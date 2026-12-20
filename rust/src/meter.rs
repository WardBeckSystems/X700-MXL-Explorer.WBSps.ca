// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The flow meters: peak and loudness of the flows that someone looks at.
//!
//! * A meter starts on the first GET of its flow and stops 5 seconds after the last GET ("lazy off screen").
//! * At most `MOST_METERS` flows are metered at the same time, and of them at most `MOST_GSTREAMER` official ones.
//! * A WBS (Ward-Beck Systems) flow is read from its ring (`ring.data`, planar Float32) each 50 milliseconds.
//! * An official flow is read through GStreamer (gstreamer.rs): a child process gives `F32LE` interleaved on its standard
//!   output.
//! * Each 200 milliseconds the meter keeps the peaks and momentary / short-term loudness; the history holds 5 minutes
//!   (1500 points).
//!
//! Why a separate file: the samples, the threads and the child processes are here; lib.rs only answers the GETs.

use crate::loudness::Loudness;
use crate::scan::{self, FlowDefinition, Format};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Most flows metered at the same time. Why: each meter is a thread. The IN and OUT meters of a module's circuit board
/// are two, and one board after the other on two pages found the four of before taken (XTM.WBSps.ca#165).
pub const MOST_METERS: usize = 16;
/// Most official flows metered at the same time. Why: each of these is a child process too.
pub const MOST_GSTREAMER: usize = 4;
/// A meter stops this long after its last GET. Why: a flow that nobody looks at is not read.
pub const IDLE: Duration = Duration::from_secs(5);
/// Interval of the history and of the peaks, in milliseconds. Why: the face polls at 250 milliseconds; 200
/// milliseconds keeps each poll new.
pub const EVERY_MILLISECONDS: u64 = 200;
/// History length: 5 minutes of points. Why: the analyzers keep 5 minutes, never more.
pub const HISTORY: usize = (300_000 / EVERY_MILLISECONDS) as usize;
/// The ring reader's tick. Why: 50 milliseconds keeps the reads small and the momentary window current.
const TICK: Duration = Duration::from_millis(50);

/// What a meter shows. Why: the meter thread writes it, the GETs read it.
struct Level {
    loudness: Loudness,
    peaks: Vec<f32>,
    /// true peaks of the last interval (XTM (Ward-Beck XTM console) issue 116)
    true_peaks: Vec<f32>,
    momentary: Option<f64>,
    short_term: Option<f64>,
    history: VecDeque<[Option<f32>; 2]>,
    /// points pushed since the start (the GET's `since` counts from it)
    pushed: u64,
    frames: u64,
    error: String,
}

/// One meter: its flow, the time of its last GET, its level.
///
/// Why: the registry finds a meter by its flow, and the thread stops when `asked` is old.
pub struct Meter {
    definition: FlowDefinition,
    domain_folder: PathBuf,
    started: Instant,
    asked: Mutex<Instant>,
    stop: AtomicBool,
    level: Mutex<Level>,
}

/// Locks a mutex; a panic in another holder does not stop the meter. Why: the meters must not poison each other.
fn lock<Guarded>(mutex: &Mutex<Guarded>) -> std::sync::MutexGuard<'_, Guarded> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The meters that run, by `<domain>/<flow>`. Why: one meter for each flow, however many faces look at it.
fn registry() -> &'static Mutex<HashMap<String, Arc<Meter>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<Meter>>>> = OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}

