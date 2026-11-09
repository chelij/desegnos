import { clipboardHtml, clipboardText, readCanvasClipboard, offsetRequest, type CanvasClipboard } from './canvasClipboard';
import { SWATCH_SIZE } from '../generated/limits';
import type { ProjectCanvasProps } from './interactionTypes';
import { type DragEvent as ReactDragEvent } from 'react';
import { isTextField } from '../textField';
import { boundaryAt, type Boundary } from './boundaryLayout';
import { insideRect, type CanvasCamera, type Point } from './camera';
import { type CanvasTarget } from './canvasTargets';
import type { Element, ElementKind, LinkedPasteInstance, Project, Rect, ReferenceItem } from '../types';
import { elementBoxesNow } from './pointerLayout';
import { type ScreenRect } from './surface';
import { nestedLayerIds } from './links';
import { pasteDefault, setPasteDefault, type PasteMode } from '../pastePreference';
import { baseSizeId, hasManySizes } from './sizes';
import {
  isClipboardMarker, pastedImageFiles, pastedImageRect, pastedNoteRect, readPastedImage,
} from './clipboardPaste';
import { createTextElement, forBackground, withPickedColours, elementChildrenOf, elementPath, findPageElement } from './elementGeometry';
import {
  ElementEntry, ClipboardEntry, PasteTarget, PasteChoice, LinkDecision, NIL_UUID, DuplicateRepeat,
  isElementTarget, elementAt, targetKey, entryTargetKey,
} from './interactionTypes';
import { MAX_NAME_CHARS, MAX_PROMPT_CHARS } from '../generated/limits';

export type PasteDropContext = {
  editProject: ProjectCanvasProps['editProject'];
  moveElements: ProjectCanvasProps['edits']['moveElements'];
  referenceToElement: ProjectCanvasProps['referenceToElement'];
  selectRequest: ProjectCanvasProps['selectRequest'];
  focused: string | null;
  focusedSize: string | null;
  canvasClipboard: import('react').RefObject<CanvasClipboard | null>;
  elementEntries: (targets: CanvasTarget[]) => ElementEntry[];
  selection: CanvasTarget[];
  clipboard: import("react").RefObject<ClipboardEntry[]>;
  pasteCount: import("react").RefObject<number>;
  setPasteChoice: import("react").Dispatch<import("react").SetStateAction<PasteChoice | null>>;
  clipboardMark: import("react").RefObject<string | null>;
  project: Project;
  boundaryRect: (sizeId: string) => Rect | null;
  lastPointer: import("react").RefObject<Point | null>;
  viewSize: { width: number; height: number; };
  camera: CanvasCamera;
  boundaryUnder: (point: Point) => Boundary | null;
  editingAllSizes: (pageId: string) => boolean;
  pasteLinked: (items: LinkedPasteInstance[]) => Promise<unknown>;
  selectTargets: (targets: { pageId: string; elementId: string; sizeId?: string | null; }[]) => void;
  insertElements: (pageId: string, parentId: string | null, index: number, elements: Element[], pictureDataUri?: string, sizeId?: string | null) => Promise<void>;
  setLinkChoice: import("react").Dispatch<import("react").SetStateAction<LinkDecision | null>>;
  pasteMode: PasteMode | null;
  pasteChoice: PasteChoice | null;
  duplicateRepeat: import("react").RefObject<DuplicateRepeat | null>;
  duplicateBurst: import("react").RefObject<{ key: string; at: number; count: number; offset: Point } | null>;
  addReference: (item: ReferenceItem, pictureDataUri?: string) => Promise<void>;
  selectReference: (itemId: string, additive?: boolean) => void;
  elementRectAt: (sizeId: string, parentOrigin: Point, boundary: Rect, rect: Rect) => Rect;
  busy: import("react").RefObject<boolean>;
  insertionPoint: (pageId: string, parentId: string | null) => number;
  selectElement: (pageId: string, elementId: string, sizeId: string | null, additive?: boolean) => void;
  placeElement: (kind: ElementKind, pageId: string, sizeId: string, parentId: string | null, parentOrigin: Point, boundary: Rect, rect: Rect, picture?: string, rotation?: number) => Promise<Element>;
  createdElement: import("react").RefObject<string | null>;
  worldPoint: (event: { clientX: number; clientY: number; }) => Point;
  latest: import("react").RefObject<Pick<ProjectCanvasProps, 'project'> & { boundaries: Boundary[] }>;
  attachToRequest: (requestId: string, files: File[], links: string[]) => void;
};

