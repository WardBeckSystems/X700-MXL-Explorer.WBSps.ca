/*! Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). */
/**
 * The face of the X700 MXL (Media eXchange Layer) DOMAIN EXPLORER (MOIP (Media over Internet Protocol) → MXL EXPLORER):
 * each MXL domain on the Tap's machine, each flow in it, and the picked flow's state and loudness.
 *
 * Why: the user asked for a domain explorer (user, 2026-12-12: "have a look at the MXL engine and be sure that there
 * is a domain explorer", "this requires the G-streamer input"). This file draws the three modules and handles the
 * clicks. explorer.ts holds the state, graph.ts draws the graph.
 *
 * - DOMAINS: one row for each domain: a lamp (green while a flow in it writes), its name (green = open), its format
 *   and its flows (active / all). Click a row to open the domain. BACK / NEXT turn the pages.
 * - FLOWS: one row for each flow of the open domain: a lamp (green while it writes), its name (its id when more flows
 *   share the name; green = picked), its rate and width, and the time since its last write. Click a row to pick the
 *   flow. BACK / NEXT turn the pages.
 * - FLOW: the picked flow: its name, its fields, a peak bar for each channel (micro POD-22, in pairs), M (momentary,
 *   400 milliseconds) and S (short-term, 3 seconds) in LUFS (Loudness Units relative to Full Scale), and a 5-minute graph of M (green) and S (yellow).
 *
 * The faults are dot alarms: NO TAP, a Tap without the explorer, no GStreamer (or no mxlsrc) while official MXL
 * domains exist, and a meter's fault.
 */
import { registerApiHover, type ApiTarget } from '../../src/app/api-hover';
import { dotName, setDotName, setDotAlarm, clearDotAlarm } from '../../src/views/xtm/lib/dot-name';
import { putText } from '../../src/modules/visible-loop';
import { Pod22Rack8 } from '../../src/meters/pod22';
import { explorer, type Domain, type Flow, type FlowDetail } from './explorer';
import { drawGraph } from './graph';
import { escapeMarkup } from '../../src/core/escape-markup';

/** Characters of a domain's name. Why: the DOMAINS module is two widths; its rows keep room for the counts. */
const DOMAIN_COLUMNS = 22;
/** Characters of a flow's name. Why: the FLOWS module is three widths; its rows keep room for rate and age. */
const FLOW_COLUMNS = 34;
/** Characters of each FLOW screen. Why: the FLOW module is two widths. */
const SCREEN_COLUMNS = 16;
/** Characters of an alarm. Why: two lines of big yellow letters fit the module's width. */
const ALARM_COLUMNS = 14;

/**
 * A time in milliseconds as a short age (on the screen: `12 MS`, `5 S`, `12 MIN`, `3 H`, `2 D`). Why: the rows show
 * the time since the last write.
 */
export function age(milliseconds: number | null | undefined): string {
  if (milliseconds === null || milliseconds === undefined) return '--';
  if (milliseconds < 1000) return `${Math.round(milliseconds)} MS`;
  const seconds = milliseconds / 1000;
  if (seconds < 90) return `${Math.round(seconds)} S`;
  if (seconds < 5400) return `${Math.round(seconds / 60)} MIN`;
  if (seconds < 172800) return `${Math.round(seconds / 3600)} H`;
  return `${Math.round(seconds / 86400)} D`;
}

/** A flow's rate and width: "48K 2CH", "44.1K 1CH", "VIDEO 30FPS". Why: the FLOWS rows and the FLOW fields. */
export function shape(flow: Pick<Flow, 'media_type' | 'rate' | 'channels'>): string {
  if (!flow.media_type.startsWith('audio')) return `${(flow.media_type.split('/')[0] || 'DATA').toUpperCase()}${flow.rate ? ` ${+flow.rate.toFixed(2)}FPS` : ''}`;
  const rate = flow.rate ? `${+(flow.rate / 1000).toFixed(1)}K` : '--';
  return `${rate} ${flow.channels}CH`;
}

/** A LUFS value for a dot screen: "-23.0", or "--" (silence or a window not yet full). */
const loudnessText = (loudness: number | null): string => (loudness === null ? '--' : loudness.toFixed(1));

