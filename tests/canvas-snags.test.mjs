import assert from 'node:assert/strict';
import test from 'node:test';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/dock/selection.ts', 'src/projectCanvas/selectionGeometry.ts',
  'src/projectCanvas/canvasClipboard.ts', 'src/projectCanvas/grid.ts', 'src/projectCanvas/keyboardActions.ts', 'src/projectCanvas/pasteDrop.ts', 'src/projectCanvas/drawing.ts', 'src/projectCanvas/requestTool.ts']);
try {
  const { createElement, resizedRectWithKeys } = await modules.load('projectCanvas/elementGeometry.js');
  const { propertySelection } = await modules.load('dock/selection.js');
  const { selectionEntries, proportionalSelectionRects, selectionResizePatches, snappedLayerMove } = await modules.load('projectCanvas/selectionGeometry.js');
  const { canvasGrid, snapCanvasPoint } = await modules.load('projectCanvas/grid.js');
  const { clipboardHtml, clipboardText, readCanvasClipboard, offsetRequest } = await modules.load('projectCanvas/canvasClipboard.js');
  const { createKeyboardActions } = await modules.load('projectCanvas/keyboardActions.js');
  const { createPasteDrop } = await modules.load('projectCanvas/pasteDrop.js');
  const { createRequestTool } = await modules.load('projectCanvas/requestTool.js');
  const { createDrawingActions } = await modules.load('projectCanvas/drawing.js');
  const { shortcutFor } = await modules.load('shortcuts.js');
  const rect = (x, y, width = 100, height = 40) => ({ x, y, width, height });
  const make = () => {
    const text = createElement('text', rect(20, 30));
    const phoneStyle = { ...structuredClone(text.style), fill: '#112233', opacity: .5 };
    text.overrides = { phone: { rect: rect(10, 15, 60, 20), text: 'Phone text', style: phoneStyle, hidden: false, dismissed: false } };
    return { id: 'project', revision: 1, styles: { colours: [], text: [] }, linked: {}, reference: [], requests: [], pointers: [],
      gridSettings: { spacing: 10, unit: 'pixels', snap: false }, homePageId: 'page', pages: [{ id: 'page', name: 'Page',
        elements: [text], sizes: [{ id: 'desktop', ...rect(100, 200, 1000, 800) }, { id: 'phone', ...rect(1300, 200, 400, 600) }] }] };
  };
  const target = (project, sizeId = 'phone') => ({ kind: 'element', pageId: 'page', elementId: project.pages[0].elements[0].id, sizeId });
  const entries = (project, selection) => selectionEntries(project, selection, sizeId => project.pages[0].sizes.find(size => size.id === sizeId));

  await test('A2/A3: Properties resolves geometry, style and text for each selected size', () => {
    const project = make();
    const selected = propertySelection(project, [target(project)], 'page', {}).selectedElements[0];
    assert.deepEqual(selected.rect, rect(10, 15, 60, 20));
    assert.equal(selected.style.fill, '#112233');
    assert.equal(selected.text, 'Phone text');
    assert.notEqual(project.pages[0].elements[0].text, 'Phone text');
  });

  await test('A4/D7/D8: style actions retain selected scope and Enter opens selected text', () => {
    const project = make(), selection = [target(project)], changes = [], opened = [];
    const actions = createKeyboardActions(() => ({ project, selection, editing: null,
      updateElements: (page, patches) => changes.push({ page, patches }),
      editProject: command => changes.push(command(project)), startEditingElement: (...args) => opened.push(args) }));
    actions.setSelectionFill('#abcdef');
    assert.equal(changes[0].patches[0].size_id, 'phone');
    assert.equal(changes[0].patches[0].style.opacity, .5);
    assert.equal(changes[0].patches[0].style.references.fill, null);
    assert.equal(actions.canvasAction('bold').enabled(), true);
    actions.canvasAction('bold').run();
    assert.equal(changes[1].patches[0].style.textStyle.weight, 700);
    assert.equal(changes[1].patches[0].size_id, 'phone');
    actions.canvasAction('selectChild').run();
    assert.deepEqual(opened[0], ['page', selection[0].elementId, 'phone', false]);
    assert.equal(shortcutFor({ key: 'b', ctrlKey: true, metaKey: false, altKey: false, shiftKey: false }, false, false, undefined, true, true), 'bold');
  });

  await test('D2: sibling guides use six screen pixels, bypass and axis locks', () => {
    const project = make();
    project.pages[0].elements.push(createElement('box', rect(200, 100)));
    const selected = entries(project, [target(project, 'desktop')]);
    const move = point => snappedLayerMove(project, selected, { x: 0, y: 0 }, point, 2, false, false, 10);
    // Moving the first layer's right edge to within two world pixels of its sibling's left.
    assert.equal(move({ x: 78, y: 0 }).delta.x, 80);
    assert.ok(move({ x: 78, y: 0 }).guides.some(guide => guide.axis === 'x'));
    assert.equal(move({ x: 76, y: 0 }).delta.x, 76);
    assert.equal(snappedLayerMove(project, selected, { x: 0, y: 0 }, { x: 78, y: 0 }, 2, true, false, 10).delta.x, 78);
    assert.equal(snappedLayerMove(project, selected, { x: 0, y: 0 }, { x: 78, y: 1 }, 2, false, true, 10).delta.y, 0);
  });

  await test('D3/D16: shared resize preserves relative positions, nested groups and size scope', () => {
    const project = make();
    const group = createElement('group', rect(200, 30, 100, 40));
    group.children = [createElement('box', rect(5, 10, 20, 10))];
    project.pages[0].elements.push(group);
    const selected = entries(project, [target(project, 'desktop'), { kind: 'element', pageId: 'page', elementId: group.id, sizeId: 'desktop' }]);
    const rects = proportionalSelectionRects(selected, rect(120, 230, 280, 40), rect(120, 230, 560, 80));
    assert.deepEqual(rects[group.id], rect(380, 30, 200, 80));
    const patches = selectionResizePatches(selected, rects).get('page');
    assert.deepEqual(patches.find(patch => patch.id === group.children[0].id).rect, rect(10, 20, 40, 20));
    assert.ok(patches.every(patch => patch.size_id === 'desktop'));
    assert.deepEqual(resizedRectWithKeys(rect(0, 0, 200, 100), 'e', { x: 100, y: 50 }, { spacing: 0, ratio: true }), rect(0, 0, 100, 50));
  });

  await test('D5: paste uses selected boundary before stale pointer location', () => {
    const project = make();
    const paste = createPasteDrop(() => ({ project, selection: [], focused: 'page', focusedSize: 'phone',
      boundaryRect: id => project.pages[0].sizes.find(size => size.id === id), lastPointer: { current: { x: -500, y: -500 } },
      viewSize: { width: 800, height: 600 }, camera: { x: 0, y: 0, zoom: 1 }, boundaryUnder: () => null, editingAllSizes: () => false }));
    assert.equal(paste.pasteTarget().sizeId, 'phone');
  });

  await test('D11: boundary click preserves click position and default dimensions', async () => {
    let created;
    const drawing = createDrawingActions(() => ({ project: { pages: [], template: 'website' }, busy: { current: false }, boundaryKind: 'page',
      createBoundary: async bounds => { created = bounds; return 'page'; }, selectBoundary: () => {}, onTool: () => {} }));
    await drawing.persistDraw(rect(425, -70, 1, 1), true);
    assert.equal(created.x, 425);
    assert.equal(created.y, -70);
    assert.ok(created.width > 1 && created.height > 1);
  });

  await test('D14: percent spacing and origin follow the active boundary on both axes', () => {
    const project = make(); project.gridSettings = { spacing: 10, unit: 'percent', snap: true };
    assert.deepEqual(canvasGrid(project, 'phone'), { x: 40, y: 60, origin: { x: 1300, y: 200 } });
    assert.deepEqual(snapCanvasPoint(project, { x: 1337, y: 257 }, 'phone'), { x: 1340, y: 260 });
    project.gridSettings.snap = false;
    assert.deepEqual(snapCanvasPoint(project, { x: 1337, y: 257 }, 'phone'), { x: 1337, y: 257 });
  });

  await test('D15: rectangle, polygon and freehand request areas snap before coverage is computed', () => {
    const project = make(); project.gridSettings.snap = true;
    let draft;
    const request = createRequestTool(() => ({ project, boundaries: [], movingItems: {}, boundaryUnder: () => null,
      setPolygonDraft: () => {}, setRequestDraft: value => { draft = value; }, surface: { current: null },
      camera: { x: 0, y: 0, zoom: 1 }, viewSize: { width: 800, height: 600 }, elementScreenRect: () => null }));
    request.closeRequestArea(rect(12, 23, 45, 32), 'rect');
    assert.deepEqual(draft.area.shape.rect, rect(10, 20, 50, 40));
    for (const kind of ['polygon', 'freehand']) {
      request.closeRequestArea([{ x: 12, y: 23 }, { x: 57, y: 23 }, { x: 57, y: 55 }], kind);
      assert.deepEqual(draft.area.shape.points, [{ x: 10, y: 20 }, { x: 60, y: 20 }, { x: 60, y: 60 }]);
    }
  });

  await test('D6/D18: clipboard carries portable JSON and readable fallback without a marker', () => {
    const value = { format: 'desegnos-canvas', version: 1, projectId: 'source', layers: [], pictures: {},
      reference: [{ id: 'note', rect: rect(1, 2), kind: { kind: 'note', text: '<hello> & "world"' } }],
      requests: [{ id: 'request', text: 'Make it blue', targets: [], attachments: [], area: { page: null, size: null, shape: { kind: 'rect', rect: rect(5, 10) } } }] };
    assert.deepEqual(readCanvasClipboard(clipboardHtml(value)), value);
    assert.equal(clipboardText(value), '<hello> & "world"\nMake it blue');
    assert.equal(readCanvasClipboard('<div data-desegnos-clipboard="bad">oops</div>'), null);
    const moved = offsetRequest(value.requests[0], { x: 16, y: 16 });
    assert.deepEqual(moved.area.shape.rect, rect(21, 26));
    assert.equal(value.requests[0].area.shape.rect.x, 5);
    assert.notEqual(moved.id, 'request');
  });
} finally { await modules.cleanup(); }