export function createPasteDrop(context: () => PasteDropContext) {
  function copyElements() {
    const { elementEntries, selection, clipboard, pasteCount, setPasteChoice, clipboardMark } = context();
    const entries = elementEntries(selection);
    if (!entries.length && !selection.some(target => target.kind === 'reference' || target.kind === 'request')) return;
    clipboard.current = entries.map(entry => ({ id: entry.id, pageId: entry.pageId, parentId: entry.parentId, index: entry.index,
      element: structuredClone(entry.element), boundaryOrigin: entry.boundaryOrigin, world: entry.world, rect: entry.rect }));
    pasteCount.current = 0;
    setPasteChoice(null);
    const { project, canvasClipboard } = context();
    const reference = project.reference.filter(item => selection.some(target => target.kind === 'reference' && target.itemId === item.id));
    const requests = project.requests.filter(item => selection.some(target => target.kind === 'request' && target.requestId === item.id));
    const pictures: Record<string, string> = {};
    const picture = (id: string | null) => { if (id && project.pictures[id]) pictures[id] = project.pictures[id]; };
    const collect = (element: Element) => { picture(element.image); element.children.forEach(collect); };
    clipboard.current.forEach(entry => collect(entry.element));
    reference.forEach(item => { if (item.kind.kind === 'image') picture(item.kind.picture); else if (item.kind.kind === 'element') collect(item.kind.element); });
    const value: CanvasClipboard = { format: 'desegnos-canvas', version: 1, projectId: project.id, layers: clipboard.current, reference: structuredClone(reference), requests: requests.map(source => {
      const copy = structuredClone(source);
      const target = copy.targets.length === 1 && copy.targets[0].kind === 'element' ? copy.targets[0] : null;
      const entry = target && !copy.area ? elementEntries([{ kind: 'element', pageId: target.page, elementId: target.id, sizeId: target.size ?? null }])[0] : null;
      if (entry && target) copy.area = { page: target.page, size: target.size, shape: { kind: 'rect', rect: entry.world } };
      return copy;
    }), pictures };
    canvasClipboard.current = value;
    const text = clipboardText(value);
    clipboardMark.current = text;
    const unwritten = () => { if (clipboardMark.current === text) clipboardMark.current = null; };
    try {
      void navigator.clipboard.write([new ClipboardItem({ 'text/html': new Blob([clipboardHtml(value)], { type: 'text/html' }),
        'text/plain': new Blob([text], { type: 'text/plain' }) })]).catch(() => navigator.clipboard.writeText(text).catch(unwritten));
    } catch { try { void navigator.clipboard.writeText(text).catch(unwritten); } catch { unwritten(); } }
  }

  function pasteTarget(): PasteTarget | null {
    const { selection, project, boundaryRect, lastPointer, viewSize, camera, boundaryUnder, editingAllSizes, focused, focusedSize } = context();
    const selected = selection.find(isElementTarget);
    const shared = nestedLayerIds(project);
    if (selected && !shared.has(selected.elementId)) {
      const page = project.pages.find(item => item.id === selected.pageId);
      const sizeId = selected.sizeId ?? (page ? baseSizeId(page) : null);
      const element = findPageElement(project, selected.pageId, selected.elementId, sizeId);
      const path = sizeId ? elementPath(project, selected.pageId, selected.elementId, sizeId) : null;
      const boundary = sizeId ? boundaryRect(sizeId) : null;
      const last = path?.[path.length - 1];
      if (element?.kind === 'box' && last && boundary && sizeId) return { pageId: selected.pageId, sizeId, allSizes: selected.sizeId === null, parentId: element.id, parentOrigin: last.origin, boundary };
    }
    const point = lastPointer.current ?? { x: (viewSize.width / 2 - camera.x) / camera.zoom, y: (viewSize.height / 2 - camera.y) / camera.zoom };
    const pageId = selected?.pageId ?? focused;
    const page = project.pages.find(page => page.id === pageId);
    const sizeId = selected?.sizeId ?? focusedSize ?? page?.sizes[0]?.id;
    const selectedRect = sizeId ? boundaryRect(sizeId) : null;
    const boundary = page && sizeId && selectedRect ? { pageId: page.id, sizeId, rect: selectedRect } : boundaryUnder(point);
    if (!boundary) return null;
    return { pageId: boundary.pageId, sizeId: boundary.sizeId, allSizes: editingAllSizes(boundary.pageId), parentId: null, parentOrigin: { x: 0, y: 0 }, boundary: boundary.rect };
  }

  function pasteScreen(): ScreenRect {
    const { lastPointer, camera } = context();
    const point = lastPointer.current;
    if (!point) return { left: 24, top: 24, width: 0, height: 0 };
    return { left: point.x * camera.zoom + camera.x, top: point.y * camera.zoom + camera.y, width: 0, height: 0 };
  }

  async function pasteEntries(entries: ClipboardEntry[], mode: PasteMode, target: PasteTarget, offset: Point,
    onInserted?: (targets: { pageId: string; elementId: string; sizeId: string | null }[]) => void, selectAfter = true) {
    const { project, pasteLinked, selectTargets, insertElements } = context();
    if (!entries.length) return;
    const index = elementChildrenOf(project, target.pageId, target.parentId).length;
    if (mode === 'linked') {
      const items: LinkedPasteInstance[] = entries.map((entry, position) => {
        const world = { x: entry.world.x + offset.x + (entry.boundaryOrigin ? target.boundary.x - entry.boundaryOrigin.x : 0), y: entry.world.y + offset.y + (entry.boundaryOrigin ? target.boundary.y - entry.boundaryOrigin.y : 0) };
        return {
          id: crypto.randomUUID(), sourceId: entry.id, pageId: target.pageId, parentId: target.parentId, index: index + position,
          rect: { x: world.x - target.boundary.x - target.parentOrigin.x, y: world.y - target.boundary.y - target.parentOrigin.y, width: entry.rect.width, height: entry.rect.height },
        };
      });
      const targets = items.map(item => ({ pageId: item.pageId, elementId: item.id, sizeId: target.allSizes ? null : target.sizeId }));
      await pasteLinked(items);
      onInserted?.(targets); if (selectAfter) selectTargets(targets);
      return targets;
    }
    const inserted: { pageId: string; elementId: string; sizeId: string | null }[] = [];
    const elements = entries.map(entry => {
      const world = { x: entry.world.x + offset.x + (entry.boundaryOrigin ? target.boundary.x - entry.boundaryOrigin.x : 0), y: entry.world.y + offset.y + (entry.boundaryOrigin ? target.boundary.y - entry.boundaryOrigin.y : 0) };
      const element: Element = { ...structuredClone(entry.element), id: crypto.randomUUID(), link: null, overrides: {},
        rect: { x: world.x - target.boundary.x - target.parentOrigin.x, y: world.y - target.boundary.y - target.parentOrigin.y, width: entry.rect.width, height: entry.rect.height },
        children: cloneChildren(entry.element.children) };
      inserted.push({ pageId: target.pageId, elementId: element.id, sizeId: target.allSizes ? null : target.sizeId });
      return element;
    });
    // Keep the insertion size as the source for shared responsive placement.
    await insertElements(target.pageId, target.parentId, index, elements, undefined, target.sizeId);
    onInserted?.(inserted); if (selectAfter) selectTargets(inserted);
    return inserted;
  }

  function pasteElements(alwaysAsk = false, forceUnlinked = false) {
    const { clipboard, setLinkChoice, pasteMode, pasteCount, setPasteChoice } = context();
    if (!clipboard.current.length) return;
    setLinkChoice(null);
    const target = pasteTarget();
    if (!target) return;
    const preferred = forceUnlinked ? 'unlinked' : pasteMode ?? pasteDefault() ?? 'unlinked';
    if (!alwaysAsk) {
      pasteCount.current += 1;
      pasteEntries(clipboard.current, preferred, target, { x: 16 * pasteCount.current, y: 16 * pasteCount.current });
      return;
    }
    setPasteChoice({ target, offset: 16 * (pasteCount.current + 1), value: preferred, useDefault: false, screen: pasteScreen() });
  }

  function confirmPaste() {
    const { pasteChoice, setPasteChoice, pasteCount, clipboard } = context();
    const choice = pasteChoice;
    if (!choice) return;
    setPasteChoice(null);
    pasteCount.current += 1;
    if (choice.useDefault) setPasteDefault(choice.value);
    pasteEntries(clipboard.current, choice.value, choice.target, { x: choice.offset, y: choice.offset });
  }

  function cloneChildren(children: Element[]): Element[] {
    return children.map(child => ({ ...structuredClone(child), id: crypto.randomUUID(), children: cloneChildren(child.children) }));
  }

  function duplicateElements() {
    const { elementEntries, selection, duplicateRepeat, duplicateBurst, pasteMode, project, boundaryRect, selectTargets } = context();
    const entries = elementEntries(selection);
    const references = project.reference.filter(item => selection.some(target => target.kind === 'reference' && target.itemId === item.id));
    const requests = project.requests.filter(item => selection.some(target => target.kind === 'request' && target.requestId === item.id));
    if (references.length || requests.length) void pasteExtras({ format: 'desegnos-canvas', version: 1, projectId: project.id, layers: [], reference: structuredClone(references), requests: structuredClone(requests), pictures: {} }, { x: 16, y: 16 });
    if (!entries.length) return;
    const repeat = duplicateRepeat.current;
    const key = entryTargetKey(entries);
    // Native edits can finish after the next keydown. Copies queued from the same
    // source still advance, rather than piling up at one stale absolute position.
    const previous = duplicateBurst.current;
    const at = performance.now();
    const continues = previous?.key === key && at - previous.at < 500;
    const step = continues ? previous.offset : repeat?.key === key ? repeat.offset : { x: 16, y: 16 };
    const count = continues ? previous.count + 1 : 1;
    duplicateBurst.current = { key, at, count, offset: step };
    const offset = { x: step.x * count, y: step.y * count };
    const mode = pasteMode ?? pasteDefault() ?? 'unlinked';
    const shared = nestedLayerIds(project);
    const groups = new Map<string, { target: PasteTarget; entries: ClipboardEntry[] }>();
    for (const entry of entries) {
      const boundary = boundaryRect(entry.sizeId);
      if (!boundary) continue;
      // A layer inside a linked element is copied beside its copy, not into the shared box.
      const parentId = entry.parentId && !shared.has(entry.parentId) ? entry.parentId : null;
      const parentOrigin = parentId ? entry.parentOrigin : { x: 0, y: 0 };
      const groupKey = `${entry.pageId}\u0000${entry.sizeId}\u0000${parentId ?? ''}`;
      const group = groups.get(groupKey) ?? { target: { pageId: entry.pageId, sizeId: entry.sizeId, allSizes: entry.allSizes, parentId, parentOrigin, boundary }, entries: [] };
      group.entries.push({ id: entry.id, pageId: entry.pageId, parentId: entry.parentId, index: entry.index, element: entry.element, boundaryOrigin: entry.boundaryOrigin, world: entry.world, rect: entry.rect });
      groups.set(groupKey, group);
    }
    // Copies can land in several boxes; select them all and arm the repeat once they exist.
    const inserted: { pageId: string; elementId: string; sizeId: string | null }[] = [];
    let pending = groups.size;
    for (const group of groups.values()) {
      pasteEntries(group.entries, mode, group.target, offset, targets => {
        inserted.push(...targets);
        pending -= 1;
        if (pending > 0) return;
        duplicateRepeat.current = { key: targetKey(inserted), offset: step };
        selectTargets(inserted);
      }, false);
    }
  }

  function createReference(text: string, point: Point): boolean {
    const { addReference, selectReference } = context();
    if (/^#([0-9a-f]{3}|[0-9a-f]{6})$/i.test(text)) {
      const id = crypto.randomUUID();
      void addReference({ id, rect: { x: point.x, y: point.y, width: SWATCH_SIZE, height: SWATCH_SIZE }, kind: { kind: 'swatch', color: text.toLowerCase() } })
        .then(() => selectReference(id));
      return true;
    }
    let url: URL;
    try { url = new URL(text); } catch { return false; }
    if (url.protocol !== 'http:' && url.protocol !== 'https:') return false;
    const id = crypto.randomUUID();
    void addReference({ id, rect: { x: point.x, y: point.y, width: 240, height: 100 }, kind: { kind: 'link', url: text, title: url.hostname } })
      .then(() => selectReference(id));
    return true;
  }

  function referencePoint(): Point | null {
    const { lastPointer, viewSize, camera } = context();
    if (lastPointer.current) return lastPointer.current;
    if (viewSize.width < 1 || viewSize.height < 1) return null;
    return { x: (viewSize.width / 2 - camera.x) / camera.zoom, y: (viewSize.height / 2 - camera.y) / camera.zoom };
  }

  async function pasteText(text: string, point: Point) {
    const { boundaryUnder, addReference, selectReference, project, elementRectAt, editingAllSizes, busy, insertElements, insertionPoint, selectElement } = context();
    const selectedTarget = pasteTarget();
    const boundary = selectedTarget ? { ...selectedTarget, rect: selectedTarget.boundary } : boundaryUnder(point);
    if (selectedTarget && boundary && !insideRect(boundary.rect, point)) point = { x: boundary.rect.x + 16, y: boundary.rect.y + 16 };
    if (!boundary) {
      if (createReference(text, point)) return;
      const id = crypto.randomUUID();
      await addReference({ id, rect: pastedNoteRect(point), kind: { kind: 'note', text: text.slice(0, MAX_PROMPT_CHARS) } })
        .then(() => selectReference(id));
      return;
    }
    const page = project.pages.find(item => item.id === boundary.pageId);
    const local = elementRectAt(boundary.sizeId, { x: 0, y: 0 }, boundary.rect, { ...point, width: 0, height: 0 });
    const element = withPickedColours(forBackground(createTextElement({ ...local, width: 0, height: 0 }, text, page?.output), page?.background ?? '#ffffff'));
    const singleSize = !!page && hasManySizes(page) && !editingAllSizes(boundary.pageId);
    busy.current = true;
    try {
      await insertElements(boundary.pageId, null, insertionPoint(boundary.pageId, null), [element], undefined, boundary.sizeId);
      selectElement(boundary.pageId, element.id, singleSize ? boundary.sizeId : null);
    } finally { busy.current = false; }
  }

  async function pasteImage(files: File[]) {
    const { boundaryUnder, busy, placeElement, createdElement, addReference, selectReference } = context();
    // One picture per paste keeps the whole paste a single undo step.
    const point = referencePoint();
    const image = await readPastedImage(files[0]);
    if (!image || !point) return;
    const rect = pastedImageRect(point, image.width, image.height);
    const selectedTarget = pasteTarget();
    const boundary = selectedTarget ? { ...selectedTarget, rect: selectedTarget.boundary } : boundaryUnder(point);
    if (selectedTarget && boundary && !insideRect(boundary.rect, rect)) { rect.x = boundary.rect.x + 16; rect.y = boundary.rect.y + 16; }
    if (boundary) {
      busy.current = true;
      try { await placeElement('image', boundary.pageId, boundary.sizeId, null, { x: 0, y: 0 }, boundary.rect, rect, image.uri); }
      finally { busy.current = false; createdElement.current = null; }
      return;
    }
    const id = crypto.randomUUID();
    await addReference({ id, rect, kind: { kind: 'image', picture: NIL_UUID, name: image.name.slice(0, MAX_NAME_CHARS) } }, image.uri)
      .then(() => selectReference(id));
  }

  async function pasteExtras(value: CanvasClipboard, delta: Point, layerTargets: { pageId: string; elementId: string; sizeId: string | null }[] = []) {
    const { editProject, selectReference, selectRequest, project } = context();
    const reference = value.reference.map(item => {
      const copy = { ...structuredClone(item), id: crypto.randomUUID(), rect: { ...item.rect, x: item.rect.x + delta.x, y: item.rect.y + delta.y } };
      if (copy.kind.kind === 'element') copy.kind.element = cloneChildren([copy.kind.element])[0];
      return copy;
    });
    if (reference.length) {
      await editProject({ type: 'import_website', pages: [], reference, pointers: [], pictures: value.pictures });
      reference.forEach((item, index) => selectReference(item.id, index > 0));
    }
    for (const source of value.requests) {
      const request = offsetRequest(source, delta);
      if (!request.area && request.targets.length === 1 && request.targets[0].kind === 'element') {
        const sourceTarget = request.targets[0];
        const entry = context().elementEntries([{ kind: 'element', pageId: sourceTarget.page, elementId: sourceTarget.id, sizeId: sourceTarget.size ?? null }])[0];
        if (entry) request.area = { page: sourceTarget.page, size: sourceTarget.size, shape: { kind: 'rect', rect: { ...entry.world, x: entry.world.x + delta.x, y: entry.world.y + delta.y } } };
      }
      request.targets = request.targets.map(target => {
        if (target.kind === 'element') {
          const index = value.layers.findIndex(entry => entry.id === target.id);
          const copy = layerTargets[index];
          if (copy) return { kind: 'element', page: copy.pageId, size: copy.sizeId, id: copy.elementId };
        } else if (target.kind === 'reference') {
          const index = value.reference.findIndex(item => item.id === target.id);
          if (reference[index]) return { kind: 'reference', id: reference[index].id };
        }
        return target;
      });
      if (value.projectId !== project.id) {
        const target = pasteTarget();
        request.targets = target ? [{ kind: 'boundary', page: target.pageId, size: target.sizeId }] : [];
        if (request.area) { request.area.page = target?.pageId ?? null; request.area.size = target?.sizeId ?? null; }
      }
      if (!request.targets.length && !request.area) continue;
      await editProject({ type: 'add_request', request });
      selectRequest(request.id);
    }
  }

  async function pastePortable(value: CanvasClipboard, alwaysAsk = false) {
    const { clipboard, canvasClipboard, project, editProject, referenceToElement, moveElements, selectTargets } = context();
    canvasClipboard.current = value;
    clipboard.current = structuredClone(value.layers);
    if (value.projectId !== project.id) {
      const detach = (element: Element) => { element.style.references = {}; element.overrides = {}; element.children.forEach(detach); };
      clipboard.current.forEach(entry => detach(entry.element));
    }
    const target = pasteTarget();
    let layerTargets: { pageId: string; elementId: string; sizeId: string | null }[] = [];
    if (alwaysAsk && value.projectId === project.id && !value.reference.length && !value.requests.length) { pasteElements(true); return; }
    // Import pictures together with temporary reference layers so the native picture store
    // retains every nested image before those layers move into the selected boundary.
    const missingPictures = Object.keys(value.pictures).some(id => !project.pictures[id]);
    if (value.layers.length && (missingPictures || !target)) {
      const inserted = value.layers.map(entry => {
        const element = { ...structuredClone(entry.element), id: crypto.randomUUID(), link: null, overrides: {}, children: cloneChildren(entry.element.children) } as Element;
        const detach = (item: Element) => { item.style.references = {}; item.overrides = {}; item.children.forEach(detach); };
        detach(element);
        const rect = { ...entry.world, x: entry.world.x + 16 + (target ? target.boundary.x - (entry.boundaryOrigin?.x ?? 0) : 0), y: entry.world.y + 16 + (target ? target.boundary.y - (entry.boundaryOrigin?.y ?? 0) : 0) };
        return { id: crypto.randomUUID(), rect, kind: { kind: 'element' as const, element, size: null } };
      });
      await editProject({ type: 'import_website', pages: [], reference: inserted, pointers: [], pictures: value.pictures });
      const targets = [];
      if (!target) inserted.forEach((item, index) => context().selectReference(item.id, index > 0));
      for (const [index, item] of inserted.entries()) {
        if (!target) break;
        const rect = { ...item.rect, x: item.rect.x - target.boundary.x - target.parentOrigin.x, y: item.rect.y - target.boundary.y - target.parentOrigin.y };
        await referenceToElement(item.id, target.pageId, { ...rect, x: rect.x + target.parentOrigin.x, y: rect.y + target.parentOrigin.y }, target.sizeId);
        if (target.parentId) await moveElements([{ id: item.kind.element.id, to_page_id: target.pageId, to_parent_id: target.parentId,
          index: elementChildrenOf(project, target.pageId, target.parentId).length + index, rect, size_id: target.sizeId, all_sizes: target.allSizes }]);
        targets.push({ pageId: target.pageId, elementId: item.kind.element.id, sizeId: target.allSizes ? null : target.sizeId });
      }
      if (targets.length) selectTargets(targets);
      layerTargets = targets;
    } else if (value.layers.length && target) {
      const live = value.projectId === project.id && value.layers.every(entry => !!findPageElement(project, entry.pageId, entry.id));
      const mode = live ? context().pasteMode ?? pasteDefault() ?? 'unlinked' : 'unlinked';
      context().pasteCount.current += 1;
      const offset = 16 * context().pasteCount.current;
      layerTargets = await pasteEntries(clipboard.current, mode, target, { x: offset, y: offset }) ?? [];
    }
    await pasteExtras(value, { x: 16, y: 16 }, layerTargets);
  }

  async function pasteSystemClipboard(alwaysAsk = false) {
    try {
      for (const item of await navigator.clipboard.read()) {
        if (item.types.includes('text/html')) {
          const value = readCanvasClipboard(await (await item.getType('text/html')).text());
          if (value) { await pastePortable(value, alwaysAsk); return; }
        }
        const imageType = item.types.find(type => type.startsWith('image/'));
        if (imageType) { await pasteImage([new File([await item.getType(imageType)], 'Pasted image', { type: imageType })]); return; }
        if (item.types.includes('text/plain')) {
          const text = await (await item.getType('text/plain')).text();
          if (text && text !== context().clipboardMark.current) { const point = referencePoint(); if (point) await pasteText(text, point); return; }
        }
      }
    } catch { /* A denied system read still permits the in-window copy. */ }
    const value = context().canvasClipboard.current;
    if (value?.reference.length || value?.requests.length) await pasteExtras(value, { x: 16, y: 16 });
    pasteElements(alwaysAsk);
  }

  function pasteClipboard(data: DataTransfer | null, target: EventTarget | null): boolean {
    const { clipboard, clipboardMark } = context();
    if (!data || isTextField(target)) return false;
    const portable = readCanvasClipboard(data.getData('text/html'));
    if (portable) { void pastePortable(portable); return true; }
    const images = pastedImageFiles(data);
    if (images.length) { void pasteImage(images); return true; }
    const text = data.getData('text');
    const internal = clipboard.current.length > 0 || !!context().canvasClipboard.current;
    // Plain-text-only clipboard APIs can still recognize the copy made in this window.
    if (internal && (!clipboardMark.current || !text || text === clipboardMark.current)) {
      const value = context().canvasClipboard.current;
      if (value) void pastePortable(value); else pasteElements(false);
      return true;
    }
    if (!text) return false;
    if (isClipboardMarker(text)) return true;
    const point = referencePoint();
    if (!point) return false;
    void pasteText(text, point);
    return true;
  }

  function paste(event: React.ClipboardEvent<HTMLDivElement>) {
    if (pasteClipboard(event.clipboardData, event.target)) event.preventDefault();
  }

  function dropText(event: ReactDragEvent<HTMLDivElement>) {
    const { worldPoint, latest, attachToRequest } = context();
    if (isTextField(event.target) || event.dataTransfer.files.length) return;
    const text = (event.dataTransfer.getData('text/uri-list') || event.dataTransfer.getData('text/plain') || '').trim();
    if (!text) return;
    event.preventDefault();
    const point = worldPoint(event);
    if (boundaryAt(latest.current.boundaries, point)) {
      const element = elementAt(elementBoxesNow(latest.current.project, latest.current.boundaries), point);
      if (element) attachToRequest(element.elementId, [], [text]);
      return;
    }
    createReference(text, point);
  }

  return {
    copyElements, pasteTarget, pasteElements, confirmPaste,
    duplicateElements, pasteSystemClipboard, pasteClipboard, paste, dropText,
  };
}
