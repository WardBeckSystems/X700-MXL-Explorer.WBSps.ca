# Block diagrams: SUB MODULE - MXL-Explorer.WBSps.ca

Written from `blocks.json` by `tools/block_diagrams.py`; do not edit by hand. Solid lines: audio or data. Dotted lines: side chain or control.

## X700 MXL Domains, Flows and Flow

Read from: [rust/src/lib.rs](rust/src/lib.rs), [rust/src/scan.rs](rust/src/scan.rs), [rust/src/meter.rs](rust/src/meter.rs), [rust/src/loudness.rs](rust/src/loudness.rs), [rust/src/truepeak.rs](rust/src/truepeak.rs), [rust/src/gstreamer.rs](rust/src/gstreamer.rs), [web/explorer.ts](web/explorer.ts)

```mermaid
flowchart LR
    X700__domains(["MXL DOMAINS"])
    X700__scan>"FLOW SCAN"]
    X700__lists(["DOMAIN AND FLOW LISTS"])
    X700__pick[["PICKED FLOW"]]
    X700__reader(["FLOW READER"])
    X700__peak>"SAMPLE PEAK"]
    X700__true>"TRUE PEAK"]
    X700__weight["K WEIGHTING"]
    X700__loudness>"LOUDNESS"]
    X700__history[("HISTORY")]
    X700__flow(["FLOW READOUT"])
    X700__domains --> X700__scan
    X700__scan --> X700__lists
    X700__domains --> X700__reader
    X700__reader --> X700__peak
    X700__peak --> X700__flow
    X700__reader --> X700__true
    X700__true --> X700__flow
    X700__reader --> X700__weight
    X700__weight --> X700__loudness
    X700__loudness --> X700__flow
    X700__loudness --> X700__history
    X700__history --> X700__flow
    X700__pick -.-> X700__reader
    X700__scan -.-> X700__pick
```

| Block | Role | What it does | Parameters |
|---|---|---|---|
| MXL DOMAINS | input | the domain folders under the shared memory base | – |
| FLOW SCAN | detector | at most once a second; a flow is active while its last write is under 2 s old | – |
| DOMAIN AND FLOW LISTS | output | GET /api/mxl/explorer | – |
| PICKED FLOW | control | asking for a flow starts its meter; it stops 5 s after the last ask; 16 meters, 4 through GStreamer | – |
| FLOW READER | input | a Tap ring file is read every 50 ms; an MXL flow by gst-launch with mxlsrc | – |
| SAMPLE PEAK | meter | for each channel, dBFS | – |
| TRUE PEAK | meter | 4 times oversampled with 12 taps a phase, dBTP | – |
| K WEIGHTING | filter | shelf and high-pass; 6 channel flows drop channel 4 and weigh channels 5 and 6 by 1.41 | – |
| LOUDNESS | meter | momentary 400 ms and short term 3 s, LUFS | – |
| HISTORY | store | a point every 200 ms, 5 minutes | – |
| FLOW READOUT | output | GET /api/mxl/explorer/flow | – |

## X67 MXL Transmitter: MXL flows out as AES67

Read from: [apps/aes67/src/lib.rs](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/blob/main/apps/aes67/src/lib.rs), [apps/aes67/src/sender.rs](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/blob/main/apps/aes67/src/sender.rs), [apps/aes67/src/quality.rs](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap/blob/main/apps/aes67/src/quality.rs)

```mermaid
flowchart LR
    X67__source(["MXL FLOW"])
    X67__queue["QUEUE"]
    X67__servo["RATE SERVO"]
    X67__packet["L24 RTP PACKETS"]
    X67__quality["LINE QUALITY"]
    X67__send(["AES67 SEND"])
    X67__announce[["ANNOUNCE"]]
    X67__source --> X67__queue
    X67__queue --> X67__servo
    X67__servo --> X67__packet
    X67__packet --> X67__quality
    X67__quality --> X67__send
    X67__announce -.-> X67__send
```

| Block | Role | What it does | Parameters |
|---|---|---|---|
| MXL FLOW | input | one engine flow for each transmitter, or a receiver fold-down | – |
| QUEUE | delay | preroll before playing; trimmed back when too long; silence after 2 s with no audio | – |
| RATE SERVO | processor | drops or repeats a frame to follow the writer of the flow | – |
| L24 RTP PACKETS | processor | RTP (Real-time Transport Protocol) 24 bit, 48 frames at 48 kHz; TAI (International Atomic Time) timestamps | – |
| LINE QUALITY | processor | GOOD as is; BAD and UGLY lose, delay, reorder and double packets on purpose | – |
| AES67 SEND | output | multicast 239.69.host.N; a GStreamer twin on N+100 | – |
| ANNOUNCE | control | SAP (Session Announcement Protocol) every 30 s, and RAVENNA Bonjour with RTSP (Real Time Streaming Protocol) | – |
