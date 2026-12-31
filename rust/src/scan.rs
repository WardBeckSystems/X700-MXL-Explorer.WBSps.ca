// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The domain scan: each MXL (Media eXchange Layer) domain under the shared-memory base and each flow in it, with its
//! state.
//!
//! Two flow formats share the base:
//!
//! * **WBS (Ward-Beck Systems)** (`<domain>/<flow>/`): `flow_def.json`, `ring.header` (the 64-byte "MXL1" header: write
//!   head, write sequence, TAI (International Atomic Time) of the last write) and `ring.data` (planar Float32).
//! * **MXL** (the official SDK (Software Development Kit), `<domain>/<uuid>.mxl-flow/`): `flow_def.json` (NMOS
//!   (Networked Media Open Specifications) style), `data` (the SDK's 2048-byte `mxlFlowInfo`: `headIndex` at 0xC8,
//!   `lastWriteTime` at 0xD0, `lastReadTime` at 0xD8, TAI nanoseconds; the head index counts samples or grains since the
//!   TAI epoch, so it gives the time of the last write) and `channels` or `grains`.
//!
//! Why a separate file: the scan reads only headers and definitions. The meters (meter.rs) read samples. lib.rs
//! calls `Scanner::domains` and `Scanner::state` at most once a second, and only while a GET comes.

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

/// A flow is active while its last write is younger than this, in milliseconds.
///
/// Why: writers commit a grain each 5 … 20 milliseconds. A flow that has not written for 2 seconds has stopped.
pub const ACTIVE_MILLISECONDS: u64 = 2000;

/// "MXL1", the first 4 bytes of a WBS `ring.header`.
///
/// Why: the header is `<IIIIQQIIIIII8s>` (utils/mxl): magic, version, write head (u32 at 8), write sequence (u64 at 16),
/// TAI nanoseconds of the last write (u64 at 24). The scan reads only these, so it needs no ring library.
pub const WBS_MAGIC: u32 = 0x4D58_4C31;

/// Offset of `headIndex` in the official `data` file (`mxlFlowInfo.runtime`). Why: the SDK's flowinfo.h layout.
const MXL_RUNTIME_AT: u64 = 0xC8;

/// The format of a flow or a domain.
///
/// Why: the two formats have different files and are read in different ways (ring or GStreamer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Wbs,
    Mxl,
}

impl Format {
    /// Gives the name the API (Application Programming Interface) uses. Why: the face shows it and picks the reader by it.
    pub fn name(self) -> &'static str {
        match self {
            Format::Wbs => "wbs",
            Format::Mxl => "mxl",
        }
    }
}

/// What `flow_def.json` says about a flow. Fields mirror the definition file.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowDefinition {
    /// the flow's id (its folder's name when the file gives none)
    pub id: String,
    /// the name that a person reads (the id when the file gives none)
    pub label: String,
    /// the description (empty when the file gives none)
    pub description: String,
    /// for example `audio/float32` or `video/v210`
    pub media_type: String,
    /// samples a second (audio) or grains a second (video)
    pub rate: Option<f64>,
    /// audio channels (0 for video)
    pub channels: usize,
    /// WBS only: frames in each channel's ring
    pub buffer_length: usize,
    /// official only: the domain's label as the flow gives it
    pub domain_label: String,
    /// who wrote it: WBS or the official SDK
    pub format: Format,
    /// the flow's own folder
    pub folder: PathBuf,
}

impl FlowDefinition {
    /// True for an audio flow. Why: only audio flows have loudness; video flows are listed only.
    pub fn is_audio(&self) -> bool {
        self.media_type.starts_with("audio/")
    }
}

