// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GStreamer for the official MXL (Media eXchange Layer) flows: where `gst-launch-1.0` and libmxl are, whether the `mxlsrc` element is
//! installed, and the reader child process.
//!
//! The reader is one `gst-launch-1.0` child for each metered flow (`fdsink fd=1` is the standard output):
//!
//! `mxlsrc domain=<domain folder> audio-flow-id=<uuid> ! audioconvert ! audio/x-raw,format=F32LE,layout=interleaved ! fdsink fd=1`
//!
//! The Tap reads the raw samples from the child's standard output. Nothing links to GStreamer, so the Tap builds
//! without it.
//! `mxlsrc` comes from the MXL SDK's (Software Development Kit's) `rust/gst-mxl-rs` (libgstmxl). It loads libmxl, so the child gets the libmxl
//! folder on `LD_LIBRARY_PATH`.
//!
//! Why a separate file: the official flows need GStreamer and the WBS (Ward-Beck Systems) flows do not. meter.rs calls `spawn`, lib.rs
//! shows `describe`.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const LAUNCH: &str = if cfg!(windows) { "gst-launch-1.0.exe" } else { "gst-launch-1.0" };
const INSPECT: &str = if cfg!(windows) { "gst-inspect-1.0.exe" } else { "gst-inspect-1.0" };
const LIBMXL: &str = if cfg!(windows) {
    "mxl.dll"
} else if cfg!(target_os = "macos") {
    "libmxl.dylib"
} else {
    "libmxl.so"
};
/// The variable that the loader reads for the libmxl folder. Why: mxlsrc opens libmxl by name.
const LIBRARY_PATH_VARIABLE: &str = if cfg!(windows) {
    "PATH"
} else if cfg!(target_os = "macos") {
    "DYLD_LIBRARY_PATH"
} else {
    "LD_LIBRARY_PATH"
};

/// Folders that the official GStreamer installers use.
///
/// Why: on Windows and macOS, gst-launch-1.0 is often not on PATH.
fn known_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if cfg!(windows) {
        for variable in ["GSTREAMER_1_0_ROOT_MSVC_X86_64", "GSTREAMER_1_0_ROOT_X86_64"] {
            if let Ok(root) = std::env::var(variable) {
                folders.push(Path::new(&root).join("bin"));
            }
        }
        folders.push(PathBuf::from(r"C:\gstreamer\1.0\msvc_x86_64\bin"));
    } else if cfg!(target_os = "macos") {
        folders.push(PathBuf::from("/Library/Frameworks/GStreamer.framework/Versions/1.0/bin"));
        folders.push(PathBuf::from("/opt/homebrew/bin"));
        folders.push(PathBuf::from("/usr/local/bin"));
    }
    folders
}

/// Finds gst-launch-1.0: `WBS_GST_LAUNCH`, then PATH, then the installers' folders.
///
/// Why: the official flows are read only through GStreamer (user, 2026-12-12: "this requires the G-streamer input").
pub fn find_launch() -> Option<PathBuf> {
    if let Ok(configured) = std::env::var("WBS_GST_LAUNCH") {
        let configured = PathBuf::from(configured.trim());
        return configured.is_file().then_some(configured);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(known_folders()).map(|folder| folder.join(LAUNCH)).find(|candidate| candidate.is_file())
}

/// The folders where libmxl can be, in the order of the search.
///
/// Why: mxlsrc loads libmxl, which is seldom on the loader's path. `WBS_MXL_LIB_DIR` overrides the list.
pub fn library_folders() -> Vec<PathBuf> {
    if let Ok(configured) = std::env::var("WBS_MXL_LIB_DIR") {
        if !configured.trim().is_empty() {
            return vec![PathBuf::from(configured.trim())];
        }
    }
    let mut folders = Vec::new();
    if let Some(folder) = std::env::current_exe().ok().and_then(|executable| executable.parent().map(Path::to_path_buf)) {
        folders.push(folder.join("lib"));
        folders.push(folder.clone());
    }
    // The MXL SDK's own build in the Tap's tree (modules/<repository>/rust → the Tap's root).
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../MXL-SDK/build");
    for preset in ["Linux-Clang-Release", "Linux-GCC-Release", "Linux-Clang-Debug", "Linux-GCC-Debug", "Darwin-Clang-Release"] {
        folders.push(sdk.join(preset).join("lib"));
    }
    folders.push(PathBuf::from("/opt/mxl/lib"));
    folders.push(PathBuf::from("/usr/local/lib"));
    folders
}

/// The first folder of `library_folders` that holds libmxl. Why: it goes on the child's library path.
pub fn library_folder() -> Option<PathBuf> {
    library_folders().into_iter().find(|folder| folder.join(LIBMXL).is_file()).and_then(|folder| folder.canonicalize().ok().or(Some(folder)))
}

/// Puts `folder` first on the child's library path. Why: mxlsrc in the child must find libmxl.
fn with_library(command: &mut Command, folder: Option<&Path>) {
    let Some(folder) = folder else { return };
    let old = std::env::var_os(LIBRARY_PATH_VARIABLE).unwrap_or_default();
    let mut parts = vec![folder.to_path_buf()];
    parts.extend(std::env::split_paths(&old));
    if let Ok(joined) = std::env::join_paths(parts) {
        command.env(LIBRARY_PATH_VARIABLE, joined);
    }
}

/// What the probe found.
///
/// Why: the face shows a GStreamer alarm when an official domain exists and mxlsrc is missing.
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub launch: Option<PathBuf>,
    pub mxlsrc: bool,
    pub library_folder: Option<PathBuf>,
    pub checking: bool,
    at: Option<Instant>,
}

