import assert from 'node:assert/strict';
import test from 'node:test';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/dock/exportPanel.tsx']);
try {
  const { ExportPanel } = await modules.load('dock/exportPanel.js');
  const noop = () => {};
  const action = async () => {};
  const render = (patch, exportPatch = {}) => renderToStaticMarkup(React.createElement(ExportPanel, {
    project: { pages: [{ id: 'home', name: 'Page 1', included: true, output: 'webpage' }] }, busy: false, selectBoundary: noop, setIncluded: noop, setOutput: noop,
    close: noop, openSettings: noop,
    exports: {
      destination: '/Documents/Desegnos', sending: false, error: '', setDestination: noop, openFolder: noop,
      chooseDestination: action, run: action, send: action, cancel: action, openInBrowser: action,
      job: { status: 'ready', kind: 'code', message: 'Exported 3 boundaries.', summary: '',
        pages: Array.from({ length: 3 }, (_, i) => ({ pageId: String(i), name: `Page ${i}`, file: `${i}.html` })),
        sizeCount: 9, pointerCount: 3, reusedBehaviourCount: 3, warnings: [], attempts: [], ...patch },
      ...exportPatch,
    },
  }));

  await test('boundary names stay plain while the output picker identifies the format', () => {
    const html = render({});
    assert.match(html, /class="export-panel-name"[^>]*>Page 1/);
    assert.doesNotMatch(html, /dock-action export-panel-name/);
    assert.match(html, /value="webpage"[^>]*>HTML/);
    assert.doesNotMatch(html, /<option[^>]*>Page<\/option>/);
  });
  await test('preparation disables competing export actions immediately', () => {
    const html = render({}, { sending: true });
    assert.match(html, /disabled=""[^>]*>Exporting…/);
    assert.match(html, /disabled=""[^>]*>Choose folder…/);
  });
  await test('sending disables starting a second export from a prepared job', () => {
    const html = render({ status: 'prepared', estimateUsd: 0.01 }, { sending: true });
    assert.match(html, /disabled=""[^>]*>Exporting…/);
    assert.match(html, /disabled=""[^>]*>Sending…/);
    assert.match(html, /Writing behaviour…/);
  });

  await test('export counts behaviour code reused after Preview', () => {
    const html = render({});
    assert.match(html, /Export 3 boundaries · 9 sizes · 3 behaviours · 3 behaviours reused/);
    assert.doesNotMatch(html, /0 pointers|Rendered directly from the design/);
  });
  await test('mixed and singular reuse stays explicit', () => {
    assert.match(render({ pointerCount: 4, reusedBehaviourCount: 1 }), /4 behaviours · 1 behaviour reused/);
    assert.match(render({ pointerCount: 1, reusedBehaviourCount: 0 }), /1 behaviour<\/p>/);
    assert.doesNotMatch(render({ pointerCount: 0, reusedBehaviourCount: 0 }), /behaviours reused/);
  });
} finally {
  await modules.cleanup();
}