/// A rational `{numerator, denominator}` or a plain number as f64.
///
/// Why: the official definition gives rates as NMOS rationals, the WBS definition as numbers.
fn rate_of(value: &Value) -> Option<f64> {
    if let Some(number) = value.as_f64() {
        return (number > 0.0).then_some(number);
    }
    let numerator = value.get("numerator")?.as_f64()?;
    let denominator = value.get("denominator").and_then(Value::as_f64).unwrap_or(1.0);
    (numerator > 0.0 && denominator > 0.0).then_some(numerator / denominator)
}

/// The most channels of a flow. Why: another program writes the number, and each channel takes memory in a meter.
const MOST_CHANNELS: usize = 1024;

/// Reads a flow's `flow_def.json` in the given format.
///
/// Why: the scan and the meters need the flow's id, label, rate and width. Errors give None, and the flow is not
/// listed.
pub fn parse_definition(text: &str, format: Format, folder: &Path) -> Option<FlowDefinition> {
    let definition: Value = serde_json::from_str(text).ok()?;
    let text_of = |key: &str| definition.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let id = match format {
        Format::Wbs => text_of("flow_id"),
        Format::Mxl => text_of("id"),
    };
    let id = if id.is_empty() { folder.file_name()?.to_string_lossy().trim_end_matches(".mxl-flow").to_string() } else { id };
    let rate = definition.get("sample_rate").and_then(rate_of).or_else(|| definition.get("grain_rate").and_then(rate_of));
    // The id becomes an argument of gst-launch-1.0, and a word of its own there could start another element.
    if id.chars().any(|character| character.is_whitespace() || character.is_control() || matches!(character, '!' | '"' | '\'' | '\\')) {
        return None;
    }
    let channels = definition.get("channel_count").and_then(Value::as_u64).unwrap_or(0) as usize;
    let sound = text_of("media_type").starts_with("audio") || definition.get("sample_rate").is_some();
    // the meter holds memory for each channel and for a time at the rate
    if channels > MOST_CHANNELS || sound && rate.is_some_and(|rate| !(1_000.0..=768_000.0).contains(&rate)) {
        return None;
    }
    Some(FlowDefinition {
        label: if text_of("label").is_empty() { id.clone() } else { text_of("label") },
        id,
        description: text_of("description"),
        media_type: text_of("media_type"),
        rate,
        channels,
        buffer_length: definition.get("buffer_length").and_then(Value::as_u64).unwrap_or(0) as usize,
        domain_label: text_of("domain_label"),
        format,
        folder: folder.to_path_buf(),
    })
}

/// What the flow's header says now.
///
/// Why: the activity of a flow comes from its writer's own counters, not from the file times (a write through a
/// memory map does not always change them).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Runtime {
    /// WBS: ring position of the write head. MXL: the absolute `headIndex`.
    pub head: u64,
    /// WBS: the write sequence (one a write). MXL: the absolute `headIndex` again (samples).
    pub mark: u64,
    /// TAI nanoseconds of the last write (0 = not known)
    pub last_write_tai: u64,
    /// MXL only: TAI nanoseconds of the last read by a consumer (0 = never)
    pub last_read_tai: u64,
}

/// Reads `length` bytes at `at` of `path`. Why: the headers are small; one read each scan is cheap.
fn read_at(path: &Path, at: u64, length: usize) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = vec![0u8; length];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// The unsigned 64-bit number, little endian, at `offset` of `bytes`. Why: both headers are little endian.
fn unsigned_64_at(bytes: &[u8], offset: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[offset..offset + 8]);
    u64::from_le_bytes(word)
}