/// Runs `gst-inspect-1.0 mxlsrc` with the libmxl folder; true when it exits 0 within 20 seconds.
///
/// Why: the element can be missing although GStreamer is installed. The first run can rebuild GStreamer's registry,
/// which takes some seconds.
fn has_mxlsrc(launch: &Path, library: Option<&Path>) -> bool {
    let mut command = Command::new(launch.with_file_name(INSPECT));
    command.arg("mxlsrc").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    with_library(&mut command, library);
    let Ok(mut child) = command.spawn() else { return false };
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// The last probe. Why: the GETs read it while a new probe runs.
fn probe_cell() -> &'static Mutex<Probe> {
    static PROBE: OnceLock<Mutex<Probe>> = OnceLock::new();
    PROBE.get_or_init(Default::default)
}

/// Gives the last probe, and starts a new probe in the background when it is due (the first call, then once a
/// minute while mxlsrc is missing).
///
/// Why: a GET must not wait for gst-inspect. GStreamer or the element can be installed while the Tap runs.
pub fn probe() -> Probe {
    let mut last = probe_cell().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let due = match last.at {
        None => true,
        Some(at) => !last.mxlsrc && at.elapsed() > Duration::from_secs(60),
    };
    if due && !last.checking {
        last.checking = true;
        last.at = Some(Instant::now());
        let _ = std::thread::Builder::new().name("mxl-explorer-gst".into()).spawn(|| {
            let launch = find_launch();
            let library = library_folder();
            let mxlsrc = launch.as_deref().map(|launch_path| has_mxlsrc(launch_path, library.as_deref())).unwrap_or(false);
            if !mxlsrc {
                wbs_log::log_limited(wbs_log::Level::Info, "MXL EXPLORER", "no-mxlsrc", Duration::from_secs(3600), &hint_for(launch.is_some(), false, library.is_some()));
            }
            let mut found = probe_cell().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            *found = Probe { launch, mxlsrc, library_folder: library, checking: false, at: Some(Instant::now()) };
        });
    }
    last.clone()
}

/// What to do to read official flows. Why: the API (Application Programming Interface) and the face's alarm say how to
/// fix it.
fn hint_for(launch: bool, mxlsrc: bool, library: bool) -> String {
    if !launch {
        "GStreamer not found: install gst-launch-1.0 (Debian/Ubuntu: gstreamer1.0-tools gstreamer1.0-plugins-base), or set WBS_GST_LAUNCH".into()
    } else if !mxlsrc && !library {
        "mxlsrc needs libmxl: build the MXL SDK (MXL-SDK/build/<preset>/lib) or set WBS_MXL_LIB_DIR".into()
    } else if !mxlsrc {
        "GStreamer has no mxlsrc: build MXL-SDK rust/gst-mxl-rs and copy libgstmxl to ~/.local/share/gstreamer-1.0/plugins (or GST_PLUGIN_PATH)".into()
    } else {
        String::new()
    }
}

/// GStreamer as GET /api/mxl/explorer shows it: `{launch, mxlsrc, lib_dir, checking, hint}`.
///
/// Why: without GStreamer, the WBS flows still meter, and the face tells why the official flows do not.
pub fn describe() -> Value {
    let probed = probe();
    json!({
        "launch": probed.launch.is_some(),
        "mxlsrc": probed.mxlsrc,
        "path": probed.launch.as_ref().map(|launch| launch.display().to_string()),
        "lib_dir": probed.library_folder.as_ref().map(|folder| folder.display().to_string()),
        "checking": probed.checking,
        "hint": if probed.checking { String::new() } else { hint_for(probed.launch.is_some(), probed.mxlsrc, probed.library_folder.is_some()) },
    })
}

/// The gst-launch-1.0 arguments that read one official audio flow as `F32LE` interleaved on the standard output.
///
/// Why: one place for the pipeline, so the test checks it.
pub fn reader_arguments(domain_folder: &Path, flow_id: &str) -> Vec<String> {
    vec![
        "-q".into(),
        "mxlsrc".into(),
        format!("domain={}", domain_folder.display()),
        format!("audio-flow-id={flow_id}"),
        "!".into(),
        "audioconvert".into(),
        "!".into(),
        "audio/x-raw,format=F32LE,layout=interleaved".into(),
        "!".into(),
        "fdsink".into(),
        "fd=1".into(),
    ]
}

/// Starts the reader child for one official audio flow; its standard output gives the samples, its standard error the
/// faults.
///
/// Why: the meter of an official flow reads through GStreamer. On Linux the child dies with the Tap.
pub fn spawn(domain_folder: &Path, flow_id: &str) -> Result<Child, String> {
    let probed = probe();
    let Some(launch) = probed.launch else { return Err(hint_for(false, false, false)) };
    if !probed.mxlsrc {
        return Err(if probed.checking { "GStreamer: looking for mxlsrc".into() } else { hint_for(true, false, probed.library_folder.is_some()) });
    }
    let mut command = Command::new(launch);
    command.args(reader_arguments(domain_folder, flow_id)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    with_library(&mut command, probed.library_folder.as_deref());
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    command.spawn().map_err(|spawn_error| format!("gst-launch-1.0: {spawn_error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_pipeline() {
        let arguments = reader_arguments(Path::new("/dev/shm/mxl/d"), "abc").join(" ");
        assert_eq!(arguments, "-q mxlsrc domain=/dev/shm/mxl/d audio-flow-id=abc ! audioconvert ! audio/x-raw,format=F32LE,layout=interleaved ! fdsink fd=1");
    }

    #[test]
    fn hints_name_the_missing_part() {
        assert!(hint_for(false, false, false).contains("GStreamer not found"));
        assert!(hint_for(true, false, false).contains("libmxl"));
        assert!(hint_for(true, false, true).contains("gst-mxl-rs"));
        assert!(hint_for(true, true, true).is_empty());
    }
}
