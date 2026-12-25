// Runs via gpui-editor.mjs --floating-panel on its guarded private X11 display.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {mkdir, writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {promisify} from 'node:util';

const exec = promisify(execFile);
const prompt = 'Amber quartz glows.';
const reply = 'Violet summit holds.';
const latestPrompt = 'Finish the sample';
const followUp = 'Reply from the short floating panel';

export const floatingPanelTarget = {
  id:randomUUID(), name:'Clipboard target', color:'#e51ba9', rect:{x:84,y:180,width:130,height:245},
};
export const floatingPanelCode = {
  html: `<!doctype html><html><body><main><button type="button" id="clipboard-target" data-d="${floatingPanelTarget.id}" data-d-name="${floatingPanelTarget.name}" data-d-kind="button"></button></main></body></html>`,
  css: 'html,body{margin:0;background:#463356}main{height:900px}'
    + '#clipboard-target{appearance:none;border:0;padding:0;position:absolute;display:block;background:#e51ba9;left:84px;top:180px;width:130px;height:245px}'
    + 'main::after{content:"";position:absolute;display:block;background:#26d5cf;left:800px;top:100px;width:290px;height:89px}',
  js: '',
};

export async function prepareFloatingPanel(project) {
  const page = project.pages[0];
  const data = join(process.env.DESEGNOS_DATA_DIR, 'generation');
  const records = join(data, project.id, 'inline-requests');
  await mkdir(records, {recursive:true, mode:0o700});
  const requestId = randomUUID();
  // Several saved turns exceed the minimum-height conversation viewport.
  const history = [
    {role:'user', text:prompt},
    {role:'assistant', text:reply},
    ...Array.from({length:10}, (_, i) => ({
      role:i % 2 ? 'assistant' : 'user',
      text:`Earlier response ${i+1}. The artwork should stay in the same place after moving the window.`,
    })),
    {role:'user',text:latestPrompt},
    {role:'assistant',text:'The sample is ready.'},
  ];
  // The seeded authored hook is the canonical target; document layouts
  // no longer expose a legacy elements array.
  const changed = {id:floatingPanelTarget.id,name:floatingPanelTarget.name};
  await writeFile(join(records, requestId+'.json'), JSON.stringify({
    projectId:project.id, owner:project.requestOwner, requestId, source:'inline', createdAt:'2026-12-01T12:00:00Z',
    status:changed?'applied':'message', summary:reply, error:null, pageId:page.id, sizeId:page.sizes[0].id,
    elementIds:[], history,
    ...(changed?{changes:{layers:[{id:changed.id,pageId:page.id,sizeId:page.sizes[0].id,name:changed.name,
      layout:page.sizes[0].label,change:'changed'}],otherLayers:0,pageCode:false}}:{}),
  }), {mode:0o600});
  const requests = [];
  const server = createServer(async (req, res) => {
    res.setHeader('content-type', 'application/json');
    if (req.url === '/v1/models') return res.end(JSON.stringify({data:[{id:'floating-panel-test'}]}));
    if (req.url !== '/v1/chat/completions') return res.writeHead(404).end('{}');
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    requests.push(Buffer.concat(chunks).toString('utf8'));
    res.end(JSON.stringify({choices:[{finish_reason:'stop',
      message:{role:'assistant',content:'Signup form added'}}]}));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  try {
    await writeFile(join(data, 'provider.json'), JSON.stringify({version:1,provider:'local'}));
    await writeFile(join(data, 'settings-local.json'), JSON.stringify({
      model:'floating-panel-test', maxOutputTokens:1024, reasoningEffort:'none', spendingLimitUsd:2,
      endpoint:`http://127.0.0.1:${server.address().port}/v1`,
      imageGeneration:false, localAuthentication:false,
      pricing:{model:'floating-panel-test',inputUsdPerMillion:0,outputUsdPerMillion:0},
    }));
  } catch (error) {
    server.close();
    throw error;
  }
  return {requests, close:() => server.close()};
}

export async function words(path, {left,top,right,bottom}, invert = false) {
  await exec('python3', ['-c', `
from PIL import Image, ImageOps
import sys
im=Image.open(sys.argv[1]).convert('L').crop(tuple(map(int, sys.argv[2:6])))
if sys.argv[6]=='true': im=ImageOps.invert(im)
ImageOps.autocontrast(im).resize((im.width*3, im.height*3), Image.Resampling.LANCZOS).save(sys.argv[1]+'.ocr.png')
`, path, Math.floor(left), Math.floor(top), Math.ceil(right), Math.ceil(bottom), invert].map(String));
  const {stdout:tsv} = await exec('tesseract', [path+'.ocr.png','stdout','--psm',invert?'7':'11','tsv']);
  const rows = tsv.split('\n').map(line => line.split('\t')).filter(c => c[11]);
  return rows.map(c => ({line:c.slice(1,5).join(':'), text:c[11],
    left:left+Number(c[6])/3, top:top+Number(c[7])/3, width:Number(c[8])/3, height:Number(c[9])/3}));
}

export function phrase(ocr, value) {
  const expected = value.toLowerCase().split(' ');
  for (let i=0; i<=ocr.length-expected.length; i++) {
    const found = ocr.slice(i, i+expected.length);
    if (found.every((word,j) => word.line === found[0].line && word.text.toLowerCase() === expected[j])) {
      const first = found[0], last = found.at(-1);
      return {...first, width:last.left+last.width-first.left};
    }
  }
}

const middle = ({left,top,width,height}) => ({x:left+width/2,y:top+height/2});
const area = ({x,y,width,height}) => ({left:x, top:y, right:x+width, bottom:y+height});
const near = (value, expected, label) => assert.ok(
  Math.abs(value-expected)<=3, `${label}: expected ${expected} ±3, got ${value}`);

async function paneBounds(path, window) {
  const {x,y,width,height} = window;
  const header = phrase(await words(path,{left:x+15, top:y+44, right:x+width-6, bottom:y+height-24}), 'Request history');
  assert.ok(header, 'Request history title was not visible');
  const {stdout} = await exec('python3',['-c',`
import json,sys
from PIL import Image
im=Image.open(sys.argv[1]).convert('RGB')
l,t,r,b,x,y=map(int,sys.argv[2:])
def inside(px,py): return min(im.getpixel((px,py))) >= 229
# Include the light title separator, but stop at the darker outer border.
# The column next to the left padded
# edge avoids the title, rows, fields and controls, so it reaches both borders.
x -= 3
y += 10
assert inside(x,y), (x,y,im.getpixel((x,y)))
start=end=x
while start>l and inside(start-1,y): start -= 1
while end+1<r and inside(end+1,y): end += 1
x=start+5
top=bottom=y
while top>t and inside(x,top-1): top -= 1
while bottom+1<b and inside(x,bottom+1): bottom += 1
print(json.dumps(dict(left=start-1,top=top-1,right=end+2,bottom=bottom+2)))
`, path,x,y+43,x+width,y+height-23,Math.round(header.left),Math.round(header.top+header.height)].map(String));
  return JSON.parse(stdout);
}

export async function clipboardText() {
  assert.match(process.env.DISPLAY ?? '',/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
  assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
  const {stdout} = await exec('python3',['-c',`
import ctypes as c, json
gtk=c.CDLL('libgtk-3.so.0')
assert gtk.gtk_init_check(None,None), 'Clipboard needs the private X11 display'
def bind(name,args,result):
    fn=getattr(gtk,name); fn.argtypes=args; fn.restype=result
    return fn
atom=bind('gdk_atom_intern_static_string',[c.c_char_p],c.c_void_p)(b'CLIPBOARD')
clipboard=bind('gtk_clipboard_get',[c.c_void_p],c.c_void_p)(atom)
text=bind('gtk_clipboard_wait_for_text',[c.c_void_p],c.c_char_p)(clipboard)
print(json.dumps(text.decode() if text is not None else None))
`], {timeout:2500});
  return JSON.parse(stdout);
}

export async function verifyFloatingPanel({folder,input,shot,key,window,requests}) {
  assert.match((await input({action:'inspect'})).window.title,/Floating panel fixture/);
  const capture = async name => {
    await delay(220);
    await shot(name);
    return join(folder,name+'.png');
  };
  const click = (point) => input({action:'click',point});
  const drag = (from,to) => input({action:'drag',from,to});
  const find = async (name, region, label, invert = false) => {
    let last;
    for (let i=0; i<5; i++) {
      last = await words(await capture(name),region,invert);
      const item = phrase(last,label);
      if (item) return item;
    }
    assert.fail(`Could not see "${label}": ${last.map(w=>w.text).join(' ')}`);
  };
  const bounds = async name => paneBounds(await capture(name),window);
  const open = async () => {
    const row = area(window);
    const menu = await find('floating-panel-menu-button',{...row,bottom:row.top+43},'Menu');
    await click(middle(menu));
    const item = await find('floating-panel-menu',
      {...row,left:Math.floor(menu.left-26),top:row.top+44,right:Math.min(row.right,Math.ceil(menu.left+190))},
      'Request history');
    await click(middle(item));
  };
  const editor = area(window);
  const layer = await find('floating-panel-canvas-target',
    {...editor,left:editor.right-262,top:editor.top+44,bottom:editor.bottom-24},
    floatingPanelTarget.name);
  await click(middle(layer));
  await delay(300);
  await key('c',['Control']);
  assert.equal(await clipboardText(), 'Desegnos authored artwork',
    'Checking panel copy with a real, copyable canvas layer still selected');
  const before = await capture('floating-panel-before');
  await open();
  const original = await bounds('floating-panel-initial');
  assert.ok(original.right-original.left>300 && original.bottom-original.top>240,
    'The initial Request history panel leaves room to test shrinking it');
  if(process.env.GPUI_TEST_FLOATING_COPY_ONLY==='1'){
    const record=await find('floating-panel-copy-record',original,latestPrompt);
    await click(middle(record));
    let word;
    // Use the default-height panel, independent of the minimum-height
    // layout regression tracked separately.
    for(let i=0;i<8;i++){
      const region={...original,top:original.top+78,bottom:original.bottom-145};
      word=phrase(await words(await capture('floating-panel-copy-message'),region),'quartz');
      if(word)break;
      await input({action:'wheel',point:{x:original.left+130,y:original.top+105},direction:'down',count:2});
    }
    assert.ok(word,'Visible real message text');
    const mid=middle(word);await drag({x:word.left-1,y:mid.y},{x:word.left+word.width+1,y:mid.y});
    await key('c',['Control']);assert.match(await clipboardText(),/quartz/i,'Drag copy message');
    await key('a',['Control']);await key('c',['Control']);
    assert.equal(await clipboardText(),prompt,'Ctrl+A/C selects focused message, not canvas artwork');
    console.log('Floating request history: actual drag copy and full-message select-all/copy');return;
  }
  const dx = original.right+110<window.x+window.width ? 92 : -90;
  const dy = original.bottom+82<window.y+window.height-24 ? 64 : -40;
  const header = {x:original.left+170,y:original.top+18};
  await drag(header,{x:header.x+dx,y:header.y+dy});
  let r = await bounds('floating-panel-moved');
  near(r.left,original.left+dx,'Title drag moves X');
  near(r.top,original.top+dy,'Title drag moves Y');
  near(r.right-r.left,original.right-original.left,'Title drag preserves width');
  near(r.bottom-r.top,original.bottom-original.top,'Title drag preserves height');

  await drag({x:r.right-4,y:r.bottom-4},{x:r.left+55,y:r.top+95});
  const compact = await bounds('floating-panel-corner-resized');
  near(compact.left,r.left,'Corner drag anchors left');
  near(compact.top,r.top,'Corner drag anchors top');
  near(compact.right-compact.left,300,'Corner drag enforces minimum width');
  near(compact.bottom-compact.top,240,'Corner drag enforces minimum height');
  const canGrowRight = compact.right+46<window.x+window.width;
  const edge = {x:canGrowRight ? compact.right-4 : compact.left+4,y:compact.top+110};
  await drag(edge,{x:edge.x+(canGrowRight ? 42 : -42),y:edge.y});
  r = await bounds('floating-panel-edge-resized');
  near(r.right-r.left,342,'Side drag grows width');
  near(r.bottom-r.top,240,'Side drag preserves height');
  near(canGrowRight ? r.left : r.right,canGrowRight ? compact.left : compact.right,'Side drag anchors opposite side');

  const record = await find('floating-panel-history-row',r,latestPrompt);
  await click(middle(record));
  await find('floating-panel-edited-layer',r,'Clipboard target');
  const bodyRegion={left:r.left+4,right:r.right-4,top:r.top+70,bottom:r.bottom-83};
  const pinnedRegion={...r,left:r.left+11,right:r.right-11,top:r.bottom-49,bottom:r.bottom-3};
  const pinnedBefore=await find('floating-panel-send-pinned-before',pinnedRegion,'Send reply',true);
  const scrollToWord = async(label) => {
    for(let i=0;i<12;i++){
      const row=phrase(await words(await capture('floating-panel-visible-'+label),bodyRegion),label);
      if(row)return row;
      await input({action:'wheel',point:{x:r.left+125,y:bodyRegion.top+20},direction:'down',count:1});
      await delay(180);
    }
    assert.fail('Conversation body cannot scroll to '+label);
  };
  const copyWord = async (label, expected) => {
    const word = await scrollToWord(label);
    const start = middle(word);
    // Stay on this text line and select only part of the author’s message.
    await drag({x:word.left-1,y:start.y},{x:word.left+word.width+1,y:start.y});
    await key('c',['Control']);
    const text = await clipboardText();
    assert.match(text ?? '',expected,`Ctrl+C must copy selected ${label} from the panel, got ${JSON.stringify(text)}`);
  };
  await copyWord('quartz',/quartz/i);
  await key('a',['Control']);await key('c',['Control']);
  assert.equal(await clipboardText(),prompt,'Ctrl+A/C selects the focused report message, not canvas artwork');
  await copyWord('summit',/summit/i);
  const pinnedAfter=await find('floating-panel-send-pinned-after',pinnedRegion,'Send reply',true);
  near(pinnedAfter.top,pinnedBefore.top,'Pinned Send stays in place while conversation scrolls');
  const selected = await bounds('floating-panel-text-selected');
  assert.deepEqual(selected,r,'Dragging message text must not drag or resize the card');
  await click({x:r.right-15,y:r.top+18});
  const after = await capture('floating-panel-after');
  const {stdout:artworks} = await exec('python3',['-c',`
import json,sys
from PIL import Image
colors={(229,27,169):0,(38,213,207):1}
results=[]
for path in sys.argv[1:]:
    im=Image.open(path).convert('RGB')
    # Attach coordinates, not just a checksum of the set of colors; pan shifts them.
    matches=[[],[]]
    for i,color in enumerate(im.getdata()):
        if color in colors: matches[colors[color]].append(i)
    results.append([[len(m),sum(m),m[0] if m else -1,m[-1] if m else -1] for m in matches])
print(json.dumps(results))
`,before,after]);
  const [beforeArt,afterArt] = JSON.parse(artworks);
  assert.ok(beforeArt.every(p=>p[0]>200),'Both test canvas markers must be visibly painted');
  assert.deepEqual(afterArt,beforeArt,'Panel move/resize/selection must not pan or alter canvas artwork');

  await open();
  const remembered = await bounds('floating-panel-reopened');
  assert.deepEqual(remembered,r,'Each panel keeps its geometry on normal close/reopen');
  const width = Math.max(540, remembered.right-window.x-95);
  const height = Math.max(350, remembered.bottom-window.y-80);
  await input({action:'resize',width,height});
  await delay(350);
  window = (await input({action:'inspect'})).window;
  r = await bounds('floating-panel-short-window');
  assert.ok(r.left>=window.x-1 && r.top>=window.y+43, 'Header stays below app bar and inside viewport');
  assert.ok(r.right<=window.x+window.width+1 && r.bottom<=window.y+window.height-23,
    'The whole frame remains above the status bar after shrinking the app');

  const content = {...r,top:r.top+37};
  const listing = await words(await capture('floating-panel-short-before-scroll'),content);
  if (!phrase(listing,'Back to requests')) {
    const record = await find('floating-panel-short-history-row',content,latestPrompt);
    await click(middle(record));
  }
  // Primary action is visible immediately, even with a long conversation.
  const sendArea={...content,left:r.left+11,right:r.right-11,top:r.bottom-51,bottom:r.bottom-3};
  const sendBefore=await find('floating-panel-short-send-before-scroll',sendArea,'Send reply',true);
  await input({action:'wheel',point:{x:r.left+130,y:r.top+105},direction:'down',count:20});
  const field = await find('floating-panel-short-reply-field',content,'Reply to this request');
  const send = await find('floating-panel-short-send-button',sendArea,'Send reply',true);
  near(send.top,sendBefore.top,'Pinned Send stays visible in short window');
  // Compact input has the label as its placeholder.
  await click(middle(field));
  await input({action:'text',text:followUp});
  await find('floating-panel-short-reply-entered',content,followUp);
  await click(middle(send));
  for(let i=0;i<60 && !requests.length;i++) await delay(100);
  assert.equal(requests.length,1,'Send reply remains actionable after scrolling the short panel');
  assert.ok(requests[0].includes(followUp),'The loopback provider received the entered follow-up');
  // Same-owner reply preserves the bounded recent conversation; the backend
  // deliberately keeps only its latest 12 turns (bounded_history).
  assert.match(requests[0],/Finish the sample/,'Reply retains the latest saved prompt');
  assert.match(requests[0],/The sample is ready/,'Reply retains the latest saved answer');
  assert.doesNotMatch(requests[0],/Amber quartz|Violet summit/,'Old turns outside the history window are not sent');
  assert.equal((await input({action:'inspect'})).window.title,'Floating panel fixture — Desegnos');
  await click({x:r.right-15,y:r.top+18});
  await input({action:'resize',width:editor.right-editor.left,height:editor.bottom-editor.top});
  await delay(400);
  window = (await input({action:'inspect'})).window;
  const canvas = {left:window.x+72, top:window.y+45,
    right:window.x+window.width, bottom:window.y+window.height-24};
  await find('floating-panel-false-completion',canvas,'Signup form added');
  await find('floating-panel-no-change-outcome',canvas,'No changes made');
  await writeFile(join(folder,'result.json'), JSON.stringify({completed:true, checks:[
    'header drag and corner/edge resizing',
    'keeping panel in the viewport during main-window shrink',
    'drag-select and X11 clipboard copy for prompt and AI reply',
    'no canvas movement or changes during panel interaction',
    'scrolling to Reply and sending it through the real UI on a short window',
    'actual no-change status is separate from a model that claims it made an edit',
  ]},null,2));
  console.log('Verified floating Request history geometry, text selection, and reachable reply.');
}