/// Gives the meter of `definition` (in `domain_folder`), and starts it on the first call.
///
/// Why: GET /api/mxl/explorer/flow calls it each poll; the call also keeps the meter running.
/// Errors: the flow is not audio, or `MOST_METERS` meters (`MOST_GSTREAMER` for an official flow) run already.
pub fn ask(key: &str, definition: &FlowDefinition, domain_folder: &Path) -> Result<Arc<Meter>, String> {
    let mut meters = lock(registry());
    if let Some(meter) = meters.get(key) {
        if meter.definition == *definition {
            *lock(&meter.asked) = Instant::now();
            return Ok(meter.clone());
        }
        // The writer made the flow again with another format (a mixer whose input became wider): the old meter ends.
        meter.stop.store(true, Ordering::Relaxed);
        meters.remove(key);
    }
    if !definition.is_audio() {
        return Err(format!("{} is not audio: it is listed only", definition.media_type));
    }
    let official = meters.values().filter(|meter| matches!(meter.definition.format, Format::Mxl)).count();
    for (full, most) in [
        (meters.len() >= MOST_METERS, MOST_METERS),
        (matches!(definition.format, Format::Mxl) && official >= MOST_GSTREAMER, MOST_GSTREAMER),
    ] {
        if full {
            return Err(format!("{most} flows are metered already: close one, or wait 5 s"));
        }
    }
    let meter = Arc::new(Meter {
        definition: definition.clone(),
        domain_folder: domain_folder.to_path_buf(),
        started: Instant::now(),
        asked: Mutex::new(Instant::now()),
        stop: AtomicBool::new(false),
        level: Mutex::new(Level {
            loudness: Loudness::new(definition.rate.unwrap_or(48000.0), definition.channels.max(1)),
            peaks: vec![0.0; definition.channels.max(1)],
            true_peaks: vec![0.0; definition.channels.max(1)],
            momentary: None,
            short_term: None,
            history: VecDeque::with_capacity(HISTORY),
            pushed: 0,
            frames: 0,
            error: String::new(),
        }),
    });
    meters.insert(key.to_string(), meter.clone());
    let (thread_meter, thread_key) = (meter.clone(), key.to_string());
    let spawned = std::thread::Builder::new().name("mxl-explorer-meter".into()).spawn(move || {
        run(&thread_meter);
        let mut meters = lock(registry());
        // (not the meter that came after this one, see `ask`)
        if meters.get(&thread_key).is_some_and(|listed| Arc::ptr_eq(listed, &thread_meter)) {
            meters.remove(&thread_key);
        }
    });
    if let Err(spawn_error) = spawned {
        meters.remove(key);
        return Err(format!("meter thread: {spawn_error}"));
    }
    Ok(meter)
}

/// The flow ids that are metered now. Why: the plugin's device lists what it reads (BCP-008 status).
pub fn metered() -> Vec<String> {
    lock(registry()).values().map(|meter| meter.definition.id.clone()).collect()
}

/// The dBFS value of a linear peak, rounded to 0.1 decibels; None for silence. Why: the face draws bars in dBFS.
fn dbfs(peak: f32) -> Option<f64> {
    (peak > 0.0).then(|| ((20.0 * (peak as f64).log10()) * 10.0).round() / 10.0)
}

/// A LUFS (Loudness Units relative to Full Scale) value rounded to 0.1, None when it is not a number (silence or a
/// window not yet full).
///
/// Why: JSON (JavaScript Object Notation) has no −∞; the face shows a dash.
fn round_to_tenth(value: Option<f64>) -> Option<f32> {
    value.filter(|number| number.is_finite()).map(|number| ((number * 10.0).round() / 10.0) as f32)
}

impl Meter {
    /// The meter's readout: peaks (sample peak dBFS and true peak in decibels), momentary and short-term loudness, and
    /// the history after point `since` (all of it when `since` is None).
    ///
    /// Why: the face asks only for the points it does not have, so a 250 millisecond poll stays small.
    pub fn readout(&self, since: Option<u64>) -> Value {
        let level = lock(&self.level);
        let have = level.history.len() as u64;
        let first = level.pushed - have; // the number of the oldest point kept
        let from = match since {
            Some(point) if point >= first && point <= level.pushed => (point - first) as usize,
            _ => 0,
        };
        let points: Vec<Value> = level.history.iter().skip(from).map(|point| json!([point[0], point[1]])).collect();
        json!({
            "metering": {
                "source": match self.definition.format { Format::Wbs => "ring", Format::Mxl => "gstreamer" },
                "running_s": (self.started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
                "frames": level.frames,
                "error": level.error,
            },
            "peak_dbfs": level.peaks.iter().map(|peak| dbfs(*peak)).collect::<Vec<_>>(),
            "tp_dbtp": level.true_peaks.iter().map(|peak| dbfs(*peak)).collect::<Vec<_>>(),
            "momentary_lufs": round_to_tenth(level.momentary),
            "short_term_lufs": round_to_tenth(level.short_term),
            "history": {"every_ms": EVERY_MILLISECONDS, "max": HISTORY, "next": level.pushed, "from": first + from as u64, "points": points},
        })
    }

    /// Feeds samples into the loudness meter. Why: both readers end here.
    fn feed(&self, planar: &[Vec<f32>]) {
        let mut level = lock(&self.level);
        level.frames += planar.first().map_or(0, |channel| channel.len() as u64);
        level.loudness.feed(planar);
    }

    /// Keeps one point: the peaks of the last 200 milliseconds, momentary and short-term loudness, into the history.
    ///
    /// Why: the face draws 5 minutes of both loudness values, and its peak bars read the last interval.
    fn publish(&self) {
        let mut level = lock(&self.level);
        level.peaks = level.loudness.take_peaks();
        level.true_peaks = level.loudness.take_true_peaks();
        level.momentary = level.loudness.momentary();
        level.short_term = level.loudness.short_term();
        let point = [round_to_tenth(level.momentary), round_to_tenth(level.short_term)];
        if level.history.len() >= HISTORY {
            level.history.pop_front();
        }
        level.history.push_back(point);
        level.pushed += 1;
    }

    /// Writes the meter's fault (empty = none). Why: the FLOW module shows it as a dot alarm.
    fn set_error(&self, error: &str) {
        lock(&self.level).error = error.to_string();
    }

    /// True while a GET came in the last `IDLE`. Why: the thread stops when nobody looks.
    fn wanted(&self) -> bool {
        lock(&self.asked).elapsed() < IDLE && !self.stop.load(Ordering::Relaxed)
    }
}

/// The meter's thread: reads its flow until nobody asks for 5 seconds.
///
/// Why: one thread for each metered flow; it ends by itself.
fn run(meter: &Arc<Meter>) {
    match meter.definition.format {
        Format::Wbs => run_ring(meter),
        Format::Mxl => run_gstreamer(meter),
    }
}

/// Reads `count` frames of each channel from ring position `start` of a WBS `ring.data` (planar, wrapping).
///
/// Why: the WBS ring holds channel `channel` at `channel × buffer_length` floats; a read can wrap at the end of the
/// ring.
pub fn read_ring(file: &mut std::fs::File, ring_length: usize, channels: usize, start: usize, count: usize) -> Vec<Vec<f32>> {
    (0..channels)
        .map(|channel| {
            let mut out = Vec::with_capacity(count);
            let (mut position, mut left) = (start % ring_length, count.min(ring_length));
            while left > 0 {
                let take = left.min(ring_length - position);
                let mut raw = vec![0u8; take * 4];
                let read = file.seek(SeekFrom::Start(((channel * ring_length + position) * 4) as u64)).is_ok() && file.read_exact(&mut raw).is_ok();
                if !read {
                    raw.fill(0);
                }
                out.extend(raw.chunks_exact(4).map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])));
                left -= take;
                position = 0;
            }
            out
        })
        .collect()
}

