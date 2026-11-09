import assert from 'node:assert/strict';
import test from 'node:test';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/projectCanvas/requestTool.ts', 'src/projectCanvas/keyboardActions.ts', 'src/session/useRequestEdits.ts']);
try {
  const { createRequestTool } = await modules.load('projectCanvas/requestTool.js');
  const { createKeyboardActions } = await modules.load('projectCanvas/keyboardActions.js');
  await modules.rewrite('session/useRequestEdits.js', source => source.replace(
    /^import .* from 'react';$/m, 'const useCallback = callback => callback;'));
  const { useRequestEdits } = await modules.load('session/useRequestEdits.js');
  const draft = () => ({ targets: [{ kind: 'boundary', page: 'page', size: null }], area: null, screen: {} });

  await test('failed saves retain the target draft; successful saves close and select it', async () => {
    let resolve;
    const selected = [], commands = [];
    const context = { requestDraft: draft(), surface: { current: { focus() {} } },
      setRequestDraft(value) { context.requestDraft = value; }, selectRequest(id) { selected.push(id); },
      editProject(command) { commands.push(command); return new Promise(done => { resolve = done; }); } };
    const tool = createRequestTool(() => context);
    const original = context.requestDraft;
    const failed = tool.submitRequestDraft('  Keep this request  ');
    assert.equal(context.requestDraft, original);
    resolve(null);
    assert.equal(await failed, false);
    assert.equal(context.requestDraft, original);
    assert.deepEqual(selected, []);
    assert.equal(commands[0].request.text, 'Keep this request');
    const saved = tool.submitRequestDraft('Keep this request');
    resolve({});
    assert.equal(await saved, true);
    assert.equal(context.requestDraft, null);
    assert.deepEqual(selected, [commands[1].request.id]);
  });

  await test('a save finishing for an old target leaves the newer target open', async () => {
    let resolve;
    const context = { requestDraft: draft(), surface: { current: null }, setRequestDraft(value) { context.requestDraft = value; },
      selectRequest() { assert.fail('Must not select the old request'); }, editProject: () => new Promise(done => { resolve = done; }) };
    const saving = createRequestTool(() => context).submitRequestDraft('First target');
    const newer = { ...draft(), targets: [{ kind: 'boundary', page: 'other', size: null }] };
    context.requestDraft = newer;
    resolve({});
    assert.equal(await saving, true);
    assert.equal(context.requestDraft, newer);
  });

  await test('Escape gives a canvas gesture priority, then defers selection clearing to Stop', () => {
    const calls = [];
    const context = { drag: { current: {} }, cancelDrag() { calls.push('gesture'); }, latest: { current: { play: { boundary: null, hidden: {}, swaps: {} } } },
      selection: [{ kind: 'element', pageId: 'page' }], selectBoundary() { calls.push('selection'); } };
    const { escapeCanvas } = createKeyboardActions(() => context);
    assert.equal(escapeCanvas(true), true);
    context.drag.current = null;
    assert.equal(escapeCanvas(true), false);
    assert.deepEqual(calls, ['gesture']);
    assert.equal(escapeCanvas(), true);
    assert.deepEqual(calls, ['gesture', 'selection']);
  });

  await test('boundary feedback restores its frozen request and keeps its scope', async () => {
    const commands = [];
    const request = { id: 'request', text: 'Build a page', targets: [{ kind: 'boundary', page: 'page', size: null }], attachments: [], area: null, requestedAt: 'now' };
    const current = { current: { project: { pages: [{ id: 'page', elements: [] }], requests: [] } } };
    const edits = useRequestEdits({ current, mutate: async command => { commands.push(command); return current.current; } });
    const result = await edits.addFeedback([{ pageId: 'page', request }], 'Use a dark background');
    assert.deepEqual(result, { elementIds: [], boundary: true });
    assert.deepEqual(commands, [{ type: 'add_request', request: { ...request, text: 'Build a page\n\nFeedback: Use a dark background' } }]);
  });

  await test('failed feedback saves reject so the conversation retains the reply', async () => {
    const request = { id: 'request', text: 'Build a page', targets: [], attachments: [], area: null, requestedAt: 'now' };
    const current = { current: { project: { pages: [{ id: 'page', elements: [] }], requests: [request] } } };
    const edits = useRequestEdits({ current, mutate: async () => null });
    await assert.rejects(edits.addFeedback([{ pageId: 'page', request }], 'Try again'), /could not be saved/);
  });
} finally {
  await modules.cleanup();
}
