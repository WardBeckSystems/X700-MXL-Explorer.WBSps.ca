/*! Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). */
/**
 * The FLOW module's 5-minute graph: momentary (M) and short-term (S) loudness on one canvas.
 *
 * - The graph is a screen in the dot-matrix material: its inks are the screens' own (green M, yellow S, red grid),
 *   the same in each theme, as every other screen of the rack.
 * - The scale is −60 … 0 LUFS (Loudness Units relative to Full Scale), with a line each 10 LU. The −23 LUFS line
 *   (EBU (European Broadcasting Union) R 128) is brighter.
 * - The newest point is at the right edge. Five minutes fill the width.
 *
 * Why a separate file: drawing only; index.ts gives the points.
 */
import { DOT_MATRIX_GREEN, DOT_MATRIX_YELLOW, DOT_MATRIX_RED } from '../../src/views/xtm/lib/dot-name';
import type { Point } from './explorer';

/** The bottom and the top of the scale, in LUFS. Why: the speech and programme range of a broadcast flow. */
const LOWEST = -60, HIGHEST = 0;
/** The grid and its numbers: the screen's red at 35 % and 70 %. Why: faint lines that do not hide the curves. */
// the grid in the dots' red, faint (its own: the screens' unlit dots went neutral, 2026-12-12)
const GRID = 'rgba(255, 59, 47, 0.35)', GRID_TEXT = 'rgba(255, 59, 47, 0.7)';

/**
 * Draws `points` (oldest first, `pointCount` = 5 minutes) on `canvas`, at the canvas's shown size.
 *
 * Why: the FLOW module calls it after each poll of the picked flow (each 250 milliseconds, only while it shows).
 */
export function drawGraph(canvas: HTMLCanvasElement, points: Point[], pointCount: number): void {
  const width = canvas.clientWidth || 300, height = canvas.clientHeight || 100, pixelRatio = devicePixelRatio || 1;
  if (canvas.width !== Math.round(width * pixelRatio) || canvas.height !== Math.round(height * pixelRatio)) { canvas.width = Math.round(width * pixelRatio); canvas.height = Math.round(height * pixelRatio); }
  const context = canvas.getContext('2d');
  if (!context) return;
  context.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0);
  context.clearRect(0, 0, width, height);
  const vertical = (loudness: number) => height - ((Math.max(LOWEST, Math.min(HIGHEST, loudness)) - LOWEST) / (HIGHEST - LOWEST)) * height;
  context.lineWidth = 1;
  context.font = '8px ui-monospace, monospace';
  context.textBaseline = 'top';
  for (let loudness = LOWEST + 10; loudness < HIGHEST; loudness += 10) {
    context.strokeStyle = GRID;
    context.beginPath(); context.moveTo(0, vertical(loudness) + 0.5); context.lineTo(width, vertical(loudness) + 0.5); context.stroke();
    context.fillStyle = GRID_TEXT;
    context.fillText(String(loudness), 2, vertical(loudness) + 1);
  }
  context.strokeStyle = DOT_MATRIX_RED;
  context.setLineDash([3, 3]);
  context.beginPath(); context.moveTo(0, vertical(-23) + 0.5); context.lineTo(width, vertical(-23) + 0.5); context.stroke();
  context.setLineDash([]);
  if (points.length < 2) return;
  const step = width / Math.max(1, pointCount - 1);
  const horizontal = (pointIndex: number) => width - (points.length - 1 - pointIndex) * step;
  const line = (ink: string, which: 0 | 1) => {
    context.strokeStyle = ink;
    context.lineWidth = 1.5;
    context.beginPath();
    let pen = false;
    points.forEach((point, pointIndex) => {
      const loudness = point[which];
      if (loudness === null) { pen = false; return; }
      if (pen) context.lineTo(horizontal(pointIndex), vertical(loudness)); else context.moveTo(horizontal(pointIndex), vertical(loudness));
      pen = true;
    });
    context.stroke();
  };
  line(DOT_MATRIX_YELLOW, 1);
  line(DOT_MATRIX_GREEN, 0);
}