/// Reads the runtime counters of a flow.
///
/// Why: the scan and the WBS ring reader use them. None when the header is missing or not valid.
pub fn runtime(definition: &FlowDefinition) -> Option<Runtime> {
    match definition.format {
        Format::Wbs => {
            let header = read_at(&definition.folder.join("ring.header"), 0, 32)?;
            (header[0..4] == WBS_MAGIC.to_le_bytes()).then(|| Runtime {
                head: u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as u64,
                mark: unsigned_64_at(&header, 16),
                last_write_tai: unsigned_64_at(&header, 24),
                last_read_tai: 0,
            })
        }
        Format::Mxl => {
            let header = read_at(&definition.folder.join("data"), MXL_RUNTIME_AT, 24)?;
            let head = unsigned_64_at(&header, 0);
            // libmxl does not set lastWriteTime on each commit of a continuous flow. The head index counts samples
            // (grains for video) since the TAI epoch, so the head's own time is the time of the last write.
            let head_tai = definition.rate.filter(|rate| *rate > 0.0 && head > 0).map_or(0, |rate| (head as f64 * 1e9 / rate) as u64);
            Some(Runtime { head, mark: head, last_write_tai: unsigned_64_at(&header, 8).max(head_tai), last_read_tai: unsigned_64_at(&header, 16) })
        }
    }
}

/// What the scan remembers of a flow between two scans.
///
/// Why: the write rate is the change of the counters between two scans, divided by the time between them.
#[derive(Clone, Copy, Debug)]
struct Track {
    at: Instant,
    runtime: Runtime,
    write_rate_hertz: Option<f64>,
    samples_per_second: Option<f64>,
}

/// One domain as found.
#[derive(Clone, Debug)]
pub struct Domain {
    /// the domain's id (its folder's name)
    pub id: String,
    /// the name that a person reads
    pub label: String,
    /// the description (empty when no file gives one)
    pub description: String,
    /// the domain's folder
    pub path: PathBuf,
    /// other names (symbolic links in the base) of this domain
    pub aliases: Vec<String>,
    /// the flows in it
    pub flows: Vec<FlowDefinition>,
}

impl Domain {
    /// Gives the domain's format: "wbs", "mxl", "mixed" or "empty".
    ///
    /// Why: the face shows it, and an official domain needs GStreamer for its meters.
    pub fn format(&self) -> &'static str {
        let wbs = self.flows.iter().any(|flow| flow.format == Format::Wbs);
        let mxl = self.flows.iter().any(|flow| flow.format == Format::Mxl);
        match (wbs, mxl) {
            (true, true) => "mixed",
            (true, false) => "wbs",
            (false, true) => "mxl",
            _ => "empty",
        }
    }
}

/// The scanner: the definitions read so far (by file time) and the counters of the last scan.
///
/// Why: 400 flows a second must not re-read 400 definitions; the counters give the write rates.
#[derive(Default)]
pub struct Scanner {
    definitions: HashMap<PathBuf, (SystemTime, Option<FlowDefinition>)>,
    tracks: HashMap<PathBuf, Track>,
}

/// The format of a directory in a domain: a flow of one of the two formats, or None (not a flow).
///
/// Why: a domain can hold other folders (a nested domain, `access`), which are not flows.
fn flow_format(folder: &Path) -> Option<Format> {
    let name = folder.file_name()?.to_string_lossy().to_string();
    if !folder.join("flow_def.json").is_file() {
        return None;
    }
    if name.ends_with(".mxl-flow") {
        Some(Format::Mxl)
    } else if folder.join("ring.header").is_file() {
        Some(Format::Wbs)
    } else {
        None
    }
}

impl Scanner {
    /// Gives the definition of the flow in `folder`, read again only when its file time changes.
    ///
    /// Why: definitions change seldom, and a scan reads a few hundred of them.
    fn definition(&mut self, folder: &Path, format: Format) -> Option<FlowDefinition> {
        let path = folder.join("flow_def.json");
        let modified = std::fs::metadata(&path).and_then(|metadata| metadata.modified()).ok()?;
        if let Some((read_at_time, definition)) = self.definitions.get(folder) {
            if *read_at_time == modified {
                return definition.clone();
            }
        }
        let definition = std::fs::read_to_string(&path).ok().and_then(|text| parse_definition(&text, format, folder));
        self.definitions.insert(folder.to_path_buf(), (modified, definition.clone()));
        definition
    }

