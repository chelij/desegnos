// Run on the guarded backend: node tests/native/gpui-services.mjs --independent-layouts
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {createHash,randomUUID} from 'node:crypto';
import {copyFile,mkdir,mkdtemp,readdir,readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {pathToFileURL} from 'node:url';
import {promisify} from 'node:util';
import {verifyResponsiveBreakpoints,verifyResponsiveNavigation} from './responsive-browser.mjs';

const exec = promisify(execFile);
const desktopPaint = '#a9452a', editedPaint = '#244ac3', tabletPaint = '#674ca8', mobilePaint = '#257d52';

function authored(elementId, name, color) {
  return {
    html:`<!doctype html><html><head><meta charset="utf-8"></head>
      <body><main id="shared-headline" data-d="${elementId}">${name}</main>
      <form id="contact" action="/thank-you"><input name="name" value="Fixture"><button>Send</button></form>
      <section id="faq" style="margin-top:1000px;height:650px">FAQ</section></body></html>`,
    css:`html,body{margin:0;width:100%;height:100%}#shared-headline[data-d="${elementId}"]{width:100%;height:100%;background:${color}}`,
    js:'window.startupRoute=[location.search,location.hash];',
  };
}

function layout(label, width, x, color) {
  const id = randomUUID();
  return {
    id:randomUUID(), label, width, height:500, x, y:0, kind:'page',
    elements:[{
      id, kind:'box', name:`${label} marker`, rect:{x:16,y:16,width:100,height:90},
      rotation:0, visible:true, locked:false, text:'', image:null, url:null,
      layout:{kind:'free'}, children:[], meta:{requests:[],context:[]},
      style:{fill:color,stroke:{color:null,width:0},radius:0,opacity:1,
        shadow:{x:0,y:0,blur:0,color:null},textStyle:{fontFamily:'system-ui',size:16,
          weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},
    }],
    code:authored(id,label,color),
  };
}

async function verifyBrowser(folder, entry, width, expected) {
  const height = 360;
  const shot = join(folder,`export-${width}.png`);
  const profile = await mkdtemp(join(folder,`browser-${width}-`));
  const chromium = process.env.DESEGNOS_CHROMIUM ?? 'chromium';
  const {stderr} = await exec(chromium, [
    '--headless','--no-first-run','--no-default-browser-check','--disable-background-networking',
    '--disable-component-update','--disable-sync','--disable-extensions','--disable-gpu','--hide-scrollbars',
    '--password-store=basic',
    '--force-device-scale-factor=1','--virtual-time-budget=1000',`--window-size=${width},${height}`,
    `--user-data-dir=${profile}`,`--screenshot=${shot}`,pathToFileURL(entry).href,
  ],{timeout:15000});
  await writeFile(join(folder,`browser-${width}.log`),stderr);
  const {stdout} = await exec('python3',['-c',`
from PIL import Image
import json,sys
im = Image.open(sys.argv[1]).convert('RGB')
print(json.dumps(dict(size=im.size, pixels=[im.getpixel((35,80)), im.getpixel((im.width-20,im.height-20))])))
`,shot]);
  const actual = JSON.parse(stdout);
  const rgb = expected.slice(1).match(/../g).map(component=>parseInt(component,16));
  assert.deepEqual(actual, {size:[width,height],pixels:[rgb,rgb]},
    `Public export must paint the matching layout at ${width}px`);
}

async function savedLayoutParts(path, pageId, sizeId) {
  const {stdout} = await exec('python3',['-c',`
import hashlib,json,sqlite3,sys
from pathlib import Path
path,page,size=sys.argv[1:]
with sqlite3.connect(Path(path).as_uri()+'?mode=ro',uri=True) as db:
    manifest = json.loads(db.execute("select versions.manifest from versions join branches on versions.id=branches.head where branches.name='Main'").fetchone()[0])
    def part(name):
        return db.execute('select bytes from blobs where hash=?',(manifest[name],)).fetchone()[0]
    boundary = next(name for name in manifest if name.startswith('boundary/') and name.endswith('/'+page))
    layout = next(row for row in json.loads(part(boundary))['sizes'] if row['id']==size)
    fingerprints = {name:hashlib.sha256(part('code/'+size+'/'+name)).hexdigest()
                    for name in ('index.html','styles.css','script.js') if 'code/'+size+'/'+name in manifest}
    assert 'index.html' in fingerprints and 'styles.css' in fingerprints
    print(json.dumps(dict(layout=layout, code=fingerprints)))
`,path,pageId,sizeId]);
  return JSON.parse(stdout);
}

export async function verifyIndependentLayouts({call,folder,root}) {
  const imported = join(folder,'legacy.desegnos');
  await copyFile(join(root,'tests/fixtures/layout-v14-migration.sqlite'),imported);
  const originalFile = await readFile(imported);
  const legacy = (await call('open_project',{path:imported})).project;
  assert.equal(legacy.schemaVersion,15,'Opening v14 must materialize v15 in memory');
  assert.ok(legacy.pages.some(page=>page.sizes.length>=3 && page.sizes.every(size=>size.elements?.length)),
    'Desktop, Tablet, and Mobile legacy content must load in all three independent roots');
  assert.deepEqual(await readFile(imported),originalFile,'Opening a v14 project must not rewrite its database');

  const destination = join(folder,'exports');
  await mkdir(destination);
  let {project} = await call('new_untitled_project',{template:'blank',appearance:'light'});
  assert.equal(project.schemaVersion,15);
  const desktop = layout('Desktop',1440,0,desktopPaint);
  const mobile = layout('Mobile',390,1600,mobilePaint);
  const tablet = layout('Tablet',768,2100,tabletPaint);
  const pageId = randomUUID();
  const edit = async command => {
    ({project}=await call('edit_project',{revision:project.revision,command}));
  };
  const getLayout = id => project.pages.find(page=>page.id===pageId).sizes.find(size=>size.id===id);
  await edit({type:'create_boundary',page:{id:pageId,name:'Adaptive page',path:'/',included:true,
    output:'webpage',sizes:[desktop,tablet,mobile],background:'#ffffff'}});
  const projectPath = join(folder,'responsive.desegnos');
  let saved = await call('save_untitled_project',{name:'Native independent layouts',path:projectPath});
  assert.equal(saved.status,'saved');
  project = saved.workspace.project;
  const mobileBytes = JSON.stringify(getLayout(mobile.id));
  const mobileOnDisk = await savedLayoutParts(projectPath,pageId,mobile.id);
  const desktopLayer = desktop.elements[0];
  const shiftedRect = {...desktopLayer.rect,x:48,width:160};
  await edit({type:'update_elements',page_id:pageId,patches:[{
    id:desktopLayer.id,size_id:desktop.id,rect:shiftedRect,
  }]});
  assert.deepEqual(getLayout(desktop.id).elements[0].rect,shiftedRect,'Desktop geometry edit did not apply');
  const positioned = getLayout(desktop.id).code;
  await edit({type:'set_layout_code',page_id:pageId,size_id:desktop.id,code:{
    ...positioned,html:positioned.html.replace('>Desktop<','>New desktop<'),
    css:positioned.css.replace(desktopPaint,editedPaint),
  }});
  assert.deepEqual(getLayout(desktop.id).elements[0].rect,shiftedRect,
    'An unrelated text and paint edit must keep the exact managed geometry');
  assert.equal(JSON.stringify(getLayout(mobile.id)),mobileBytes,'Desktop geometry and code must not change Mobile bytes');

  const duplicate = {id:randomUUID(),label:'Desktop copy',width:desktop.width,height:500,x:3000,y:0,kind:'page'};
  await edit({type:'duplicate_page_size',page_id:pageId,source_size_id:desktop.id,size:duplicate});
  const copy = getLayout(duplicate.id);
  const copyLayer = copy.elements[0];
  assert.notEqual(copyLayer.id,desktopLayer.id);
  assert.notEqual(copyLayer.id,mobile.elements[0].id);
  assert.deepEqual(copyLayer.rect,shiftedRect,'Duplicating a layout must preserve its geometry');
  for (const field of ['html','css']) {
    assert.ok(copy.code[field].includes(`data-d="${copyLayer.id}"`),`Duplicated layout must remap its ${field}`);
    assert.ok(!copy.code[field].includes(desktopLayer.id),`Duplicated layout ${field} retains a source element ID`);
  }
  // Keep both layouts editable, but never silently write an export missing one.
  await assert.rejects(call('prepare_export',{projectId:project.id,revision:project.revision,
    destination,pageIds:[],preview:false,buildBehaviours:false}),
    {message:/Adaptive page.*Desktop.*Desktop copy.*1440 px.*Properties/});
  assert.deepEqual(await readdir(destination),[],'An ambiguous breakpoint must not leave a partial export');
  await edit({type:'update_page_size',page_id:pageId,size_id:duplicate.id,width:1000});
  const desktopBytes = JSON.stringify(getLayout(desktop.id));
  await edit({type:'update_elements',page_id:pageId,patches:[{
    id:copyLayer.id,size_id:duplicate.id,rect:{...copyLayer.rect,x:72},
  }]});
  assert.notEqual(getLayout(duplicate.id).elements[0].rect.x,shiftedRect.x);
  assert.equal(JSON.stringify(getLayout(desktop.id)),desktopBytes,'Editing a duplicate changed the source layout');
  assert.equal(JSON.stringify(getLayout(mobile.id)),mobileBytes,'Editing a duplicate changed Mobile');
  await edit({type:'remove_page_size',page_id:pageId,size_id:duplicate.id});

  saved = await call('save_project_checked',{saveAs:false});
  assert.equal(saved.status,'saved');
  project = saved.workspace.project;
  assert.equal(JSON.stringify(getLayout(mobile.id)),mobileBytes,'Saving must preserve Mobile bytes');
  assert.deepEqual(await savedLayoutParts(projectPath,pageId,mobile.id),mobileOnDisk,
    'The persisted Mobile layout and exact code blob bytes must not change');
  const desktopOnDisk = await savedLayoutParts(projectPath,pageId,desktop.id);
  assert.deepEqual(desktopOnDisk.layout.elements[0].rect,shiftedRect,'Saving persisted Desktop geometry');
  assert.equal(desktopOnDisk.code['styles.css'],
    createHash('sha256').update(getLayout(desktop.id).code.css).digest('hex'),
    'Saving persisted the exact Desktop stylesheet');
  assert.deepEqual(await readFile(imported),originalFile,'Switching away from a migrated project must not autosave the migration');

  // The browser part uses a full-viewport coloured headline. Full source
  // replacement intentionally removes the move/resize from the previous test.
  const responsiveSource = authored(desktopLayer.id,'New desktop',editedPaint);
  await edit({type:'set_layout_code',page_id:pageId,size_id:desktop.id,code:responsiveSource});
  assert.equal(getLayout(desktop.id).code.css,responsiveSource.css,
    'Explicit source replacement must not restore deleted managed placement');
  assert.equal(JSON.stringify(getLayout(mobile.id)),mobileBytes,
    'Full source replacement must still be isolated to Desktop');
  const confirmationLayout = (label,width,x) => ({
    id:randomUUID(), label, width, height:500, x, y:700, kind:'page', elements:[],
    code:{html:`<!doctype html><h1 id="confirmation">Thank you (${label})</h1>`,css:'',js:''},
  });
  await edit({type:'create_boundary',page:{id:randomUUID(),name:'Thank you',path:'/thank-you',included:true,
    output:'webpage',sizes:[confirmationLayout('Desktop',1440,0),confirmationLayout('Mobile',390,1600)],background:'#ffffff'}});
  const exported = await call('prepare_export',{projectId:project.id,revision:project.revision,
    destination,pageIds:[],preview:false,buildBehaviours:false});
  assert.equal(exported.status,'ready',JSON.stringify(exported));
  const entry = join(exported.result.path,'index.html');
  await verifyBrowser(folder,entry,1440,editedPaint);
  await verifyBrowser(folder,entry,390,mobilePaint);
  const breakpoints = await verifyResponsiveBreakpoints(folder,entry,[
    {label:desktop.label,width:desktop.width,text:'New desktop',modelId:desktopLayer.id,color:editedPaint},
    {label:tablet.label,width:tablet.width,text:tablet.label,modelId:tablet.elements[0].id,color:tabletPaint},
    {label:mobile.label,width:mobile.width,text:mobile.label,modelId:mobile.elements[0].id,color:mobilePaint},
  ]);
  await verifyResponsiveNavigation(folder,entry,'thank-you.html');
  await writeFile(join(folder,'layout-result.json'),JSON.stringify({
    migratedWithoutWriting:true, untouchedMobile:true, freshIdsAndCode:true,
    responsiveBrowser:{desktop:1440,tablet:768,mobile:390,worksWithoutScripts:true,navigation:true,...breakpoints},
  },null,2));
  console.log('PASS: v14 opens without rewriting, Desktop changes preserve Mobile, duplicates remap IDs, and Chromium verifies CSS-only breakpoints, deep links, URL parameters, and native form navigation.');
}
