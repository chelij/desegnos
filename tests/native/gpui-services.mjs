import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {createInterface} from 'node:readline';
import {mkdir,mkdtemp,readFile,writeFile,rm} from 'node:fs/promises';
import {randomUUID} from 'node:crypto';
import {resolve,join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
import {createPrivateXdg,desktopState,checkDesktop,stopGroup,exit as childExit} from '../../scripts/native-guard.mjs';
import {resolveXvfbRun,resolveDbusRunSession,xvfbEnvironment} from '../../scripts/xvfb.mjs';
import {startExportOwnershipFixture,verifyExportOwnership} from './gpui-export-ownership.mjs';
import {startGenerationOwnershipFixture,verifyGenerationOwnership} from './gpui-generation-ownership.mjs';
import {verifyFileOwnership} from './gpui-file-ownership.mjs';
import {verifyIndependentLayouts} from './gpui-independent-layouts.mjs';
const root=fileURLToPath(new URL('../../',import.meta.url));
if(!process.argv.includes('--isolated')){
 const evidence=await mkdtemp(join(root,'test-results/gpui-services-')),scratch=join(evidence,'session');await mkdir(scratch);const before=await desktopState();const env=xvfbEnvironment({...process.env,GPUI_SERVICE_EVIDENCE:evidence,DESEGNOS_DESKTOP_DISPLAY:process.env.DISPLAY??'',WEBKIT_DISABLE_DMABUF_RENDERER:'1'});await createPrivateXdg(scratch,env);env.DESEGNOS_DATA_DIR=join(scratch,"app-data");
 if(process.argv.includes('--independent-layouts')) env.GPUI_SERVICE_LAYOUTS='1';
 if(process.argv.includes('--file-ownership')) env.GPUI_SERVICE_FILE_OWNERSHIP='1';
 if(process.argv.includes('--generation-ownership')) env.GPUI_SERVICE_GENERATION_OWNERSHIP='1';
 if(process.argv.includes('--export-ownership')) env.GPUI_SERVICE_EXPORT_OWNERSHIP='1';
 const child=spawn(resolveXvfbRun(),['-d','-e',join(evidence,'xvfb.log'),'-s','-screen 0 1600x1100x24',resolveDbusRunSession(),'--','node',fileURLToPath(import.meta.url),'--isolated'],{cwd:root,env,stdio:'inherit',detached:true});
 let code;try{code=await childExit(child);}finally{await stopGroup(child.pid);await writeFile(join(evidence,'desktop-check.json'),JSON.stringify(await checkDesktop(before),null,2));}
 console.log(`Service evidence: ${evidence}`);process.exitCode=code;
}else{
 assert.match(process.env.DISPLAY,/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
 const folder=process.env.GPUI_SERVICE_EVIDENCE;
 const env={...process.env};delete env.FIRECRAWL_API_KEY;delete env.DESEGNOS_SEARXNG_URL;
 const exportFixture=process.env.GPUI_SERVICE_EXPORT_OWNERSHIP==='1' ? await startExportOwnershipFixture(process.env.DESEGNOS_DATA_DIR) : null;
 const generationFixture=process.env.GPUI_SERVICE_GENERATION_OWNERSHIP==='1' ? await startGenerationOwnershipFixture(process.env.DESEGNOS_DATA_DIR) : null;
 const child=spawn(join(root,'target/debug/desegnos'),['--gpui-backend'],{env,stdio:['pipe','pipe','inherit']});
 const pending=new Map();let serial=0;const lines=createInterface({input:child.stdout});lines.on('line',line=>{try{const value=JSON.parse(line);const done=pending.get(value.id);if(done){pending.delete(value.id);value.error?done.reject(value.error):done.resolve(value.value);}}catch{}});
 const call=(command,args={})=>new Promise((resolve,reject)=>{const id=++serial;const timer=setTimeout(()=>{pending.delete(id);reject(Error(`No response to ${command}`));},20000);pending.set(id,{resolve:v=>{clearTimeout(timer);resolve(v)},reject:e=>{clearTimeout(timer);reject(e)}});child.stdin.write(JSON.stringify({id,command,args})+'\n');});
 try{
  const status=await call('__status');assert.equal(status.editorWebviews,0);assert.equal(status.dataDirectory,process.env.DESEGNOS_DATA_DIR);
  let ordinaryResult;
  if (process.env.GPUI_SERVICE_FILE_OWNERSHIP==='1') {
    await verifyFileOwnership({call,folder});
  } else if (generationFixture) {
    await verifyGenerationOwnership({call,folder,fixture:generationFixture});
  } else if (exportFixture) {
    await verifyExportOwnership({call,folder,fixture:exportFixture});
  } else if (process.env.GPUI_SERVICE_LAYOUTS==='1') {
    await verifyIndependentLayouts({call,folder,root});
  } else {
  const originalSettings=await call('get_app_settings');assert.equal(originalSettings.editorTheme,'system');await call('set_editor_theme',{value:'dark'});await call('set_show_start_page',{value:false});const settings=await call('get_app_settings');assert.equal(settings.editorTheme,'dark');assert.equal(settings.showStartPage,false);await call('set_editor_theme',{value:'light'});const layout={dockWidth:340,codeWidth:550,propertiesHeight:400,propertiesCollapsed:true,layersCollapsed:false,panelWeights:{history:0.8,export:0.9,properties:1.6,layers:1.1},collapsedPanels:['export']};await call('set_editor_layout',{value:layout});assert.deepEqual((await call('get_app_settings')).editorLayout,layout);await assert.rejects(call('set_editor_layout',{value:{...layout,dockWidth:10000}}));await assert.rejects(call('set_editor_layout',{value:{...layout,codeWidth:10000}}));assert.deepEqual((await call('get_app_settings')).editorLayout,layout);
  assert.equal(originalSettings.editorUiScale,null,'Unconfigured interface size should follow the desktop');
  await call('set_editor_ui_scale',{value:125});
  const storedSettings=JSON.parse(await readFile(join(process.env.DESEGNOS_DATA_DIR,'project-settings.json'),'utf8'));
  assert.equal(storedSettings.editorUiScale,125);
  assert.equal(storedSettings.editorTheme,'light','Interface size must not replace other preferences');
  await assert.rejects(call('set_editor_ui_scale',{value:999}));
  assert.equal((await call('get_app_settings')).editorUiScale,125);
  await call('set_editor_ui_scale',{value:null});
  assert.equal((await call('get_app_settings')).editorUiScale,null);
  let searchSettings=await call('get_web_search_settings');
  assert.equal(searchSettings.preferences.provider,'automatic');
  assert.equal(searchSettings.automaticProvider,null);
  await assert.rejects(call('search_web_reference',{query:'unconfigured automatic',context:randomUUID()}),e=>/No web search provider is configured/i.test(e.message));
  await assert.rejects(call('set_web_search_settings',{preferences:{provider:'searxng',searxngUrl:'https://name:password@search.example'}}));
  await assert.rejects(call('set_web_search_settings',{preferences:{provider:'temporary'},key:'fixture-must-not-be-saved'}));
  let searchPath;
  const searchServer=createServer((request,response)=>{
    searchPath=request.url;
    response.setHeader('Content-Type','application/json');
    response.end(JSON.stringify({results:[{title:'Reference fixture',url:'https://example.com/design',content:'Local fixture result'}]}));
  });
  await new Promise(resolve=>searchServer.listen(0,'127.0.0.1',resolve));
  try {
    const searxngUrl='http://127.0.0.1:'+searchServer.address().port+'/s';
    searchSettings=await call('set_web_search_settings',{preferences:{provider:'searxng',searxngUrl}});
    assert.deepEqual(searchSettings.preferences,{provider:'searxng',searxngUrl});
    assert.deepEqual((await call('get_web_search_settings')).preferences,searchSettings.preferences);
    const storedSearch=await readFile(join(env.DESEGNOS_DATA_DIR,'project-settings.json'),'utf8');
    assert.deepEqual(JSON.parse(storedSearch).webSearch,searchSettings.preferences);
    assert.ok(!storedSearch.includes('fixture-must-not-be-saved'));
    const found=await call('search_web_reference',{query:'  reference query  ',context:randomUUID()});
    assert.equal(found.status,'results');
    assert.deepEqual(found.results,[{title:'Reference fixture',url:'https://example.com/design',snippet:'Local fixture result'}]);
    const url=new URL(searchPath,searxngUrl);
    assert.equal(url.pathname,'/s/search');
    assert.deepEqual(Object.fromEntries(url.searchParams),{q:'reference query',format:'json',categories:'general'});
  } finally {
    searchServer.closeAllConnections();
    await new Promise(resolve=>searchServer.close(resolve));
  }
  await assert.rejects(call('search_web_reference',{query:'do not fall back',context:randomUUID()}),e=>e.message==='Could not reach SearXNG.');
  await call('set_web_search_settings',{preferences:{provider:'temporary'}});
  assert.equal((await call('get_web_search_settings')).preferences.provider,'temporary');
  await assert.rejects(call('install_update',{version:'0.0.0'}));assert.equal((await call('__status')).editorWebviews,0);
  const initial=await call('get_workspace');assert.equal(initial.project,null);
  await mkdir(join(folder,'projects'));
  await call('set_project_location',{path:join(folder,'projects')});
  let view=await call('new_untitled_project',{template:'website',appearance:'light'});assert.equal(view.project.pages.length,1);
  const id=view.project.id;view=await call('edit_project',{revision:view.project.revision,command:{type:'rename_project',name:'GPUI service test'}});assert.equal(view.project.name,'GPUI service test');assert.ok(view.canUndo);
  view=await call('undo_project');assert.notEqual(view.project.name,'GPUI service test');view=await call('redo_project');assert.equal(view.project.name,'GPUI service test');
  const saved=await call('save_untitled_project',{name:'GPUI service test',path:join(folder,'service-test.desegnos')});assert.equal(saved.status,'saved');view=saved.workspace;assert.equal(view.dirty,false);await readFile(view.path);
  view=await call('edit_project',{revision:view.project.revision,command:{type:'rename_project',name:'GPUI service saved edit'}});const savedAgain=await call('save_project_checked',{saveAs:false});assert.equal(savedAgain.status,'saved');view=savedAgain.workspace;assert.equal(view.dirty,false);
  const preview=await call('prepare_export',{projectId:id,revision:view.project.revision,pageIds:[view.project.pages[0].id],preview:true});assert.equal(preview.status,'ready');assert.ok(preview.result.previewUrl);const page=await fetch(preview.result.previewUrl);assert.equal(page.status,200);assert.ok((await page.text()).includes('desegnos'));const exportJob=await call('get_export_job',{projectId:id});assert.equal(exportJob,null,'Temporary previews do not replace the saved export job');await call('close_preview');
  const history=await call('get_project_history');assert.ok(history);
  const recent=await call('get_recent_projects');assert.ok(recent.projects.some(p=>p.name==='GPUI service saved edit'));
  await assert.rejects(call('edit_project',{revision:view.project.revision-1,command:{type:'rename_project',name:'stale'}}));
  await assert.rejects(call('get_workspace_not_registered'));
  const latest=await call('get_workspace');assert.equal(latest.project.id,id);assert.equal(latest.project.name,'GPUI service saved edit');
  ordinaryResult={passed:true,projectId:id,checks:['workspace','new','edit','undo','redo','save','history','recent','stale edit rejection','unknown command rejection','clean shutdown','zero editor webviews','private data directory','save existing project','preview HTML','export job lookup','appearance persistence','validated dock layout persistence','interface size persistence and reset','web search provider persistence, validation, routing and no silent fallback']};
  }
  child.stdin.end(JSON.stringify({id:++serial,command:'__quit'})+'\n');assert.equal(await Promise.race([childExit(child),delay(10000).then(()=>{throw Error('Native host did not quit')})]),0);
  if (ordinaryResult) {
    await writeFile(join(folder,'result.json'),JSON.stringify(ordinaryResult,null,2));
    console.log('PASS: GPUI native service project flows');
  }
 }finally{lines.close();if(child.exitCode===null){child.stdin.end();child.kill('SIGTERM');}await exportFixture?.close();await generationFixture?.close();}
}
