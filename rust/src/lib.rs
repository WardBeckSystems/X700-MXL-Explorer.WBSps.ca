// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MXL DOMAIN EXPLORER: each MXL (Media eXchange Layer) domain on this machine, each flow in it, its state and its
//! loudness.
//!
//! The user asked for it (user, 2026-12-12: "have a look at the MXL engine and be sure that there is a domain
//! explorer", "this requires the G-streamer input").
//!
//! * `GET /api/mxl/explorer`: the domains under the shared-memory base (`wbs_common::shared_memory_base()`, Linux
//!   `/dev/shm/mxl`), each flow with its state (scan.rs), and GStreamer's state (gstreamer.rs). The scan runs at most once
//!   a second, and only while GETs come.
//! * `GET /api/mxl/explorer/flow?domain=<id>&flow=<id>[&since=<n>]`: one flow, with its peaks, its momentary and
//!   short-term loudness and 5 minutes of history (meter.rs, loudness.rs). WBS (Ward-Beck Systems) flows are read from
//!   their ring, official MXL flows through GStreamer `mxlsrc`.
//!
//! The XTM (Ward-Beck XTM console) shows it under MOIP (Media over Internet Protocol) → MXL EXPLORER (`web/index.ts`).

mod gstreamer;
pub mod loudness;
mod meter;
mod plugin;
pub mod scan;
pub mod truepeak;
pub use plugin::plug;

use scan::{Domain, Scanner};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The scan's state: the scanner, the domains of the last scan, its time, its JSON (JavaScript Object Notation) for
/// each domain's flows.
///
/// Why: the GETs of several faces share one scan a second.
#[derive(Default)]
struct State {
    scanner: Scanner,
    domains: Vec<Domain>,
    flows: Vec<Vec<Value>>,
    at: Option<Instant>,
}

/// Gives the scan's state. Why: every GET shares the one scan.
fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

/// The shared-memory base. Why: `WBS_SHM_BASE` moves it (the tests, other operating systems); the scan reads all
/// domains there.
pub fn base() -> PathBuf {
    PathBuf::from(wbs_common::shared_memory_base())
}

/// Scans again when the last scan is older than 1 second.
///
/// Why: the face polls each second; 400 headers a second are cheap, but not more often ("lazy off screen").
fn fresh(scan_state: &mut State) {
    if scan_state.at.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
        return;
    }
    let now_tai = wbs_common::current_tai_nanoseconds();
    let mut scanner = std::mem::take(&mut scan_state.scanner);
    scan_state.domains = scanner.domains(&base());
    scan_state.flows = scan_state.domains.iter().map(|domain| domain.flows.iter().map(|flow| scanner.state(flow, now_tai)).collect()).collect();
    scan_state.scanner = scanner;
    scan_state.at = Some(Instant::now());
}

/// GET /api/mxl/explorer: `{base, gst, domains: [{id, label, path, format, aliases, flow_count, active_count, flows}]}`.
///
/// Why: the DOMAINS and FLOWS modules list them. With `domain=<id>`, only that domain lists its flows (the others
/// give their counts), so the poll of a 400-flow machine stays small.
pub fn explorer(query: &str) -> Value {
    let only = wbs_plugin::reply::query_value(query, "domain");
    let mut scan_state = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    fresh(&mut scan_state);
    let domains: Vec<Value> = scan_state
        .domains
        .iter()
        .zip(&scan_state.flows)
        .map(|(domain, flows)| {
            let mut listed = json!({
                "id": domain.id,
                "label": domain.label,
                "description": domain.description,
                "path": domain.path.display().to_string(),
                "format": domain.format(),
                "aliases": domain.aliases,
                "flow_count": flows.len(),
                "active_count": flows.iter().filter(|flow| flow["active"] == true).count(),
            });
            if only.as_deref().is_none_or(|wanted| wanted == domain.id || domain.aliases.iter().any(|alias| alias == wanted)) {
                listed["flows"] = json!(flows);
            }
            listed
        })
        .collect();
    json!({"base": base().display().to_string(), "gst": gstreamer::describe(), "domains": domains})
}

