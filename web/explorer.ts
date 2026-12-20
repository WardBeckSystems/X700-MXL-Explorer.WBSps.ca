/*! Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). */
/**
 * The state of MXL (Media eXchange Layer) DOMAIN EXPLORER in the XTM (Ward-Beck XTM console): a copy of GET /api/mxl/explorer (the domains, the open domain's
 * flows) and of GET /api/mxl/explorer/flow (the picked flow, its loudness and its history).
 *
 * Why a separate file: the face (index.ts) draws the modules, and this file talks to the Tap. The two polls run only
 * while the rack shows ("lazy off screen"). The Tap meters a flow only while this file asks for it.
 */
import { ShownTimer } from '../../src/modules/visible-loop';
import { tapBase } from '../../src/core/tap-base';

/** The Tap's address. Why: the Tap serves /api/mxl/explorer on this machine. */
const DAEMON = tapBase();

/** One flow as GET /api/mxl/explorer gives it. Why: the FLOWS module draws a row from it. */
export interface Flow {
  id: string; label: string; media_type: string; rate: number | null; channels: number; format: 'wbs' | 'mxl';
  active: boolean;
  /** milliseconds since the last write (the latency that a reader sees); null when not known */
  age_ms: number | null;
  /** writes a second (WBS (Ward-Beck Systems) flows only) */
  write_rate_hz: number | null;
  samples_per_s: number | null;
  head: number | null;
  /** official flows: milliseconds since a consumer last read */
  read_age_ms?: number | null;
}

/** One domain. Why: the DOMAINS module draws a row from it; `flows` is there only for the open domain. */
export interface Domain {
  id: string; label: string; description: string; path: string; format: 'wbs' | 'mxl' | 'mixed' | 'empty';
  aliases: string[]; flow_count: number; active_count: number; flows?: Flow[];
}

/** GStreamer on the Tap's machine. Why: official flows meter only through GStreamer mxlsrc. */
export interface GstreamerState { launch: boolean; mxlsrc: boolean; path: string | null; lib_dir: string | null; checking: boolean; hint: string }

/** The reply of GET /api/mxl/explorer. */
export interface Explorer { base: string; gst: GstreamerState; domains: Domain[] }

/** One history point: [momentary, short-term] in LUFS (Loudness Units relative to Full Scale), null = silence or not yet full. */
export type Point = [number | null, number | null];

/** The reply of GET /api/mxl/explorer/flow. Why: the FLOW module draws its fields, bars, M, S and graph from it. */
export interface FlowDetail extends Flow {
  domain: string; description: string;
  metering: { source: 'ring' | 'gstreamer' | null; running_s?: number; frames?: number; error: string };
  peak_dbfs: (number | null)[];
  /** True peak (BS.1770-4 Annex 2, 4x oversampled) of each channel, in decibels true peak (XTM issue 116); absent from an older Tap. */
  tp_dbtp?: (number | null)[];
  momentary_lufs: number | null;
  short_term_lufs: number | null;
  history: { every_ms: number; max: number; next: number; from: number; points: Point[] };
}

/** Where the Tap stands. Why: the face shows NO TAP, or an alarm when the Tap has no explorer (an older build). */
export type Online = 'yes' | 'no-tap' | 'no-explorer';

/**
 * Polls the list each second and the picked flow each 250 milliseconds, only while the rack shows.
 *
 * Why: the FLOWS lamps and ages must be current, and the FLOW meter must move. A hidden rack asks nothing, so the
 * Tap scans nothing and meters nothing (its meters stop 5 seconds after the last GET).
 */
class ExplorerState {
  list: Explorer | null = null;
  online: Online = 'no-tap';
  /** the open domain (its flows are listed) */
  open = '';
  /** the picked flow */
  pick: { domain: string; flow: string } | null = null;
  detail: FlowDetail | null = null;
  /** the picked flow's momentary / short-term history, 5 minutes at most */
  points: Point[] = [];
  private next: number | null = null;
  private listeners = new Set<() => void>();
  private listTimer = new ShownTimer(1000, () => void this.pollList());
  private flowTimer = new ShownTimer(250, () => void this.pollFlow());
  private busy = { list: false, flow: false };

