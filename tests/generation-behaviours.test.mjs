import assert from 'node:assert/strict';
import test from 'node:test';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/exportJobs/previewCodeJob.ts']);
try {
  const { createBehaviourWriter } = await modules.load('exportJobs/previewCodeJob.js');
  const project = { id: 'project', revision: 1, pages: [{ id: 'home', output: 'webpage' }], pointers: [
    { id: 'motion', kind: 'change', from: { kind: 'boundary', pageId: 'home' },
      to: { kind: 'boundary', pageId: 'home' }, comment: 'Follow the mouse' },
    { id: 'timer', kind: 'change', from: { kind: 'element', pageId: 'home', elementId: 'timer' }, comment: 'Count seconds' },
  ] };

  const unbuiltStates = project.pointers.map(pointer => ({ id: pointer.id, state: 'needsExporting', clashWith: [] }));

  function harness({ connected = true, estimate = 0.01, hold = false, states = unbuiltStates } = {}) {
    const calls = [], notices = [];
    let live = project, liveStates = states, release, started;
    const sending = new Promise(resolve => { started = resolve; });
    const held = new Promise(resolve => { release = resolve; });
    const call = async (command, args) => {
      calls.push({ command, args });
      if (command === 'get_workspace') return { project: live, pointerStates: liveStates };
      if (command === 'prepare_export') return { jobId: `job-${live.revision}`, kind: 'code',
        status: connected ? 'prepared' : 'ready', estimateUsd: estimate,
        warnings: connected ? [] : ['Connect AI to build behaviours.'] };
      if (command === 'start_export') {
        started();
        if (hold && args.jobId === 'job-1') await held;
        return { jobId: args.jobId, status: 'ready', warnings: [] };
      }
      if (command === 'cancel_export') { release(); return {}; }
      throw new Error(command);
    };
    const writer = createBehaviourWriter(call, () => ({ project: live, aiConnected: connected, spendingLimitUsd: 0.1,
      accept: workspace => { live = workspace.project; }, setNotice: text => notices.push(text) }));
    return { write: applied => writer({ project: applied, pointerStates: liveStates }), calls, notices, sending,
      update: (next, states = liveStates) => { live = next; liveStates = states; } };
  }

  await test('an applied generation with behaviours starts one background code job for its page', async () => {
    const h = harness();
    await h.write(project);
    const prepared = h.calls.filter(call => call.command === 'prepare_export');
    assert.equal(prepared.length, 1);
    assert.deepEqual(prepared[0].args, { projectId: 'project', revision: 1, destination: null,
      pageIds: ['home'], preview: true, buildBehaviours: true, background: true });
    assert.equal(h.calls.filter(call => call.command === 'start_export').length, 1);
    assert.deepEqual(h.notices, ['Writing behaviour…', 'Behaviour written.']);
  });

  await test('an applied generation with only wired behaviours skips writing notices and native jobs', async () => {
    const h = harness({ states: unbuiltStates.map(pointer => ({ ...pointer, state: 'wired' })) });
    await h.write(project);
    assert.deepEqual(h.calls, []);
    assert.deepEqual(h.notices, ['Generated result applied.']);
  });

  await test('only pages with unbuilt code are prepared; clashes are left alone', async () => {
    const h = harness();
    const next = { ...project, pages: [...project.pages, { id: 'built', output: 'webpage' }, { id: 'clash', output: 'webpage' }],
      pointers: [...project.pointers,
        { ...project.pointers[0], id: 'built', from: { kind: 'boundary', pageId: 'built' } },
        { ...project.pointers[0], id: 'clash', from: { kind: 'boundary', pageId: 'clash' } }] };
    h.update(next, [...unbuiltStates, { id: 'built', state: 'wired' }, { id: 'clash', state: 'codeChanged' }]);
    await h.write(next);
    assert.deepEqual(h.calls.filter(call => call.command === 'prepare_export').map(call => call.args.pageIds), [['home']]);
  });

  await test('a newer apply cancels the old send before preparing its replacement', async () => {
    const h = harness({ hold: true });
    const first = h.write(project);
    await h.sending;
    const next = { ...project, revision: 2 };
    h.update(next);
    const second = h.write(next);
    await Promise.all([first, second]);
    assert.deepEqual(h.calls.filter(call => call.command !== 'get_workspace').map(call => call.command),
      ['prepare_export', 'start_export', 'cancel_export', 'prepare_export', 'start_export']);
    assert.equal(h.calls.filter(call => call.command === 'prepare_export')[1].args.revision, 2);
    assert.equal(h.notices.filter(text => text === 'Behaviour written.').length, 1);
  });

  for (const options of [{ estimate: 1 }, { connected: false }]) {
    await test(`leaves code unbuilt without automatic Send: ${JSON.stringify(options)}`, async () => {
      const h = harness(options);
      await h.write(project);
      assert.equal(h.calls.filter(call => call.command === 'start_export').length, 0);
      assert.equal(h.notices.filter(text => text.startsWith('Behaviour left unbuilt:')).length, 1);
    });
  }
} finally {
  await modules.cleanup();
}
