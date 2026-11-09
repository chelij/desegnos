import assert from 'node:assert/strict';
import test from 'node:test';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/editorActions.ts']);
try {
  const { createEditorActions } = await modules.load('editorActions.js');
  await test('toolbar and keyboard Export only toggle the panel', async () => {
    const calls = [];
    let pending;
    const context = {
      showStartPage: false, current: { current: { project: { id: 'project' } } }, canvasRef: { current: null },
      panel: { kind: 'closed' }, run: action => { pending = action(); },
      openExportPanel: () => { calls.push('open'); context.panel = { kind: 'export' }; },
      closePanel: () => { calls.push('close'); context.panel = { kind: 'closed' }; },
      runExport: () => { throw new Error('Opening Export must never write files'); },
    };
    const actions = createEditorActions(() => context);
    actions.perform('export'); await pending;
    actions.perform('export', { key: 'e', preventDefault() {} }); await pending;
    assert.deepEqual(calls, ['open', 'close']);
  });
  await test('Play delegates stopping and starting to the same toggle, including Preview fallback', async () => {
    let toggles = 0, pending;
    const context = {
      showStartPage: false, current: { current: { project: {} } }, canvasRef: { current: null },
      run: action => { pending = action(); }, togglePlay: () => { toggles++; },
    };
    const actions = createEditorActions(() => context);
    actions.perform('play'); await pending;
    actions.perform('play'); await pending;
    assert.equal(toggles, 2);
  });
} finally { await modules.cleanup(); }
