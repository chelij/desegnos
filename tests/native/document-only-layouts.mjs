import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFile, mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const scratch = await mkdtemp(join(tmpdir(), 'desegnos-document-only-'));
const child = spawn(join(root, 'target/debug/desegnos'), ['--gpui-backend'], {
  env: { ...process.env, DESEGNOS_DATA_DIR: scratch },
  stdio: ['pipe', 'pipe', 'inherit'],
});
const exited = once(child, 'exit');
const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
let sequence = 0;

async function call(command, args = {}, expectedError) {
  const id = ++sequence;
  child.stdin.write(JSON.stringify({ id, command, args }) + '\n');
  for (;;) {
    const { value, done } = await Promise.race([
      lines.next(),
      delay(10000, null, { ref: false }).then(() => { throw Error(`Timeout waiting for ${command}`); }),
    ]);
    assert.ok(!done, `The backend closed before replying to ${command}`);
    const reply = JSON.parse(value);
    if (reply.id !== id) continue;
    if (expectedError) {
      assert.match(JSON.stringify(reply.error ?? ''), expectedError);
    } else {
      assert.equal(reply.error, undefined, JSON.stringify(reply.error));
    }
    return reply.value;
  }
}

try {
  const { project: blank } = await call('new_untitled_project', { template: 'blank', appearance: 'light' });
  assert.deepEqual(blank.pages, []);
  await call('close_project', { projectId: blank.id, discard: true });

  const { project } = await call('new_untitled_project', { template: 'website', appearance: 'light' });
  const [page] = project.pages;
  const [layout] = page.sizes;
  assert.ok(layout.code.html);

  for (const name of ['layout-v14-migration.sqlite', 'layout-phase2-v15.sqlite']) {
    const path = join(scratch, name.replace('.sqlite', '.desegnos'));
    await copyFile(join(root, 'tests/fixtures', name), path);
    const before = await readFile(path);
    await call('open_project', { path, discardRecovery: true }, /older (layout|artwork) format|has no document source/);
    assert.deepEqual(await readFile(path), before, 'Rejecting an old project must leave the file intact');
    assert.equal((await call('get_workspace')).project.id, project.id);
  }

  const id = '7e60b593-60c9-4d99-8a4d-19a5634416df';
  const inserted = layout.code.html.replace('</main>', `<p data-d="${id}">Source-only clip</p></main>`);
  assert.notEqual(inserted, layout.code.html);
  await call('edit_project', {
    revision: project.revision,
    command: {
      type: 'restore_authored_cut',
      page_id: page.id,
      size_id: layout.id,
      html: { expected: layout.code.html, text: inserted },
      insertions: [{ pageId: page.id, sizeId: layout.id, index: 0, elements: [] }],
      pictures: {},
    },
  }, /older artwork format/);
  assert.equal((await call('get_workspace')).project.revision, project.revision);

  const { project: edited } = await call('edit_project', {
    revision: project.revision,
    command: {
      type: 'restore_authored_cut',
      page_id: page.id,
      size_id: layout.id,
      html: { expected: layout.code.html, text: inserted },
      insertions: [],
      pictures: {},
    },
  });
  const editedLayout = edited.pages[0].sizes[0];
  assert.equal(editedLayout.code.html, inserted);
  assert.deepEqual(editedLayout.elements ?? [], []);
  const { project: undone } = await call('undo_project');
  assert.equal(undone.pages[0].sizes[0].code.html, layout.code.html);
  await call('redo_project');
  const path = join(scratch, 'Current.desegnos');
  assert.equal((await call('save_untitled_project', { name: 'Current', path })).status, 'saved');
  await call('close_project', { projectId: project.id, discard: false });
  const { project: reopened } = await call('open_recent_project', { path });
  assert.deepEqual(reopened.pages[0].sizes[0], editedLayout);
  console.log('Default native backend rejects old layouts and preserves source-only paste through Undo, Redo, Save, and reopen.');
} finally {
  if (child.exitCode === null && child.signalCode === null) {
    child.stdin.end(JSON.stringify({ id: ++sequence, command: '__quit' }) + '\n');
  }
  try {
    assert.equal((await exited)[0], 0);
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}
