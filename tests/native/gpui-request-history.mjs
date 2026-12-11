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
  const requests = [];
  let fail = false;
  let select = null;
  const server = createServer(async (req, res) => {
    res.setHeader('content-type','application/json');
    if (req.url === '/v1/models') {
      return res.end(JSON.stringify({data:[{id:'local-model'}]}));
    }
    if (req.url !== '/v1/chat/completions') return res.writeHead(404).end('{}');
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    requests.push(JSON.parse(Buffer.concat(chunks)).messages);
    if (fail) return res.writeHead(400).end(JSON.stringify({error:{message:'Fixture rejected this request'}}));
    if (select?.length) {
      const step = select.shift();
      if (step.error) {
        const last = requests.at(-1).filter(message => message.role === 'tool').at(-1);
        select.responses.push(JSON.parse(last?.content ?? '{}').error ?? '');
      }
      if (step.name) {
        const tool_calls = [{id:randomUUID(), type:'function', function:{
          name:step.name, arguments:JSON.stringify(step.args),
        }}];
        return res.end(JSON.stringify({choices:[{finish_reason:'tool_calls',
          message:{role:'assistant',content:null,tool_calls}}]}));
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
    const base = {projectId:a.id,pageId,sizeId};
    const older = await complete(await native.call('start_inline_edit',{...base,prompt:'Explain the cobalt layout.'}));
    assert.equal(older.status, 'message');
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
    const reply = await complete(await native.call('reply_to_request_history_entry',{
      ...chosen,prompt:'Keep the contrast.\nExplain the spacing.',
    }));
    assert.deepEqual([reply.pageId,reply.sizeId,reply.status],[pageId,sizeId,'message']);
    const wire = JSON.stringify(requests.at(-1));
    assert.match(wire, /cobalt layout/);
    assert.match(wire, /fixture answered/);
    assert.match(wire, /Explain the spacing/);
    assert.doesNotMatch(wire, /crimson title/);
    assert.equal((await list()).jobs[0].jobId,reply.runId);
    const saved = JSON.parse(await readFile(join(data,a.id,'inline-requests',reply.runId+'.json'),'utf8'));
    assert.equal(saved.history.at(-2).text,'Keep the contrast.\nExplain the spacing.');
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
    const rects = [{x:0,y:0,width:1200,height:740},{x:80,y:40,width:220,height:55}];
    const command = {type:'insert_elements',page_id:pageId,parent_id:null,index:0,
      elements:ids.map((id,i)=>({
        id, kind:i===0?'box':'text', name:names[i], rect:rects[i], rotation:0,
        visible:true, locked:false, text:i===0?'':names[i], image:null, url:null,
        layout:{kind:'free'}, children:[], meta:{requests:[],context:[]},
        style:{fill:i===0?fill:null,stroke:{color:null,width:0},radius:0,opacity:1,
          shadow:{x:0,y:0,blur:0,color:null},textStyle:{fontFamily:'system-ui',
            size:18,weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#ffffff',align:'left'}},
      }))};
    const seeded = (await native.call('edit_project',{revision:project.revision,command})).project;
    const design = seeded.pages[0];
    const [id,other] = ids;
    const css = `[data-d="${id}"]::before{content:"";position:absolute;inset:0;background-image:linear-gradient(transparent,#ffffff);animation:griddrift 1s infinite linear}@keyframes griddrift{to{transform:translateY(-20px)}}`;
    select = [
      {name:'update_layer',args:{elementId:other,text:'Should not change'}},
      {error:true,name:'patch_css',args:{pageId,appendCss:`.d-${id.replaceAll('-','')}{background:${fill}}`}},
      {error:true,name:'patch_css',args:{pageId,appendCss:css}},
      {name:'get_canvas',args:{pageId}},
      {},
    ];
    const responses = select.responses = [];
    const edited = await complete(await native.call('start_inline_edit',{
      ...base,elementIds:[id],prompt:'Animate a grid on the selected background, keeping its fill.',
    }));
    assert.equal(edited.changed,true,JSON.stringify(edited));
    assert.deepEqual(responses.map(s=>s.split('.')[0]),[
      'Edit a selected layer by its elementId','Leave the existing layer fill alone',
    ]);
    const after = (await native.call('get_workspace')).project.pages[0];
    assert.deepEqual(after.elements,design.elements);
    assert.equal(after.background,design.background);
    assert.ok(after.code.css.includes(css),'The original layer receives the effect');
    assert.match(after.code.html,new RegExp(`data-d="${id}"`));
    assert.doesNotMatch(after.code.css,new RegExp(`\\.d-${id.replaceAll('-','')}\\{background:`));
    console.log('Selected layer enforced by the backend: wrong layer and duplicated fill rejected, scoped animation applied.');

  } finally {
    await native.stop();
    await new Promise(resolve => server.close(resolve));
  }
}