/**
 * Gives the HTML (HyperText Markup Language) of the three modules (empty lists; the polls fill them).
 *
 * Why: the view draws the bay once. The lists are drawn again only when their rows change.
 */
function bayHtml(): string {
  const top = '<div class="wbs-mod-top"><span>WBS</span><i class="wbs-screw"></i><span>X700</span></div>';
  const pager = (list: string) => `<div class="mxe-pager">
      <button type="button" class="wbs-key" data-mxe-back="${list}" title="The page before">BACK</button>
      <span class="mxe-page" data-mxe-page="${list}"></span>
      <button type="button" class="wbs-key" data-mxe-next="${list}" title="The next page">NEXT</button></div>`;
  return `<div class="wbs-bay ir-bay mxe-bay">
    <section class="wbs-mod ir-mod mxe-mod mxe-domains" data-rack-units="2" style="--rack-units:2" aria-label="MXL domains">${top}
      <div class="mxe-alarm" data-mxe-alarm="domains"></div>
      <div class="wbs-mod-grp mxe-listgrp" data-title="DOMAINS"><div class="mxe-list" data-mxe-list="domains"></div></div>
      ${pager('domains')}
      <div class="wbs-mod-grp" data-title="GSTREAMER"><div class="mxe-line" data-mxe-gst title="GStreamer reads the official MXL flows (mxlsrc)">--</div></div>
      <div class="wbs-mod-does">DOMAINS</div>
    </section>
    <section class="wbs-mod ir-mod mxe-mod mxe-flows" data-rack-units="3" style="--rack-units:3" aria-label="MXL flows">${top}
      <div class="mxe-alarm" data-mxe-alarm="flows"></div>
      <div class="wbs-mod-grp mxe-listgrp" data-title="FLOWS" data-mxe-flows-title><div class="mxe-list" data-mxe-list="flows"></div></div>
      ${pager('flows')}
      <div class="wbs-mod-does">FLOWS</div>
    </section>
    <section class="wbs-mod ir-mod mxe-mod mxe-flow" data-rack-units="2" style="--rack-units:2" aria-label="MXL flow">${top}
      <div class="wbs-mod-grp" data-title="FLOW"><span class="mxe-name" data-mxe-name></span></div>
      <div class="mxe-alarm" data-mxe-alarm="flow"></div>
      <div class="mxe-fields" data-mxe-fields></div>
      <div class="wbs-mod-grp mxe-meter" data-title="PEAK"><div class="rc-tx-bars mxe-bars" data-mxe-bars></div></div>
      <div class="wbs-mod-grp" data-title="LOUDNESS LUFS"><div class="mxe-ms">
        <span data-mxe-m title="Momentary loudness (400 ms), LUFS"></span>
        <span data-mxe-s title="Short-term loudness (3 s), LUFS"></span>
      </div></div>
      <div class="wbs-mod-grp mxe-graphgrp" data-title="5 MIN · M GREEN · S YELLOW"><canvas class="mxe-graph" data-mxe-graph title="Five minutes: momentary (green) and short-term (yellow) loudness, −60 … 0 LUFS; dashed: −23 LUFS"></canvas></div>
      <div class="wbs-mod-does">FLOW</div>
    </section>
  </div>`;
}

/** The fields of the FLOW module, in order: [key, legend, title]. Why: one list draws the lines and their tooltips. */
const FIELDS: [string, string, string][] = [
  ['format', 'FORMAT', 'WBS: a Ward-Beck ring (read directly). MXL: an official MXL SDK flow (read through GStreamer mxlsrc)'],
  ['shape', 'RATE', 'The sample rate and the channels (video: the grain rate)'],
  ['age', 'LAST WRITE', 'The time since the writer last wrote: the latency that a reader sees'],
  ['writes', 'WRITES/S', 'Writes a second, measured between two scans (WBS flows)'],
  ['samples', 'SAMPLES/S', 'Samples a second, measured from the write head between two scans'],
  ['read', 'LAST READ', 'The time since a consumer last read (official flows)'],
  ['meter', 'METER', 'How the Tap reads this flow for the meter: ring or GStreamer'],
];

/**
 * The view of MXL DOMAIN EXPLORER: it draws the bay, fills the lists, moves the meter and handles the clicks.
 *
 * Why: the XTM (Ward-Beck XTM console) shows this view under MOIP → MXL EXPLORER.
 */
