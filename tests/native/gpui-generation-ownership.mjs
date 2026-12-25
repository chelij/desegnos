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
      const parts = payload.messages.flatMap(({content}) =>
        typeof content === 'string' ? [content] :
          (content ?? []).filter(part=>part.type==='text').map(part=>part.text));
      const parse = text => { try { return JSON.parse(text); } catch { return undefined; } };
      const meta = parts.map(parse).find(value=>value?.jobId && value.requirementsSha256);
      let content = 'Proceed.';
      if (meta) {
        const markdown = parts.find(part=>part.includes('Requirements format:'));
        const blocks = [...markdown.matchAll(/^(`{3,})json\n([\s\S]*?)\n\1\n/gm)];
        const {requests} = blocks.map(([, , body])=>parse(body))
          .find(value=>value?.requests?.some(request=>request.requestId));
        content = JSON.stringify({
          jobId:meta.jobId, requirementsSha256:meta.requirementsSha256,
          summary:'Rename on the owning branch.',
          requests:requests.map(request=>({
            requestId:request.requestId, status:'implemented', explanation:'Renamed the page.',
            operations:[{kind:'setPage',pageId:request.targets[0].pageId,
              name:'Generated for Main',path:null,background:null}],
          })),
        });
        sent.push(meta.jobId);
        if (hold) {
          controlled = hold;
          hold = undefined;
          controlled.arrive(meta.jobId);
          await controlled.released;
        }
      }
      const frame = JSON.stringify({id:'generation-owner-fixture',choices:[
        {index:0,delta:{content},finish_reason:'stop'},
      ]});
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
  return {endpoint,sent,
    async waitForReady(projectId,jobId) {
      const path=join(directory,projectId,jobId,'job.json');
      for (let i=0;i<60;i++) {
        const {view}=JSON.parse(await readFile(path,'utf8'));
        if (view.status!=='generating') return view;
        await delay(80);
      }
      assert.fail('The fake provider result was not recorded');
    },
    holdNext() {
      let arrive, release, done;
      const arrived=new Promise(resolve=>{arrive=resolve;});
      const released=new Promise(resolve=>{release=resolve;});
      const replied=new Promise(resolve=>{done=resolve;});
      hold={arrive,released,done};
      return {arrived,release,replied};
    },
    async close() {
      server.closeAllConnections();
      await new Promise(resolve=>server.close(resolve));
    },
  };
}

export async function verifyGenerationOwnership({call,folder,fixture}) {
  const settings=await call('set_ai_provider',{provider:'local'});
  assert.equal(settings.settings.endpoint,fixture.endpoint);
  assert.equal(settings.settings.localAuthentication ?? false,false);
  let view=await call('new_untitled_project',{template:'website',appearance:'light'});
  const projectId=view.project.id;
  const page=view.project.pages[0];
  const path=join(folder,'generate.desegnos');
  const backup=join(folder,'generate-copy.desegnos');
  view=await call('edit_project',{revision:view.project.revision,command:{type:'add_request',request:{
    id:randomUUID(),requestedAt:new Date().toISOString(),text:'Rename this page to Generated for Main.',
    targets:[{kind:'boundary',page:page.id,size:page.sizes[0].id}],
  }}});
  view=(await call('save_untitled_project',{name:'Generation owner fixture',path})).workspace;
  const revision=view.project.revision;
  const prepared=await call('prepare_generation',{allowImageDownload:false});
  assert.equal(prepared.status,'prepared',JSON.stringify(prepared));
  const jobId=prepared.jobId;
  const active=()=>call('get_generation',{projectId});
  const review=()=>call('apply_generation',{jobId,acceptedDecisionIndices:[]});
  const submit=()=>call('start_generation',{jobId});
  const notOwned=error=>/project and alternative|different alternative/i.test(error.message);

  view=await call('create_alternative',{name:'Staging'});
  assert.equal(view.project.revision,revision);
  await assert.rejects(submit(),notOwned);
  await assert.rejects(call('retry_generation',{jobId}),notOwned);
  assert.deepEqual(fixture.sent,[],'A foreign job must not reach the provider');
  assert.equal(await active(),null,'Staging must not display the Main review');
  await assert.rejects(review(),notOwned);

  await call('switch_alternative',{branch:'Main'});
  assert.equal((await active()).jobId,jobId,'The original alternative can resume its job');
  const {arrived,release}=fixture.holdNext();
  try {
    assert.equal((await submit()).status,'generating');
    assert.equal(await Promise.race([arrived,delay(5000,null,{ref:false})]),jobId);
    view=await call('switch_alternative',{branch:'Staging'});
    assert.equal(view.project.revision,revision);
  } finally {
    release();
  }
  const result=await fixture.waitForReady(projectId,jobId);
  assert.equal(result.status,'ready',JSON.stringify(result));
  assert.equal(await active(),null);
  await assert.rejects(review(),notOwned);
  assert.equal((await call('get_workspace')).project.latestGeneration ?? null,null);

  await call('switch_alternative',{branch:'Main'});
  const ready=await active();
  assert.equal(ready.status,'ready',JSON.stringify(ready));
  assert.deepEqual(fixture.sent,[jobId]);
  await call('save_project_checked',{saveAs:false});
  await call('close_project',{projectId,discard:false});
  await copyFile(path,backup);
  view=await call('open_project',{path:backup});
  assert.equal(view.project.id,projectId);
  assert.equal(await active(),null,'A backup file must not adopt the original review');
  await assert.rejects(review(),notOwned);
  await call('close_project',{projectId,discard:false});
  await call('open_project',{path});
  assert.equal((await active()).jobId,jobId,'Reopening the owning file retains its review');
  view=await review();
  assert.equal(view.project.pages[0].name,'Generated for Main');
  view=await call('switch_alternative',{branch:'Staging'});
  assert.equal(view.project.pages[0].name,page.name);
  assert.equal(view.project.latestGeneration ?? null,null,'Late results must not write dossiers on Staging');
  console.log('PASS: generation dispatch, its late dossier, and apply remain on the owning file and alternative.');
  // The same file and branch have a stable owner on reopen, but a new
  // editor session. Cancellation must still fence the previous submission.
  const reopenedJob = (await call('prepare_generation',{allowImageDownload:false})).jobId;
  const previousSession = view.history.sessionId;
  const originalProject = view.project;
  const saved = await readFile(path);
  const delayed = fixture.holdNext();
  try {
    assert.equal((await call('start_generation',{jobId:reopenedJob})).status,'generating');
    assert.equal(await Promise.race([delayed.arrived,delay(5000,null,{ref:false})]),reopenedJob);
    await assert.rejects(call('close_project',{projectId,discard:false}),
      error=>/still running/i.test(error.message),'An in-flight Generate must be cancelled before closing');
    assert.equal((await call('cancel_generation',{jobId:reopenedJob})).status,'cancelled');
    const closed = await call('close_project',{projectId,discard:false});
    assert.equal(closed.project,null);
    assert.deepEqual(closed.openProjects,[]);
    view = await call('open_project',{path});
    assert.notEqual(view.history.sessionId,previousSession);
    assert.deepEqual(view.project,originalProject,'Reopen must load the same saved revision and design');
  } finally {
    delayed.release();
  }
  assert.equal(await Promise.race([delayed.replied.then(()=>true),delay(5000,false,{ref:false})]),true);
  assert.equal((await fixture.waitForReady(projectId,reopenedJob)).status,'cancelled',
    'A late provider reply cannot resurrect the cancelled run');
  await assert.rejects(call('apply_generation',{jobId:reopenedJob,acceptedDecisionIndices:[]}),
    error=>/only a current candidate/i.test(error.message));
  assert.deepEqual((await call('get_workspace')).project,originalProject,
    'Late completion must not change the reopened project or its dossier');
  assert.deepEqual(await readFile(path),saved,'A cancelled run must not change saved bytes, even after same-file reopen');
  console.log('PASS: same-file reopen starts a new session and ignores the cancelled late reply without touching saved bytes.');

}
