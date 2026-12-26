import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {mkdir, copyFile, readFile, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';

export async function startGenerationOwnershipFixture(dataDirectory) {
  const sent = [];
  let hold;
  const server = createServer(async (request, response) => {
    if (request.url === '/v1/models') {
      response.writeHead(200, {'content-type':'application/json'})
        .end(JSON.stringify({data:[{id:'local-model'}]}));
      return;
    }
    if (request.url !== '/v1/chat/completions') {
      response.writeHead(404).end();
      return;
    }
    let controlled;
    try {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      const payload = JSON.parse(Buffer.concat(chunks));
      sent.push(payload);
      if (hold) {
        controlled = hold;
        hold = undefined;
        controlled.arrive(sent.length);
        await controlled.released;
      }
      const frame = JSON.stringify({
        id: 'inline-owner-fixture',
        choices: [{index: 0, delta: {content: 'Checked on owning branch.'}, finish_reason: 'stop'}],
        usage: {prompt_tokens: 12, completion_tokens: 6, total_tokens: 18},
      });
      response.writeHead(200, {'content-type':'text/event-stream'})
        .end(`data: ${frame}\n\ndata: [DONE]\n\n`);
    } catch {
      response.writeHead(500).end();
    } finally {
      controlled?.done();
    }
  });
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const endpoint = `http://127.0.0.1:${server.address().port}/v1`;
  const directory = join(dataDirectory,'generation');
  await mkdir(directory,{recursive:true});
  await writeFile(join(directory,'provider.json'),JSON.stringify({version:1,provider:'local'}));
  await writeFile(join(directory,'settings-local.json'),JSON.stringify({
    model:'local-model',maxOutputTokens:1024,reasoningEffort:'none',spendingLimitUsd:2,
    endpoint,imageGeneration:false,localAuthentication:false,
    pricing:{model:'local-model',inputUsdPerMillion:0,outputUsdPerMillion:0},
  }));
  return {
    endpoint,
    sent,
    holdNext() {
      let arrive, release, done;
      const arrived = new Promise(resolve=>{arrive=resolve;});
      const released = new Promise(resolve=>{release=resolve;});
      const replied = new Promise(resolve=>{done=resolve;});
      hold = {arrive, released, done};
      return {arrived, release, replied};
    },
    async close() {
      server.closeAllConnections();
      await new Promise(resolve=>server.close(resolve));
    },
  };
}

export async function verifyGenerationOwnership({call, folder, fixture}) {
  // Confirm legacy batch-generation RPCs are retired.
  for (const retired of [
    'prepare_generation',
    'get_generation',
    'get_past_generation',
    'start_generation',
    'retry_generation',
    'cancel_generation',
    'discard_generation',
    'apply_generation',
  ]) {
    await assert.rejects(
      call(retired, {}),
      err => /Unknown native operation/i.test(err?.message ?? JSON.stringify(err)),
      retired
    );
  }

  const settings = await call('set_ai_provider', {provider:'local'});
  assert.equal(settings.settings.endpoint, fixture.endpoint);
  let view = await call('new_untitled_project', {template:'website', appearance:'light'});
  const projectId = view.project.id;
  const page = view.project.pages[0];
  const size = page.sizes[0];
  const path = join(folder, 'inline-owner.desegnos');
  const backup = join(folder, 'inline-owner-copy.desegnos');
  view = (await call('save_untitled_project', {name:'Inline owner fixture', path})).workspace;
  const mainOwner = view.requestOwner;
  const revision = view.project.revision;

  const held = fixture.holdNext();
  let started;
  try {
    started = await call('start_inline_edit', {
      projectId,
      pageId: page.id,
      sizeId: size.id,
      expectedOwner: mainOwner,
      prompt: 'Inspect the Main layout without editing.',
    });
    assert.equal(started.status, 'working');
    assert.equal(await Promise.race([held.arrived, delay(5000, null, {ref:false})]), 1);
    await assert.rejects(
      call('create_alternative', {name: 'DuringRun'}),
      err => /request|locked|running|finish|cancel/i.test(err?.message ?? JSON.stringify(err)),
      'An in-flight Inline Request must block creating/switching alternatives until finished or cancelled'
    );
  } finally {
    held.release();
  }
  await Promise.race([held.replied, delay(5000, null, {ref:false})]);
  let completed = null;
  for (let i = 0; i < 60; i++) {
    completed = await call('get_inline_edit', {projectId});
    if (completed && completed.status !== 'working') break;
    await delay(50);
  }
  assert.equal(completed?.status, 'message');
  assert.equal(completed?.finishReason, 'stop');

  view = await call('create_alternative', {name:'Staging'});
  assert.equal(view.project.revision, revision);
  assert.notEqual(view.requestOwner, mainOwner);
  assert.equal(await call('get_inline_edit', {projectId}), null, 'Staging must not adopt Main inline run');
  await assert.rejects(
    call('reply_to_request_history_entry', {
      projectId,
      requestId: started.runId,
      source: 'inline',
      prompt: 'Foreign alternative reply',
    }),
    err => /another project file or alternative/i.test(err?.message ?? JSON.stringify(err))
  );
  assert.equal(fixture.sent.length, 1, 'Rejected foreign-alternative reply must make 0 provider calls');

  await call('switch_alternative', {branch:'Main'});
  assert.equal((await call('get_inline_edit', {projectId}))?.runId, started.runId);
  await call('close_project', {projectId, discard:false});
  await copyFile(path, backup);
  view = await call('open_project', {path:backup});
  assert.equal(view.project.id, projectId);
  assert.notEqual(view.requestOwner, mainOwner);
  assert.equal(await call('get_inline_edit', {projectId}), null, 'Copied backup file must not adopt Main inline run');
  await call('close_project', {projectId, discard:false});

  view = await call('open_project', {path});
  const savedBytes = await readFile(path);
  const originalProject = view.project;
  const cancelledTurn = fixture.holdNext();
  try {
    const running = await call('start_inline_edit', {
      projectId,
      pageId: page.id,
      sizeId: size.id,
      expectedOwner: mainOwner,
      prompt: 'Cancel before completion.',
    });
    assert.equal(running.status, 'working');
    assert.equal(await Promise.race([cancelledTurn.arrived, delay(5000, null, {ref:false})]), 2);
    const closed = await call('close_project', {projectId, discard:false});
    assert.equal(closed.project, null);
    view = await call('open_project', {path});
  } finally {
    cancelledTurn.release();
  }
  await Promise.race([cancelledTurn.replied, delay(5000, null, {ref:false})]);
  assert.deepEqual((await call('get_workspace')).project, originalProject);
  assert.deepEqual(await readFile(path), savedBytes);
  console.log('PASS: retired batch RPCs are absent and active inline requests isolate file, alternative, and cancelled runs.');
}