export class MxlExplorerView {
  private page = { domains: 0, flows: 0 };
  private rows = { domains: 8, flows: 12 };
  private signature = { domains: '', flows: '' };
  private bars: Pod22Rack8 | null = null;
  private barsChannels = -1;
  private flowKey = '';
  private fitted = false;

  constructor(private element: HTMLElement) {}

  /**
   * Draws the bay, connects it to the state and starts the polls while the view shows.
   *
   * Why: the XTM calls this once when it makes the view.
   */
  build(): this {
    this.element.innerHTML = bayHtml();
    this.element.querySelector('[data-mxe-fields]')!.innerHTML = FIELDS.map(([key, label, tip]) => `<div title="${escapeMarkup(tip)}"><b>${label}</b><span data-mxe-f="${key}">--</span></div>`).join('');
    explorer.onChange(() => this.paint());
    explorer.watch(this.element);
    this.element.addEventListener('click', (clickEvent) => this.click(clickEvent));
    // the rows a page holds follow the module's height (the bay fits the tab, never a scroll bar)
    new ResizeObserver(() => this.fit()).observe(this.element);
    registerApiHover((hovered) => this.apiOf(hovered));
    this.paint();
    return this;
  }

  /**
   * Counts the rows that each list can hold and draws the lists again when the count changes.
   *
   * Why: the modules shrink with the tab; a page holds what fits, BACK / NEXT show the rest.
   */
  private fit(): void {
    let changed = false;
    for (const listName of ['domains', 'flows'] as const) {
      const list = this.element.querySelector<HTMLElement>(`[data-mxe-list="${listName}"]`);
      const row = list?.querySelector<HTMLElement>('.mxe-row');
      if (!list || !row || !list.clientHeight) continue;
      const pitch = row.offsetHeight + 2;
      const rowCount = Math.max(3, Math.floor((list.clientHeight + 2) / pitch));
      if (rowCount !== this.rows[listName]) { this.rows[listName] = rowCount; this.signature[listName] = ''; changed = true; }
    }
    if (changed) this.paint();
  }

  /** Draws all three modules from the state. Why: the state calls this after each reply. */
  private paint(): void {
    const on = explorer.online, list = explorer.list;
    const off = on === 'no-tap' ? 'NO TAP' : on === 'no-explorer' ? 'NO EXPLORER: the Tap has no /api/mxl/explorer; restart the Tap with this build' : '';
    this.element.querySelectorAll('.mxe-mod').forEach((module) => module.classList.toggle('ir-idle', !!off));
    const domainAlarm = this.element.querySelector('[data-mxe-alarm="domains"]');
    const gstreamer = list?.gst;
    const official = (list?.domains ?? []).some((domain) => domain.format === 'mxl' || domain.format === 'mixed');
    if (off) setDotAlarm(domainAlarm, off, ALARM_COLUMNS);
    else if (gstreamer && official && !gstreamer.checking && !gstreamer.mxlsrc) setDotAlarm(domainAlarm, `${gstreamer.launch ? 'NO MXLSRC' : 'NO GSTREAMER'}: ${gstreamer.hint}`, ALARM_COLUMNS);
    else clearDotAlarm(domainAlarm);
    putText(this.element.querySelector('[data-mxe-gst]')!, !gstreamer ? '--' : gstreamer.checking ? 'LOOKING …' : gstreamer.mxlsrc ? 'MXLSRC READY' : gstreamer.launch ? 'NO MXLSRC' : 'NOT FOUND');
    this.element.querySelector('[data-mxe-gst]')!.setAttribute('title', gstreamer ? `gst-launch-1.0: ${gstreamer.path ?? 'not found'}\nlibmxl: ${gstreamer.lib_dir ?? 'not found'}${gstreamer.hint ? `\n${gstreamer.hint}` : ''}` : '');
    this.paintDomains(list?.domains ?? []);
    const open = list?.domains.find((domain) => domain.id === explorer.open);
    this.paintFlows(open);
    this.paintFlow(explorer.detail);
    // the first rows drawn give the row pitch: count again once they are there
    if (!this.fitted && this.element.querySelector('[data-mxe-list="flows"] .mxe-row')) { this.fitted = true; requestAnimationFrame(() => this.fit()); }
  }

