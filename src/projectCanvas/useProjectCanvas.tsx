import { canvasGrid } from './grid';
import { sizeTarget } from './canvasTargets';
import type { CanvasClipboard } from './canvasClipboard';
import { shortcutFor } from '../shortcuts';
import { proportionalSelectionRects, selectionResizePatches, selectionEntries as resolveSelectionEntries } from './selectionGeometry';
import { createRequestTool, type RequestToolContext } from './requestTool';
import { createPointerTool, type PointerToolContext } from './pointerTool';
import { createDrawingActions, type DrawingContext, type TextEditing, type TextEditingEvent } from './drawing';
import { createMovingActions, type MovingContext } from './moving';
import { createPasteDrop, type PasteDropContext } from './pasteDrop';
import { createKeyboardActions, type KeyboardContext, type Painter, type PainterEvent } from './keyboardActions';
import { createCanvasInteraction, type InteractionContext } from './interaction';
import { elementTargetAt, ElementEntry, ClipboardEntry, PasteChoice, LinkDecision, Drag, DragInput, ProjectCanvasHandle, DuplicateRepeat, type CanvasHookProps, isElementTarget, targetKey } from './interactionTypes';
import { canvasView } from './canvasView';
import { useNativeDrop } from './useNativeDrop';
import { useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { isTextField } from '../textField';
import { automaticLinks } from './autoLinks';
import { boundaryAt, boundaryNear, type Boundary } from './boundaryLayout';
import { canvasTargetKey, selectedPointers, type CanvasTarget, type RequestBox } from './canvasTargets';
import { dotGrid, fitCamera, textEditingCamera, unionBounds, viewportWorldRect, type CanvasCamera, type Point } from './camera';
import { nearestEdgeAnchors } from './pointerGeometry';
import { resizedReferenceRect, type ReferenceCorner, type ReferenceBox } from './referenceGeometry';
import type { Element, NamedView, Page, Project, Rect, ReferenceItem, RequestArea, RequestShape, RequestTarget } from '../types';
import { onEditScope, type EditScope } from './selectionBar';
import { elementBoxes, pointerWorld } from './pointerLayout';
import { shownReference } from './reference';
import { pointerEntries } from './pointers';
import { behaviourEntries } from './behaviours';
import { screenRect, useCanvasCamera, type ScreenRect } from './surface';
import { contentFitsViewport, overviewRects } from './minimapGeometry';
import { textEditorScreen } from './elements';
import { linkedDefinition, resolveElements } from './links';
import { usePasteDefault } from '../pastePreference';
import { baseSizeId, hasManySizes, resolveForSize, sizeAtWidth } from './sizes';
import { isPresenting, playIsActive } from './play';
import { resizedRectWithKeys, type ElementCorner, drawRectWithKeys, rectFromPoints } from './elementGeometry';
import { findElementIn } from './elementFacts';
import type { ForwardedRef } from 'react';

const EMPTY_RECTS: Record<string, Rect> = {};

type CanvasContext = RequestToolContext & PointerToolContext & DrawingContext & MovingContext & PasteDropContext & KeyboardContext & InteractionContext;

export function useProjectCanvas({
  editProject, project, openPage, createBoundary, savePlacements, saveView, selection, focused, selectBoundary, selectReference, selectPointer, selectElement, clearSelection,
  removeSelection, removeElements, deleteBoundary, addReference, updateReference, elementToReference, referenceToElement, attachToRequest,
  selectRequest,
  insertElements, updateElements, moveElements, groupElements, ungroupElements, linkElements, unlinkElements, pasteLinked,
  addPointer, updatePointer, pointerStates, tool, insertKind, onTool, boundaryKind, requestShape, focusedSize, widthPreview = null, onZoom,
  play, onPlayBoundary, onPlayElement, onPlayExit, preview, previewClose, previewRefresh, focusRequest, generate,
}: CanvasHookProps, ref: ForwardedRef<ProjectCanvasHandle>) {

  // Everything the canvas parts share. Filled in below once every piece exists; the parts only read it from event handlers.
  const shared = useRef<CanvasContext | null>(null);
  const context = () => shared.current!;
  const {
    requestTargetAt, requestEditorScreen, closeRequestArea, startRequestOnSelection,
    startRequestFromShape, submitRequestDraft, cancelRequestDraft,
  } = createRequestTool(context);
  const {
    armPointer, endpointAt, pointerSourceAt, startReattach,
  } = createPointerTool(context);
  const {
    chooseImage, insertionPoint, elementRectAt, placeElement, drawElementDrag, persistDraw,
  } = createDrawingActions(context);
  const {
    startPan, beginMove, marqueeTargets, rememberRepeatMove, duplicateElementMove,
    commitElementMove, startElementResize, startReferenceResize, persistMove, commitMove,
  } = createMovingActions(context);
  const {
    copyElements, pasteTarget, pasteElements, confirmPaste,
    duplicateElements, pasteSystemClipboard, pasteClipboard, paste, dropText,
  } = createPasteDrop(context);
  const {
    escapeCanvas, copyStyle, pasteStyle, paintFormat, applyPainterStyle,
    alignSelection, distributeSelection, setSelectionFill, deleteSelectedLayers, linkSelection, linkCopies, unlinkSelection,
    canvasAction,
    keyDown,
  } = createKeyboardActions(context);
  const {
    pointerDown, beginPointerSession, endPointerSession, cancelDrag, pointerMove, pointerUp, doubleClick,
  } = createCanvasInteraction(context);

  const surface = useRef<HTMLDivElement>(null);
  const [, renderDrag] = useState(0);
  const dragValue = useRef<Drag | null>(null);
  const drag = useMemo(() => ({
    get current() { return dragValue.current; },
    set current(value: Drag | null) { dragValue.current = value; renderDrag(version => version + 1); },
  }), []);
  const busy = useRef(false);
  // Independent autofocus markers: closing one editor does not clear the others.
  const createdItem = useRef<string | null>(null);
  const createdPointer = useRef<string | null>(null);
  const createdElement = useRef<string | null>(null);
  const lastPointer = useRef<Point | null>(null);
  const imagePicker = useRef<HTMLInputElement>(null);
  const clipboard = useRef<ClipboardEntry[]>([]);
  const canvasClipboard = useRef<CanvasClipboard | null>(null);
  // Plain-text fallback for the current copy; null when the system clipboard write failed.
  const clipboardMark = useRef<string | null>(null);
  const pasteCount = useRef(0);
  const pasteMode = usePasteDefault();
  // A copied style survives disarming, but an armed painter always has a style.
  const painter = useRef<Painter>({ kind: 'empty' });
  const painterArmed = painter.current.kind === 'armed';
  function transitionPainter(event: PainterEvent) {
    const current = painter.current;
    if (event.kind === 'copy') painter.current = { kind: current.kind === 'armed' ? 'armed' : 'ready', style: event.style };
    else if (current.kind !== 'empty') painter.current = { kind: event.kind === 'arm' ? 'armed' : 'ready', style: current.style };
    else return;
    if ((current.kind === 'armed') !== (painter.current.kind === 'armed')) renderDrag(version => version + 1);
  }
  // Smart duplicate: what the last duplicate was, so Ctrl/Cmd+D can repeat its offset.
  const duplicateRepeat = useRef<DuplicateRepeat | null>(null);
  const duplicateBurst = useRef<{ key: string; at: number; count: number; offset: Point } | null>(null);
  const [pasteChoice, setPasteChoice] = useState<PasteChoice | null>(null);
  const [placeholderChoice, setPlaceholderChoice] = useState<{ pageId: string; sizeId: string; elementId: string; screen: ScreenRect } | null>(null);
  const [linkChoice, setLinkChoice] = useState<LinkDecision | null>(null);
  const { boundaries } = useMemo(() => canvasView(project), [project, project.revision]);
  const scrubbed = useMemo(() => {
    if (!widthPreview) return { project, boundaries };
    const previewProject = structuredClone(project);
    const page = previewProject.pages.find(page => page.sizes.some(size => size.id === widthPreview.sizeId));
    if (!page) return { project, boundaries };
    const previewElements = resolveForSize(project, page, sizeAtWidth(page, widthPreview.width).id);
    const desired = new Map<string, Element>();
    const collect = (elements: Element[]) => { for (const element of elements) { desired.set(element.id, element); collect(element.children); } };
    collect(previewElements);
    page.elements = structuredClone(resolveElements(project, page.elements));
    const override = (elements: Element[]) => { for (const element of elements) {
      const preview = desired.get(element.id)!;
      element.link = null;
      element.overrides = { ...element.overrides, [widthPreview.sizeId]: { rect: preview.rect, style: preview.style, layout: preview.layout, hidden: !preview.visible, dismissed: false } };
      override(element.children);
    } };
    override(page.elements);
    const size = page.sizes.find(size => size.id === widthPreview.sizeId)!;
    size.width = widthPreview.width;
    return { project: previewProject, boundaries: boundaries.map(boundary => boundary.sizeId === size.id ? { ...boundary, rect: { ...boundary.rect, width: size.width } } : boundary) };
  }, [project, boundaries, widthPreview]);
  const { holdTool, heldKeyUp, camera, setCamera, panning, setPanning, spaceHeld, held, zoomHeld, touched, fit, zoomStep, zoomTo, worldPoint, currentCamera, animateTo, stopTransition } = useCanvasCamera(surface, boundaries, project.id, overviewRects(boundaries, project.reference));
  // The minimap hides itself while the whole canvas fits; the shortcut can force it on or off.
  const [minimapPreference, setMinimapPreference] = useState<'auto' | 'on' | 'off'>('auto');

  const [requestDraft, setRequestDraft] = useState<{ targets: RequestTarget[]; area: RequestArea | null; screen: ScreenRect } | null>(null);
  const activeDrag = drag.current;
  const polygonDraft = activeDrag?.kind === 'polygon-request' ? activeDrag.points : null;
  function setPolygonDraft(points: Point[] | null) {
    if (points) drag.current = { kind: 'polygon-request', pointerId: -1, points };
    else if (drag.current?.kind === 'polygon-request') drag.current = null;
  }
  const moving = activeDrag?.kind === 'move-boundary' && activeDrag.moved ? activeDrag : null;
  const draft = activeDrag?.kind === 'draw-boundary' ? activeDrag.rect : null;
  const boundaryGuides = activeDrag?.kind === 'move-boundary' || activeDrag?.kind === 'draw-boundary' || activeDrag?.kind === 'move-elements' ? activeDrag.guides ?? [] : [];
  const draftNote = activeDrag?.kind === 'draw-note' ? activeDrag.rect : null;
  const draftElement = activeDrag?.kind === 'draw-element' ? activeDrag : null;
  const marquee = activeDrag?.kind === 'marquee' && activeDrag.moved ? rectFromPoints(activeDrag.start, activeDrag.current) : null;
  const zoomRect = activeDrag?.kind === 'zoom-rect' ? rectFromPoints(activeDrag.start, activeDrag.current) : null;
  const movingElements: Record<string, Rect> = activeDrag?.kind === 'move-elements' || activeDrag?.kind === 'resize-selection' ? activeDrag.rects
    : activeDrag?.kind === 'resize-element' && activeDrag.moved ? { [activeDrag.entry.id]: activeDrag.rect } : EMPTY_RECTS;
  const movingItems: Record<string, Rect> = activeDrag?.kind === 'move-selection' ? activeDrag.rects
    : activeDrag?.kind === 'resize-reference' && activeDrag.moved ? { [activeDrag.itemId]: activeDrag.rect } : EMPTY_RECTS;
  const draftArea: RequestShape | null = activeDrag?.kind === 'polygon-request' ? { kind: 'polygon', points: activeDrag.points }
    : activeDrag?.kind === 'draw-request-area' ? activeDrag.shape === 'freehand'
      ? { kind: 'freehand', points: [...activeDrag.points, activeDrag.current] }
      : { kind: activeDrag.shape === 'ellipse' ? 'ellipse' : 'rect', rect: drawRectWithKeys(activeDrag.start, activeDrag.current, { ...activeDrag.keys, spacing: project.gridSettings.spacing }) } : null;
  // Resolve the pointer preview below, after the model hit-testing helpers exist.

  const [armedPointer, setArmedPointer] = useState<{ pointerId: string; end: 'from' | 'to' } | null>(null);

  // A drag outlives a single pointer event. The window owns motion and release, so a failed
  // pointer capture, a retargeted event or an overlay layer cannot strand an active drag.
  const dragSession = useRef<{ move: (event: PointerEvent) => void; end: (event: PointerEvent) => void } | null>(null);
  const dragHandlers = useRef<{ move: (event: DragInput) => void; end: (event: DragInput) => void } | null>(null);
  const pasteHandler = useRef<(data: DataTransfer | null, target: EventTarget | null) => boolean>(() => false);
  const textEditing = useRef<TextEditing>({ kind: 'idle' });
  const textState = textEditing.current;
  const editing = textState.kind === 'existing' || textState.kind === 'draft' ? textState.session : null;
  const textDraft = textState.kind === 'pending' || textState.kind === 'draft' ? textState.draft : null;
  const textBounds = textState.kind === 'existing' || textState.kind === 'draft' ? textState.bounds : null;
  function transitionText(event: TextEditingEvent) {
    const current = textEditing.current;
    const draft = current.kind === 'pending' || current.kind === 'draft' ? current.draft : null;
    switch (event.kind) {
      case 'prepare':
        textEditing.current = current.kind === 'existing' || current.kind === 'draft'
          ? { ...current, kind: 'draft', draft: event.draft }
          : { kind: 'pending', draft: event.draft };
        return;
      case 'open':
        textEditing.current = event.session
          ? draft ? { kind: 'draft', session: event.session, draft, bounds: null }
            : { kind: 'existing', session: event.session, bounds: null }
          : draft ? { kind: 'pending', draft } : { kind: 'idle' };
        break;
      case 'measure':
        if ((current.kind !== 'existing' && current.kind !== 'draft') || current.session !== event.session) return;
        textEditing.current = { ...current, bounds: event.bounds };
        break;
      case 'finish': textEditing.current = { kind: 'idle' }; break;
      case 'retry': textEditing.current = { kind: 'draft', session: event.session, draft: event.draft, bounds: null }; break;
    }
    renderDrag(version => version + 1);
  }
  const [layerField, setLayerField] = useState<{ field: 'name' | 'url'; pageId: string; elementId: string; value: string } | null>(null);
  const [pendingImage, setPendingImage] = useState<{ uri: string; width: number; height: number; name: string } | null>(null);
  const [viewSize, setViewSize] = useState({ width: 0, height: 0 });
  const minimapRects = overviewRects(boundaries, project.reference);
  const minimapFits = viewSize.width >= 1 && contentFitsViewport(minimapRects, viewportWorldRect(camera, viewSize));
  const minimapVisible = viewSize.width >= 1 && (minimapPreference === 'on' || (minimapPreference === 'auto' && !minimapFits));
  // The boundary (or the canvas bed) under a native file drag, and the last drop message.

  // Drop and bridge listeners need the latest canvas state without re-registering on every pan.
  const latest = useRef({ camera, boundaries, project, selection, focused, addReference, attachToRequest, selectPointer, selectReference, selectElement, clearSelection, removeElements, insertElements, updateElements, moveElements, groupElements, ungroupElements, tool, insertKind, editing, play, onPlayElement });
  latest.current = { camera, boundaries, project, selection, focused, addReference, attachToRequest, selectPointer, selectReference, selectElement, clearSelection, removeElements, insertElements, updateElements, moveElements, groupElements, ungroupElements, tool, insertKind, editing, play, onPlayElement };
  dragHandlers.current = { move: pointerMove, end: pointerUp };
  pasteHandler.current = pasteClipboard;

  useEffect(() => { onZoom(camera.zoom); }, [camera.zoom, onZoom]);
  useEffect(() => { setPasteChoice(null); setLinkChoice(null); setPlaceholderChoice(null); setLayerField(null); }, [project.id]);
  // A repeat duplicate ends as soon as the selection changes any other way.
  const selectedElementKey = targetKey(selection.filter(isElementTarget));
  useEffect(() => {
    if (duplicateRepeat.current && duplicateRepeat.current.key !== selectedElementKey) duplicateRepeat.current = null;
  }, [selectedElementKey]);
  useEffect(() => { if (tool !== 'request') { setRequestDraft(null); if (drag.current?.kind === 'draw-request-area' || drag.current?.kind === 'polygon-request') cancelDrag(); } }, [tool]);
  useEffect(() => { if (tool !== 'select') transitionPainter({ kind: 'disarm' }); }, [tool]);
  useEffect(() => { if (requestShape === 'pick') setPolygonDraft(null); }, [requestShape]);

  const { dropHover, dropNotice, setDropNotice } = useNativeDrop(surface, latest);

  // Keep the visible world in step with the surface, so far-away pointers can be culled.
  useEffect(() => {
    const node = surface.current;
    if (!node) return;
    const update = () => { const box = node.getBoundingClientRect(); setViewSize({ width: box.width, height: box.height }); };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  function focusBoundary(pageId: string) {
    const boundary = boundaries.find(item => item.pageId === pageId);
    const node = surface.current;
    if (!boundary || !node) return;
    const box = node.getBoundingClientRect();
    if (box.width < 1 || box.height < 1) return;
    setCamera(fitCamera(boundary.rect, { width: box.width, height: box.height }));
    touched.current = true;
    surface.current?.focus({ preventScroll: true });
  }

  const playCamera = useRef<{ projectId: string; camera: CanvasCamera } | null>(null);
  useLayoutEffect(() => {
    if (play.boundary && boundaries.some(boundary => boundary.pageId === play.boundary)) {
      if (!playCamera.current || playCamera.current.projectId !== project.id) playCamera.current = { projectId: project.id, camera: currentCamera() };
      stopTransition();
      focusBoundary(play.boundary);
    } else if (playCamera.current) {
      const saved = playCamera.current;
      playCamera.current = null;
      if (saved.projectId === project.id) { stopTransition(); setCamera(saved.camera); }
    }
  }, [play.boundary, project.id]);

  // A move asked for by a command that also changes the project waits for the canvas to render it.
  const [pendingMove, setPendingMove] = useState<{ kind: 'fit' } | { kind: 'boundary'; pageId: string } | null>(null);
  useLayoutEffect(() => {
    if (!pendingMove) return;
    if (pendingMove.kind === 'fit') fit(); else focusBoundary(pendingMove.pageId);
    setPendingMove(null);
  }, [pendingMove]);

  function goToView(view: NamedView) {
    animateTo({ x: view.x, y: view.y, zoom: view.zoom });
    surface.current?.focus({ preventScroll: true });
  }

  function fitSelection() {
    const node = surface.current;
    if (!node) return;
    const rects: Rect[] = [];
    for (const target of selection) {
      if (target.kind === 'element') rects.push(...elementEntries([target]).map(entry => entry.world));
      else if (target.kind === 'reference') {
        const item = project.reference.find(entry => entry.id === target.itemId);
        if (item) rects.push(shownReference(item, movingItems));
      }
    }
    if (!rects.length && focused) {
      const boundary = boundaries.find(item => item.pageId === focused && item.sizeId === focusedSize)
        ?? boundaries.find(item => item.pageId === focused);
      if (boundary) rects.push(boundary.rect);
    }
    const box = node.getBoundingClientRect();
    if (!rects.length || box.width < 1 || box.height < 1) { fit(); return; }
    const left = Math.min(...rects.map(rect => rect.x));
    const top = Math.min(...rects.map(rect => rect.y));
    const right = Math.max(...rects.map(rect => rect.x + rect.width));
    const bottom = Math.max(...rects.map(rect => rect.y + rect.height));
    touched.current = true;
    setCamera(fitCamera({ x: left, y: top, width: right - left, height: bottom - top }, { width: box.width, height: box.height }));
  }

  function handleKeyDown(event: KeyboardEvent, deferSelection = false): boolean {
    if (pasteChoice || linkChoice || event.isComposing) return false;
    const presenting = isPresenting(project, play);
    const presentationAction = presenting ? shortcutFor(event, false, false, 'presentation') : null;
    if (presentationAction) {
      event.preventDefault();
      if (presentationAction === 'exitPresentation') onPlayExit();
      else {
        const index = Math.max(0, project.pages.findIndex(page => page.id === play.boundary));
        const delta = presentationAction === 'nextSlide' ? 1 : -1;
        onPlayBoundary(project.pages[Math.max(0, Math.min(project.pages.length - 1, index + delta))].id);
      }
      return true;
    }
    if (isTextField(event.target)) return false;
    if (event.key === 'Escape') {
      if (preview) previewClose();
      else if (!escapeCanvas(deferSelection)) return false;
      event.preventDefault();
      return true;
    }
    const heldAction = shortcutFor(event, false, false, 'held');
    if (event.target instanceof HTMLElement && event.target.closest('button, a, input, select, [role="button"]')) return false;
    if (heldAction !== 'holdPan' && heldAction !== 'holdZoom') return false;
    event.preventDefault(); holdTool(heldAction); return true;
  }

  function selectContextTarget(event: { target: EventTarget | null; clientX: number; clientY: number }) {
    if (!(event.target instanceof globalThis.Element)) return;
    // The selection outline and handles sit over small layers; right-clicking them keeps the selection.
    if (event.target.closest('.element-selection-box, [data-element-handle]')) { surface.current?.focus({ preventScroll: true }); return; }
    const hit = elementTargetAt(project, selection, event.target);
    const reference = event.target.closest<HTMLElement>('[data-reference]')?.dataset.reference;
    const request = event.target.closest<HTMLElement>('[data-request]')?.dataset.request;
    if (hit) {
      if (!selection.some(target => target.kind === 'element' && target.pageId === hit.pageId && target.elementId === hit.elementId)) selectElement(hit.pageId, hit.elementId, hit.sizeId);
    } else if (reference) { if (!selection.some(target => target.kind === 'reference' && target.itemId === reference)) selectReference(reference); }
    else if (request) { if (!selection.some(target => target.kind === 'request' && target.requestId === request)) selectRequest(request); }
    else {
      const boundary = boundaryUnder(worldPoint(event));
      if (boundary) selectBoundary(boundary.pageId, boundary.sizeId);
    }
    surface.current?.focus({ preventScroll: true });
  }

  useImperativeHandle(ref, () => ({ selectContextTarget, containsTarget: target => target instanceof Node && !!surface.current?.contains(target), handleKeyDown, handleKeyUp: heldKeyUp, focusCanvas: () => surface.current?.focus({ preventScroll: true }), fit: () => setPendingMove({ kind: 'fit' }), fitSelection, zoomStep, zoomTo, focusBoundary: pageId => setPendingMove({ kind: 'boundary', pageId }), armPointer, linkSelection, unlinkSelection, copyStyle, pasteStyle, paintFormat, currentCamera, goToView, canvasAction, startRequestOnSelection }));

  /** Double-click editing is the all-sizes mode: a layer drawn then belongs to every size. */
  const editingAllSizes = (pageId: string): boolean =>
    selection.some(target => target.kind === 'element' && target.pageId === pageId && target.sizeId === null);
  const editingSizeId = (pageId: string): string => {
    const page = project.pages.find(item => item.id === pageId);
    return page ? baseSizeId(page) : '';
  };
  function openPlaceholder(pageId: string, sizeId: string, elementId: string) {
    const screen = elementScreenRect(elementId, sizeId) ?? { left: 24, top: 24, width: 0, height: 0 };
    setPlaceholderChoice({ pageId, sizeId, elementId, screen });
    surface.current?.focus({ preventScroll: true });
  }
  async function resolvePlaceholder(choice: { pageId: string; sizeId: string; elementId: string }, include: boolean) {
    setPlaceholderChoice(null);
    await updateElements(choice.pageId, [{ id: choice.elementId, visible: include, size_id: choice.sizeId, dismissed: !include }]);
    selectElement(choice.pageId, choice.elementId, choice.sizeId);
  }
  const boundaryRect = (sizeId: string): Rect | null => {
    const boundary = boundaries.find(item => item.sizeId === sizeId);
    if (!boundary) return null;
    return moving?.sizeId === sizeId ? moving.rect : boundary.rect;
  };
  const pageFor = (pageId: string, sizeId?: string | null): Page | null => {
    const page = project.pages.find(item => item.id === pageId);
    return page ? { ...page, elements: resolveForSize(project, page, sizeId ?? baseSizeId(page)) } : null;
  };
  const boundaryUnder = (point: Point): Boundary | null => boundaryAt(boundaries.map(item => moving?.sizeId === item.sizeId ? { ...item, rect: moving.rect } : item), point);
  // Drawing forgives a press that misses the edge by a few screen pixels, as at a corner.
  const boundaryNearPress = (point: Point): Boundary | null => boundaryNear(boundaries, point, 16 / camera.zoom);
  const referenceBoxes = (): ReferenceBox[] => project.reference.map(item => ({ itemId: item.id, rect: movingItems[item.id] ?? item.rect }));
  const requestBoxes = (): RequestBox[] => elementBoxes(project, boundaries, moving);
  const pointerWorldNow = () => pointerWorld(project, boundaries, moving, {}, movingItems);

  function resizeSelectionKey(event: import('react').KeyboardEvent, corner: ElementCorner) {
    if (!event.key.startsWith('Arrow')) return;
    event.preventDefault(); event.stopPropagation();
    const entries = elementEntries(selection);
    if (!entries.length) return;
    const before = unionBounds(entries.map(entry => entry.world));
    const step = event.shiftKey ? 10 : 1;
    const point = { x: before.x + (corner.includes('w') ? 0 : corner.includes('e') ? before.width : before.width / 2)
      + (event.key === 'ArrowLeft' ? -step : event.key === 'ArrowRight' ? step : 0),
      y: before.y + (corner.includes('n') ? 0 : corner.includes('s') ? before.height : before.height / 2)
      + (event.key === 'ArrowUp' ? -step : event.key === 'ArrowDown' ? step : 0) };
    const after = resizedRectWithKeys(before, corner, point, { spacing: 0 });
    if (entries.length > 1 || entries[0].element.kind === 'image') {
      if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') after.height = after.width * before.height / Math.max(1, before.width);
      else after.width = after.height * before.width / Math.max(1, before.height);
      if (corner.includes('w')) after.x = before.x + before.width - after.width;
      if (corner.includes('n')) after.y = before.y + before.height - after.height;
    }
    for (const [pageId, patches] of selectionResizePatches(entries, proportionalSelectionRects(entries, before, after))) void updateElements(pageId, patches);
  }
  function resizeReferenceKey(event: import('react').KeyboardEvent, corner: ReferenceCorner, item: ReferenceItem) {
    if (!event.key.startsWith('Arrow')) return;
    event.preventDefault(); event.stopPropagation();
    const step = event.shiftKey ? 10 : 1;
    const point = { x: item.rect.x + (corner.includes('w') ? 0 : item.rect.width) + (event.key === 'ArrowLeft' ? -step : event.key === 'ArrowRight' ? step : 0),
      y: item.rect.y + (corner.includes('n') ? 0 : item.rect.height) + (event.key === 'ArrowUp' ? -step : event.key === 'ArrowDown' ? step : 0) };
    updateReference(item.id, { rect: resizedReferenceRect(item.rect, corner, point, 0) });
  }

  function nextSelectionFor(target: CanvasTarget, additive: boolean): CanvasTarget[] {
    const key = canvasTargetKey(target);
    if (!additive) return [target];
    return selection.some(item => canvasTargetKey(item) === key) ? selection.filter(item => canvasTargetKey(item) !== key) : [...selection, target];
  }

  function elementEntries(targets: CanvasTarget[], source: Project = project): ElementEntry[] {
    return resolveSelectionEntries(source, targets, boundaryRect);
  }

  function selectTargets(targets: { pageId: string; elementId: string; sizeId?: string | null }[]) {
    clearSelection();
    for (const target of targets) selectElement(target.pageId, target.elementId, target.sizeId ?? null, true);
  }

  function startEditingElement(pageId: string, elementId: string, sizeId: string, created: boolean) {
    const element = findElementIn(pageFor(pageId, sizeId)?.elements ?? [], elementId);
    if (!element) return;
    const over = element.overrides?.[sizeId];
    const rect = over?.rect ?? element.rect;
    transitionText({ kind: 'open', session: { pageId, sizeId, elementId, autoWidth: element.style.sizing?.width === 'fit' || rect.width === 0, created, allSizes: editingAllSizes(pageId) } });
    selectElement(pageId, elementId, editingAllSizes(pageId) ? null : sizeId);
    surface.current?.focus({ preventScroll: true });
  }

  // The Image tool opens the platform file picker through the same picture store as reference.
  useEffect(() => {
    if (tool !== 'image' || pendingImage) return;
    imagePicker.current?.click();
  }, [tool, pendingImage]);
  useEffect(() => { if (tool !== 'image') setPendingImage(null); }, [tool]);
  // A chosen picture appears at once, centred in the boundary in view, rather than waiting
  // for a click nobody is told to make. Clicking or dragging can still place it instead.
  useEffect(() => {
    if (tool !== 'image' || !pendingImage || viewSize.width < 1 || busy.current) return;
    const view = viewportWorldRect(camera, viewSize);
    const centre = { x: view.x + view.width / 2, y: view.y + view.height / 2 };
    const distance = (rect: Rect) => Math.hypot(Math.max(rect.x - centre.x, 0, centre.x - rect.x - rect.width), Math.max(rect.y - centre.y, 0, centre.y - rect.y - rect.height));
    const boundary = boundaryUnder(centre) ?? [...boundaries].sort((a, b) => distance(a.rect) - distance(b.rect))[0];
    if (!boundary) return;
    const shown = {
      x: Math.max(boundary.rect.x, view.x), y: Math.max(boundary.rect.y, view.y),
      right: Math.min(boundary.rect.x + boundary.rect.width, view.x + view.width), bottom: Math.min(boundary.rect.y + boundary.rect.height, view.y + view.height),
    };
    const width = Math.max(1, Math.round(Math.min(pendingImage.width, 480, boundary.rect.width * 0.6)));
    const height = Math.max(1, Math.round(width * pendingImage.height / Math.max(1, pendingImage.width)));
    const middle = shown.right > shown.x && shown.bottom > shown.y
      ? { x: (shown.x + shown.right) / 2, y: (shown.y + shown.bottom) / 2 }
      : { x: boundary.rect.x + boundary.rect.width / 2, y: boundary.rect.y + boundary.rect.height / 2 };
    const rect = { x: Math.round(middle.x - width / 2), y: Math.round(middle.y - height / 2), width, height };
    const picture = pendingImage.uri;
    // Leave the Image tool first: clearing the picture under it would open the picker again.
    onTool('select');
    setPendingImage(null);
    busy.current = true;
    void placeElement('image', boundary.pageId, boundary.sizeId, null, { x: 0, y: 0 }, boundary.rect, rect, picture)
      .then(() => { createdElement.current = null; })
      .finally(() => { busy.current = false; });
  }, [pendingImage]);

  /**
   * Capture is best effort: the window listeners below carry the drag even when a platform
   * declines or drops the capture (WebKitGTK on Wayland does both), so drawing never depends on
   * one element keeping the pointer.
   */

  useEffect(() => endPointerSession, []);

  function worldToScreen(point: Point): Point {
    return { x: point.x * camera.zoom + camera.x, y: point.y * camera.zoom + camera.y };
  }

  function soleReferenceItem(): ReferenceItem | null {
    if (selection.length !== 1 || selection[0].kind !== 'reference') return null;
    const itemId = selection[0].itemId;
    return project.reference.find(item => item.id === itemId) ?? null;
  }

  // Layers copied here, or content from another app, pasted while focus sits outside the surface
  // (the Layers panel, say) still lands on the canvas, like the other canvas-wide keys.
  useEffect(() => {
    const handle = (event: ClipboardEvent) => {
      if (event.defaultPrevented) return;
      if (surface.current && event.target instanceof Node && surface.current.contains(event.target)) return;
      if (pasteHandler.current(event.clipboardData, event.target)) event.preventDefault();
    };
    window.addEventListener('paste', handle);
    return () => window.removeEventListener('paste', handle);
  }, []);

  shared.current = {
    addPointer, addReference, applyPainterStyle, attachToRequest, beginMove, beginPointerSession, boundaries, boundaryKind,
    boundaryNear: boundaryNearPress, boundaryRect, boundaryUnder, busy, camera, cancelDrag, cancelRequestDraft, clearSelection,
    canvasClipboard, clipboard, clipboardMark, closeRequestArea, commitElementMove, commitMove, copyElements, createBoundary, createdElement,
    createdItem, createdPointer, currentCamera, deleteBoundary, draftArea, drag, dragHandlers, dragSession,
    drawElementDrag, duplicateBurst, duplicateElementMove, duplicateElements, duplicateRepeat, editProject, editing, editingAllSizes,
    editingSizeId, elementEntries, elementRectAt, elementScreenRect, elementToReference, endpointAt, finishEditingText, focusRequest,
    editSelectionField, focused, focusedSize, generate, goToView, groupElements, held, imagePicker, insertElements,
    insertKind, insertionPoint, lastPointer, latest, linkChoice, linkElements, marqueeTargets, minimapVisible,
    moveElements, moving, movingItems, nextSelectionFor, onPlayExit, onTool, openPage, pageFor,
    painter, painterArmed, pasteChoice, pasteCount, pasteElements, pasteSystemClipboard, pasteLinked, pasteMode, pasteTarget,
    pendingImage, persistDraw, persistMove, placeElement, pointerSourceAt, pointerWorldNow, polygonDraft, project,
    referenceBoxes, referenceToElement, rememberRepeatMove, removeSelection, renderDrag, requestBoxes, requestDraft, requestEditorScreen,
    requestShape, requestTargetAt, savePlacements, saveView, selectBoundary, selectElement, selectPointer, selectReference,
    selectRequest, selectTargets, selection, setArmedPointer, setCamera, setLinkChoice, setMinimapPreference, setPanning,
    setPasteChoice, setPendingImage, setPolygonDraft, setRequestDraft, startEditingElement, startPan, startRequestFromShape, startRequestOnSelection,
    surface, tool, touched, transitionPainter, transitionText, ungroupElements, unlinkElements, updateElements,
    updatePointer, updateReference, viewSize, worldPoint, worldToScreen,
  };

  let pointerDraft: { from: Point; to: Point } | null = null;
  if (activeDrag && activeDrag.kind !== 'polygon-request' && activeDrag.moved && (activeDrag.kind === 'draw-pointer' || activeDrag.kind === 'reattach-pointer')) {
    const point = activeDrag.current;
    const hit = endpointAt(point);
    const target = hit?.rect ?? { ...point, width: 0, height: 0 };
    pointerDraft = activeDrag.kind === 'draw-pointer'
      ? nearestEdgeAnchors(activeDrag.sourceRect, target)
      : activeDrag.end === 'from' ? nearestEdgeAnchors(target, { ...activeDrag.fixed, width: 0, height: 0 })
        : nearestEdgeAnchors({ ...activeDrag.fixed, width: 0, height: 0 }, target);
  }
  const grid = canvasGrid(project, focusedSize);
  const dots = dotGrid(camera, project.showGrid, grid.x);
  const verticalDots = dotGrid(camera, project.showGrid, grid.y);
  const dotStyle: CSSProperties | undefined = dots ? {
    backgroundImage: `radial-gradient(circle at 1px 1px, color-mix(in srgb, var(--canvas-dot) ${Math.round(dots.fade * 100)}%, transparent) 1px, transparent 1.5px)`,
    backgroundSize: `${dots.size}px ${verticalDots?.size ?? dots.size}px`,
    backgroundPosition: `${dots.x + grid.origin.x * camera.zoom}px ${(verticalDots?.y ?? dots.y) + grid.origin.y * camera.zoom}px`,
  } : undefined;
  const selectedItem = soleReferenceItem();
  const selectedItemScreen = selectedItem ? screenRect(shownReference(selectedItem, movingItems), camera) : null;
  const inverse = 1 / camera.zoom;
  const pointers = project.pointers;
  const pointerWorldNowValue = useMemo(() => pointerWorld(project, boundaries, moving, {}, movingItems), [project, boundaries, moving, movingItems]);
  const viewport: Rect = viewSize.width > 0 ? viewportWorldRect(camera, viewSize) : { x: -1e7, y: -1e7, width: 2e7, height: 2e7 };
  const selectedPointerIds = new Set(selectedPointers(selection));
  const entries = pointerEntries(pointers, pointerWorldNowValue, selectedPointerIds, viewport);
  const behaviours = useMemo(() => behaviourEntries(pointers, pointerWorldNowValue), [pointers, pointerWorldNowValue]);
  const selectedPointerId = selection.length === 1 && selection[0].kind === 'pointer' ? selection[0].pointerId : null;
  const choosePointer = (pointerId: string) => { selectPointer(pointerId); surface.current?.focus({ preventScroll: true }); };
  const autoLinks = useMemo(() => automaticLinks(project, boundaries, elementBoxes(project, boundaries, moving)), [project, boundaries, moving]);
  const selectedElementTargets = useMemo(() => selection.filter(isElementTarget), [selection]);
  // The contextual bar stays out of every canvas gesture and every inline editor.
  const selectionBarVisible = tool === 'select' && !playIsActive(play) && !panning && !editing && !preview
    && !moving && !draft && !draftElement && !draftArea && !draftNote && !marquee && !zoomRect && !pointerDraft
    && !requestDraft && !pasteChoice && !linkChoice && !placeholderChoice
    && !Object.keys(movingElements).length && !Object.keys(movingItems).length;
  const selectionEntries = useMemo(() => selectionBarVisible ? elementEntries(selectedElementTargets) : [],
    [project, project.revision, boundaries, selectedElementTargets, selectionBarVisible]);
  const selectionScreen = selectionEntries.length ? screenRect(unionBounds(selectionEntries.map(entry => entry.world)), camera) : null;
  const selectionFills = [...new Set(selectionEntries.map(entry => entry.element.style.fill ?? ''))];
  const selectionFill = selectionFills.length === 1 ? selectionFills[0] : '';
  const selectionLinked = selectionEntries.length > 0 && selectionEntries.every(entry => !!linkedDefinition(project, entry.element));
  const selectionLinkable = selectionEntries.length > 0 && selectionEntries.every(entry => !linkedDefinition(project, entry.element));
  // Text, boxes and buttons can carry a hyperlink; the field lives in Properties.
  const selectionHyperlink = selectionEntries.length === 1
    && ['text', 'box', 'button'].includes(selectionEntries[0].element.kind);
  function editSelectionField(field: 'name' | 'url') {
    const target = selection.find(isElementTarget);
    if (!target) return;
    const element = findElementIn(pageFor(target.pageId, target.sizeId)?.elements ?? [], target.elementId);
    if (element) setLayerField({ field, pageId: target.pageId, elementId: target.elementId, value: element[field] ?? '' });
  }
  function commitLayerField(value: string) {
    if (!layerField) return;
    const { field, pageId, elementId } = layerField;
    setLayerField(null);
    void updateElements(pageId, [{ id: elementId, [field]: value.trim() || null }]);
    surface.current?.focus({ preventScroll: true });
  }
  function focusElementLink() {
    editSelectionField('url');
  }
  // This size / All sizes appears only for a pure layer selection on one boundary with
  // more than one linked size; the selection itself shows which scope edits use.
  const scopePage = selectedElementTargets.length > 0 && selection.every(target => target.kind === 'element')
    && selectedElementTargets.every(target => target.pageId === selectedElementTargets[0].pageId)
    ? project.pages.find(page => page.id === selectedElementTargets[0].pageId) ?? null
    : null;
  const selectionScope: EditScope | null = scopePage && hasManySizes(scopePage)
    ? (selectedElementTargets.every(target => target.sizeId === null) ? 'all' : 'this') : null;
  /** Move the selection into the size scope the control chose. */
  function setSelectionScope(next: EditScope) {
    if (!scopePage) return;
    const sizeId = next === 'all' ? null
      : selectedElementTargets.find(target => target.sizeId !== null)?.sizeId ?? focusedSize ?? baseSizeId(scopePage);
    selectedElementTargets.forEach((target, index) => selectElement(target.pageId, target.elementId, sizeId, index > 0));
  }
  useEffect(() => onEditScope(setSelectionScope));
  const editingElement = editing ? textDraft?.element ?? findElementIn(pageFor(editing.pageId, editing.sizeId)?.elements ?? [], editing.elementId) : null;
  const editingBoundary = editing ? boundaries.find(item => item.sizeId === editing.sizeId) ?? null : null;
  const editingScreen = editing && editingElement
    ? (textBounds ? screenRect(textBounds, camera)
      : textDraft ? screenRect(textDraft.worldRect, camera) : elementScreenRect(editing.elementId, editing.sizeId))
      ?? (editingBoundary ? textEditorScreen(project, editing.pageId, editingElement, editingBoundary, camera, editing.sizeId) : null)
    : null;

  // Both pending Text-tool drafts and double-click edits arrive here. Adjust
  // once on entry, before painting, so typing and later manual zoom stay put.
  useLayoutEffect(() => {
    if (!editing || !editingElement || !surface.current) return;
    const current = currentCamera();
    const screen = (textDraft ? screenRect(textDraft.worldRect, current) : elementScreenRect(editing.elementId, editing.sizeId))
      ?? (editingBoundary ? textEditorScreen(project, editing.pageId, editingElement, editingBoundary, current, editing.sizeId) : null);
    if (!screen) return;
    const font = editingElement.style.textStyle;
    const bounds = {
      x: (screen.left - current.x) / current.zoom,
      y: (screen.top - current.y) / current.zoom,
      width: screen.width / current.zoom,
      height: screen.height / current.zoom,
    };
    // Project the measured world bounds on later camera changes: reading the DOM
    // during render would still see the previous camera's transform.
    transitionText({ kind: 'measure', session: editing, bounds });
    // The dock is beside this surface; the floating selection bar hides while editing.
    const next = textEditingCamera(current, { ...bounds, width: Math.max(bounds.width, font.size),
      height: Math.max(bounds.height, font.size * font.lineHeight) }, font.size, surface.current.getBoundingClientRect());
    if (next === current) return;
    stopTransition();
    touched.current = true;
    textZoomReturn.current = { before: current, editing: next };
    setCamera(next);
  }, [editing]);

  // The editing zoom is temporary: when editing ends, glide back to where the user was,
  // unless they moved the view themselves while typing.
  const textZoomReturn = useRef<{ before: CanvasCamera; editing: CanvasCamera } | null>(null);
  useEffect(() => {
    const pending = textZoomReturn.current;
    if (editing || !pending) return;
    textZoomReturn.current = null;
    const now = currentCamera();
    const unmoved = Math.abs(now.zoom - pending.editing.zoom) < 1e-6
      && Math.abs(now.x - pending.editing.x) < 1 && Math.abs(now.y - pending.editing.y) < 1;
    if (unmoved) animateTo(pending.before);
  }, [editing]);

  function elementScreenRect(elementId: string, sizeId?: string | null): ScreenRect | null {
    const scope = sizeId ? `[data-size="${CSS.escape(sizeId)}"] ` : '';
    const node = surface.current?.querySelector<HTMLElement>(`${scope}[data-element="${CSS.escape(elementId)}"]`);
    if (!node || !surface.current) return null;
    const host = surface.current.getBoundingClientRect();
    const box = node.getBoundingClientRect();
    return { left: box.left - host.left, top: box.top - host.top, width: box.width, height: box.height };
  }

  async function commitEditingText(text: string) {
    if (!editing) return;
    const current = editing;
    const retainFocus = document.activeElement === surface.current?.querySelector('.element-text-editor');
    const state = textEditing.current;
    const pending = state.kind === 'pending' || state.kind === 'draft' ? state.draft : null;
    transitionText({ kind: 'finish' });
    createdElement.current = null;
    if (!text.trim() && (pending || editingElement?.kind === 'text')) {
      if (!pending) {
        if (current.allSizes) removeElements([{ pageId: current.pageId, elementId: current.elementId }]);
        else await updateElements(current.pageId, [{ id: current.elementId, text: '', ...sizeTarget(current) }]);
      }
      if (retainFocus) surface.current?.focus({ preventScroll: true });
      return;
    }
    if (pending) {
      try {
        await insertElements(pending.pageId, pending.parentId, pending.index, [{ ...pending.element, text }], undefined, pending.sizeId);
      } catch {
        transitionText({ kind: 'retry', session: current, draft: { ...pending, element: { ...pending.element, text } } });
        return;
      }
    } else {
      await updateElements(current.pageId, [{ id: current.elementId, text, ...sizeTarget(current) }]);
    }
    const page = project.pages.find(item => item.id === current.pageId);
    if (retainFocus || pending) selectElement(current.pageId, current.elementId, page && hasManySizes(page) && !current.allSizes ? current.sizeId : null);
    if (retainFocus) surface.current?.focus({ preventScroll: true });
  }

  function finishEditingText() {
    // Blurring uses the editor's current draft, including when Escape originates on the canvas.
    surface.current?.querySelector<HTMLTextAreaElement>('.element-text-editor')?.blur();
  }

  return {
    surface, tool, requestShape, panning, spaceHeld, zoomHeld, painterArmed, play, dropHover, dotStyle,
    pointerDown, keyDown, doubleClick, paste, dropText, imagePicker, chooseImage, camera, scrubbed, focused,
    selection, moving, openPage, editing, movingElements, openPlaceholder, viewport, inverse, project,
    boundaries, requestDraft, draftArea, selectRequest, movingItems, draftNote, draft, boundaryGuides, boundaryKind,
    draftElement, marquee, zoomRect, entries, autoLinks, behaviours, pointerDraft, selectedPointerIds, pointerStates,
    choosePointer, updatePointer, createdPointer, selectionScreen, viewSize,
    selectionFill, selectionLinked, selectionLinkable, selectionHyperlink, focusElementLink, selectionScope, setSelectionFill, alignSelection, distributeSelection,
    setSelectionScope, startRequestOnSelection, linkSelection, unlinkSelection, duplicateElements,
    deleteSelectedLayers, minimapVisible, stopTransition, touched, setCamera, selectedPointerId, armedPointer,
    resizeSelectionKey, resizeReferenceKey, startReattach, selectedElementTargets, startElementResize, editingElement, editingScreen,
    commitEditingText, finishEditingText, placeholderChoice, resolvePlaceholder, setPlaceholderChoice,
    submitRequestDraft, cancelRequestDraft, selectedItem, selectedItemScreen, createdItem, updateReference,
    startReferenceResize, pasteChoice, setPasteChoice, confirmPaste, linkChoice, linkCopies, setLinkChoice,
    layerField, setLayerField, commitLayerField, preview, previewRefresh, previewClose, dropNotice, setDropNotice,
  };
}