    /// Lists each domain under `base` and each flow in it.
    ///
    /// Why: GET /api/mxl/explorer shows them. A symbolic link to a domain in the same base is an alias of that
    /// domain, not a second domain.
    pub fn domains(&mut self, base: &Path) -> Vec<Domain> {
        let mut out: Vec<Domain> = Vec::new();
        let mut links: Vec<(String, PathBuf)> = Vec::new();
        let Ok(listing) = std::fs::read_dir(base) else { return out };
        let mut entries: Vec<_> = listing.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let id = entry.file_name().to_string_lossy().to_string();
            if !path.is_dir() {
                continue;
            }
            if entry.file_type().map(|file_type| file_type.is_symlink()).unwrap_or(false) {
                if let Ok(target) = std::fs::canonicalize(&path) {
                    if target.parent() == std::fs::canonicalize(base).ok().as_deref() {
                        links.push((id, target));
                        continue;
                    }
                }
            }
            let domain_definition: Value = std::fs::read_to_string(path.join("domain_def.json"))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or(Value::Null);
            let mut flows = Vec::new();
            if let Ok(flow_listing) = std::fs::read_dir(&path) {
                let mut folders: Vec<PathBuf> = flow_listing.flatten().map(|flow_entry| flow_entry.path()).filter(|folder| folder.is_dir()).collect();
                folders.sort();
                for folder in folders {
                    if let Some(format) = flow_format(&folder) {
                        if let Some(definition) = self.definition(&folder, format) {
                            flows.push(definition);
                        }
                    }
                }
            }
            flows.sort_by(|first, second| first.label.to_lowercase().cmp(&second.label.to_lowercase()).then(first.id.cmp(&second.id)));
            let from_flow = flows.iter().find(|flow| !flow.domain_label.is_empty()).map(|flow| flow.domain_label.clone());
            let label = domain_definition.get("label").and_then(Value::as_str).map(String::from).or(from_flow).unwrap_or_else(|| id.clone());
            let description = domain_definition.get("description").and_then(Value::as_str).unwrap_or("").to_string();
            out.push(Domain { id, label, description, path, aliases: Vec::new(), flows });
        }
        for (name, target) in links {
            if let Some(domain) = out.iter_mut().find(|domain| std::fs::canonicalize(&domain.path).ok().as_deref() == Some(target.as_path())) {
                domain.aliases.push(name);
            }
        }
        let live: std::collections::HashSet<PathBuf> = out.iter().flat_map(|domain| domain.flows.iter().map(|flow| flow.folder.clone())).collect();
        self.definitions.retain(|folder, _| live.contains(folder));
        self.tracks.retain(|folder, _| live.contains(folder));
        out
    }

    /// Gives the state of one flow now: active, age, write rate, head, and the rates measured since the last scan.
    ///
    /// Why: the FLOWS module shows a green lamp while a flow writes, and its age is the latency that a reader sees.
    pub fn state(&mut self, definition: &FlowDefinition, now_tai: u64) -> Value {
        let now = Instant::now();
        let runtime = runtime(definition);
        let mut write_rate_hertz = None;
        let mut samples_per_second = None;
        if let Some(runtime) = runtime {
            let previous = self.tracks.get(&definition.folder).copied();
            let (mut write_rate, mut sample_rate) = (None, None);
            if let Some(previous) = previous {
                let elapsed = now.duration_since(previous.at).as_secs_f64();
                // A scan that came too late (nobody looked) or too soon gives no rate; keep the last one.
                if (0.2..=8.0).contains(&elapsed) {
                    let head_moved = match definition.format {
                        Format::Wbs if definition.buffer_length > 0 => {
                            (runtime.head as i64 - previous.runtime.head as i64).rem_euclid(definition.buffer_length as i64) as f64
                        }
                        _ => runtime.head.saturating_sub(previous.runtime.head) as f64,
                    };
                    sample_rate = Some(head_moved / elapsed);
                    if definition.format == Format::Wbs {
                        write_rate = Some(runtime.mark.saturating_sub(previous.runtime.mark) as f64 / elapsed);
                    }
                } else {
                    write_rate = previous.write_rate_hertz;
                    sample_rate = previous.samples_per_second;
                }
            }
            write_rate_hertz = write_rate;
            samples_per_second = sample_rate;
            self.tracks.insert(
                definition.folder.clone(),
                Track { at: now, runtime, write_rate_hertz: write_rate, samples_per_second: sample_rate },
            );
        }
        let age_milliseconds = runtime.filter(|counters| counters.last_write_tai > 0).map(|counters| now_tai.saturating_sub(counters.last_write_tai) / 1_000_000);
        let read_age_milliseconds = runtime.filter(|counters| counters.last_read_tai > 0).map(|counters| now_tai.saturating_sub(counters.last_read_tai) / 1_000_000);
        let active = age_milliseconds.map(|age| age < ACTIVE_MILLISECONDS).unwrap_or(false);
        let round = |value: Option<f64>| value.map(|number| (number * 10.0).round() / 10.0);
        let mut state = Map::new();
        state.insert("id".into(), json!(definition.id));
        state.insert("label".into(), json!(definition.label));
        state.insert("media_type".into(), json!(definition.media_type));
        state.insert("rate".into(), json!(definition.rate));
        state.insert("channels".into(), json!(definition.channels));
        state.insert("format".into(), json!(definition.format.name()));
        state.insert("active".into(), json!(active));
        state.insert("age_ms".into(), json!(age_milliseconds));
        state.insert("write_rate_hz".into(), json!(round(write_rate_hertz)));
        state.insert("samples_per_s".into(), json!(round(samples_per_second)));
        state.insert("head".into(), json!(runtime.map(|counters| counters.head)));
        if definition.format == Format::Mxl {
            state.insert("read_age_ms".into(), json!(read_age_milliseconds));
        }
        Value::Object(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder for one test. Why: tests must not touch the live /dev/shm/mxl.
    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("wbs-mxl-explorer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A definition that no real flow has is not listed.
    #[test]
    fn a_definition_out_of_range_is_not_listed() {
        let read = |id: &str, channels: u64, rate: f64| parse_definition(&json!({"id": id, "media_type": "audio/float32", "sample_rate": rate, "channel_count": channels}).to_string(), Format::Mxl, Path::new("/nowhere/x.mxl-flow")).is_some();
        assert!(read("25030044-0440-4417-1000-000000000002", 64, 48_000.0));
        assert!(!read("a", 1 << 40, 48_000.0) && !read("a", 2, 1e12) && !read("a", 2, 0.001));
        assert!(!read("a ! filesink location=/x", 2, 48_000.0));
    }

    #[test]
    fn official_flow_definition_parses() {
        let text = r#"{"id":"25030044-0440-4417-1000-000000000002","label":"POD-33-1kHz-Reference",
            "media_type":"audio/float32","sample_rate":{"numerator":48000,"denominator":1},"channel_count":2,
            "domain_label":"Ward-Beck Test Signals"}"#;
        let definition = parse_definition(text, Format::Mxl, Path::new("/x/25030044-0440-4417-1000-000000000002.mxl-flow")).unwrap();
        assert_eq!(definition.id, "25030044-0440-4417-1000-000000000002");
        assert_eq!(definition.label, "POD-33-1kHz-Reference");
        assert_eq!(definition.rate, Some(48000.0));
        assert_eq!(definition.channels, 2);
        assert!(definition.is_audio());
        assert_eq!(definition.domain_label, "Ward-Beck Test Signals");
        let video = parse_definition(r#"{"label":"V","media_type":"video/v210","grain_rate":{"numerator":30000,"denominator":1001}}"#, Format::Mxl, Path::new("/x/abc.mxl-flow")).unwrap();
        assert_eq!(video.id, "abc");
        assert!((video.rate.unwrap() - 29.97).abs() < 0.01);
        assert!(!video.is_audio());
    }

    #[test]
    fn wbs_flow_definition_parses() {
        let text = r#"{"domain_id":"domain-wbs-dmf-01","flow_id":"wbs-a566-bus1","label":"A566 BUS 1","media_type":"audio/float32","sample_rate":48000,"channel_count":1,"buffer_length":480000}"#;
        let definition = parse_definition(text, Format::Wbs, Path::new("/x/wbs-a566-bus1")).unwrap();
        assert_eq!((definition.id.as_str(), definition.rate, definition.channels, definition.buffer_length), ("wbs-a566-bus1", Some(48000.0), 1, 480000));
    }

    #[test]
    fn domain_scan_of_a_temporary_folder() {
        let base = scratch("scan");
        // A WBS domain with one flow.
        let flow = base.join("domain-wbs").join("wbs-tone");
        std::fs::create_dir_all(&flow).unwrap();
        std::fs::write(flow.join("flow_def.json"), r#"{"flow_id":"wbs-tone","label":"TONE","media_type":"audio/float32","sample_rate":48000,"channel_count":2,"buffer_length":4800}"#).unwrap();
        let tai = wbs_common::current_tai_nanoseconds();
        let mut header = vec![0u8; 64];
        header[0..4].copy_from_slice(&WBS_MAGIC.to_le_bytes());
        header[8..12].copy_from_slice(&100u32.to_le_bytes());
        header[16..24].copy_from_slice(&7u64.to_le_bytes());
        header[24..32].copy_from_slice(&tai.to_le_bytes());
        std::fs::write(flow.join("ring.header"), header).unwrap();
        // An official domain with one flow and a label.
        let official = base.join("domain-mxl");
        let official_flow = official.join("1234.mxl-flow");
        std::fs::create_dir_all(&official_flow).unwrap();
        std::fs::write(official.join("domain_def.json"), r#"{"label":"Official"}"#).unwrap();
        std::fs::write(official_flow.join("flow_def.json"), r#"{"id":"1234","label":"A","media_type":"audio/float32","sample_rate":{"numerator":48000,"denominator":1},"channel_count":2}"#).unwrap();
        let mut data = vec![0u8; 2048];
        data[0xC8..0xD0].copy_from_slice(&96000u64.to_le_bytes());
        data[0xD0..0xD8].copy_from_slice(&(tai - 10_000_000_000).to_le_bytes());
        std::fs::write(official_flow.join("data"), &data).unwrap();
        // An empty domain, a folder that is not a flow, and an alias.
        std::fs::create_dir_all(base.join("domain-empty").join("not-a-flow")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("domain-mxl"), base.join("mxl-alias")).unwrap();

        let mut scanner = Scanner::default();
        let domains = scanner.domains(&base);
        let ids: Vec<&str> = domains.iter().map(|domain| domain.id.as_str()).collect();
        assert_eq!(ids, ["domain-empty", "domain-mxl", "domain-wbs"]);
        assert_eq!(domains[0].format(), "empty");
        assert_eq!(domains[1].format(), "mxl");
        assert_eq!(domains[1].label, "Official");
        #[cfg(unix)]
        assert_eq!(domains[1].aliases, ["mxl-alias"]);
        assert_eq!(domains[2].format(), "wbs");
        let wbs_state = scanner.state(&domains[2].flows[0], tai + 5_000_000);
        assert_eq!(wbs_state["active"], true);
        assert_eq!(wbs_state["age_ms"], 5);
        assert_eq!(wbs_state["head"], 100);
        let mxl_state = scanner.state(&domains[1].flows[0], tai);
        assert_eq!(mxl_state["active"], false);
        assert_eq!(mxl_state["age_ms"], 10_000);
        assert_eq!(mxl_state["head"], 96000);
        let _ = std::fs::remove_dir_all(&base);
    }
}
