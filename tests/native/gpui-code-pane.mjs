// Exercised through gpui-editor.mjs on its guarded private X11 session.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {promisify} from 'node:util';
import {setTimeout as delay} from 'node:timers/promises';

import {words} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);
export const mobileCodePaneFixture = {
  html:'<!doctype html><html><body><main>Mobile code layout</main></body></html>',
  css:'html,body,main{margin:0;height:100%;background:#9255a1}',
  js:'// Mobile source\n',
};

export const codePaneTarget = {
  id:'f9f0ee0b-e843-4676-ac4d-890742c7d911',name:'Jump source target',color:'#168de3',
  rect:{x:943,y:370,width:54,height:46},
};
const padding = comment => '\n'+Array.from({length:65},(_,i)=>comment(i)).join('\n')+'\n';
export const codePaneFixture = {
  html: '<!doctype html><html><body>\n<code-card class="code-card"></code-card>\n<code-card class="code-card"></code-card>'
    + padding(i=>`<!-- Spacer ${i} -->`) + `<div id="code-third" title="SourceAnchor" data-d="${codePaneTarget.id}" style="position:absolute;left:943px;top:370px;width:54px;height:46px;background:#168de3"></div>\n</body></html>`,
  css: '/* Code pane fixture */ .code-card:hover, body > div[title]::before { color: #222; }'
    + '\n:root{--test-swatch: #e92781;--SearchNeedleFirst:0}'
    + 'html,body{margin:0;background:#424257}'
    + 'code-card{position:absolute;left:755px;top:370px;width:54px;height:46px;display:block;background:#14c775}'
    + 'code-card + code-card{left:849px;background:#7334d8}'
    + padding(i=>`/* Spacer ${i} */`) + ':root{--SearchNeedleLast:0}',
  js: 'const cards = document.querySelectorAll(".code-card"); if (cards.length > 0) console.log("ready");',
};

const pixelProbe = `
import colorsys, json, os, sys
from PIL import ImageGrab
x,y,w,h,edge=map(int,sys.argv[1:6])
image=ImageGrab.grab(xdisplay=os.environ['DISPLAY']).convert('RGB')
accent=(252,195,79) if sys.argv[6]=='dark' else (173,99,0)
art=[(20,199,117),(115,52,216),(22,141,227),(184,34,203)]
# With the highlight, search also for the interior color after its 15% fill.
art_colors={color:i for i,color in enumerate(art)}
for i,color in enumerate(art):
    mixed=tuple(round(a*.15+b*.85) for a,b in zip(accent,color))
    for dr in (-1,0,1):
      for dg in (-1,0,1):
       for db in (-1,0,1):
        art_colors[(mixed[0]+dr,mixed[1]+dg,mixed[2]+db)]=i
rects=[None]*4
outlines=set()
for row in range(y+100,y+h-140):
 for col in range(x+75,edge):
    color=image.getpixel((col,row))
    if color in art_colors:
        i=art_colors[color]
        if rects[i] is None: rects[i]=[col,row,col,row]
        r=rects[i]
        r[0]=min(r[0],col); r[2]=max(r[2],col); r[3]=max(r[3],row)
    if color==accent:
        outlines.add((col,row))
aligned=[]
for r in rects[:3]:
    if r is None:
        aligned.append(False)
        continue
    l,t,right,b=r
    # Detect the actual screen-space outline, not just differently colored pixels.
    def horizontal(rows):
        return any(sum((col,row) in outlines for col in range(l+2,right-1)) >= (right-l)*.65 for row in rows)
    def vertical(cols):
        return any(sum((col,row) in outlines for row in range(t+2,b-1)) >= (b-t)*.65 for col in cols)
    aligned.append(horizontal(range(t-3,t+4)) and horizontal(range(b-3,b+4))
        and vertical(range(l-3,l+4)) and vertical(range(right-3,right+4)))
hues={}
swatch = 0
for r,g,b in image.crop((edge+28,y+85, min(edge+450,x+w-266),y+450)).getdata():
    if abs(r-233)<=1 and abs(g-39)<=1 and abs(b-129)<=1: swatch+=1
    hue,sat,value=colorsys.rgb_to_hsv(r/255,g/255,b/255)
    if sat>.22 and .16<value<.98:
        bucket=round(hue*12)%12
        hues[bucket]=hues.get(bucket,0)+1
print(json.dumps({'rects':rects,'aligned':aligned,'syntaxHues':[k for k,v in hues.items() if v>5],'swatch':swatch}))
`;

