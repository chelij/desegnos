import { TEMPLATE_GAP } from '../generated/limits';
import type { BoundaryKind, PageSize, Rect } from '../types';
import { clamp, MIN_SIZE, snapValue, Point, insideRect } from './camera';

/** One boundary per linked size: a page with three sizes draws three boundaries side by side. */
type BoundarySize = PageSize & { height: number };

type BoundaryPage = { id: string; sizes: BoundarySize[] };

export type Boundary = { pageId: string; sizeId: string; label: string; rect: Rect; kind: BoundaryKind };

export type BoundaryMove = { pageId: string; sizeId: string; x: number; y: number; kind: BoundaryKind };

export const BOUNDARY_GAP = TEMPLATE_GAP;

export const BOUNDARY_PUSH_GAP = 40;

export const MAX_BOUNDARY_HEIGHT = 6000;

export function boundaryHeight(height: number): number {
  return Number.isFinite(height) && height > 0 ? clamp(height, MIN_SIZE, MAX_BOUNDARY_HEIGHT) : MIN_SIZE;
}

const placeable = (size: PageSize): boolean => Number.isFinite(size.x) && Number.isFinite(size.y);

// Linked sizes are boundaries of their own, base first, laid out side by side by default.
// Stored placements keep their spot; everything else follows left to right past them.
// A screen boundary is exactly its height and clips; a page boundary grows with content.
export function layoutBoundaries(pages: BoundaryPage[], homePageId: string, gap = BOUNDARY_GAP): Boundary[] {
  const ordered = [...pages.filter(page => page.id === homePageId), ...pages.filter(page => page.id !== homePageId)];
  const placed = ordered.flatMap(page => page.sizes.filter(placeable));
  let x = placed.length ? Math.max(...placed.map(size => size.x + pageWidth(size))) + gap : 0;
  const rows: Boundary[] = [];
  for (const page of ordered) {
    for (const size of page.sizes) {
      const width = pageWidth(size);
      const placedHere = placeable(size);
      const height = size.kind === 'screen' ? fixedHeight(size.height) : boundaryHeight(size.height);
      rows.push({
        pageId: page.id, sizeId: size.id, label: size.label, kind: size.kind,
        rect: placedHere ? { x: size.x, y: size.y, width, height } : { x, y: 0, width, height },
      });
      if (!placedHere) x += width + gap;
    }
  }
  return rows;
}

function pageWidth(size: PageSize): number {
  return Number.isFinite(size.width) && size.width > 0 ? Math.round(size.width) : 0;
}

function fixedHeight(height: number): number {
  return Number.isFinite(height) && height > 0 ? Math.round(height) : MIN_SIZE;
}

export function drawnBoundaryRect(start: Point, end: Point, spacing: number): Rect {
  const left = Math.min(snapValue(start.x, spacing), snapValue(end.x, spacing));
  const top = Math.min(snapValue(start.y, spacing), snapValue(end.y, spacing));
  return { x: left, y: top, width: Math.max(MIN_SIZE, Math.abs(snapValue(end.x, spacing) - snapValue(start.x, spacing))),
    height: Math.max(MIN_SIZE, Math.abs(snapValue(end.y, spacing) - snapValue(start.y, spacing))) };
}

export type BoundaryGuide = { axis: 'x' | 'y'; from: Point; to: Point };

type BoundarySnapOptions = {
  excludeSizeId?: string;
  fallback?: Rect;
  // Drawing uses only the free edges: 0 is left/top, 1 is right/bottom.
  corner?: { x: 0 | 1; y: 0 | 1 };
  fromCentre?: boolean;
};

/** Match unsnapped geometry first; use the grid fallback independently on unmatched axes. */
export function snapBoundaryRect(rect: Rect, boundaries: { sizeId: string; rect: Rect }[], threshold: number, options: BoundarySnapOptions = {}) {
  const candidates = boundaries.filter(item => item.sizeId !== options.excludeSizeId);
  const result = { ...(options.fallback ?? rect) };
  const offsets: { x: number | null; y: number | null } = { x: null, y: null };
  const matches: { axis: 'x' | 'y'; value: number; boundaries: { sizeId: string; rect: Rect }[] }[] = [];
  for (const axis of ['x', 'y'] as const) {
    const dimension = axis === 'x' ? 'width' : 'height';
    const edges = options.corner ? [options.corner[axis]] : [0, 0.5, 1];
    let best: { offset: number; value: number } | null = null;
    for (const boundary of candidates) for (const edge of [0, 0.5, 1]) for (const movingEdge of edges) {
      const value = boundary.rect[axis] + boundary.rect[dimension] * edge;
      const offset = value - rect[axis] - rect[dimension] * movingEdge;
      const growth = options.corner ? offset * (options.corner[axis] === 0 ? -1 : 1) * (options.fromCentre ? 2 : 1) : 0;
      if (rect[dimension] + growth < MIN_SIZE) continue;
      if (Math.abs(offset) <= threshold && (!best || Math.abs(offset) < Math.abs(best.offset))) best = { offset, value };
    }
    if (!best) continue;
    offsets[axis] = best.offset;
    result[axis] = rect[axis]; result[dimension] = rect[dimension];
    if (options.corner) {
      const direction = options.corner[axis] === 0 ? -1 : 1;
      result[dimension] += direction * best.offset * (options.fromCentre ? 2 : 1);
      if (options.fromCentre) result[axis] -= direction * best.offset;
      else if (direction === -1) result[axis] += best.offset;
    } else result[axis] += best.offset;
    matches.push({ axis, value: best.value, boundaries: candidates.filter(item =>
      [0, 0.5, 1].some(edge => item.rect[axis] + item.rect[dimension] * edge === best.value)) });
  }
  const guides: BoundaryGuide[] = matches.map(({ axis, value, boundaries: matched }) => {
    const other = axis === 'x' ? 'y' : 'x', dimension = axis === 'x' ? 'height' : 'width';
    const rects = [result, ...matched.map(item => item.rect)];
    const start = Math.min(...rects.map(item => item[other]));
    const end = Math.max(...rects.map(item => item[other] + item[dimension]));
    return { axis, from: axis === 'x' ? { x: value, y: start } : { x: start, y: value },
      to: axis === 'x' ? { x: value, y: end } : { x: end, y: value } };
  });
  return { rect: result, offsets, guides };
}