/// The WBS reader: each 50 milliseconds, the frames between the last head and the new head.
///
/// Why: a WBS flow's ring is a file in shared memory; reading it costs no copy of the writer's work. The first read
/// takes the last 3 seconds, so the short-term loudness is full at once.
fn run_ring(meter: &Arc<Meter>) {
    let definition = &meter.definition;
    let ring_length = definition.buffer_length;
    let rate = definition.rate.unwrap_or(48000.0) as usize;
    if ring_length == 0 {
        return meter.set_error("the flow has no ring length");
    }
    let open = || std::fs::File::open(definition.folder.join("ring.data"));
    let mut file = match open() {
        Ok(opened) => opened,
        Err(open_error) => return meter.set_error(&format!("ring.data: {open_error}")),
    };
    let mut last: Option<usize> = None;
    let mut next_publish = Instant::now();
    while meter.wanted() {
        if let Some(runtime) = scan::runtime(definition) {
            let head = runtime.head as usize % ring_length;
            let (start, frame_count) = match last {
                None => ((head + ring_length - (3 * rate).min(ring_length - 1)) % ring_length, (3 * rate).min(ring_length - 1)),
                Some(last_head) => (last_head, (head + ring_length - last_head) % ring_length),
            };
            // A reader more than half a ring behind skips to the live edge.
            let frame_count = if frame_count > ring_length / 2 { 0 } else { frame_count };
            if frame_count > 0 {
                let planar = read_ring(&mut file, ring_length, definition.channels.max(1), start, frame_count);
                meter.feed(&planar);
            }
            last = Some(head);
            meter.set_error("");
        } else {
            meter.set_error("ring.header: not readable");
        }
        if Instant::now() >= next_publish {
            meter.publish();
            next_publish = next_tick(next_publish);
            // The writer made the flow again: its ring is a new file, and the open one is deleted.
            if let (Ok(new), Ok(old)) = (open(), file.metadata()) {
                if !new.metadata().is_ok_and(|new_metadata| same_file(&new_metadata, &old)) {
                    (file, last) = (new, None);
                }
            }
        }
        std::thread::sleep(TICK);
    }
}

/// Gives true when both are the same file. Why: a flow that its writer made again has a new `ring.data`.
#[cfg(unix)]
fn same_file(first: &std::fs::Metadata, second: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (first.dev(), first.ino()) == (second.dev(), second.ino())
}
/// Gives true when both are the same file, as well as the file times tell it. Why: see the Unix one.
#[cfg(not(unix))]
fn same_file(first: &std::fs::Metadata, second: &std::fs::Metadata) -> bool {
    first.created().ok() == second.created().ok()
}

/// The time of the next history point: 200 milliseconds on, or now when the thread fell behind by more than 1 second.
///
/// Why: the points stay 200 milliseconds apart on average, and a stalled thread does not push a burst of copies.
fn next_tick(tick: Instant) -> Instant {
    let next = tick + Duration::from_millis(EVERY_MILLISECONDS);
    let now = Instant::now();
    if next + Duration::from_secs(1) < now { now } else { next }
}

