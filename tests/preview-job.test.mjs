import assert from 'node:assert/strict';
import test from 'node:test';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/exportJobs/previewCodeJob.ts']);
try {
  const { previewCodeJob } = await modules.load('exportJobs/previewCodeJob.js');
  const project = { id: 'project', revision: 1 };
  const prepared = { jobId: 'job', status: 'prepared', kind: 'code', estimateUsd: 0.01 };
  const options = { aiConnected: true, spendingLimitUsd: 1 };

  await test('dismissed preparation is cancelled without publishing or sending it', async () => {
    const calls = [], shown = [];
    await previewCodeJob(async (command) => { calls.push(command); return prepared; }, project, 'page', {
      ...options, current: () => false, onJob: job => shown.push(job),
    });
    assert.deepEqual(calls, ['prepare_export', 'cancel_export']);
    assert.deepEqual(shown, []);
  });
  await test('dismissal while publishing a prepared result prevents the send', async () => {
    let current = true;
    const calls = [];
    await previewCodeJob(async (command) => { calls.push(command); return prepared; }, project, 'page', {
      ...options, current: () => current, onJob: () => { current = false; },
    });
    assert.deepEqual(calls, ['prepare_export', 'cancel_export']);
  });
  await test('a dismissed or replaced send cannot publish its late ready result', async () => {
    let current = true;
    const shown = [];
    await previewCodeJob(async command => {
      if (command === 'start_export') { current = false; return { ...prepared, status: 'ready' }; }
      return prepared;
    }, project, 'page', { ...options, current: () => current, onJob: job => shown.push(job.status) });
    assert.deepEqual(shown, ['prepared']);
  });
  await test('a current request publishes both preparation and its ready result', async () => {
    const shown = [];
    await previewCodeJob(async command => command === 'start_export' ? { ...prepared, status: 'ready' } : prepared,
      project, 'page', { ...options, current: () => true, onJob: job => shown.push(job.status) });
    assert.deepEqual(shown, ['prepared', 'ready']);
  });
} finally { await modules.cleanup(); }
