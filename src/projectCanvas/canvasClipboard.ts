import type { PendingRequest, ReferenceItem } from '../types';
import type { ClipboardEntry } from './interactionTypes';
import type { Point } from './camera';

export type CanvasClipboard = {
  format: 'desegnos-canvas'; version: 1; projectId: string;
  layers: ClipboardEntry[]; reference: ReferenceItem[]; requests: PendingRequest[]; pictures: Record<string, string>;
};

export function clipboardText(value: CanvasClipboard): string {
  return [...value.layers.map(entry => entry.element.text || entry.element.name || entry.element.kind),
    ...value.reference.map(item => item.kind.kind === 'note' ? item.kind.text : item.kind.kind === 'link' ? item.kind.url
      : item.kind.kind === 'image' ? item.kind.name : item.kind.kind === 'swatch' ? item.kind.color : item.kind.element.text || item.kind.element.name || 'Layer'),
    ...value.requests.map(request => request.text)].join('\n');
}

export function clipboardHtml(value: CanvasClipboard): string {
  const escaped = clipboardText(value).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
  return `<div data-desegnos-clipboard="${encodeURIComponent(JSON.stringify(value))}">${escaped}</div>`;
}

export function readCanvasClipboard(html: string): CanvasClipboard | null {
  if (html.length > 64 * 1024 * 1024) return null;
  const data = /data-desegnos-clipboard="([^"]+)"/.exec(html)?.[1];
  if (!data) return null;
  try {
    const value = JSON.parse(decodeURIComponent(data));
    if (value?.format !== 'desegnos-canvas' || value.version !== 1 || typeof value.projectId !== 'string'
      || !Array.isArray(value.layers) || !Array.isArray(value.reference) || !Array.isArray(value.requests) || !value.pictures || typeof value.pictures !== 'object') return null;
    const rect = (item: unknown) => !!item && typeof item === 'object' && ['x', 'y', 'width', 'height'].every(key => Number.isFinite((item as Record<string, unknown>)[key]));
    if (value.layers.some((entry: ClipboardEntry) => !entry?.element || !Array.isArray(entry.element.children) || !rect(entry.rect) || !rect(entry.world))
      || value.reference.some((item: ReferenceItem) => !item?.kind || !rect(item.rect))
      || value.requests.some((request: PendingRequest) => typeof request?.text !== 'string' || !Array.isArray(request.targets))) return null;
    return value;
  } catch { return null; }
}

export function offsetRequest(request: PendingRequest, delta: Point): PendingRequest {
  const result = structuredClone(request);
  result.id = crypto.randomUUID();
  if (result.area) {
    const shape = result.area.shape;
    if (shape.kind === 'rect' || shape.kind === 'ellipse') { shape.rect.x += delta.x; shape.rect.y += delta.y; }
    else shape.points = shape.points.map(point => ({ x: point.x + delta.x, y: point.y + delta.y }));
  }
  return result;
}
