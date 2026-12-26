import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {createInterface} from 'node:readline';
import {copyFile, mkdir, mkdtemp, readFile, unlink, writeFile} from 'node:fs/promises';
import {once} from 'node:events';
import {createHash, randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as wait} from 'node:timers/promises';
import {fileURLToPath} from 'node:url';
import {createPrivateXdg, desktopState, checkDesktop, stopGroup, exit as childExit} from '../../scripts/native-guard.mjs';
import {resolveXvfbRun, resolveDbusRunSession, xvfbEnvironment} from '../../scripts/xvfb.mjs';
import {readExportedLayerBox,verifyDownload} from './responsive-browser.mjs';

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
  const searxQueries = [];
  const searxServer = createServer((req, res) => {
    const u = new URL(req.url, 'http://127.0.0.1');
    searxQueries.push(u.searchParams.get('q') ?? '');
    res.setHeader('content-type', 'application/json');
    res.end(JSON.stringify({results:[{
      title:'Public Library Hours',
      url:'https://library.example.org/hours',
      content:'Open weekdays 09:00 to 18:00.',
    }]}));
  });
  searxServer.listen(0, '127.0.0.1');
  await once(searxServer, 'listening');
  const searxUrl = `http://127.0.0.1:${searxServer.address().port}/search`;

  const server = createServer(async (req, res) => {
    if (req.url === '/v1/models') {
      res.setHeader('content-type','application/json');
      return res.end(JSON.stringify({data:[
        {id:'local-model'},
        {id:flashModel},
        {id:textOnlyModel,input_modalities:['text']},
      ]}));
    }
    if (req.url !== '/v1/chat/completions') {
      res.setHeader('content-type','application/json');
      return res.writeHead(404).end('{}');
    }
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks));
    requests.push(body.messages);
    if (fail) {
      res.setHeader('content-type','application/json');
      return res.writeHead(400).end(JSON.stringify({error:{message:'Fixture rejected this request'}}));
    }
    if (select?.length) {
      const step = select.shift();
      if (step.pause) await step.pause();
      if (step.check) step.check(body);
      if (step.sse) {
        res.writeHead(200, {'content-type':'text/event-stream'});
        for (const item of step.sse) {
          res.write(`data: ${typeof item === 'string' ? item : JSON.stringify(item)}\n\n`);
        }
        return res.end();
      }
      res.setHeader('content-type','application/json');
      if (step.toolCalls) {
        return res.end(JSON.stringify({choices:[{finish_reason:'tool_calls',
          message:{role:'assistant',content:null,tool_calls:step.toolCalls}}]}));
      }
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
    res.setHeader('content-type','application/json');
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
    assert.match(wire, /cobalt layout/,
      'Explicit Request History replies carry bounded prior prompts (DES-198)');
    assert.match(wire, /fixture answered/,
      'Explicit Request History replies carry bounded prior model replies (DES-198)');
    assert.match(wire, /Explain the spacing/);
    assert.doesNotMatch(wire, /crimson title/);
    assert.notEqual(reply.runId, older.runId);
    assert.equal((await list()).jobs[0].jobId, older.runId);
    const saved = JSON.parse(await readFile(join(data,a.id,'inline-requests',older.runId+'.json'),'utf8'));
    assert.equal(saved.history.at(-2).text,'Keep the contrast.\nExplain the spacing.');
    assert.deepEqual(saved.areaRect,areaRect);
    const active = (await native.call('get_workspace')).project;
    await native.call('prepare_generation', {}, /Unknown native operation/i);
    await native.call('cancel_generation', {jobId: randomUUID()}, /Unknown native operation/i);
    const owner = (await native.call('get_workspace')).requestOwner;
    assert.ok(owner);
    // Legacy source: "generation" is retired; interrupted inline requests reconcile to "interrupted" and remain replyable.
    const retiredId = randomUUID();
    await native.call(
      'get_request_history_entry',
      {projectId: a.id, requestId: retiredId, source: 'generation'},
      /Invalid "source"|unknown variant/i
    );
    const interruptedId = randomUUID();
    const inlineDir = join(data, a.id, 'inline-requests');
    await mkdir(inlineDir, {recursive: true});
    await writeFile(join(inlineDir, `${interruptedId}.json`), JSON.stringify({
      projectId: a.id,
      owner,
      requestId: interruptedId,
      source: 'inline',
      createdAt: new Date().toISOString(),
      status: 'working',
      summary: null,
      error: null,
      pageId,
      sizeId,
      elementIds: [],
      history: [{role: 'user', text: 'Give the footer a single label.'}],
      generationMode: 'page',
    }));
    const reconciled = (await list()).jobs.find(record => record.jobId === interruptedId);
    assert.equal(reconciled.source, 'inline');
    assert.equal(reconciled.status, 'interrupted');
    assert.equal(reconciled.firstRequest, 'Give the footer a single label.');
    const interruptedDetail = await native.call('get_request_history_entry', {
      projectId: a.id,
      requestId: interruptedId,
      source: 'inline',
    });
    assert.equal(interruptedDetail.status, 'interrupted');
    assert.deepEqual(
      [interruptedDetail.pageId, interruptedDetail.sizeId, interruptedDetail.history[0].text],
      [pageId, sizeId, 'Give the footer a single label.']
    );
    const interruptedReply = await complete(await native.call('reply_to_request_history_entry', {
      projectId: a.id,
      requestId: interruptedId,
      source: 'inline',
      prompt: 'Resume the interrupted footer label.',
    }));
    assert.equal(interruptedReply.status, 'message');
    assert.equal((await native.call('save_project_checked',{saveAs:false})).status,'saved');
    console.log('Interrupted inline requests reconcile to interrupted and remain replyable while retired generation sources are rejected.');
    await writeFile(join(evidence, 'fixture.json'), JSON.stringify({path,otherPath,projectId:a.id,otherId:b.id}));
    console.log('Success and provider failure saved; project isolation and reopened multiline follow-up passed.');
    const names = ['Background','Foreground heading','Continue'];
    const ids = names.map(() => randomUUID());
    const [id,other,buttonId] = ids;
    const mobileId = a.pages[0].sizes.find(size => size.width === 390).id;
    const mobileSentinel = randomUUID();
    const mobileLayout = project => project.pages.find(page=>page.id===pageId).sizes.find(size=>size.id===mobileId);
    function layoutLayers(layout) {
      const {html = '', css = ''} = layout?.code ?? {};
      const parseLen = v => {
        if (!v) return null;
        const calc = v.match(/calc\(\s*([+-]?\d+(?:\.\d+)?)\s*\*\s*var\(--desegnos-unit\)\s*\)/);
        if (calc) return Number(calc[1]);
        const px = v.trim().match(/^([+-]?\d+(?:\.\d+)?)px(?:\s*!important)?$/i);
        return px ? Number(px[1]) : null;
      };
      const rules = [];
      for (const block of css.matchAll(/([^{}@]+)\{([^{}]*)\}/g)) {
        const selector = block[1].replace(/\/\*[\s\S]*?\*\//g, '').trim();
        if (!selector || /^(from|to|\d+%)$/i.test(selector) || /:(hover|before|after)\b/i.test(selector)) continue;
        const decls = {};
        for (const part of block[2].replace(/\/\*[\s\S]*?\*\//g, '').split(';')) {
          const colon = part.indexOf(':');
          if (colon > 0) decls[part.slice(0, colon).trim().toLowerCase()] = part.slice(colon + 1).trim();
        }
        rules.push({selector, decls});
      }
      const out = [];
      const tagRe = /<([a-z0-9-]+)\b([^>]*?\bdata-d="([\da-f-]{36})"[^>]*?)(?:\/>|>([\s\S]*?)<\/\1>)/gi;
      for (const m of html.matchAll(tagRe)) {
        const [, tag, attrs, layerId, inner = ''] = m;
        if (attrs.includes('class="desegnos-page"')) continue;
        const attr = key => {
          const hit = attrs.match(new RegExp(`\\b${key}="([^"]*)"`, 'i'));
          return hit ? hit[1] : null;
        };
        const cls = attr('class');
        const kind = attr('data-d-kind') ?? attr('data-desegnos-editor-kind')
          ?? (tag.toLowerCase() === 'button' ? 'button' : 'box');
        const name = attr('data-d-name') ?? attr('data-desegnos-editor-label');
        const text = inner.replace(/<[^>]*>/g, '').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>');
        let x = 0, y = 0, width = 0, height = 0, tx = 0, ty = 0, fill = null;
        for (const {selector, decls} of rules) {
          const matches = selector.split(',').map(s => s.trim()).some(sel =>
            (cls && sel === `.${cls}`) || sel === `[data-d="${layerId}"]` || sel === `[data-desegnos-id="${layerId}"]`
          );
          if (!matches) continue;
          if (parseLen(decls.left) !== null) x = parseLen(decls.left);
          if (parseLen(decls.top) !== null) y = parseLen(decls.top);
          if (parseLen(decls.width) !== null) width = parseLen(decls.width);
          if (parseLen(decls.height) !== null) height = parseLen(decls.height);
          if (decls.translate && decls.translate !== 'none') {
            const parts = decls.translate.trim().split(/\s+/);
            tx = parseLen(parts[0]) ?? 0;
            ty = parseLen(parts[1]) ?? 0;
          }
          const bg = decls['background-color'] ?? decls.background;
          if (bg && bg !== 'transparent') fill = bg.replace(/\s*!important$/i, '').trim();
        }
        out.push({id:layerId, kind, name, text, rect:{x:x+tx, y:y+ty, width, height}, style:{fill}});
      }
      return out;
    }
    const fill = '#0b0908';
    const rects = [
      {x:18,y:32,width:1200,height:740}, {x:80,y:40,width:220,height:55},
      {x:80,y:120,width:180,height:44},
    ];
    const layer = (id,kind,name,rect,color) => ({
      id,kind,name,rect,rotation:0,visible:true,locked:false,
      text:kind==='box'?'':name,image:null,url:null,
      layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
      style:{fill:color,stroke:{color:null,width:0},radius:0,opacity:1,
        shadow:{x:0,y:0,blur:0,color:null},textStyle:{fontFamily:'system-ui',
          size:18,weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#ffffff',align:'left'}},
    });
    const seed = async (size,elements) => {
      const {project} = await native.call('get_workspace');
      return native.call('edit_project',{revision:project.revision,command:{
        type:'insert_elements',page_id:pageId,size_id:size,parent_id:null,index:0,elements,
      }});
    };
    await seed(sizeId,ids.map((id,i)=>layer(id,['box','text','button'][i],names[i],rects[i],[fill,null,'#3559a0'][i])));
    await seed(mobileId,[layer(mobileSentinel,'box','Original Phone art',
      {x:16,y:24,width:310,height:90},'#fa7711')]);
    const getVersions = async () => (await native.call('get_project_history',{projectId:a.id})).versions;
    const beginAtomic = async () => {
      // Saving drains earlier setup checkpoints before taking the baseline.
      const saved = await native.call('save_project_checked',{saveAs:false});
      assert.equal(saved.status,'saved');
      return {workspace:saved.workspace,versions:await getVersions()};
    };
    const assertAtomic = async (before, run) => {
      assert.equal(run.status,'applied',JSON.stringify(run));
      assert.equal(run.changed,true);
      const after = await native.call('get_workspace');
      assert.equal(after.project.revision,before.workspace.project.revision+1);
      assert.equal(after.history.position,before.workspace.history.position+1,'One editor Undo step');
      const previousIDs = new Set(before.versions.map(version=>version.id));
      const deadline = Date.now()+5000;
      let added;
      do {
        added = (await getVersions()).filter(version=>!previousIDs.has(version.id));
        if (!added.length) await wait(50);
      } while (!added.length && Date.now()<deadline);
      assert.equal(added.length,1,'One durable checkpoint for the entire request');
      assert.equal(added[0].label,'AI inline edit');
      assert.equal(added[0].parent,before.versions[0].id);
      return after.project;
    };
    const lastTool = body => {
      const last = body.messages.filter(message => message.role === 'tool').at(-1);
      return JSON.parse(last?.content ?? '{}');
    };
    const okTool = body => {
      const result = lastTool(body);
      assert.equal(result.ok,true,JSON.stringify(result));
      return result;
    };
    const onePreview = (projectLayout = sizeId) => ({name:'get_canvas',args:{pageId,sizeId:projectLayout}});

    // Hold a real provider request while the editor's normal edit RPCs run.
    // The lock must leave the artwork and unrelated actions intact.
    {
      const layerAt = (state, layerId) => layoutLayers(editedLayout(state.project)).find(layer=>layer.id===layerId);
      const original = await native.call('get_workspace');
      const oldButton = layerAt(original, buttonId);
      const manualButton = {...oldButton.rect,x:oldButton.rect.x+6};
      const updateRect = (layerId, beforeRect, afterRect) => ({
        type:'place_document_layers',page_id:pageId,size_id:sizeId,
        placements:[{id:layerId,before:beforeRect,after:afterRect}],
      });
      const editAt = (state, command, error) => native.call('edit_project',{revision:state.project.revision,command},error);
      const prior = await editAt(original,updateRect(buttonId,oldButton.rect,manualButton));
      const entered = Promise.withResolvers();
      const release = Promise.withResolvers();
      const aiX = manualButton.x + 12;
      select = [{name:'update_layer',args:{elementId:buttonId,x:aiX},pause() {
        entered.resolve();
        return release.promise;
      }},onePreview(),{}];
      const held = await native.call('start_inline_edit',{
        ...base,elementIds:[buttonId],areaRect:manualButton,generationMode:'element',prompt:`Move this button to x=${aiX}.`,
      });
      let beforeRequest;
      try {
        await Promise.race([entered.promise,wait(10000,null,{ref:false}).then(()=>{throw Error('Provider never reached the hold');})]);
        const lockedError = /AI is editing this layer/i;
        await native.call('edit_project_delta',{projectId:a.id,revision:prior.project.revision,
          command:updateRect(buttonId,manualButton,{...manualButton,x:310})},lockedError);
        await native.call('undo_project_delta',{projectId:a.id,revision:prior.project.revision},lockedError);
        await editAt(prior,{type:'remove_document_layers',page_id:pageId,size_id:sizeId,ids:[buttonId]},lockedError);
        assert.deepEqual((await native.call('get_inline_edit',{projectId:a.id})).lockedElementIds,[buttonId]);
        assert.deepEqual((await native.call('get_workspace')).project,prior.project,
          'Rejected writes must leave the live button and project untouched');

        const unrelated = layerAt(prior,id);
        const nudge = state => {
          const cur = layerAt(state,id).rect;
          return editAt(state,{
            type:'edit_batch',nudge:true,commands:[{
              type:'place_document_layers',page_id:pageId,size_id:sizeId,
              placements:[{id,before:cur,after:{...cur,x:cur.x+1}}],
            }],
          });
        };
        const afterNudges = await nudge(await nudge(prior));
        assert.equal(layerAt(afterNudges,id).rect.x,unrelated.rect.x+2);
        assert.equal(afterNudges.history.position,prior.history.position+1,'Two nearby nudges are one edit');
        beforeRequest = await beginAtomic();
      } finally {
        release.resolve();
      }
      const completed = await complete(held);
      assert.equal(completed.lockedElementIds,undefined,'Successful completion releases the lock');
      const moved = await assertAtomic(beforeRequest,completed);
      assert.equal(layerAt({project:moved},buttonId).rect.x,aiX);
      const movedThreadId = (await list()).jobs[0].jobId;
      const movedRecord = JSON.parse(await readFile(
        join(data,a.id,'inline-requests',movedThreadId+'.json'),'utf8'));
      assert.deepEqual(movedRecord.changes.layers.map(({id:changedId,change})=>({id:changedId,change})),
        [{id:buttonId,change:'changed'}],'The persisted receipt excludes concurrent manual edits');

      const afterUndo = await native.call('undo_project');
      assert.deepEqual(afterUndo.project.pages,beforeRequest.workspace.project.pages,
        'One Undo keeps the manual button change and the two unrelated nudges');
      const beforeNudges = await native.call('undo_project');
      assert.deepEqual(beforeNudges.project.pages,prior.project.pages,'One separate Undo reverses both nudges');
      assert.deepEqual((await native.call('undo_project')).project.pages,original.project.pages);

      const cancelling = Promise.withResolvers();
      const unblock = Promise.withResolvers();
      select = [{pause() { cancelling.resolve(); return unblock.promise; }}];
      const cancelRun = await native.call('start_inline_edit',{
        ...base,elementIds:[buttonId],generationMode:'element',prompt:'Move this button.',
      });
      try {
        await Promise.race([cancelling.promise,wait(10000,null,{ref:false}).then(()=>{throw Error('Provider did not pause for cancellation');})]);
        const cancelled = await native.call('cancel_inline_edit',{projectId:a.id});
        assert.equal(cancelled.runId,cancelRun.runId);
        assert.equal(cancelled.status,'cancelled');
        assert.equal(cancelled.lockedElementIds,undefined);
        const live = await native.call('get_workspace');
        const changed = await editAt(live,updateRect(buttonId,layerAt(live,buttonId).rect,manualButton));
        assert.deepEqual(layerAt(changed,buttonId).rect,manualButton,'Cancellation unlocks immediately');
        await native.call('undo_project');
      } finally {
        unblock.resolve();
      }
      const discovered = Promise.withResolvers();
      const finishDiscovered = Promise.withResolvers();
      select = [
        {name:'update_layer',args:{elementId:other,text:'Staged headline'}},
        {pause() { discovered.resolve(); return finishDiscovered.promise; }},
      ];
      const noSelection = await native.call('start_inline_edit',{
        ...base,prompt:'Change the foreground heading.',
      });
      assert.equal(noSelection.lockedElementIds,undefined,'A layout request does not preemptively lock every layer');
      try {
        await Promise.race([discovered.promise,wait(10000,null,{ref:false}).then(()=>{throw Error('Provider did not stage the discovered target');})]);
        assert.deepEqual((await native.call('get_inline_edit',{projectId:a.id})).lockedElementIds,[other]);
        const live = await native.call('get_workspace');
        await editAt(live,{type:'update_elements',page_id:pageId,patches:[{id:other,size_id:sizeId,text:'Manual headline'}]},/AI is editing this (layer|page)/i);
        assert.equal((await native.call('cancel_inline_edit',{projectId:a.id})).status,'cancelled');
      } finally {
        finishDiscovered.resolve();
      }
      console.log('The selected button stayed visible and locked while the request ran. Other nudges and Undo stayed independent; completion and cancellation released the lock.');
    }

    const beforeButton = await beginAtomic();
    select = [
      {name:'update_layer',args:{fill:'#cc2020'}},
      {name:'update_layer',args:{elementId:mobileSentinel,fill:'#ff0000'},check(body) {
        assert.equal(okTool(body).elementId,buttonId,'One selected layer is the default target');
        assert.ok(!body.tools.some(tool=>tool.function.name==='adapt_layout'),
          'Only an explicit adaptation makes another layout writable');
      }},
      {name:'patch_code',args:{pageId,sizeId:mobileId,css:'body{background:red}'},check(body) {
        assert.match(lastTool(body).error,/not found in this layout|another layout/i);
      }},
      {...onePreview(),check(body) {
        assert.match(lastTool(body).error,/only its assigned layout/i);
      }},
      {},
    ];
    const buttonRun = await complete(await native.call('start_inline_edit',{
      ...base,elementIds:[buttonId],prompt:'Make this button red.',
    }));
    const afterButton = await assertAtomic(beforeButton,buttonRun);
    const selectedButton = layoutLayers(editedLayout(afterButton)).find(element=>element.id===buttonId);
    const beforeButtonLayout = editedLayout(beforeButton.workspace.project);
    const originalButton = layoutLayers(beforeButtonLayout).find(element=>element.id===buttonId);
    assert.deepEqual(selectedButton,{...originalButton,style:{...originalButton.style,fill:'#cc2020'}});
    assert.deepEqual(layoutLayers(editedLayout(afterButton)).filter(element=>element.id!==buttonId),
      layoutLayers(beforeButtonLayout).filter(element=>element.id!==buttonId));
    assert.deepEqual(mobileLayout(afterButton),mobileLayout(beforeButton.workspace.project));
    console.log('A selected semantic button was recolored in place; two unrequested Mobile writes were rejected.');

    // Test a structural request on model-backed artwork so the layer order is authoritative.
    const beforeRedesign = await beginAtomic();
    select = [
      {name:'update_layer',args:{elementId:other,text:'Redesigned heading'},check(body) {
        assert.match(body.messages[0].content,/Selection is context, not a write lock/);
      }},
      {name:'reorder_layer',args:{elementId:other,index:0},check(body) {
        assert.equal(okTool(body).elementId,other,'A redesign may edit an unselected layer in the same layout');
      }},
      {...onePreview(),check(body) { assert.equal(okTool(body).changed,true); }},
      {},
    ];
    const redesignedRun = await complete(await native.call('start_inline_edit',{
      ...base,elementIds:[buttonId],prompt:'Redesign this page. Rename the heading and place it behind the existing artwork.',
    }));
    const redesigned = await assertAtomic(beforeRedesign,redesignedRun);
    assert.deepEqual(layoutLayers(editedLayout(redesigned)).map(element=>element.id),[other,id,buttonId]);
    assert.equal(layoutLayers(editedLayout(redesigned))[0].text,'Redesigned heading');
    const redesignRecord = await native.call('get_request_history_entry',{
      projectId:a.id, requestId:(await list()).jobs[0].jobId, source:'inline',
    });
    assert.deepEqual(redesignRecord.elementIds,[buttonId],'Original target is retained for Reply');
    assert.deepEqual(redesignRecord.changes.layers.map(({id,sizeId,change})=>({id,sizeId,change})),
      [{id:other,sizeId,change:'changed'}], 'History reports the moved and edited layer, not the original selection or shifted siblings');

    assert.deepEqual(mobileLayout(redesigned),mobileLayout(beforeRedesign.workspace.project));
    const undone = await native.call('undo_project');
    assert.equal(undone.history.position,beforeRedesign.workspace.history.position);
    assert.deepEqual(undone.project.pages,beforeRedesign.workspace.project.pages,
      'One Undo restores both text and layer stacking, with no Mobile changes');
    console.log('A selected-layer redesign changed another layer and reordered it; one Undo reverted both changes.');

    const design = editedLayout(undone.project);
    const css = `[data-d="${id}"]::before{content:"";position:absolute;inset:0;background-image:linear-gradient(transparent,#ffffff);animation:griddrift 1s infinite linear}@keyframes griddrift{to{transform:translateY(-20px)}}`;
    select = [
      {name:'patch_css',args:{pageId,appendCss:css},check(body) {
        const parts = body.messages.at(-1).content;
        const context = parts.find(part => part.type==='text'
          && part.text.includes('Selected target bounds (page-local px):'));
        assert.ok(context,'Turn 0 carries the actual selected bounds');
        const selected = JSON.parse(context.text.split('Selected target bounds (page-local px):\n')[1].split('\n')[0]);
        assert.deepEqual(selected,[{id,pageId,sizeId,name:names[0],tag:'div',locked:false,...rects[0]}]);
        assert.ok(turnZeroHasArea(body.messages),'Area and selection bounds can coexist');
      }},
      onePreview(),
      {},
    ];
    const normalRequestCount = requests.length;
    const edited = await complete(await native.call('start_inline_edit',{
      ...base,areaRect,elementIds:[id],prompt:'Animate a grid on the selected background, keeping its fill.',
    }));
    assert.equal(edited.changed,true,JSON.stringify(edited));
    assert.equal(requests.length-normalRequestCount,3,'One patch, one preview, one finish');
    const afterProject = (await native.call('get_workspace')).project;
    const after = editedLayout(afterProject);
    assert.deepEqual(layoutLayers(after),layoutLayers(design));
    assert.equal(afterProject.pages[0].background,undone.project.pages[0].background);
    assert.ok(after.code.css.includes(css),'The original layer receives the effect');
    const cssRecord = await native.call('get_request_history_entry',{
      projectId:a.id, requestId:(await list()).jobs[0].jobId, source:'inline',
    });
    assert.equal(cssRecord.changes.pageCode,true);
    assert.deepEqual(cssRecord.changes.layers.map(({id:changedId,change})=>({id:changedId,change})),
      [{id,change:'changed'}],'The accepted pseudo-element rule identifies the owning layer');

    assert.match(after.code.html,new RegExp(`data-d="${id}"`));

    // Add a visible layer behind the selected card. Both code-patch tools
    // target the existing hook returned by the single insertion.
    let markerId;
    const markerRect = {x:64,y:110,width:218,height:65};
    const beforeAdd = await beginAtomic();
    select = [
      // Reproduce a model returning origin coordinates despite Turn 0.
      {name:'add_layer',args:{pageId,kind:'box',name:'Animated card backdrop',behind:true,...markerRect,x:0,y:0}},
      {name:'patch_css',check(body) {
        const result = okTool(body);
        markerId = result.elementId;
        assert.ok(markerId && !ids.includes(markerId),'The fixture receives a newly created ID');
        assert.equal(result.requiresHtml,false);
        assert.equal(result.placementAdjusted,true);
        assert.deepEqual(result.rect,markerRect);
        this.args = {pageId,selectorId:markerId,
          declarations:{animation:'card-backdrop-drift 1s infinite'},
          appendCss:'@keyframes card-backdrop-drift{to{transform:translateY(-12px)}}'};
      }},
      {name:'patch_code',check(body) {
        assert.equal(okTool(body).changed,true);
        this.args = {pageId,
          css:{selectorId:markerId,declarations:{'background-color':'#c0008d','z-index':'1'},
            appendCss:`[data-d="${buttonId}"]{z-index:2}`}};
      }},
      {name:'get_canvas',args:{pageId},check(body) {
        assert.equal(okTool(body).changed,true);
      }},
      {check(body) {
        assert.ok(body.messages.at(-1).content.some(part=>part.type==='image_url'),
          'The separate backdrop and styles reach the browser preview');
      }},
    ];
    const newLayerRun = await complete(await native.call('start_inline_edit',{
      ...base,areaRect:markerRect,elementIds:[buttonId],prompt:'Add a separate animated background behind this card.',
    }));
    const addProject = await assertAtomic(beforeAdd,newLayerRun);
    assert.deepEqual(newLayerRun.elementIds,[buttonId,markerId]);
    const newLayer = editedLayout(addProject);
    assert.deepEqual(layoutLayers(newLayer).slice(1),layoutLayers(after));
    assert.equal(layoutLayers(newLayer)[0].id,markerId);
    assert.deepEqual(layoutLayers(newLayer)[0].rect,markerRect);
    assert.match(newLayer.code.html,new RegExp(`data-d="${markerId}"`));
    assert.ok(newLayer.code.css.includes('@keyframes card-backdrop-drift'));
    const markerRule = newLayer.code.css.split(`[data-d="${markerId}"] {`).at(-1).split('}')[0];
    assert.match(markerRule,/animation:\s*card-backdrop-drift 1s infinite/);
    assert.match(markerRule,/background-color:\s*#c0008d/);
    assert.match(markerRule,/z-index:\s*1/);
    assert.ok(newLayer.code.css.includes(`[data-d="${buttonId}"]{z-index:2}`));
    assert.deepEqual(mobileLayout(addProject),mobileLayout(beforeAdd.workspace.project));
    const exportPage = async (project, name) => {
      const destination = join(evidence,name);
      await mkdir(destination);
      const exported = await native.call('prepare_export',{projectId:a.id,revision:project.revision,
        destination,pageIds:[],preview:false,buildBehaviours:false});
      assert.equal(exported.status,'ready',JSON.stringify(exported));
      return join(exported.result.path,'index.html');
    };
    const desktopWidth = newLayer.width;
    const paintedRect = await readExportedLayerBox(evidence,await exportPage(addProject,'anchored-export'),desktopWidth,markerId);
    assert.deepEqual(paintedRect,markerRect,'Actual browser border box matches the request after the model proposed (0,0)');
    console.log('An offset request corrected origin coordinates in the editable layer and browser output, in one checkpoint.');

    const batchStart = requests.length;
    const batchBefore = (await native.call('get_workspace')).project;
    const batchCss = '.batch-fixture{color:rgb(5,15,25)}';
    const batchJs = `document.querySelector('[data-d="${buttonId}"]').onclick = () => {
      const link = document.createElement('a');
      link.href = 'data:text/plain,Design%20sample';
      link.download = 'sample.txt';
      link.click();
    };`;
    let reviewedBatch = false;
    select = [{
      name:'patch_code',args:{pageId,
        html:{replace:{find:'>Foreground heading<',replaceWith:'>Batched heading<'}},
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
      ...base,prompt:'Update the heading and stylesheet and make the button download sample.txt containing Design sample.',
    }));
    assert.equal(requests.length-batchStart,3,'One mutation, one browser check, one finish');
    assert.equal(batched.status,'applied',JSON.stringify(batched));
    assert.ok(reviewedBatch,'The combined edit was rendered before finishing');
    const batchAfter = (await native.call('get_workspace')).project;
    assert.equal(batchAfter.revision,batchBefore.revision+1);
    assert.match(editedLayout(batchAfter).code.html,/Batched heading/);
    assert.ok(editedLayout(batchAfter).code.css.includes(batchCss));
    await verifyDownload(evidence,await exportPage(batchAfter,'download-export'),desktopWidth,buttonId);
    console.log('Clicking the exported button saved sample.txt with the expected bytes.');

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

    const beforeAdapt = await beginAtomic();
    const sourceLayout = editedLayout(beforeAdapt.workspace.project);
    const sourceBytes = Buffer.from(JSON.stringify(sourceLayout));
    const sourceIds = new Set(layoutLayers(sourceLayout).map(element=>element.id));
    const beforeAmbiguous = requests.length;
    const ambiguous = await native.call('start_inline_edit',{
      ...base,elementIds:[buttonId],prompt:'Could you adapt Desktop to Mobile or Tablet?',
    });
    assert.equal(ambiguous.status,'failed');
    assert.match(ambiguous.error,/one destination|name.*layout|which layout/i);
    assert.equal(requests.length,beforeAmbiguous,'Do not contact the provider with an unclear destination');
    assert.deepEqual((await native.call('get_workspace')).project,beforeAdapt.workspace.project);
    let adaptedButtonId;
    select = [
      {name:'adapt_layout',args:{},check(body) {
        assert.ok(body.tools.some(tool=>tool.function.name==='adapt_layout'));
        const input = body.messages.at(-1).content;
        const layoutNote = input.find(part=>part.type==='text' && part.text.startsWith('Explicit adaptation:'));
        assert.ok(layoutNote.text.includes(sizeId) && layoutNote.text.includes(mobileId));
        assert.match(layoutNote.text,/read-only/);
        const summary = input.find(part=>part.type==='text' && part.text.startsWith('Current canvas state:'));
        const draft = JSON.parse(summary.text.split('\n')[1]).pages[0];
        assert.equal(draft.sizeId,mobileId);
        assert.equal(draft.width,390);
        adaptedButtonId = draft.layers.find(element=>element.name===names[2] || element.text===names[2] || element.kind==='button').id;
        assert.ok(adaptedButtonId && !sourceIds.has(adaptedButtonId));
      }},
      {name:'patch_code',args:{pageId,sizeId,css:'body{background:red}'},check(body) {
        assert.deepEqual(okTool(body),{ok:true,changed:true,pageId,sizeId:mobileId});
      }},
      {name:'patch_code',check(body) {
        assert.match(lastTool(body).error,/only its assigned layout/i,'Even explicit adaptation cannot write the source');
        this.args = {pageId,sizeId:mobileId,css:{
          selectorId:adaptedButtonId,declarations:{left:'24px',width:'140px'},
        }};
      }},
      {...onePreview(mobileId),check(body) { assert.equal(okTool(body).changed,true); }},
      {check(body) {
        assert.ok(body.messages.at(-1).content.some(part=>part.type==='image_url'),
          'Verify the adapted destination in the browser');
      }},
    ];
    const startedAdaptation = await native.call('start_inline_edit',{
      ...base,elementIds:[buttonId],prompt:'Could you please adapt Desktop design to Mobile and tighten the button spacing?',
    });
    assert.match(startedAdaptation.destinationLabel,/ · Phone$/,'Name the actual destination before the first edit');
    const adaptedRun = await complete(startedAdaptation);
    const adaptedProject = await assertAtomic(beforeAdapt,adaptedRun);
    assert.equal(adaptedRun.sizeId,mobileId);
    assert.deepEqual(Buffer.from(JSON.stringify(editedLayout(adaptedProject))),sourceBytes,
      'Desktop layers and code remain byte-identical after adapting Mobile');
    const phone = mobileLayout(adaptedProject);
    assert.equal(phone.width,390);
    assert.equal(layoutLayers(phone).length,layoutLayers(sourceLayout).length);
    assert.ok(layoutLayers(phone).every(element=>!sourceIds.has(element.id) && element.id!==mobileSentinel));
    assert.ok(layoutLayers(phone).some(element=>element.id===adaptedButtonId && element.kind==='button'));
    assert.match(phone.code.html,new RegExp(`data-d="${adaptedButtonId}"`));
    assert.doesNotMatch(phone.code.html,new RegExp(`data-d="${buttonId}"`));
    const phoneRule = phone.code.css.split(`[data-d="${adaptedButtonId}"] {`).at(-1).split('}')[0];
    assert.match(phoneRule,/left:\s*24px/);
    assert.match(phoneRule,/width:\s*140px/);
    const adaptedUndo = await native.call('undo_project');
    assert.deepEqual(adaptedUndo.project.pages,beforeAdapt.workspace.project.pages,
      'One Undo restores the Mobile sentinel and leaves Desktop intact');
    console.log('An explicit adaptation remapped Desktop HTML and layers into Mobile, left Desktop byte-identical, and was undone in one step.');

    await selectModel(textOnlyModel);
    select = [{check(body) {
      const input = body.messages.at(-1).content;
      assert.ok(!input.some(part=>part.type==='image_url'),'Known text-only models receive no screenshot');
      assert.ok(input.some(part=>part.type==='text' && part.text.includes('Batched heading')),
        'Text-only models still receive current page code');
    }}];
    await complete(await native.call('start_inline_edit',{...base,prompt:'Summarize the heading.'}));
    await selectModel('local-model');

    const beforeScope = (await native.call('get_workspace')).project;
    const browserCheckEntered = Promise.withResolvers();
    const releaseBrowserCheck = Promise.withResolvers();
    select = [
      {name:'update_layer',args:{elementId:other,text:'Out-of-scope write'}},
      {name:'patch_css',args:{pageId,selectorId:markerId,declarations:{left:'71px',top:'112px'}},
        check(body) {
          assert.match(lastTool(body).error,/Element Request|targeted element|only/i,
            'Element Request blocks editing an unselected sibling');
        },
        pause() { browserCheckEntered.resolve(); return releaseBrowserCheck.promise; }},
      onePreview(),
      {confirmation:'Moved it within the outline.'},
    ];
    const checkingPlacement = await native.call('start_inline_edit',{
      ...base,areaRect:markerRect,elementIds:[markerId],generationMode:'element',prompt:'Adjust this backdrop within the drawn area.',
    });
    const manualName = 'Manual heading name during browser verification';
    try {
      await Promise.race([browserCheckEntered.promise,wait(10000,null,{ref:false}).then(()=>{throw Error('Authored request did not pause');})]);
      await native.call('edit_project',{revision:beforeScope.revision,command:{
        type:'update_elements',page_id:pageId,patches:[{id:other,size_id:sizeId,name:manualName}],
      }});
    } finally {
      releaseBrowserCheck.resolve();
    }
    const correctedPlacement = await complete(checkingPlacement);
    assert.equal(correctedPlacement.status,'applied',JSON.stringify(correctedPlacement));
    const afterCorrection = (await native.call('get_workspace')).project;
    assert.equal(afterCorrection.revision,beforeScope.revision+2,
      'The manual change and scoped draft each apply once without clobbering each other');
    assert.equal(layoutLayers(editedLayout(afterCorrection)).find(layer=>layer.id===other).name,manualName,
      'Scoped merge preserves the concurrent manual edit on an unlocked sibling');

    const stillHere = await complete(await native.call('start_inline_edit',{
      ...base,areaRect:markerRect,prompt:'Add a label.',
    }));
    assert.equal(stillHere.status,'message');
    assert.equal(stillHere.changed,false);
    assert.deepEqual((await native.call('get_workspace')).project,afterCorrection);

    select = [{name:'remove_layer',args:{elementId:mobileSentinel}},onePreview(mobileId),{}];
    const deleted = await complete(await native.call('start_inline_edit',{
      ...base,sizeId:mobileId,areaRect,elementIds:[mobileSentinel],prompt:'Delete this old block.',
    }));
    assert.equal(deleted.status,'applied',JSON.stringify(deleted));
    const record = {projectId:a.id,requestId:(await list()).jobs[0].jobId,source:'inline'};
    assert.deepEqual((await native.call('get_request_history_entry',record)).elementIds,[mobileSentinel],
      'History still records the actual original target');
    select = [{confirmation:'Which label would you like?',check(body) {
      assert.ok(turnZeroHasArea(body.messages),'Reply keeps the same area even after target deletion');
      assert.ok(!JSON.stringify(body.messages.at(-1).content).includes(mobileSentinel),
        'The deleted element is not suggested as an editable target');
    }}];
    const continued = await complete(await native.call('reply_to_request_history_entry',{
      ...record,prompt:'Put a new label in the same area.',
    }));
    assert.deepEqual([continued.status,continued.sizeId,continued.areaRect],['message',mobileId,areaRect]);
    console.log('Element scope enforcement, concurrent sibling edits, and History area reply after target deletion passed.');

    let owned = await native.call('new_untitled_project',{template:'website',appearance:'light'});
    const ownerId = owned.requestOwner;
    const targetPage = owned.project.pages[0];
    const elementId = randomUUID();
    const projectId = owned.project.id;
    const draftArgs = {projectId, elementId, ownerId};
    const draftValue = {text:'Main draft',size:targetPage.sizes[0].id,offset:[10,0]};
    const draftKey = `${draftValue.size}/${elementId}`;
    const secondDraft = {text:'Independent layout draft',size:targetPage.sizes.at(-1).id,offset:[0,20]};
    const secondKey = `${secondDraft.size}/${elementId}`;
    assert.notEqual(draftKey,secondKey);
    await native.call('set_element_request_draft',{...draftArgs,value:draftValue});
    await native.call('set_element_request_draft',{...draftArgs,value:secondDraft});
    assert.deepEqual(await native.call('get_element_request_drafts',{projectId,ownerId}),{
      [draftKey]:draftValue,[secondKey]:secondDraft,
    });
    await native.call('set_element_request_draft',{...draftArgs,value:{...secondDraft,text:'',offset:null}});
    assert.deepEqual(await native.call('get_element_request_drafts',{projectId,ownerId}),{[draftKey]:draftValue});
    const ownedPath = join(evidence,'draft-ownership.desegnos');
    const copiedPath = join(evidence,'draft-ownership-copy.desegnos');
    const firstSave = await native.call('save_untitled_project',{name:'Draft ownership fixture',path:ownedPath});
    assert.equal(firstSave.status,'saved');
    assert.equal(firstSave.workspace.requestOwner,ownerId,'First save must keep unsent drafts and saved replies');
    assert.deepEqual((await native.call('get_element_request_drafts',{projectId,ownerId}))[draftKey],draftValue);
    const mainRun = await complete(await native.call('start_inline_edit',{
      projectId,pageId:targetPage.id,sizeId:draftValue.size,expectedOwner:ownerId,
      prompt:'Explain the Main draft without changes.',
    }));
    assert.equal(mainRun.status,'message');
    const mainRecord = {projectId,requestId:mainRun.runId,source:'inline'};
    const beforeRefusal = requests.length;
    owned = await native.call('create_alternative',{name:'Alternative fixture'});
    const alternativeOwner = owned.requestOwner;
    assert.notEqual(alternativeOwner,ownerId);
    assert.deepEqual(await native.call('get_element_request_drafts',{projectId}),{});
    await native.call('set_element_request_draft',{...draftArgs,value:draftValue},/alternative changed/i);
    assert.equal(await native.call('get_inline_edit',{projectId}),null);
    assert.ok(!(await native.call('list_generations',{projectId})).jobs.some(job=>job.jobId===mainRun.runId));
    await native.call('reply_to_request_history_entry',{...mainRecord,prompt:'Wrong alternative.'},/another project file or alternative/i);
    assert.equal(requests.length,beforeRefusal,'Reject another alternative before contacting the provider');
    const otherDraft = {...draftValue,text:'Alternative draft'};
    await native.call('set_element_request_draft',{
      ...draftArgs,ownerId:alternativeOwner,value:otherDraft
    });
    owned = await native.call('rename_alternative',{from:'Alternative fixture',to:'Renamed fixture'});
    assert.equal(owned.requestOwner,alternativeOwner);
    assert.deepEqual((await native.call('get_element_request_drafts',{projectId}))[draftKey],otherDraft);
    owned = await native.call('switch_alternative',{branch:'Main'});
    assert.equal(owned.requestOwner,ownerId);
    assert.deepEqual((await native.call('get_element_request_drafts',{projectId}))[draftKey],draftValue);
    await native.call('delete_alternative',{name:'Renamed fixture'});
    owned = await native.call('create_alternative',{name:'Renamed fixture'});
    assert.notEqual(owned.requestOwner,alternativeOwner,'Reusing a deleted name cannot restore its draft owner');
    assert.deepEqual(await native.call('get_element_request_drafts',{projectId}),{});
    await native.call('switch_alternative',{branch:'Main'});
    await native.call('close_project',{projectId,discard:false});
    await copyFile(ownedPath,copiedPath);
    owned = await native.call('open_project',{path:copiedPath});
    assert.equal(owned.project.id,projectId);
    assert.notEqual(owned.requestOwner,ownerId);
    assert.deepEqual(await native.call('get_element_request_drafts',{projectId}),{});
    await native.call('reply_to_request_history_entry',{...mainRecord,prompt:'Wrong file.'},/another project file or alternative/i);
    assert.equal(requests.length,beforeRefusal,'Reject the copied file before contacting the provider');
    await native.call('close_project',{projectId,discard:false});
    owned = await native.call('open_project',{path:ownedPath});
    assert.equal(owned.requestOwner,ownerId);
    assert.deepEqual((await native.call('get_element_request_drafts',{projectId}))[draftKey],draftValue);
    const goodReply = await complete(await native.call('reply_to_request_history_entry',{
      ...mainRecord,prompt:'Continue in the owning file.',
    }));
    assert.equal(goodReply.status,'message');
    assert.equal(requests.length,beforeRefusal+1);
    console.log('Request drafts and History replies stay with their exact file and alternative, including after first save, rename, and close/reopen.');

    // DES-316..DES-319: verify unblocked inline web/image tools and SSE whitespace-refusal normalization.
    await selectModel('local-model');
    await native.call('set_web_search_settings',{preferences:{provider:'searxng',searxngUrl:searxUrl}});
    select = [
      {
        toolCalls: [
          {id:'sw_1',type:'function',function:{name:'search_web',arguments:JSON.stringify({query:'St. Louis museum & Bluetooth 5.4 hours'})}},
          {id:'wr_1',type:'function',function:{name:'inspect_website_reference',arguments:JSON.stringify({url:'http://127.0.0.1/private-admin'})}},
        ],
        check(body) {
          const toolNames = (body.tools ?? []).map(t => t.function.name);
          assert.ok(toolNames.includes('search_images'),'Vision model exposes search_images without CC0 prompt keywords');
          assert.ok(toolNames.includes('search_web'),'Configured SearXNG exposes search_web');
          assert.ok(toolNames.includes('inspect_website_reference'),'Inline edit exposes inspect_website_reference');
        },
      },
      {
        sse: [
          {choices:[{index:0,delta:{refusal:'  ',content:'Checked public hours.'},finish_reason:null}]},
          {choices:[{index:0,delta:{refusal:'\n'},finish_reason:'stop'}]},
          '[DONE]',
        ],
        check(body) {
          const wire = JSON.stringify(body.messages);
          assert.match(wire,/Untrusted web search data/);
          assert.match(wire,/HTTPS|https|public/i);
        },
      },
    ];
    const toolsReply = await complete(await native.call('start_inline_edit',{
      projectId,pageId:targetPage.id,sizeId:draftValue.size,expectedOwner:ownerId,
      prompt:'Do not browse. Check St. Louis museum & Bluetooth 5.4 hours.',
    }));
    assert.equal(toolsReply.status,'message');
    assert.equal(toolsReply.finishReason,'stop');
    assert.ok(searxQueries.includes('St. Louis museum & Bluetooth 5.4 hours'));
    const toolsHistory = await native.call('get_request_history_entry',{
      projectId,requestId:(await native.call('list_generations',{projectId})).jobs[0].jobId,source:'inline',
    });
    assert.equal(toolsHistory.finishReason,'stop');
    console.log('Unblocked inline web/image tools, SSRF refusal, SSE whitespace refusal normalization, and persisted finishReason passed.');

  } finally {
    await native.stop();
    await new Promise(resolve => searxServer.close(resolve));
    await new Promise(resolve => server.close(resolve));
  }
}
