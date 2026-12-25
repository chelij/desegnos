// Headless backend verification that DES-294 slide transitions (Fade, PushHorizontal,
// PushVertical) leave standalone Slide PDF export intact across Pixel, Vector, and Text modes.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createInterface} from 'node:readline';
import {mkdir, mkdtemp, readdir, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';

const root = resolve(import.meta.dirname, '../..');
const folder = await mkdtemp(join(tmpdir(), 'des-slide-pdf-'));
const env = {...process.env, DESEGNOS_DATA_DIR: join(folder, 'app-data')};
for (const key of ['DISPLAY', 'WAYLAND_DISPLAY', 'WAYLAND_SOCKET', 'XAUTHORITY', 'DBUS_SESSION_BUS_ADDRESS']) {
  delete env[key];
}
await mkdir(env.DESEGNOS_DATA_DIR, {recursive: true});

const child = spawn(process.env.DESEGNOS_NATIVE_BINARY ?? join(root, 'target/debug/desegnos'), ['--gpui-backend'], {
  env,
  stdio: ['pipe', 'pipe', 'inherit'],
});
let serial = 0;
const pending = new Map();
createInterface({input: child.stdout}).on('line', line => {
  let reply;
  try {
    reply = JSON.parse(line);
  } catch {
    return;
  }
  const p = pending.get(reply.id);
  if (p) {
    pending.delete(reply.id);
    reply.error ? p.reject(Error(JSON.stringify(reply.error))) : p.resolve(reply.value);
  }
});
const call = (command, args = {}) =>
  new Promise((resolveReply, reject) => {
    const id = ++serial;
    pending.set(id, {resolve: resolveReply, reject});
    child.stdin.write(JSON.stringify({id, command, args}) + '\n');
  });

try {
  let {project} = await call('new_untitled_project', {template: 'slideDeck', appearance: 'light'});
  const [s1, s2, s3] = project.pages.map(p => p.id);
  for (const [pageId, kind, duration] of [
    [s1, 'fade', 0.35],
    [s2, 'pushHorizontal', 0.5],
    [s3, 'pushVertical', 0.8],
  ]) {
    const cur = (await call('get_workspace')).project;
    await call('edit_project', {
      revision: cur.revision,
      command: {
        type: 'set_slide_transitions',
        page_ids: [pageId],
        transition: {kind, duration},
      },
    });
  }
  await call('save_untitled_project', {
    name: 'Slide Transitions PDF Export',
    path: join(folder, 'deck.desegnos'),
  });

  for (const pdfMode of ['pixel', 'vector', 'text']) {
    const cur = (await call('get_workspace')).project;
    const destination = join(folder, `pdf-${pdfMode}`);
    await mkdir(destination, {recursive: true});
    let result = await call('prepare_export', {
      projectId: cur.id,
      revision: cur.revision,
      pageIds: [],
      preview: false,
      destination,
      buildBehaviours: false,
      pdfMode,
    });
    if (result.status === 'prepared') {
      await call('start_export', {jobId: result.jobId});
      for (let i = 0; i < 120; i++) {
        result = await call('get_export_job', {projectId: cur.id});
        if (!['prepared', 'running', 'queued'].includes(result?.status)) break;
        await delay(100);
      }
    }
    assert.equal(result.status, 'ready', `Slide PDF (${pdfMode}): ${JSON.stringify(result)}`);
    const files = await readdir(destination, {recursive: true});
    const pdfRel = files.find(f => f.endsWith('.pdf'));
    assert.ok(pdfRel, `Expected exported PDF in ${JSON.stringify(files)}`);
    const pdfBytes = await readFile(join(destination, pdfRel));
    assert.equal(pdfBytes.subarray(0, 5).toString('ascii'), '%PDF-', `Valid PDF header for ${pdfMode}`);
    assert.ok(pdfBytes.length > 500, `Non-trivial PDF output for ${pdfMode}`);
  }
  console.log('PASS DES-294 Slide PDF export across pixel, vector, and text modes with transitions configured');
} finally {
  child.stdin.end(JSON.stringify({id: ++serial, command: '__quit'}) + '\n');
  await rm(folder, {recursive: true, force: true}).catch(() => {});
}
