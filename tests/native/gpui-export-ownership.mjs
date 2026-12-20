import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {mkdir,readdir,writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';

export async function startExportOwnershipFixture(dataDirectory) {
  let pointerId, held;
  const requests = [];
  const server = createServer(async (request,response) => {
    if (request.url === '/v1/models') {
      response.setHeader('Content-Type','application/json');
      response.end(JSON.stringify({data:[{id:'local-model'}]}));
      return;
    }
    if (request.url !== '/v1/chat/completions') {
      response.writeHead(404).end();
      return;
    }
    try {
      const body = [];
      for await (const chunk of request) body.push(chunk);
      const messages = JSON.parse(Buffer.concat(body)).messages;
      const metadata = messages.find(message=>message.role==='user').content
        .filter(part=>part.type==='text')
        .map(part=>{try{return JSON.parse(part.text)}catch{return null}})
        .find(part=>part?.requirementsSha256 && part?.jobId);
      assert.ok(metadata,'An export completion must include frozen job metadata');
      requests.push(metadata.jobId);
      const latch = held;
      if (latch) {
        held = undefined;
        latch.arrive(metadata.jobId);
        await latch.released;
      }
      const content = JSON.stringify({
        jobId:metadata.jobId,requirementsSha256:metadata.requirementsSha256,
        summary:'Synthetic behaviour',pages:[],
        shared:{css:'',js:`/* desegnos-pointer:${pointerId} */ document.title = "Synthetic fixture"; /* /desegnos-pointer:${pointerId} */`},
        pointers:[{pointerId,implemented:true}],
      });
      const frame = JSON.stringify({id:'export-fixture',choices:[
        {index:0,delta:{content},finish_reason:'stop'},
      ]});
      response.writeHead(200,{'Content-Type':'text/event-stream'}).end(`data: ${frame}\n\ndata: [DONE]\n\n`);
    } catch {
      response.writeHead(500).end();
    }
  });
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const endpoint = `http://127.0.0.1:${server.address().port}/v1`;
  const data = join(dataDirectory,'generation');
  await mkdir(data,{recursive:true});
  await writeFile(join(data,'provider.json'),JSON.stringify({version:1,provider:'local'}));
  await writeFile(join(data,'settings-local.json'),JSON.stringify({
    model:'local-model',maxOutputTokens:1024,reasoningEffort:'none',spendingLimitUsd:2,
    endpoint,imageGeneration:false,localAuthentication:false,
    pricing:{model:'local-model',inputUsdPerMillion:0,outputUsdPerMillion:0},
  }));
  return {
    requests,endpoint,
    setPointer(id) {pointerId = id;},
    holdNext() {
      let arrive, release;
      const arrived = new Promise(resolve=>{arrive=resolve;});
      const released = new Promise(resolve=>{release=resolve;});
      held = {arrive,released};
      return {arrived,release};
    },
    async close() {
      server.closeAllConnections();
      await new Promise(resolve=>server.close(resolve));
    },
  };
}

export async function verifyExportOwnership({call,folder,fixture}) {
  const config = await call('set_ai_provider',{provider:'local'});
  assert.equal(config.settings.endpoint,fixture.endpoint,'Use only the synthetic loopback provider');
  assert.equal(config.settings.localAuthentication ?? false,false);
  let state = await call('new_untitled_project',{template:'website',appearance:'light'});
  const id = state.project.id;
  const page = state.project.pages[0];
  const sizeId = page.sizes.find(size=>size.label==='Desktop').id;
  const elementId = randomUUID();
  const pointerId = randomUUID();
  fixture.setPointer(pointerId);
  const edit = async command=>{
    state = await call('edit_project',{revision:state.project.revision,command});
  };
  const save = async()=>{
    const result = await call('save_project_checked',{saveAs:false});
    assert.equal(result.status,'saved');
    state = result.workspace;
  };
  await edit({type:'insert_elements',page_id:page.id,size_id:sizeId,index:0,elements:[{
    id:elementId,kind:'box',name:'Fixture layer',rect:{x:80,y:160,width:170,height:90},
    rotation:0,visible:true,locked:false,style:{fill:'#112233',stroke:{color:null,width:0},
    radius:0,opacity:1,shadow:{x:0,y:0,blur:0,color:null},
    textStyle:{fontFamily:'system-ui',size:16,weight:400,italic:false,lineHeight:1.4,
    letterSpacing:0,color:'#000000',align:'left'}},text:'',image:null,url:null,
    layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
  }]});
  await edit({type:'add_pointer',pointer:{id:pointerId,kind:'change',
    from:{kind:'element',pageId:page.id,sizeId,elementId},
    to:{kind:'boundary',pageId:page.id,sizeId},
    comment:'Update the page title when this control is pressed.',wiring:null,play:null}});
  const saved = await call('save_untitled_project',{
    name:'Export ownership fixture',path:join(folder,'export-ownership.desegnos'),
  });
  assert.equal(saved.status,'saved');
  state = saved.workspace;
  const destination = join(folder,'export-output');
  await mkdir(destination);
  const prepare = async()=>{
    const job = await call('prepare_export',{projectId:id,revision:state.project.revision,
      pageIds:[],preview:false,destination,buildBehaviours:true});
    assert.equal(job.status,'prepared',JSON.stringify(job));
    return job.jobId;
  };
  const start = jobId=>call('start_export',{jobId});
  const switchTo = async branch=>{state = await call('switch_alternative',{branch});};

  const created = await prepare();
  const {sessionId} = state.history;
  const beforeCreate = state.project.revision;
  state = await call('create_alternative',{name:'Staging'});
  assert.equal(state.history.sessionId,sessionId,'Create preserves the session ID');
  assert.equal(state.project.revision,beforeCreate);
  await assert.rejects(call('start_inline_edit',{
    projectId:id,pageId:page.id,sizeId,elementIds:[],
    areaRect:{x:16,y:16,width:100,height:90},prompt:'Stale Main area request',
    expectedScope:[sessionId,'Main'],
  }), {message:/alternative changed/i},'An already queued Main Request cannot dispatch in Staging even with the same session and revision');
  const afterCreate = await start(created);
  assert.equal(afterCreate.status,'stale',JSON.stringify(afterCreate));
  assert.deepEqual(fixture.requests,[],'Creating an alternative must not send the prior prepared job');

  const author = title=>edit({type:'set_layout_code',page_id:page.id,size_id:sizeId,
    code:{html:`<!doctype html><html><body><h1>${title}</h1></body></html>`,css:'',js:''}});
  await author('Staging artwork');
  await save();
  const stagingRevision = state.project.revision;
  await switchTo('Main');
  await author('Main artwork');
  await save();
  assert.equal(state.project.revision,stagingRevision);

  const beforeSwitch = await prepare();
  await switchTo('Staging');
  assert.equal(state.project.revision,stagingRevision);
  assert.equal(await call('get_export_job',{projectId:id}),null,
    'Staging must not display a prepared export from Main');
  const afterSwitch = await start(beforeSwitch);
  assert.equal(afterSwitch.status,'stale',JSON.stringify(afterSwitch));
  assert.deepEqual(fixture.requests,[],'An equal-revision alternative must not send the prepared job');

  await switchTo('Main');
  const inFlightId = await prepare();
  const {arrived,release} = fixture.holdNext();
  const inFlight = start(inFlightId);
  // Keep the RPC outcome observed even when the timeout or a switch assertion fails.
  inFlight.catch(()=>{});
  try {
    assert.equal(await Promise.race([arrived,delay(5000,null,{ref:false})]),inFlightId,
      'The active alternative must reach the loopback provider');
    await switchTo('Staging');
    assert.equal(state.project.revision,stagingRevision);
  } finally {
    release();
  }
  const completed = await inFlight;
  assert.equal(completed.status,'stale',JSON.stringify(completed));
  assert.equal(completed.attempts.at(-1)?.status,'received','Refuse even a valid late provider reply');
  assert.equal((await call('get_workspace')).project.lastExport ?? null,null,
    'The late reply must not record an export on the wrong alternative');
  assert.deepEqual(await readdir(destination),[],'No stale export may create output files');

  await switchTo('Main');
  const ready = await start(await prepare());
  assert.equal(ready.status,'ready',JSON.stringify(ready));
  assert.equal((await readdir(destination)).length,1,'A fresh request on its owning alternative still writes');
  assert.equal((await call('get_export_job',{projectId:id})).jobId,ready.jobId);
  await call('close_project',{projectId:id,discard:false});
  assert.equal(await call('get_export_job',{projectId:id}),null,'Closing removes the project’s in-process jobs');
  state = await call('open_project',{path:join(folder,'export-ownership.desegnos')});
  assert.ok(state.project.lastExport,'Dropping the job cache must not erase the saved export record');
  assert.equal(await call('get_export_job',{projectId:id}),null,'Reopening does not resurrect a stale live export job');
  console.log('PASS: Prepared and in-flight AI exports stay with their working alternative');
}