export function pageRectFromCanvas(rect: Rect, origin: Point): Rect {
  return { x: rect.x - origin.x, y: rect.y - origin.y, width: rect.width, height: rect.height };
}

export function pushAway(mover: Rect, stayer: Rect, gap: number): boolean {
  const overlapX = Math.min(mover.x + mover.width, stayer.x + stayer.width) - Math.max(mover.x, stayer.x);
  const overlapY = Math.min(mover.y + mover.height, stayer.y + stayer.height) - Math.max(mover.y, stayer.y);
  if (overlapX <= -gap || overlapY <= -gap) return false;
  const dx = mover.x + mover.width / 2 >= stayer.x + stayer.width / 2
    ? stayer.x + stayer.width + gap - mover.x : -(mover.x + mover.width - stayer.x + gap);
  const dy = mover.y + mover.height / 2 >= stayer.y + stayer.height / 2
    ? stayer.y + stayer.height + gap - mover.y : -(mover.y + mover.height - stayer.y + gap);
  if (Math.abs(dx) <= Math.abs(dy)) mover.x += dx; else mover.y += dy;
  return true;
}

export function pushApartBoundaries(items: Boundary[], anchorId: string, gap = BOUNDARY_PUSH_GAP): Boundary[] {
  const result = items.map(item => ({ ...item, rect: { ...item.rect } }));
  const anchor = result.find(item => item.sizeId === anchorId);
  if (!anchor) return result;
  const centre = (rect: Rect) => ({ x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 });
  const anchorCentre = centre(anchor.rect), ranks = new Map(result.map((item, index) => [item.sizeId, {
    distance: item.sizeId === anchorId ? -1 : Math.hypot(centre(item.rect).x - anchorCentre.x, centre(item.rect).y - anchorCentre.y), index }]));
  const farther = (first: Boundary, second: Boundary) => {
    const a = ranks.get(first.sizeId)!, b = ranks.get(second.sizeId)!;
    return a.distance > b.distance || (a.distance === b.distance && a.index > b.index) ? first : second;
  };
  for (let pass = 0; pass < 200; pass++) {
    let pushed = false;
    for (let i = 0; i < result.length; i++) for (let j = i + 1; j < result.length; j++) {
      const first = result[i], second = result[j];
      const mover = first.sizeId === anchorId ? second : second.sizeId === anchorId ? first : farther(first, second);
      const stayer = mover === first ? second : first;
      pushed = pushAway(mover.rect, stayer.rect, gap) || pushed;
    }
    if (!pushed) break;
  }
  return result;
}

export function boundaryMoves(boundaries: Boundary[], previous: Boundary[]): BoundaryMove[] {
  return boundaries.flatMap(item => {
    const before = previous.find(entry => entry.sizeId === item.sizeId);
    if (before && before.rect.x === item.rect.x && before.rect.y === item.rect.y && before.kind === item.kind) return [];
    return [{ pageId: item.pageId, sizeId: item.sizeId, x: item.rect.x, y: item.rect.y, kind: item.kind }];
  });
}

export function boundariesByPosition(boundaries: Boundary[]): Boundary[] {
  return [...boundaries].sort((first, second) => first.rect.y - second.rect.y || first.rect.x - second.rect.x || first.sizeId.localeCompare(second.sizeId));
}

export function boundaryAt<T extends { rect: Rect }>(items: T[], point: Point): T | null {
  for (let index = items.length - 1; index >= 0; index--) if (insideRect(items[index].rect, point)) return items[index];
  return null;
}

/** The boundary a press within `slack` of its edge belongs to, nearest first. */
export function boundaryNear<T extends { rect: Rect }>(items: T[], point: Point, slack: number): T | null {
  let best: T | null = null;
  let bestDistance = slack;
  for (const item of items) {
    const { x, y, width, height } = item.rect;
    const distance = Math.hypot(Math.max(x - point.x, 0, point.x - x - width), Math.max(y - point.y, 0, point.y - y - height));
    if (distance <= bestDistance) { best = item; bestDistance = distance; }
  }
  return best;
}
