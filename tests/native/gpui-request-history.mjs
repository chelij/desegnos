import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {createInterface} from 'node:readline';
import {mkdir, mkdtemp, readFile, writeFile} from 'node:fs/promises';
import {once} from 'node:events';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as wait} from 'node:timers/promises';
import {fileURLToPath} from 'node:url';
import {createPrivateXdg, desktopState, checkDesktop, stopGroup, exit as childExit} from '../../scripts/native-guard.mjs';
import {resolveXvfbRun, resolveDbusRunSession, xvfbEnvironment} from '../../scripts/xvfb.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const self = fileURLToPath(import.meta.url);
const editingTurns = 24;
const flashModel = 'deepseek-flash';
const textOnlyModel = 'deepseek-v4-pro';
if (!process.argv.includes('--isolated')) {
  const evidence = await mkdtemp(join(root, 'test-results/gpui-request-history-'));
  const before = await desktopState();
  const env = xvfbEnvironment({
    ...process.env, EVIDENCE: evidence, DESEGNOS_DATA_DIR: join(evidence, 'data'),
    DESEGNOS_DESKTOP_DISPLAY: process.env.DISPLAY ?? '', LIBGL_ALWAYS_SOFTWARE: '1',
    WEBKIT_DISABLE_DMABUF_RENDERER: '1',
  });
  await createPrivateXdg(evidence, env);
  const processGroup = spawn(resolveXvfbRun(), [
    '-d', '-s', '-screen 0 1600x1100x24', resolveDbusRunSession(), '--', 'node', self, '--isolated',
  ], {cwd:root, env, stdio:'inherit', detached:true});
  try {
    process.exitCode = await childExit(processGroup);
  } finally {
    await stopGroup(processGroup.pid);
    await writeFile(join(evidence, 'desktop-check.json'), JSON.stringify(await checkDesktop(before), null, 2));
    console.log('Evidence:', evidence);
  }
} else {
  assert.match(process.env.DISPLAY, /^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
  assert.notEqual(process.env.DISPLAY, process.env.DESEGNOS_DESKTOP_DISPLAY);
  process.env.DBUS_SESSION_BUS_ADDRESS = 'unix:path=' + join(process.env.EVIDENCE, 'unused-session-bus');
  const requests = [];
  let fail = false;
  let select = null;
  const server = createServer(async (req, res) => {
    res.setHeader('content-type','application/json');
    if (req.url === '/v1/models') {
      return res.end(JSON.stringify({data:[{id:'local-model'},{id:flashModel},{id:textOnlyModel}]}));
    }
    if (req.url !== '/v1/chat/completions') return res.writeHead(404).end('{}');
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks));
    requests.push(body.messages);
    if (fail) return res.writeHead(400).end(JSON.stringify({error:{message:'Fixture rejected this request'}}));
    if (select?.length) {
      const step = select.shift();
      if (step.error) {
        const last = requests.at(-1).filter(message => message.role === 'tool').at(-1);
        select.responses.push(JSON.parse(last?.content ?? '{}').error ?? '');
      }
      if (step.check) step.check(body);
      if (step.name) {
        const tool_calls = [{id:randomUUID(), type:'function', function:{
          name:step.name, arguments:JSON.stringify(step.args),
        }}];
        return res.end(JSON.stringify({choices:[{finish_reason:'tool_calls',
          message:{role:'assistant',content:step.confirmation ?? null,tool_calls}}]}));
      }
      if (step.confirmation) {
        return res.end(JSON.stringify({choices:[{finish_reason:'stop',
          message:{role:'assistant',content:step.confirmation}}]}));
      }
    }
    res.end(JSON.stringify({choices:[{finish_reason:'stop',message:{role:'assistant',content:'The fixture answered.'}}]}));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const endpoint = `http://127.0.0.1:${server.address().port}/v1`;
  const data = join(process.env.DESEGNOS_DATA_DIR, 'generation');
  await mkdir(data, {recursive:true});
  await writeFile(join(data, 'provider.json'), JSON.stringify({version:1,provider:'local'}));
  await writeFile(join(data, 'settings-local.json'), JSON.stringify({
    model:'local-model', maxOutputTokens:1024, reasoningEffort:'none', spendingLimitUsd:2,
    endpoint, imageGeneration:false, localAuthentication:false,
    pricing:{model:'local-model',inputUsdPerMillion:0,outputUsdPerMillion:0},
  }));

  function host() {
    const child = spawn(join(root,'target/debug/desegnos'), ['--gpui-backend'], {stdio:['pipe','pipe','inherit']});
    const pending = new Map();
    let id = 0;
    createInterface({input:child.stdout}).on('line', line => {
      const reply = JSON.parse(line);
      pending.get(reply.id)?.(reply);
      pending.delete(reply.id);
    });
    return {
      async call(command, args = {}, error) {
        const seq = ++id;
        const reply = await Promise.race([new Promise(resolve => {
          pending.set(seq, resolve);
          child.stdin.write(JSON.stringify({id:seq,command,args})+'\n');
        }), wait(15000, null, {ref:false}).then(() => { throw Error('Timed out: '+command); })]);
        if (error) return assert.match(reply.error?.message ?? '', error);
        assert.equal(reply.error, undefined, JSON.stringify(reply.error));
        return reply.value;
      },
      async stop() {
        if (child.exitCode !== null || child.signalCode !== null) return;
        child.stdin.end(JSON.stringify({id:++id,command:'__quit'})+'\n');
        assert.equal(await childExit(child), 0);
      },
    };
  }
  let native = host();
  const complete = async run => {
    for (let i = 0; i < 200; i++) {
      const view = await native.call('get_inline_edit', {projectId:run.projectId});
      if (view?.runId === run.runId && view.status !== 'working') return view;
      await wait(75);
    }
    throw Error('Run did not finish: '+run.runId);
  };
  async function configureLoopback() {
    const config = await native.call('set_ai_provider',{provider:'local'});
    assert.equal(config.settings.endpoint, endpoint, 'The fixture must never use a remote provider.');
    assert.equal(config.settings.localAuthentication ?? false, false);
    return config.settings;
  }
  const evidence = process.env.EVIDENCE;
  const path = join(evidence, 'alpha.desegnos');
  const otherPath = join(evidence, 'bravo.desegnos');
  try {
    await configureLoopback();
    const {project:a} = await native.call('new_untitled_project',{template:'website',appearance:'light'});
    assert.equal((await native.call('save_untitled_project',{name:'Alpha fixture',path})).status,'saved');
    const pageId = a.pages[0].id;
    const sizeId = a.pages[0].sizes[0].id;
    const editedLayout = project => project.pages.find(page=>page.id===pageId).sizes.find(size=>size.id===sizeId);
    const base = {projectId:a.id,pageId,sizeId};
    const areaRect = {x:223.5,y:164.25,width:190,height:105.5};
    const areaLine = 'Requested target area (page-local px): x=223.5, y=164.25, width=190, height=105.5';
    const turnZeroHasArea = wire => wire.at(-1).content.some(part=>
      part.type==='text' && part.text.includes(areaLine));
    await native.call('start_inline_edit',{...base,areaRect:{...areaRect,width:0},
      prompt:'Reject a degenerate area.'},/at least 1 pixel/);
    assert.equal(requests.length,0,'Invalid geometry never reaches the provider');
    const older = await complete(await native.call('start_inline_edit',{
      ...base,areaRect,prompt:'Explain the cobalt layout.',
    }));
    assert.equal(older.status, 'message');
    assert.deepEqual(older.areaRect,areaRect);
    assert.ok(turnZeroHasArea(requests.at(-1)),'Turn 0 must receive the submitted page-local bounds');
    fail = true;
    const failed = await complete(await native.call('start_inline_edit',{...base,prompt:'Change the crimson title.'}));
    fail = false;
    assert.equal(failed.status, 'failed');
    const list = () => native.call('list_generations',{projectId:a.id});
    const chosen = {projectId:a.id,requestId:older.runId,source:'inline'};
    const rejected = {...chosen,requestId:failed.runId};
    assert.deepEqual((await list()).jobs.map(({jobId,status})=>[jobId,status]), [
      [failed.runId,'failed'], [older.runId,'message'],
    ]);
    const rejectedView = await native.call('get_request_history_entry', rejected);
    assert.equal(rejectedView.history.at(-1).text, 'Change the crimson title.');
    assert.match(rejectedView.error, /rejected this request/i);

    const {project:b} = await native.call('new_untitled_project',{template:'website',appearance:'light'});
    assert.equal((await native.call('save_untitled_project',{name:'Bravo fixture',path:otherPath})).status,'saved');
    assert.deepEqual((await native.call('list_generations',{projectId:b.id})).jobs, []);
    await native.call('get_request_history_entry', chosen, /active project changed/i);
    await native.call('reply_to_request_history_entry', {...chosen,prompt:'Do not send.'}, /active project changed/i);
    assert.equal(requests.length, 2);
    await native.stop();
    native = host();
    await configureLoopback();
    await native.call('open_recent_project', {path});
    assert.equal((await list()).jobs.length,2);
    const before = await native.call('get_request_history_entry',chosen);
    assert.deepEqual([before.pageId,before.sizeId],[pageId,sizeId]);
    assert.deepEqual(before.areaRect,areaRect);
    const reply = await complete(await native.call('reply_to_request_history_entry',{
      ...chosen,prompt:'Keep the contrast.\nExplain the spacing.',
    }));
    assert.deepEqual([reply.pageId,reply.sizeId,reply.status],[pageId,sizeId,'message']);
    assert.deepEqual(reply.areaRect,areaRect);
    assert.ok(turnZeroHasArea(requests.at(-1)),'The reopened follow-up keeps its original target area');
    const wire = JSON.stringify(requests.at(-1));
    assert.match(wire, /cobalt layout/);
    assert.match(wire, /fixture answered/);
    assert.match(wire, /Explain the spacing/);
    assert.doesNotMatch(wire, /crimson title/);
    assert.equal((await list()).jobs[0].jobId,reply.runId);
    const saved = JSON.parse(await readFile(join(data,a.id,'inline-requests',reply.runId+'.json'),'utf8'));
    assert.equal(saved.history.at(-2).text,'Keep the contrast.\nExplain the spacing.');
    assert.deepEqual(saved.areaRect,areaRect);
    const active = (await native.call('get_workspace')).project;
    await native.call('edit_project', {
      revision:active.revision, command:{type:'add_request',request:{
        id:randomUUID(),text:'Give the footer a single label.',requestedAt:new Date().toISOString(),
        targets:[{kind:'boundary',page:pageId,size:sizeId}],
      }},
    });
    const prepared = await native.call('prepare_generation');
    const cancelled = await native.call('cancel_generation',{jobId:prepared.jobId});
    assert.equal(cancelled.status,'cancelled');
    const oldGeneration = (await list()).jobs.find(record=>record.jobId===prepared.jobId);
    assert.equal(oldGeneration.source,'generation');
    assert.equal(oldGeneration.firstRequest,'Give the footer a single label.');
    const original = await native.call('get_request_history_entry',{
      projectId:a.id,requestId:prepared.jobId,source:'generation',
    });
    assert.deepEqual([original.pageId,original.sizeId,original.history[0].text],
      [pageId,sizeId,'Give the footer a single label.']);
    assert.equal((await native.call('save_project_checked',{saveAs:false})).status,'saved');
    console.log('The original generation job is visible with its prompt and target.');
    await writeFile(join(evidence, 'fixture.json'), JSON.stringify({path,otherPath,projectId:a.id,otherId:b.id}));
    console.log('Success and provider failure saved; project isolation and reopened multiline follow-up passed.');
    const names = ['Background','Foreground heading'];
    const ids = [randomUUID(),randomUUID()];
    const fill = '#0b0908';
    const project = (await native.call('get_workspace')).project;
    const rects = [{x:18,y:32,width:1200,height:740},{x:80,y:40,width:220,height:55}];
    const command = {type:'insert_elements',page_id:pageId,size_id:sizeId,parent_id:null,index:0,
      elements:ids.map((id,i)=>({
        id, kind:i===0?'box':'text', name:names[i], rect:rects[i], rotation:0,
        visible:true, locked:false, text:i===0?'':names[i], image:null, url:null,
        layout:{kind:'free'}, children:[], meta:{requests:[],context:[]},
        style:{fill:i===0?fill:null,stroke:{color:null,width:0},radius:0,opacity:1,
          shadow:{x:0,y:0,blur:0,color:null},textStyle:{fontFamily:'system-ui',
            size:18,weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#ffffff',align:'left'}},
      }))};
    const seeded = (await native.call('edit_project',{revision:project.revision,command})).project;
    const design = editedLayout(seeded);
    const [id,other] = ids;
    const css = `[data-d="${id}"]::before{content:"";position:absolute;inset:0;background-image:linear-gradient(transparent,#ffffff);animation:griddrift 1s infinite linear}@keyframes griddrift{to{transform:translateY(-20px)}}`;
    select = [
      {name:'update_layer',args:{elementId:other,text:'Should not change'},check(body) {
        const parts = body.messages.at(-1).content;
        const context = parts.find(part => part.type==='text'
          && part.text.includes('Selected target bounds (page-local px):'));
        assert.ok(context,'Turn 0 carries the actual selected bounds');
        const selected = JSON.parse(context.text.split('Selected target bounds (page-local px):\n')[1]);
        assert.deepEqual(selected,[{id,pageId,sizeId,name:names[0],kind:'box',...rects[0]}]);
        assert.ok(turnZeroHasArea(body.messages),'Area and selection bounds can coexist');
      }},
      {error:true,name:'patch_css',args:{pageId,appendCss:`.d-${id.replaceAll('-','')}{background:${fill}}`}},
      {error:true,name:'patch_css',args:{pageId,appendCss:css}},
      {name:'get_canvas',args:{pageId}},
      {},
    ];
    const normalRequestCount = requests.length;
    const responses = select.responses = [];
    const edited = await complete(await native.call('start_inline_edit',{
      ...base,areaRect,elementIds:[id],prompt:'Animate a grid on the selected background, keeping its fill.',
    }));
    assert.equal(edited.changed,true,JSON.stringify(edited));
    assert.equal(requests.length-normalRequestCount,5,'An ordinary approved edit adds no extra AI turn');
    assert.deepEqual(responses.map(s=>s.split('.')[0]),[
      'Edit a selected layer by its elementId','Leave the existing layer fill alone',
    ]);
    const afterProject = (await native.call('get_workspace')).project;
    const after = editedLayout(afterProject);
    assert.deepEqual(after.elements,design.elements);
    assert.equal(afterProject.pages[0].background,seeded.pages[0].background);
    assert.ok(after.code.css.includes(css),'The original layer receives the effect');
    assert.match(after.code.html,new RegExp(`data-d="${id}"`));
    assert.doesNotMatch(after.code.css,new RegExp(`\\.d-${id.replaceAll('-','')}\\{background:`));
    console.log('Selected layer enforced by the backend: wrong layer and duplicated fill rejected, scoped animation applied.');

    // Model the real tool order: a selected-layer request adds a new layer,
    // styles its returned UUID, then inserts its markup on a code-backed page.
    let markerId;
    const markerRect = {x:230,y:90,width:128,height:42};
    const okTool = body => {
      const last = body.messages.filter(message => message.role === 'tool').at(-1);
      const result = JSON.parse(last?.content ?? '{}');
      assert.equal(result.ok,true,JSON.stringify(result));
      return result;
    };
    select = [
      {name:'add_layer',args:{pageId,kind:'text',name:'Animated marker',text:'New marker',...markerRect}},
      {name:'patch_css',check(body) {
        markerId = okTool(body).elementId;
        assert.ok(markerId && !ids.includes(markerId),'The fixture receives a newly created ID');
        this.args = {pageId,selectorId:markerId,
          declarations:{animation:'new-marker-drift 1s infinite'},
          appendCss:'@keyframes new-marker-drift{to{transform:translateY(-12px)}}'};
      }},
      {name:'patch_code',check(body) {
        assert.equal(okTool(body).changed,true);
        this.args = {pageId,
          html:{insertElement:{elementId:markerId,tag:'span',text:'New marker',...markerRect}},
          css:{selectorId:markerId,declarations:{color:'#c0008d'}}};
      }},
      {name:'get_canvas',args:{pageId},check(body) {
        assert.equal(okTool(body).changed,true);
      }},
      {check(body) {
        assert.ok(body.messages.at(-1).content.some(part=>part.type==='image_url'),
          'The new layer and its styles reach the browser preview');
      }},
    ];
    const newLayerRun = await complete(await native.call('start_inline_edit',{
      ...base,elementIds:[id],prompt:'Add a separate animated marker alongside the selected background.',
    }));
    assert.equal(newLayerRun.status,'applied',JSON.stringify(newLayerRun));
    assert.deepEqual(newLayerRun.elementIds,[id,markerId]);
    const newLayer = editedLayout((await native.call('get_workspace')).project);
    assert.deepEqual(newLayer.elements.slice(0,2),after.elements);
    assert.equal(newLayer.elements.find(layer=>layer.id===markerId)?.text,'New marker');
    assert.ok(newLayer.code.html.includes(`data-d="${markerId}">New marker</span>`));
    assert.ok(newLayer.code.css.includes('@keyframes new-marker-drift'));
    const markerRule = newLayer.code.css.split(`[data-d="${markerId}"] {`).at(-1).split('}')[0];
    assert.match(markerRule,/animation:\s*new-marker-drift 1s infinite/);
    assert.match(markerRule,/color:\s*#c0008d/);
    console.log('A scoped request styled its newly added layer through both code tools.');

    const batchStart = requests.length;
    const batchBefore = (await native.call('get_workspace')).project;
    const batchCss = '.batch-fixture{color:rgb(5,15,25)}';
    const batchJs = "document.documentElement.dataset.batchFixture = 'ok';";
    let reviewedBatch = false;
    select = [{
      name:'patch_code',args:{pageId,
        html:{replace:{find:'Foreground heading',replaceWith:'Batched heading'}},
        css:batchCss,js:{appendJs:batchJs},
      },
      check(body) {
        const parts = body.messages.at(-1).content;
        assert.ok(parts.some(part=>part.type==='image_url'),'Turn 0 has a current canvas image');
        const text = parts.filter(part=>part.type==='text').map(part=>part.text).join('\n');
        for (const marker of ['HTML:','CSS:','JavaScript:','Foreground heading','griddrift']) {
          assert.ok(text.includes(marker), 'Turn 0 includes existing page code: '+marker);
        }
      },
    },{name:'get_canvas',args:{pageId}},{
      check(body) {
        reviewedBatch = body.messages.at(-1).content.some(part=>part.type==='image_url');
      },
    }];
    const batched = await complete(await native.call('start_inline_edit',{
      ...base,prompt:'Update the heading, stylesheet and page script.',
    }));
    assert.equal(requests.length-batchStart,3,'One mutation, one browser check, one finish');
    assert.equal(batched.status,'applied',JSON.stringify(batched));
    assert.ok(reviewedBatch,'The combined edit was rendered before finishing');
    const batchAfter = (await native.call('get_workspace')).project;
    assert.equal(batchAfter.revision,batchBefore.revision+1);
    assert.match(editedLayout(batchAfter).code.html,/Batched heading/);
    assert.ok(editedLayout(batchAfter).code.css.includes(batchCss));
    assert.ok(editedLayout(batchAfter).code.js.includes(batchJs));

    // Distinct scoped drafts keep the run making progress up to the budget.
    const progressTurns = count => Array.from({length:count},(_,i)=>({
      name:'patch_css',args:{pageId,appendCss:`[data-d="${id}"]::before{--harness-stage:${i}}`},
    }));
    const hasNudge = (messages,prefix) => messages.some(message=>
      typeof message.content==='string' && message.content.startsWith(prefix));

    // Recreate the cutoff: the final editing turn either requests a preview,
    // or makes a new patch after the preceding preview. Both must reach a
    // read-only check on the current draft, without allowing another edit.
    for (const lastTool of ['get_canvas', 'patch_css']) {
      const beforeCutoff = (await native.call('get_workspace')).project;
      const cssAtCutoff = `[data-d="${id}"]::before{opacity:${lastTool === 'get_canvas' ? '.7' : '.8'}}`;
      const patch = {name:'patch_css',args:{pageId,appendCss:cssAtCutoff}};
      const read = {name:'read_code',args:{pageId}};
      const preview = {name:'get_canvas',args:{pageId}};
      const last = lastTool === 'get_canvas' ? [patch,preview] : [preview,patch];
      const received = requests.length;
      let actualPreview = false;
      const refinements = [4, 5, 6].map(n=>({
        name:'patch_css',args:{pageId,appendCss:`[data-d="${id}"]::before{opacity:.${n}}`},
      }));
      select = [...progressTurns(editingTurns - 8),read,...refinements,preview,preview,...last,{
        confirmation:'CONFIRMED',
        check(body) {
          const last = body.messages.at(-1);
          const parts = last.content;
          assert.equal(last.role,'user');
          assert.ok(!body.tools?.length && body.tool_choice !== 'auto',
            'The reserved turn cannot call editing tools');
          actualPreview = body.messages.some(message => Array.isArray(message.content) &&
            message.content.some(part => part.type === 'text' && part.text.includes('Browser preview of the staged page')) &&
            message.content.some(part => part.type === 'image_url' && part.image_url.url.startsWith('data:image/jpeg;base64,')));
          if (lastTool === 'patch_css') {
            assert.ok(parts.some(part => part.type === 'image_url'),
              'A fresh render must be attached after the final patch');
          } else {
            assert.ok(!parts.some(part => part.type === 'image_url'),
              'A current browser render should be reused');
          }
        },
      }];
      const result = await complete(await native.call('start_inline_edit',{
        ...base,elementIds:[id],prompt:'Tune the grid opacity on the selected background.',
      }));
      const committed = (await native.call('get_workspace')).project;
      assert.equal(requests.length-received,editingTurns+1,'The cutoff must reserve exactly one additional check');
      assert.equal(result.status,'applied',JSON.stringify(result));
      assert.equal(requests.slice(received).findIndex(m=>hasNudge(m,'Two editing turns remain.')),editingTurns-2);
      assert.ok(actualPreview,'Approval requires the browser render, not merely a tool receipt');
      assert.equal(committed.revision,beforeCutoff.revision+1);
      assert.ok(editedLayout(committed).code.css.includes(cssAtCutoff));
    }
    for (const verdict of [
      {confirmation:'REJECTED'},
      {confirmation:'CONFIRMED',name:'patch_css',args:{pageId,appendCss:`[data-d="${id}"]::before{opacity:.2}`}},
    ]) {
      const beforeRejected = (await native.call('get_workspace')).project;
      select = progressTurns(editingTurns-1).concat([
        {name:'patch_css',args:{pageId,appendCss:`[data-d="${id}"]::before{opacity:.9}`}},
        verdict,
      ]);
      const received = requests.length;
      const rejectedDraft = await complete(await native.call('start_inline_edit',{
        ...base,elementIds:[id],prompt:'Set another grid opacity.',
      }));
      assert.equal(requests.length-received,editingTurns+1);
      assert.equal(rejectedDraft.status,'failed');
      assert.equal(rejectedDraft.changed,false);
      const afterRejected = (await native.call('get_workspace')).project;
      assert.equal(afterRejected.revision,beforeRejected.revision);
      assert.deepEqual(afterRejected.pages,beforeRejected.pages);
    }
    console.log('The turn cutoff gets one read-only check; confirmed edits apply once and rejected drafts leave the page unchanged.');

    const local = await configureLoopback();
    const selectModel = async model => {
      const saved = await native.call('save_ai_settings',{settings:{
        ...local,model,pricing:{...local.pricing,model},
      }});
      assert.equal(saved.settings.model,model);
    };
    await selectModel(flashModel);
    const flashCss = `[data-d="${id}"]::before{opacity:.42}`;
    const flashBefore = (await native.call('get_workspace')).project;
    const flashStart = requests.length;
    select = progressTurns(editingTurns-1).concat([
      {name:'patch_css',args:{pageId,appendCss:flashCss}},
      {confirmation:'CONFIRMED',check(body) {
        assert.equal(body.model,flashModel);
        assert.ok(!body.tools?.length,'Flash uses the same read-only final check');
        assert.ok(body.messages.at(-1).content.some(part=>part.type==='image_url'),
          'The last-turn Flash edit gets a real browser preview');
      }},
    ]);
    const lateEdit = await complete(await native.call('start_inline_edit',{
      ...base,elementIds:[id],prompt:'Set the opacity of the grid.',
    }));
    assert.equal(requests.length-flashStart,editingTurns+1,'Flash has the same ceiling');
    assert.equal(lateEdit.status,'applied',JSON.stringify(lateEdit));
    const flashAfter = (await native.call('get_workspace')).project;
    assert.equal(flashAfter.revision,flashBefore.revision+1);
    assert.ok(editedLayout(flashAfter).code.css.includes(flashCss));

    for (const [call,expectedTurns] of [
      [{name:'read_code',args:{pageId}},6],
      [{name:'update_layer',args:{elementId:id,name:'Background'}},6],
      [{name:'patch_css',args:{pageId,appendCss:`[data-d="${id}"]::before{opacity:.66}`}},7],
    ]) {
      const received = requests.length;
      select = Array(24).fill(call);
      const stalled = await complete(await native.call('start_inline_edit',{
        ...base,elementIds:[id],prompt:'Update the selected background.',
      }));
      const calls = requests.slice(received);
      assert.equal(calls.length,expectedTurns,'A stalled run stops before the global limit');
      const warned = calls.at(-1).filter(message=>typeof message.content==='string'
        && message.content.startsWith('The last four tool turns did not change'));
      assert.equal(warned.length,1);
      assert.equal(stalled.status,'failed');
      assert.equal(stalled.changed,false);
      assert.equal((await native.call('get_workspace')).project.revision,flashAfter.revision);
    }
    console.log('Turn-0 code and canvas, one batched edit, one preview, a uniform cutoff, and stalled runs passed.');

    await selectModel(textOnlyModel);
    select = [{check(body) {
      const input = body.messages.at(-1).content;
      assert.ok(!input.some(part=>part.type==='image_url'),'Known text-only models receive no screenshot');
      assert.ok(input.some(part=>part.type==='text' && part.text.includes('Batched heading')),
        'Text-only models still receive current page code');
    }}];
    await complete(await native.call('start_inline_edit',{...base,prompt:'Summarize the heading.'}));


  } finally {
    await native.stop();
    await new Promise(resolve => server.close(resolve));
  }
}