/// De-interleaves `F32LE` frames into planar channels. Why: GStreamer gives interleaved samples, the meter planar.
pub fn deinterleave(bytes: &[u8], channels: usize) -> Vec<Vec<f32>> {
    let frames = bytes.len() / 4 / channels.max(1);
    let mut out = vec![Vec::with_capacity(frames); channels];
    for (sample_index, sample_bytes) in bytes.chunks_exact(4).take(frames * channels).enumerate() {
        out[sample_index % channels].push(f32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sample_bytes[3]]));
    }
    out
}

/// The GStreamer reader: a gst-launch-1.0 child, its standard output read on a second thread. A child that ends starts
/// again after 2 seconds while the flow is wanted.
///
/// Why: official MXL (Media eXchange Layer) flows are read through GStreamer mxlsrc (user, 2026-12-12: "this requires
/// the G-streamer input").
fn run_gstreamer(meter: &Arc<Meter>) {
    let channels = meter.definition.channels.max(1);
    let mut next_publish = Instant::now();
    while meter.wanted() {
        let mut child = match crate::gstreamer::spawn(&meter.domain_folder, &meter.definition.id) {
            Ok(child) => child,
            Err(spawn_error) => {
                meter.set_error(&spawn_error);
                meter.publish();
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        meter.set_error("");
        let tail = Arc::new(Mutex::new(String::new()));
        if let Some(error_output) = child.stderr.take() {
            let tail = tail.clone();
            let _ = std::thread::Builder::new().name("mxl-explorer-gst-err".into()).spawn(move || {
                for line in BufReader::new(error_output).lines().map_while(Result::ok) {
                    let line = line.trim().to_string();
                    if !line.is_empty() {
                        *lock(&tail) = line;
                    }
                }
            });
        }
        let done = Arc::new(AtomicBool::new(false));
        if let Some(mut output) = child.stdout.take() {
            let (thread_meter, thread_done) = (meter.clone(), done.clone());
            let _ = std::thread::Builder::new().name("mxl-explorer-gst-rd".into()).spawn(move || {
                let frame = 4 * channels;
                let mut buffer = vec![0u8; 1024 * frame];
                let mut keep: Vec<u8> = Vec::new();
                while let Ok(byte_count) = output.read(&mut buffer) {
                    if byte_count == 0 {
                        break;
                    }
                    keep.extend_from_slice(&buffer[..byte_count]);
                    let whole = keep.len() / frame * frame;
                    if whole > 0 {
                        thread_meter.feed(&deinterleave(&keep[..whole], channels));
                        keep.drain(..whole);
                    }
                }
                thread_done.store(true, Ordering::Release);
            });
        }
        while meter.wanted() && !done.load(Ordering::Acquire) {
            if Instant::now() >= next_publish {
                meter.publish();
                next_publish += Duration::from_millis(EVERY_MILLISECONDS);
            }
            std::thread::sleep(TICK);
        }
        let _ = child.kill();
        let _ = child.wait();
        if meter.wanted() {
            let last_line = lock(&tail).clone();
            meter.set_error(&format!("GStreamer stopped{}", if last_line.is_empty() { String::new() } else { format!(": {last_line}") }));
            meter.publish();
            std::thread::sleep(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deinterleave_splits_frames() {
        let bytes: Vec<u8> = [1.0f32, 2.0, 3.0, 4.0, 5.0].iter().flat_map(|sample| sample.to_le_bytes()).collect();
        assert_eq!(deinterleave(&bytes, 2), vec![vec![1.0, 3.0], vec![2.0, 4.0]]);
    }

    #[test]
    fn ring_reads_wrap() {
        let path = std::env::temp_dir().join(format!("wbs-mxl-explorer-ring-{}", std::process::id()));
        // 2 channels × 4 frames: channel 0 = 0 1 2 3, channel 1 = 10 11 12 13
        let bytes: Vec<u8> = [0.0f32, 1.0, 2.0, 3.0, 10.0, 11.0, 12.0, 13.0].iter().flat_map(|sample| sample.to_le_bytes()).collect();
        std::fs::write(&path, bytes).unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        assert_eq!(read_ring(&mut file, 4, 2, 3, 3), vec![vec![3.0, 0.0, 1.0], vec![13.0, 10.0, 11.0]]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decibels() {
        assert_eq!(dbfs(0.1), Some(-20.0));
        assert_eq!(dbfs(0.0), None);
        assert_eq!(round_to_tenth(Some(f64::NEG_INFINITY)), None);
        assert_eq!(round_to_tenth(Some(-23.04)), Some(-23.0));
    }
}