  /** Adds a listener that runs after each reply. Why: the face updates its modules then. */
  onChange(listener: () => void): () => void { this.listeners.add(listener); return () => this.listeners.delete(listener); }
  /** Calls each listener. Why: one place tells the face to update. */
  private emit(): void { this.listeners.forEach((listener) => listener()); }

  /** Polls only while `element` shows on the screen. Why: hidden views must not load the Tap. */
  watch(element: Element): void { this.listTimer.watch(element); this.flowTimer.watch(element); }

  /**
   * Opens a domain: its flows come with the next poll. Why: the list of a 400-flow domain is large; only the open
   * domain's flows are asked for.
   */
  openDomain(id: string): void {
    if (this.open === id) return;
    this.open = id;
    void this.pollList();
  }

  /**
   * Picks a flow (null: none). The history starts again. Why: the FLOW module shows one flow; the Tap starts its
   * meter on the first GET.
   */
  pickFlow(picked: { domain: string; flow: string } | null): void {
    if (picked && this.pick && picked.domain === this.pick.domain && picked.flow === this.pick.flow) return;
    this.pick = picked;
    this.detail = null;
    this.points = [];
    this.next = null;
    this.emit();
    void this.pollFlow();
  }

  /**
   * Gets GET /api/mxl/explorer once, with the open domain. Why: the timer calls this each second. The first open domain
   * is the first one with flows, so the rack is never empty.
   */
  async pollList(): Promise<void> {
    if (this.busy.list) return;
    this.busy.list = true;
    let again = false;
    try {
      const query = this.open ? `?domain=${encodeURIComponent(this.open)}` : '';
      const response = await fetch(`${DAEMON}/api/mxl/explorer${query}`, { cache: 'no-store' });
      if (!response.ok) { this.online = 'no-explorer'; this.list = null; this.emit(); return; }
      this.list = await response.json();
      this.online = 'yes';
      const domains = this.list!.domains;
      if (!domains.some((domain) => domain.id === this.open)) {
        this.open = (domains.find((domain) => domain.flow_count > 0) ?? domains[0])?.id ?? '';
        again = !!this.open;
      }
    } catch {
      this.online = 'no-tap';
      this.list = null;
    } finally { this.busy.list = false; }
    if (again) return this.pollList();
    this.emit();
  }

  /**
   * Gets GET /api/mxl/explorer/flow once for the picked flow, with only the history points that are new.
   *
   * Why: the timer calls this each 250 milliseconds; 5 minutes of history (1500 points) are sent once, then only what is new.
   */
  async pollFlow(): Promise<void> {
    const picked = this.pick;
    if (!picked || this.busy.flow) return;
    this.busy.flow = true;
    try {
      const since = this.next === null ? '' : `&since=${this.next}`;
      const response = await fetch(`${DAEMON}/api/mxl/explorer/flow?domain=${encodeURIComponent(picked.domain)}&flow=${encodeURIComponent(picked.flow)}${since}`, { cache: 'no-store' });
      if (picked !== this.pick) return;
      if (!response.ok) {
        const failure = await response.json().catch(() => ({ error: `HTTP ${response.status}` }));
        this.detail = null;
        this.points = [];
        this.next = null;
        this.error = String(failure.error ?? failure.detail ?? `HTTP ${response.status}`);
      } else {
        const detail: FlowDetail = await response.json();
        const history = detail.history;
        // The points continue ours when they start where ours end; else (a new meter) they replace them.
        this.points = this.next !== null && history.from === this.next ? this.points.concat(history.points) : history.points.slice();
        if (this.points.length > history.max) this.points.splice(0, this.points.length - history.max);
        this.next = history.next;
        this.detail = detail;
        this.error = '';
      }
    } catch {
      this.detail = null;
      this.error = '';
    } finally { this.busy.flow = false; }
    this.emit();
  }

  /** The last fault of the flow GET (no such flow …). Why: the FLOW module shows it as a dot alarm. */
  error = '';
}

/** The one state of the explorer. Why: the face and its modules share it. */
export const explorer = new ExplorerState();