  /**
   * Gives the rows of the page of list `listName` in `items`, and writes the page screen ("2/5").
   *
   * Why: both lists turn pages the same way.
   */
  private pageOf<Item>(listName: 'domains' | 'flows', items: Item[]): Item[] {
    const rowCount = this.rows[listName], pages = Math.max(1, Math.ceil(items.length / rowCount));
    this.page[listName] = Math.min(this.page[listName], pages - 1);
    setDotName(this.element.querySelector(`[data-mxe-page="${listName}"]`), `${this.page[listName] + 1}/${pages}`, 6, 'red');
    this.element.querySelector<HTMLButtonElement>(`[data-mxe-back="${listName}"]`)!.disabled = this.page[listName] === 0;
    this.element.querySelector<HTMLButtonElement>(`[data-mxe-next="${listName}"]`)!.disabled = this.page[listName] >= pages - 1;
    return items.slice(this.page[listName] * rowCount, this.page[listName] * rowCount + rowCount);
  }

  /**
   * Fills the DOMAINS list: a row for each domain of the page.
   *
   * Why: the user opens a domain here. The rows are drawn again only when a name, a lamp or the open domain changes.
   */
  private paintDomains(domains: Domain[]): void {
    const rows = this.pageOf('domains', domains);
    const signature = rows.map((domain) => `${domain.id}|${domain.label}|${domain.active_count > 0}|${domain.id === explorer.open}|${domain.format}|${domain.active_count}/${domain.flow_count}`).join('\n') + `#${this.rows.domains}`;
    if (signature === this.signature.domains) return;
    this.signature.domains = signature;
    this.element.querySelector('[data-mxe-list="domains"]')!.innerHTML = rows.map((domain) => {
      const openNow = domain.id === explorer.open, live = domain.active_count > 0;
      const title = `${domain.label} (${domain.id})${domain.aliases.length ? `, also ${domain.aliases.join(', ')}` : ''}\n${domain.path}\n${domain.format.toUpperCase()}: ${domain.active_count} of ${domain.flow_count} flows write${domain.description ? `\n${domain.description}` : ''}`;
      return `<button type="button" class="mxe-row${openNow ? ' active' : ''}" data-mxe-domain="${escapeMarkup(domain.id)}" aria-pressed="${openNow}" title="${escapeMarkup(title)}">
        <i class="mxe-lamp${live ? ' lit' : ''}"></i>${dotName(domain.label, DOMAIN_COLUMNS, '', openNow ? 'green' : 'red')}
        <span class="mxe-meta">${domain.format.toUpperCase()} ${domain.active_count}/${domain.flow_count}</span></button>`;
    }).join('');
  }

  /**
   * Fills the FLOWS list: a row for each flow of the open domain's page; between redraws only the ages change.
   *
   * Why: the user picks a flow here; the lamps and ages must follow the writers each second.
   */
  private paintFlows(domain: Domain | undefined): void {
    const group = this.element.querySelector<HTMLElement>('[data-mxe-flows-title]')!;
    const title = domain ? `FLOWS · ${domain.label.toUpperCase()}` : 'FLOWS';
    if (group.dataset.title !== title) group.dataset.title = title;
    const flows = domain?.flows ?? [];
    const rows = this.pageOf('flows', flows);
    const pick = explorer.pick;
    // a label that more flows share (the racks' outputs) shows the flow's id instead, so each row is its own
    const seen = new Map<string, number>();
    flows.forEach((flow) => seen.set(flow.label, (seen.get(flow.label) ?? 0) + 1));
    const nameOf = (flow: Flow) => ((seen.get(flow.label) ?? 0) > 1 ? flow.id : flow.label);
    const isPick = (flow: Flow) => !!pick && pick.domain === domain?.id && pick.flow === flow.id;
    const signature = (domain?.id ?? '') + rows.map((flow) => `${flow.id}|${nameOf(flow)}|${flow.active}|${isPick(flow)}`).join('\n') + `#${this.rows.flows}`;
    const list = this.element.querySelector('[data-mxe-list="flows"]')!;
    if (signature !== this.signature.flows) {
      this.signature.flows = signature;
      list.innerHTML = rows.map((flow) => {
        const title = `${flow.label} (${flow.id})\n${flow.media_type}, ${flow.format.toUpperCase()}${flow.active ? '' : '\nnot writing'}`;
        return `<button type="button" class="mxe-row${isPick(flow) ? ' active' : ''}" data-mxe-flow="${escapeMarkup(flow.id)}" aria-pressed="${isPick(flow)}" title="${escapeMarkup(title)}">
          <i class="mxe-lamp${flow.active ? ' lit' : ''}"></i>${dotName(nameOf(flow), FLOW_COLUMNS, '', isPick(flow) ? 'green' : 'red')}
          <span class="mxe-meta">${escapeMarkup(shape(flow))}</span><span class="mxe-age" data-mxe-age></span></button>`;
      }).join('');
    }
    const ages = list.querySelectorAll('[data-mxe-age]');
    rows.forEach((flow, rowIndex) => { if (ages[rowIndex]) putText(ages[rowIndex]!, age(flow.age_ms)); });
  }

