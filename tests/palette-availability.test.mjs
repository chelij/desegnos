import assert from 'node:assert/strict';
import test from 'node:test';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/editorActions.ts']);
try {
  const { createEditorActions } = await modules.load('editorActions.js');
  await test('disabled commands explain the project, history or selection requirement', () => {
    const context = { showStartPage: true, current: { current: null }, canvasRef: { current: null } };
    const actions = createEditorActions(() => context);
    assert.equal(actions.disabledReason('undo'), 'Open a project to use this command.');
    context.current.current = { project: { id: 'one' }, canUndo: false };
    assert.equal(actions.disabledReason('undo'), 'Return to the canvas to use this command.');
    context.showStartPage = false;
    assert.equal(actions.disabledReason('undo'), 'No changes to undo.');
    assert.equal(actions.disabledReason('help'), undefined);
    context.canvasRef.current = { canvasAction: () => ({ enabled: () => false }) };
    assert.equal(actions.disabledReason('group'), 'Select at least two layers in the same boundary.');
    assert.equal(actions.disabledReason('paste'), 'Copy layers and choose a boundary to paste into.');
  });
} finally { await modules.cleanup(); }