/// Finds flow `id` of domain `domain_id` in the scan: its definition, the domain's folder, and its state.
///
/// Why: `flow` looks again when its want gave the flow a ring. Errors: no such domain or flow.
fn listed(domain_id: &str, id: &str) -> Result<(scan::FlowDefinition, PathBuf, Value), String> {
    let mut scan_state = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    fresh(&mut scan_state);
    let Some(domain_index) = scan_state.domains.iter().position(|domain| domain.id == domain_id || domain.aliases.iter().any(|alias| alias == domain_id)) else {
        return Err(format!("no domain {domain_id}"));
    };
    let domain = &scan_state.domains[domain_index];
    let Some(flow_index) = domain.flows.iter().position(|flow| flow.id == id) else { return Err(format!("no flow {id} in {domain_id}")) };
    let mut flow_state = scan_state.flows[domain_index][flow_index].clone();
    flow_state["domain"] = json!(domain.id);
    flow_state["description"] = json!(domain.flows[flow_index].description);
    Ok((domain.flows[flow_index].clone(), domain.path.clone(), flow_state))
}

/// Wants the ring of flow `id`: a flow of this process gets it now (gives true), a flow of another process of the Tap
/// gets it soon (the finder asks its writer). Gives false also for a flow of another domain and for an unknown flow.
///
/// Why: a flow has no ring until something reads it, and the scan sees only the rings.
fn want(domain_id: &str, id: &str) -> bool {
    let own = wbs_mxl::registered_flows().into_iter().find(|flow| flow.flow_id == id).or_else(|| wbs_mxl::engine().flow(id));
    match own {
        Some(flow) if flow.domain_id == domain_id => {
            flow.birth();
            // The next look scans again, not after a second.
            state().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).at = None;
            flow.is_born()
        }
        Some(_) => false,
        None => {
            let _ = wbs_mxl::engine().external_flow(id);
            false
        }
    }
}

/// GET /api/mxl/explorer/flow?domain=&flow=[&since=]: the flow's state and its meter's readout.
///
/// Why: the FLOW module shows the picked flow. The GET starts the flow's meter, and the meter stops 5 seconds after
/// the last GET. Errors: no such domain or flow (the face shows them as a dot alarm).
///
/// A flow that the scan does not find can be one that has no ring yet (wbs_mxl birth.rs: nobody has read it). This GET
/// reads it, so it is the flow's first want (`want`): a module's output that nothing else takes has a meter too
/// (XTM.WBSps.ca#165: the OUT meter of a board stayed SILENT).
pub fn flow(query: &str) -> Result<Value, String> {
    let query_value = |key| wbs_plugin::reply::query_value(query, key).unwrap_or_default();
    let (domain_id, id) = (query_value("domain"), query_value("flow"));
    if domain_id.is_empty() || id.is_empty() {
        return Err("domain and flow are needed".into());
    }
    let since = wbs_plugin::reply::query_value(query, "since").and_then(|text| text.parse::<u64>().ok());
    let (definition, folder, mut reply) = match listed(&domain_id, &id) {
        Err(_) if want(&domain_id, &id) => listed(&domain_id, &id)?,
        found => found?,
    };
    let key = format!("{}/{}", folder.display(), definition.id);
    match meter::ask(&key, &definition, &folder) {
        Ok(meter) => {
            if let (Some(object), Value::Object(readout)) = (reply.as_object_mut(), meter.readout(since)) {
                object.extend(readout);
            }
        }
        Err(meter_error) => {
            reply["metering"] = json!({"source": null, "error": meter_error});
            reply["peak_dbfs"] = json!([]);
            reply["momentary_lufs"] = Value::Null;
            reply["short_term_lufs"] = Value::Null;
            reply["history"] = json!({"every_ms": meter::EVERY_MILLISECONDS, "max": meter::HISTORY, "next": 0, "from": 0, "points": []});
        }
    }
    Ok(reply)
}