  /**
   * Fills the FLOW module from the picked flow's reply: name, fields, peak bars, M, S, graph, and its alarm.
   *
   * Why: the user sees the picked flow's state and loudness here.
   */
  private paintFlow(detail: FlowDetail | null): void {
    const pick = explorer.pick;
    const name = this.element.querySelector('[data-mxe-name]');
    const alarm = this.element.querySelector('[data-mxe-alarm="flow"]');
    const audio = !!detail && detail.media_type.startsWith('audio');
    setDotName(name, detail ? detail.label : pick ? 'WAIT' : 'PICK A FLOW', SCREEN_COLUMNS, detail?.active ? 'green' : 'red', 2);
    const fault = explorer.error || (audio ? detail!.metering.error : '');
    if (fault) setDotAlarm(alarm, fault, ALARM_COLUMNS); else clearDotAlarm(alarm);
    const set = (key: string, text: string) => { const field = this.element.querySelector(`[data-mxe-f="${key}"]`); if (field) putText(field, text); };
    set('format', detail ? `${detail.format.toUpperCase()} ${detail.media_type}` : '--');
    set('shape', detail ? shape(detail) : '--');
    set('age', detail ? age(detail.age_ms) : '--');
    set('writes', detail?.write_rate_hz != null ? detail.write_rate_hz.toFixed(1) : '--');
    set('samples', detail?.samples_per_s != null ? Math.round(detail.samples_per_s).toString() : '--');
    set('read', detail && detail.format === 'mxl' ? age(detail.read_age_ms) : '--');
    set('meter', !detail ? '--' : !audio ? 'NOT AUDIO' : detail.metering.source === 'gstreamer' ? 'GSTREAMER' : detail.metering.source === 'ring' ? 'RING' : '--');
    // the bars: one for each channel, in pairs (at most 8); made again when the width changes
    const channels = audio ? Math.max(1, Math.min(8, detail!.channels)) : 0;
    const key = pick ? `${pick.domain}/${pick.flow}` : '';
    if (channels !== this.barsChannels || key !== this.flowKey) {
      this.barsChannels = channels;
      this.flowKey = key;
      const host = this.element.querySelector<HTMLElement>('[data-mxe-bars]')!;
      host.className = 'rc-tx-bars mxe-bars';
      host.innerHTML = Array.from({ length: Math.ceil(Math.max(channels, 2) / 2) }, (_, pair) =>
        `<span class="rc-tx-pair">${[2 * pair, 2 * pair + 1].filter((channel) => channel < Math.max(channels, 2)).map((channel) => `<div class="rc-tx-bar" data-meter-ch="${channel}"></div>`).join('')}</span>`).join('');
      this.bars = new Pod22Rack8(host, 8, true);
    }
    const peaks = audio ? detail!.peak_dbfs.map((peak) => (peak === null ? -120 : peak)) : [];
    // the bar is the sample peak, its peak mark the true peak (in decibels, XTM issue 116) when the Tap gives it
    const truePeaks = audio && detail!.tp_dbtp ? detail!.tp_dbtp.map((peak, channel) => (peak === null ? peaks[channel] ?? -120 : peak)) : peaks;
    this.bars?.render(peaks.length ? { peak: truePeaks, rms: peaks } : null);
    const metering = audio && detail!.metering.source;
    setDotName(this.element.querySelector('[data-mxe-m]'), `M ${metering ? loudnessText(detail!.momentary_lufs) : '--'}`, 8, metering && detail!.momentary_lufs !== null ? 'green' : 'red');
    setDotName(this.element.querySelector('[data-mxe-s]'), `S ${metering ? loudnessText(detail!.short_term_lufs) : '--'}`, 8, metering && detail!.short_term_lufs !== null ? 'yellow' : 'red');
    const canvas = this.element.querySelector<HTMLCanvasElement>('[data-mxe-graph]');
    if (canvas) drawGraph(canvas, explorer.points, detail?.history.max ?? 1500);
  }

