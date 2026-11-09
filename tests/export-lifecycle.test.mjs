import assert from 'node:assert/strict';
import test from 'node:test';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/exportJobs/useExportJobs.ts']);
const deferred = () => { let resolve; const promise = new Promise(done => { resolve = done; }); return { promise, resolve }; };
try {
  // Exercise async hook actions directly, following generation-cancellation.test.mjs.
  // Background effects are excluded: each test controls the operation and project explicitly.
  await modules.rewrite('exportJobs/useExportJobs.js', source => source
    .replace(/^import .* from 'react';$/m, 'const { useCallback, useEffect, useMemo, useRef, useState } = globalThis.__exportLifecycle.hooks;')
    .replace(/^import .* from '\.\.\/api.js';$/m, 'const native = (...args) => globalThis.__exportLifecycle.native(...args);')
    .replace(/^import .* from '\.\/exportFolder.js';$/m, "const defaultExportFolder = async () => '/tmp/export-test';"));
  let slots, cursor, call;
  globalThis.__exportLifecycle = {
    hooks: {
      useState(initial) { const index = cursor++; if (!(index in slots)) slots[index] = typeof initial === 'function' ? initial() : initial; return [slots[index], value => { slots[index] = typeof value === 'function' ? value(slots[index]) : value; }]; },
      useRef(initial) { const index = cursor++; return slots[index] ??= { current: initial }; },
      useCallback(callback) { return callback; }, useMemo(callback) { return callback(); }, useEffect() {},
    },
    native: (...args) => call(...args),
  };
  const { useExportJobs } = await modules.load('exportJobs/useExportJobs.js');
  function setup(native, panel = 'closed') {
    slots = []; cursor = 0;
    const notices = [], opened = [];
    const project = { id: 'project', revision: 1, pages: [{ id: 'page', output: 'webpage' }] };
    const context = {
      current: { current: { project } }, view: { project }, panel: { kind: panel },
      aiConnected: false, spendingLimitUsd: null, settle: async () => {},
      setNotice: message => notices.push(message), accept: workspace => { context.current.current = workspace; },
      openPanel: panel => opened.push(panel.kind), closePanel() {}, setPlay() {},
      play: { boundary: null }, panels: {}, panelActions: {},
    };
    call = native;
    return { context, notices, opened, render: () => { cursor = 0; return useExportJobs(context); } };
  }
  const ready = { jobId: 'job', projectId: 'project', status: 'ready', message: 'Exported 1 boundary.',
    result: { previewUrl: 'http://127.0.0.1:1234/token/index.html' }, pages: [{ pageId: 'page' }] };

  await test('Preview leaves the Export panel and job alone', async () => {
    let h;
    h = setup(async command => command === 'prepare_export' ? ready : command === 'get_workspace' ? h.context.current.current : null);
    await h.render().run('page');
    assert.deepEqual(h.opened, []);
    assert.equal(h.render().job, null);
    assert.equal(h.render().preview.url, ready.result.previewUrl);
    assert.deepEqual(h.notices, []);
  });
  await test('dismissing while the ready workspace is in flight cannot reopen Preview', async () => {
    const workspace = deferred(), accepting = deferred();
    const h = setup(async command => {
      if (command === 'prepare_export') return ready;
      if (command === 'get_workspace') { accepting.resolve(); return workspace.promise; }
      return null;
    });
    const pending = h.render().run('page', true);
    await accepting.promise;
    assert.equal(h.render().playingPreview, true);
    h.render().closePreview();
    workspace.resolve(h.context.current.current);
    await pending;
    assert.equal(h.render().preview, null);
    assert.equal(h.render().playingPreview, false);
  });
  await test('replacing preparation ignores the older result and preserves the new preview', async () => {
    const old = deferred(), preparing = deferred(); let count = 0, h;
    h = setup(async command => {
      if (command === 'prepare_export') { if (++count === 1) { preparing.resolve(); return old.promise; } return { ...ready, jobId: 'new' }; }
      if (command === 'get_workspace') return h.context.current.current;
      return null;
    });
    const pending = h.render().run('page'); await preparing.promise;
    await h.render().run('page');
    old.resolve({ ...ready, result: { previewUrl: 'http://old' } }); await pending;
    assert.equal(h.render().preview.url, ready.result.previewUrl);
  });
  await test('a project switch blocks an in-flight result', async () => {
    const gate = deferred(), preparing = deferred();
    const h = setup(async command => { if (command === 'prepare_export') { preparing.resolve(); return gate.promise; } return null; });
    const pending = h.render().run('page'); await preparing.promise;
    h.context.current.current = { project: { id: 'other' } };
    gate.resolve(ready); await pending;
    assert.notEqual(h.render().preview?.url, ready.result.previewUrl);
  });
  await test('export is busy before settling and ignores duplicate starts', async () => {
    const gate = deferred(); let prepares = 0, h;
    h = setup(async command => { if (command === 'prepare_export') { prepares++; return { ...ready, result: null }; } if (command === 'get_workspace') return h.context.current.current; return null; });
    h.context.settle = () => gate.promise;
    const pending = h.render().run();
    assert.equal(h.render().sending, true);
    await h.render().run();
    assert.equal(prepares, 0);
    gate.resolve(); await pending;
    assert.equal(prepares, 1);
    assert.equal(h.render().sending, false);
  });
  await test('an open Export panel suppresses the duplicate completion notice', async () => {
    let h;
    h = setup(async command => command === 'prepare_export' ? { ...ready, result: null } : command === 'get_workspace' ? h.context.current.current : null, 'export');
    await h.render().run();
    assert.deepEqual(h.notices, []);
    h.context.panel = { kind: 'closed' };
    await h.render().run();
    assert.deepEqual(h.notices, ['Exported 1 boundary.']);
  });
} finally { delete globalThis.__exportLifecycle; await modules.cleanup(); }