export async function verifyCodePane({folder,input,shot,key:sendKey,window:{x,y,width,height}}) {
  assert.match((await input({action:'inspect'})).window.title,/Code pane fixture/);
  const dark = process.env.GPUI_EDITOR_THEME === 'dark';
  let edge = x+width-264-480;
  const center = r => ({x:Math.round((r[0]+r[2])/2),y:Math.round((r[1]+r[3])/2)});
  const click = (x,y) => input({action:'click',point:{x,y}});
  const key = async (...args) => { await sendKey(...args); await delay(95); };
  const text = async text => { await input({action:'text',text}); await delay(220); };
  const readBuffer = async () => {
    await key('a',['Control']); await key('c',['Control']);
    return JSON.parse((await exec('python3',['-c',`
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
`], {timeout:2500})).stdout);
  };
  const wait = async (check, message) => {
    let result;
    for (let i=0;i<9;i++) {
      result = await check();
      if (result === true) return;
      await delay(120);
    }
    assert.equal(result,true,message);
  };
  const pixels = async () => JSON.parse((await exec('python3',['-c',pixelProbe,
    ...[x,y,width,height,edge,dark?'dark':'light'].map(String)])).stdout);
  let codeButton;
  await wait(async()=> {
    await shot('code-closed-status');
    await exec('python3',['-c',`
from PIL import Image
import sys
x,y,w,h = map(int,sys.argv[1:5])
bar = Image.open(sys.argv[5]).crop((x,y+h-25,x+w,y+h))
bar.resize((w*3,75), Image.Resampling.LANCZOS).save(sys.argv[6])
`,...([x,y,width,height,join(folder,'code-closed-status.png'),join(folder,'status-ocr.png')].map(String))]);
    const {stdout: bar} = await exec('tesseract',[join(folder,'status-ocr.png'),'stdout','--psm','7','tsv']);
    codeButton = bar.split('\n').map(line=>line.split('\t')).find(c=>c[11]==='Code');
    return Boolean(codeButton);
  },'The rendered status bar must expose Code');
  await click(x+Math.round((Number(codeButton[6])+Number(codeButton[8])/2)/3),y+height-12);
  let reference;
  await wait(async () => {
    reference = await pixels();
    return reference.rects.slice(0,3).every(r=>r && r[2]-r[0]>10) || JSON.stringify(reference);
  },'The live CEF artwork remains visible beside the Code pane');
  const start = async () => {await key('Home',['Control']); await delay(120);};
  const selectLine = async (source, marker) => {
    const row = source.split('\n').findIndex(line=>line.includes(marker));
    assert.ok(row>=0, `Can't find ${marker} in ${source}`);
    await start();
    for (let step=0;step<row;step+=20) {
      await input({action:'key',key:'Down',count:Math.min(20,row-step)});
    }
    await key('Home'); await key('End',['Shift']);
  };
  const align = async expected => {
    await wait(async () => {
      const image = await pixels();
      return JSON.stringify(image.aligned) === JSON.stringify(expected) || JSON.stringify(image);
    },'The highlight must outline exactly the affected live element rectangles');
  };
  const syntax = async tab => {
    await start();
    await shot(`code-${tab}-${dark?'dark':'light'}`);
    const {syntaxHues} = await pixels();
    assert.ok(syntaxHues.length>=2,`${tab} should show at least two syntax colors: ${syntaxHues}`);
  };
  const seesCode = async (label, top = 120) => {
    await shot('code-navigation');
    const code = await words(join(folder,'code-navigation.png'), {
      left:edge+22,top:y+top,right:x+width-269,bottom:y+height-32,
    });
    return code.some(word=>word.text.toLowerCase().includes(label.toLowerCase()));
  };

  await syntax('css');
  await wait(async()=> (await pixels()).swatch>=32,
    'The CSS hex literal should show its actual pink color inside the code editor');
  const css = await readBuffer();
  await selectLine(css,'.code-card:hover');
  await shot("code-css-rule-selected");
  await align([true,true,true]);
  await shot('code-css-selector-highlights');
  await click(x+280,y+300);
  await align([false,false,false]);
  await key('f',['Control']);
  await text('SearchNeedle');
  await wait(()=>seesCode('SearchNeedleFirst'),'Typing a query reveals its first result');
  await key('Return');
  await wait(()=>seesCode('SearchNeedleLast'),
    'Ctrl+F must open Find from the canvas and jump to an offscreen match');
  await key('Return');
  await wait(()=>seesCode('SearchNeedleFirst'),'Next wraps to the earlier offscreen result');
  await key('Return',['Shift']);
  await wait(()=>seesCode('SearchNeedleLast'),'Previous wraps to the later offscreen result');
  await key('Escape');
  assert.equal(await readBuffer(),css,'Searching must not change the code');

  const target = center(reference.rects[2]);
  await click(target.x,target.y);
  await wait(()=>seesCode('SourceAnchor',84),'Selecting the tagged canvas layer must reveal its HTML when CSS has no direct rule');
  await click(edge+30,y+64);
  await delay(250);
  await syntax('html');
  const html = await readBuffer();
  assert.ok(html.includes(codePaneTarget.id));
  await start();
  assert.equal(await seesCode('SourceAnchor',84),false,'Starting at the top should hide the lower source');
  await click(x+280,y+300);
  await click(target.x,target.y);
  await wait(()=>seesCode('SourceAnchor',84),'Selecting the tagged canvas layer must reveal its HTML');
  await click(x+280,y+300);
  await click(edge+30,y+64);
  await selectLine(html,'id="code-third"');
  await align([false,false,true]);
  await shot('code-html-highlight');

  await click(edge+111,y+64);
  await delay(250);
  await syntax('js');
  const js = await readBuffer();
  await selectLine(js,'querySelectorAll');
  await align([true,true,false]);
  await key('f',['Control']);
  await text('querySelectorAll');
  await align([false,false,false]); // Search field gets focus; typing there must not edit JS.
  await key('Escape');
  assert.equal(await readBuffer(),js);
  await delay(200);
  await shot("code-editor-after-find");

  // Real key events against gpui-component, not synthesized buffer mutations.
  await text('if (true) {');
  await key('Return');
  await key('Tab');
  const statement = 'document.querySelector("#code-third").style.background = "#b822cb";';
  await text(statement);
  await key('Return');
  const indented = `if (true) {\n  ${statement}\n  `;
  await wait(async()=> (await readBuffer())===indented,
    'Tab inserts two spaces and Enter inherits line indentation');
  await shot("code-editor-after-tab");
  // Move the caret to the end again (reading used Ctrl+A).
  await key('End',['Control']);
  await key('Tab',['Shift']);
  await text('}');
  const expected = `if (true) {\n  ${statement}\n}`;
  assert.equal(await readBuffer(),expected);
  await key('Tab');
  assert.equal(await readBuffer(), '  '+expected.replaceAll('\n','\n  '), 'Tab indents all selected lines');
  await key('Tab',['Shift']);
  assert.equal(await readBuffer(), expected, 'Shift+Tab outdents all selected lines');
  await key('End',['Control']);
  await delay(1200); // gpui-component groups typing within one second.
  await text(' // local');
  const edited = await readBuffer();
  assert.equal(edited, expected+' // local');
  await key('z',['Control']);
  await wait(async()=> (await readBuffer())===expected, 'Ctrl+Z undoes code text, not the canvas');
  await key('z',['Control','Shift']);
  await wait(async()=> (await readBuffer())===edited, 'Ctrl+Shift+Z redoes code text');
  assert.equal((await pixels()).rects[3],null,'Code edits and undo must not change the canvas until Apply');

  await key('Return',['Control']);
  await wait(async()=> (await pixels()).rects[3] !== null,'Ctrl+Enter must update the running CEF canvas');
  await shot('code-js-applied');

  // The split changes the artwork aperture and stores its preferred width in user settings.
  assert.ok(reference.rects[0][0] > x && center(reference.rects[2]).x < edge);
  await input({action:'drag',from:{x:edge+3,y:y+320},to:{x:edge-67,y:y+320}});
  edge -= 70;
  const settings = join(process.env.DESEGNOS_DATA_DIR,'project-settings.json');
  await wait(async () => Math.abs((JSON.parse(await readFile(settings,'utf8')).editorLayout?.codeWidth ?? 0)-550)<=2,
    'Dragging the split must save its width');
  await shot('code-split-resized');

  // Change only editor-local text, then switch to another layout of the same
  // page. Neither the CEF document nor the draft may stick to the page ID.
  await click(edge+111,y+64);
  await key('s',['Control']);
  const savedTitle = 'Code pane fixture — Desegnos';
  await wait(async()=> (await input({action:'inspect'})).window.title === savedTitle,
    'Save the applied JS before testing unapplied drafts');
  await key('End',['Control']);
  const desktopDraft = edited+' // Desktop-only draft';
  await text(' // Desktop-only draft');
  assert.equal(await readBuffer(),desktopDraft);
  const chooseLayout = async label => {
    const name = `code-choose-${label.toLowerCase()}`;
    await shot(name);
    const sidebar = await words(join(folder,name+'.png'),{
      left:x+width-260,top:y+Math.round(height*.65),right:x+width-5,bottom:y+height-29,
    });
    const row = sidebar.find(word=>word.text.toLowerCase().endsWith(label.toLowerCase()));
    assert.ok(row,`Layers must expose the separate ${label} artboard`);
    await input({action:'click',count:2,point:{x:Math.round(row.left+row.width/2),y:Math.round(row.top+row.height/2)}});
  };
  const canvasHas = async rgb => JSON.parse((await exec('python3',['-c',`
import json, os, sys
from PIL import ImageGrab
left,top,right,bottom=map(int,sys.argv[1:5])
r,g,b=map(int,sys.argv[5:])
im=ImageGrab.grab(bbox=(left,top,right,bottom),xdisplay=os.environ['DISPLAY']).convert('RGB')
print(json.dumps(sum(1 for pixel in im.getdata() if pixel==(r,g,b))>300))
`,...[x+90,y+115,edge-8,y+height-110,...rgb].map(String)])).stdout);
  await chooseLayout('Phone');
  await wait(()=>canvasHas([146,85,161]),'CEF did not load the Phone HTML/CSS for the same page');
  await click(edge+111,y+64);
  assert.equal(await readBuffer(),mobileCodePaneFixture.js,'Desktop draft must be absent from the Phone editor');
  await key('End',['Control']);
  const phoneMarker = 'const phoneDraftOnly = true;';
  await text(phoneMarker);
  const phoneJs = mobileCodePaneFixture.js+phoneMarker;
  assert.equal(await readBuffer(),phoneJs);
  await click(edge+69,y+64);
  await key('End',['Control']);
  await key('Return');
  const phoneCss = 'body { background: #c43265 }';
  await text(phoneCss);
  assert.ok((await readBuffer()).includes(phoneCss));
  await chooseLayout('Desktop');
  await wait(()=>canvasHas([66,66,87]),'CEF did not restore the Desktop HTML/CSS');
  await click(edge+111,y+64);
  assert.equal(await readBuffer(),desktopDraft,'Returning to Desktop did not restore its unapplied draft');
  await shot('code-desktop-draft-restored');

  // Closing a project with no applied edits must still protect unapplied Code.
  await input({action:'close'});
  await delay(400);
  await shot('code-quit-protects-draft');
  // Isolate the modal's first body line so the dimmed editor behind it
  // doesn't wash out or confuse OCR in the dark theme.
  const quitBody = {
    left:x+width/2-207,top:y+height/2-23,right:x+width/2+209,bottom:y+height/2-5,
  };
  const modalText = await words(join(folder,'code-quit-protects-draft.png'),quitBody,dark);
  assert.ok(modalText.some(word=>word.text.includes('unapplied')),'Quit must explain why Code drafts need saving');
  await key('Escape');
  await shot('code-quit-cancelled');
  const afterEscape = await words(join(folder,'code-quit-cancelled.png'),quitBody,dark);
  assert.ok(!afterEscape.some(word=>word.text.includes('unapplied')),
    'Escape must dismiss the Quit confirmation even if the Code editor was focused');
  await click(edge+111,y+64);
  await key('s',['Control']);
  await wait(async()=> {
    const title = (await input({action:'inspect'})).window.title;
    if (title === savedTitle) return true;
    await shot('code-save-not-finished');
    return title;
  },
    'Ctrl+S must apply all Code drafts, then save the project');
  await writeFile(join(folder,'result.json'),JSON.stringify({completed:true,theme:dark?'dark':'light',checks:[
    'HTML/CSS/JS syntax colors','CSS and JS selector list geometry','HTML cursor geometry','focus loss clears highlight',
    'Canvas selection reveals HTML, actual hex swatch, Ctrl+F finds an offscreen match', 'Tab, Shift+Tab, auto-indent and local Undo/Redo','Ctrl+Enter updates CEF','split width persistence','same-page CEF layout and draft isolation',
    'Quit protects unapplied Code drafts','Ctrl+S saves dirty tabs on both layouts',
  ]},null,2));
  console.log(`Verified split Code pane and live CEF highlighting in ${dark?'dark':'light'} theme.`);
  return {desktopDraft, phoneJs, phoneCss};
}
