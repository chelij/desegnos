import { snapBoundaryRect } from './boundaryLayout';
import { elementMoveDelta } from './interactionTypes';
import type { Point } from './camera';
import { snapCanvasPoint } from './grid';
import { sizeTarget } from './canvasTargets';
import type { ElementPatch, Project, Rect } from '../types';
import type { CanvasTarget } from './canvasTargets';
import { type ElementEntry, isElementTarget } from './interactionTypes';
import { elementTree, elementChildrenOf, elementPath, elementParents, elementWorldRect } from './elementGeometry';
import { unionBounds } from './camera';
import { baseSizeId } from './sizes';

export function selectionEntries(project: Project, targets: CanvasTarget[], boundaryRect: (sizeId: string) => Rect | null): ElementEntry[] {
  const entries: ElementEntry[] = [];
  for (const target of targets.filter(isElementTarget)) {
    const page = project.pages.find(item => item.id === target.pageId);
    if (!page) continue;
    const allSizes = target.sizeId === null;
    const sizeId = target.sizeId ?? baseSizeId(page);
    const path = elementPath(project, target.pageId, target.elementId, sizeId);
    const boundary = boundaryRect(sizeId);
    const last = path?.[path.length - 1];
    if (!last || !boundary) continue;
    const over = last.element.overrides?.[sizeId];
    const rect = over?.rect ?? last.element.rect;
    const origin = { x: last.parentOrigin.x + rect.x, y: last.parentOrigin.y + rect.y };
    entries.push({
      id: last.element.id, element: last.element, pageId: target.pageId, sizeId, allSizes, parentId: last.parentId, index: last.index, rect,
      parentOrigin: last.parentOrigin, boundaryOrigin: { x: boundary.x, y: boundary.y },
      world: { x: boundary.x + origin.x, y: boundary.y + origin.y, width: rect.width, height: rect.height },
    });
  }
  // A selected ancestor moves its subtree; never move both.
  const selected = new Set(entries.map(entry => entry.id));
  return entries.filter(entry => !elementParents(project, entry.pageId, entry.id).some(id => selected.has(id)));
}

function targetCanvasRect(project: Project, target: CanvasTarget): Rect | null {
  if (target.kind === 'reference') return project.reference.find(item => item.id === target.itemId)?.rect ?? null;
  if (target.kind !== 'element') return null;
  const page = project.pages.find(item => item.id === target.pageId);
  const size = page ? page.sizes.find(item => item.id === target.sizeId) ?? page.sizes[0] : null;
  if (!page || !size) return null;
  return elementWorldRect(project, page.id, target.elementId, { x: size.x, y: size.y });
}

export function selectionBounds(project: Project, selection: CanvasTarget[]): Rect | null {
  const rects = selection.flatMap(target => { const rect = targetCanvasRect(project, target); return rect ? [rect] : []; });
  return rects.length ? unionBounds(rects) : null;
}

/** Scale a selection in world space, then convert each layer back into its parent. */
export function proportionalSelectionRects(entries: ElementEntry[], before: Rect, after: Rect): Record<string, Rect> {
  const sx = after.width / Math.max(1, before.width), sy = after.height / Math.max(1, before.height);
  return Object.fromEntries(entries.map(entry => [entry.id, {
    x: after.x + (entry.world.x - before.x) * sx - entry.boundaryOrigin.x - entry.parentOrigin.x,
    y: after.y + (entry.world.y - before.y) * sy - entry.boundaryOrigin.y - entry.parentOrigin.y,
    width: entry.rect.width * sx, height: entry.rect.height * sy,
  }]));
}

/** One shared delta preserves the selection while its edges and centres meet siblings. */
export function snappedLayerMove(project: Project, entries: ElementEntry[], start: Point, point: Point, zoom: number, bypass: boolean, axisLock: boolean, spacing: number) {
  const delta = elementMoveDelta(entries, start, point, false, axisLock, spacing);
  if (entries.length && !bypass && project.gridSettings.snap) {
    const first = entries[0];
    const snapped = snapCanvasPoint(project, { x: first.world.x + delta.x, y: first.world.y + delta.y }, first.sizeId);
    if (!axisLock || delta.x) delta.x = snapped.x - first.world.x;
    if (!axisLock || delta.y) delta.y = snapped.y - first.world.y;
  }
  if (!entries.length || bypass) return { delta, guides: [] };
  const before = unionBounds(entries.map(entry => entry.world));
  const travel = elementMoveDelta(entries, start, point, false, axisLock, 0);
  const rect = { ...before, x: before.x + travel.x, y: before.y + travel.y };
  const selected = new Set(entries.map(entry => entry.id));
  const candidates: { sizeId: string; rect: Rect }[] = [];
  for (const entry of entries) {
    const page = project.pages.find(page => page.id === entry.pageId)!;
    const size = page.sizes.find(size => size.id === entry.sizeId)!;
    candidates.push({ sizeId: size.id, rect: { ...entry.boundaryOrigin, width: size.width, height: size.height } });
    for (const sibling of elementChildrenOf(project, entry.pageId, entry.parentId)) {
      if (selected.has(sibling.id)) continue;
      const path = elementPath(project, entry.pageId, sibling.id, entry.sizeId);
      const last = path?.at(-1);
      if (!last || !last.element.visible) continue;
      candidates.push({ sizeId: sibling.id, rect: { x: entry.boundaryOrigin.x + last.origin.x, y: entry.boundaryOrigin.y + last.origin.y, width: last.element.rect.width, height: last.element.rect.height } });
    }
  }
  const snapped = snapBoundaryRect(rect, candidates, 6 / zoom, { fallback: { ...before, x: before.x + delta.x, y: before.y + delta.y } });
  const result = { x: snapped.rect.x - before.x, y: snapped.rect.y - before.y };
  if (axisLock) { if (!travel.x) result.x = 0; else result.y = 0; }
  return { delta: result, guides: snapped.guides.filter(guide => !axisLock || (travel.x ? guide.axis === 'x' : guide.axis === 'y')) };
}

export function selectionResizePatches(entries: ElementEntry[], rects: Record<string, Rect>): Map<string, ElementPatch[]> {
  const pages = new Map<string, ElementPatch[]>();
  for (const entry of entries) {
    const rect = rects[entry.id];
    if (!rect) continue;
    const patches = pages.get(entry.pageId) ?? [];
    patches.push({ id: entry.id, rect, ...sizeTarget(entry) });
    if (entry.element.kind === 'group') {
      const sx = rect.width / Math.max(1, entry.rect.width), sy = rect.height / Math.max(1, entry.rect.height);
      for (const child of elementTree(entry.element.children)) patches.push({ id: child.id,
        rect: { x: child.rect.x * sx, y: child.rect.y * sy, width: child.rect.width * sx, height: child.rect.height * sy }, ...sizeTarget(entry) });
    }
    pages.set(entry.pageId, patches);
  }
  return pages;
}