  /**
   * Handles a click: a domain row opens it, a flow row picks it, BACK / NEXT turn a page.
   *
   * Why: one listener on the bay serves every row, also after each new drawing.
   */
  private click(clickEvent: Event): void {
    const target = clickEvent.target as HTMLElement;
    if (explorer.online !== 'yes') return;
    const back = target.closest<HTMLElement>('[data-mxe-back]'), next = target.closest<HTMLElement>('[data-mxe-next]');
    if (back || next) {
      const listName = (back ?? next)!.dataset[back ? 'mxeBack' : 'mxeNext'] as 'domains' | 'flows';
      this.page[listName] = Math.max(0, this.page[listName] + (back ? -1 : 1));
      this.signature[listName] = '';
      this.paint();
      return;
    }
    const domainRow = target.closest<HTMLElement>('[data-mxe-domain]');
    if (domainRow) {
      this.page.flows = 0;
      this.signature.domains = '';
      explorer.openDomain(domainRow.dataset.mxeDomain!);
      this.paint();
      return;
    }
    const flowRow = target.closest<HTMLElement>('[data-mxe-flow]');
    if (flowRow && explorer.open) explorer.pickFlow({ domain: explorer.open, flow: flowRow.dataset.mxeFlow! });
  }

  /**
   * Gives the API (Application Programming Interface) call of the row or screen under the pointer (null: not part of this rack).
   *
   * Why: the API hover shows the user the GET behind each row; the explorer only reads.
   */
  private apiOf(hovered: Element): ApiTarget | null {
    if (!this.element.contains(hovered)) return null;
    const control = hovered as HTMLElement;
    const domainRow = control.closest<HTMLElement>('[data-mxe-domain]');
    if (domainRow) {
      const domain = explorer.list?.domains.find((listed) => listed.id === domainRow.dataset.mxeDomain);
      return { module: 'MXL EXPLORER DOMAINS', does: 'Each MXL domain on the Tap\'s machine', control: domainRow.dataset.mxeDomain!, value: domain ? `${domain.format} · ${domain.active_count}/${domain.flow_count} flows` : '--', method: 'GET', path: `/api/mxl/explorer?domain=${domainRow.dataset.mxeDomain}`, read: '/api/mxl/explorer → .domains[]' };
    }
    const flowRow = control.closest<HTMLElement>('[data-mxe-flow]');
    if (flowRow) {
      const flow = explorer.list?.domains.find((listed) => listed.id === explorer.open)?.flows?.find((listed) => listed.id === flowRow.dataset.mxeFlow);
      return { module: 'MXL EXPLORER FLOWS', does: 'Each flow of the open domain', control: flow?.label ?? flowRow.dataset.mxeFlow!, value: flow ? `${flow.active ? 'writing' : 'not writing'} · ${age(flow.age_ms)}` : '--', method: 'GET', path: `/api/mxl/explorer/flow?domain=${explorer.open}&flow=${flowRow.dataset.mxeFlow}`, read: `/api/mxl/explorer?domain=${explorer.open} → .domains[].flows[]` };
    }
    if (control.closest('.mxe-flow') && explorer.pick) {
      const picked = explorer.pick, detail = explorer.detail;
      return { module: 'MXL EXPLORER FLOW', does: 'The picked flow: state, peaks, M and S loudness, 5 minutes of history', control: detail?.label ?? picked.flow, value: detail ? `M ${loudnessText(detail.momentary_lufs)} · S ${loudnessText(detail.short_term_lufs)} LUFS` : '--', method: 'GET', path: `/api/mxl/explorer/flow?domain=${picked.domain}&flow=${picked.flow}`, read: '/api/mxl/explorer/flow → .momentary_lufs, .short_term_lufs, .history' };
    }
    return null;
  }
}