/// The flows that the meters read now. Why: the plugin's device lists them (`reads`).
pub fn metered() -> Vec<String> {
    meter::metered()
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};
    use std::sync::Arc;
    use wbs_mxl::MxlFlow;

    /// Asks for the meter of `id` until it gives a peak or 3 seconds are over. Why: the meter thread needs its first
    /// pass.
    fn peaks(domain_id: &str, id: &str) -> Value {
        for _ in 0..30 {
            let peaks = super::flow(&format!("domain={domain_id}&flow={id}")).map(|reply| reply["peak_dbfs"].clone()).unwrap_or(Value::Null);
            if peaks.as_array().is_some_and(|list| list.iter().any(|peak| !peak.is_null())) {
                return peaks;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Value::Null
    }

    /// A module's output that nobody has read yet has no ring: the meter's GET is its first want. And the same flow made
    /// again with more channels gets a new meter, not the old one's (XTM.WBSps.ca#165).
    #[test]
    fn a_meter_wakes_a_flow_that_nobody_reads() {
        let base = super::base().display().to_string();
        let play = |channels: usize| {
            let flow = Arc::new(MxlFlow::new_unborn(&base, "dom-want", "wbs-want-out", "OUT", 48000, channels, 48000, 256, "rack"));
            flow.set_clock_locked(false);
            wbs_mxl::register_flow(flow.clone());
            let (writer_flow, on) = (flow.clone(), Arc::new(std::sync::atomic::AtomicBool::new(true)));
            let writer_on = on.clone();
            let writer = std::thread::spawn(move || {
                while writer_on.load(std::sync::atomic::Ordering::Relaxed) {
                    wbs_mxl::write_planar(&writer_flow, &vec![vec![0.1; 480]; channels]);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            });
            (flow, on, writer)
        };
        type Playing = (Arc<MxlFlow>, Arc<std::sync::atomic::AtomicBool>, std::thread::JoinHandle<()>);
        let stop = |playing: Playing| {
            let (flow, on, writer) = playing;
            on.store(false, std::sync::atomic::Ordering::Relaxed);
            let _ = writer.join();
            wbs_mxl::unregister_flow(&flow.flow_id);
            flow.close();
        };
        let one = play(1);
        assert!(!one.0.is_born(), "nobody reads it");
        // The domain is there as soon as one flow of it has a ring; a Tap always has its timecode.
        let ltc = MxlFlow::new(&base, "dom-want", "wbs-ltc-test", "LTC", 48000, 1, 4800, 256, "ltc");
        ltc.birth();
        assert!(super::flow("domain=dom-want&flow=wbs-no-such-flow").is_err(), "an unknown flow stays unknown");
        assert_eq!(peaks("dom-want", "wbs-want-out"), json!([-20.0]));
        stop(one);
        let two = play(2);
        assert_eq!(peaks_of(2), json!([-20.0, -20.0]));
        stop(two);
    }

    /// The peaks once the meter has `channel_count` channels. Why: the first answers can still be of the flow before.
    fn peaks_of(channel_count: usize) -> Value {
        let mut latest = Value::Null;
        for _ in 0..10 {
            latest = peaks("dom-want", "wbs-want-out");
            if latest.as_array().is_some_and(|list| list.len() == channel_count && list.iter().all(|peak| !peak.is_null())) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        latest
    }

    /// Prints GET /api/mxl/explorer of this machine (`WBS_SHM_BASE=/dev/shm/mxl cargo test -p
    /// wbs-mxl-explorer -- --ignored --nocapture`; a test has its own rings without it).
    ///
    /// Why: a check against the live /dev/shm/mxl without the Tap; it only reads.
    #[test]
    #[ignore]
    fn live_scan() {
        let first = super::explorer("");
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let second = super::explorer("");
        for domain in second["domains"].as_array().unwrap() {
            println!("{} [{}] {} flows, {} active, aliases {:?}", domain["id"], domain["format"], domain["flow_count"], domain["active_count"], domain["aliases"]);
            for flow in domain["flows"].as_array().unwrap().iter().take(3) {
                println!("   {}", flow);
            }
        }
        println!("gst: {}", second["gst"]);
        assert!(first["domains"].is_array());
        // Meter one flow for 4 seconds: WBS_EXPLORER_FLOW=<domain>/<flow>, else the first active audio flow.
        let pick = std::env::var("WBS_EXPLORER_FLOW").ok().and_then(|picked| picked.split_once('/').map(|(domain, flow)| (domain.to_string(), flow.to_string())));
        if let Some((domain_id, flow_id)) = pick.or_else(|| second["domains"].as_array().unwrap().iter().find_map(|domain| {
            domain["flows"].as_array().unwrap().iter().find(|flow| flow["active"] == true && flow["media_type"].as_str().unwrap_or("").starts_with("audio")).map(|flow| (domain["id"].as_str().unwrap().to_string(), flow["id"].as_str().unwrap().to_string()))
        })) {
            let query = format!("domain={domain_id}&flow={flow_id}");
            for _ in 0..8 {
                let _ = super::flow(&query);
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            let reply = super::flow(&query).unwrap();
            // WBS_EXPLORER_DUMP=<folder>: the two replies as files (a scratch build of the face can show them).
            if let Ok(folder) = std::env::var("WBS_EXPLORER_DUMP") {
                let _ = std::fs::write(format!("{folder}/explorer.json"), super::explorer(&format!("domain={domain_id}")).to_string());
                let _ = std::fs::write(format!("{folder}/flow.json"), reply.to_string());
            }
            println!("meter {domain_id}/{flow_id}: peaks {} M {} S {} points {} {}", reply["peak_dbfs"], reply["momentary_lufs"], reply["short_term_lufs"], reply["history"]["points"].as_array().unwrap().len(), reply["metering"]);
        }
    }
}
