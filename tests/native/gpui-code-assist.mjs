// Actual draft-only diagnostics/completion through physical input on the
// guarded private X11 display, including local history and committed source.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {spawn,execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase,clipboardText} from './gpui-floating-panel.mjs';

const pin={id:randomUUID(),name:'Brand Primary',value:'#aa4488'};
const textStyle={id:randomUUID(),name:'Headline',fontFamily:'Arial',size:32,weight:700,lineHeight:1.2,letterSpacing:1,italic:false};
const tokens={spacing:[{id:randomUUID(),name:'Wide Gap',value:'16px'}],radii:[{id:randomUUID(),name:'Round Small',value:'8px'}],shadows:[{id:randomUUID(),name:'Shadow Soft',value:'0 4px 8px #0003'}]};
const marker=randomUUID();
const baseHtml='<!doctype html><html><body><div data-d="'+marker+'" data-d-kind="box" data-d-name="Proof" id="proof"></div></body></html>';
const cssBase='html,body{margin:0;background:#ece7de}#proof{position:absolute;left:80px;top:80px;width:300px;height:160px;background:#6783a6}';
const largeCss=cssBase+'\n:root{--draft-gap:12px}\n'+Array.from({length:2000},(_,i)=>'.unused-'+i+'{--local:'+i+'px}').join('\n');
export const codeAssistFixture={pin,textStyle,tokens,code:{html:baseHtml,css:largeCss,js:'// JS local draft'},phone:{html:baseHtml,css:cssBase+'\n:root{--phone-only:22px}',js:'// Phone'},other:{html:baseHtml,css:cssBase+'\n:root{--other-only:33px}',js:'// Other'}};

export async function verifyCodeAssist({folder,path,input,shot,key,window,pixelBounds}){
 const dpi=Number(process.env.GPUI_X11_SCALE_FACTOR??1);
 const full={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const scan=async(name,crop=full)=>{await shot(name);return words(join(folder,name+'.png'),crop)};
 let narrow=false;
 const codeHeader={left:window.x+window.width-744*dpi,top:window.y+40*dpi,right:window.x+window.width-266*dpi,bottom:window.y+125*dpi};
 const codeRegion={...codeHeader,bottom:window.y+window.height-25*dpi};
 const wait=async(check,label)=>{for(let i=0;i<15;i++){if(await check())return;await delay(120)}throw Error(label)};
 const click=point=>input({action:'click',point});
 const clickText=async(label,name='click-'+label)=>{let box;
   await wait(async()=>!!(box=phrase(await scan(name,label==='Line'?codeHeader:codeRegion),label)),'actual '+label+' control');await click({x:Math.round(box.left+box.width/2),y:Math.round(box.top+box.height/2)});await delay(250);
 };
 // Clipboard owner lives only on this guarded test display. Every paste is
 // a physical Ctrl+V into actual InputState (not set_text or source mutation).
 const paste=async(text)=>{
   assert.match(process.env.DISPLAY??'',/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
   assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
   const child=spawn('python3',['-c',`import ctypes as c,sys
gtk=c.CDLL("libgtk-3.so.0")
assert gtk.gtk_init_check(None,None)
def bind(n,a,r):
 f=getattr(gtk,n);f.argtypes=a;f.restype=r;return f
atom=bind("gdk_atom_intern_static_string",[c.c_char_p],c.c_void_p)(b"CLIPBOARD")
clip=bind("gtk_clipboard_get",[c.c_void_p],c.c_void_p)(atom)
data=sys.stdin.buffer.read()
bind("gtk_clipboard_set_text",[c.c_void_p,c.c_char_p,c.c_int],None)(clip,data,len(data))
print("READY",flush=True)
gtk.gtk_main()`],{stdio:['pipe','pipe','inherit']});
   child.stdin.end(text);
   try{
      await Promise.race([once(child.stdout,'data'),delay(2000).then(()=>{throw Error('private clipboard not ready')})]);
      await key('v',['Control']);await delay(250);
   }finally{child.kill();await once(child,'exit').catch(()=>{})}
 };
 const replace=async(text)=>{await key('a',['Control']);await paste(text);await delay(180)};
 const read=async()=>{await key('a',['Control']);for(let i=0;i<6;i++){await key('c',['Control']);await delay(240);const value=await clipboardText();if(value!==null)return value;}throw Error('actual private Code clipboard not available');};
 const end=async()=>{await key('End',['Control']);await delay(110)};
 const db=()=>JSON.parse(execFileSync('python3',['-c',`import sqlite3,json,sys
from pathlib import Path
d=sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True)
head=d.execute("select version from head").fetchone()[0]
print(json.dumps({"head":head,"parts":json.loads(d.execute("select manifest from versions where id=?",(head,)).fetchone()[0])}))
`,path],{encoding:'utf8'}));
 const before=db();
 const tab=async(name)=>{const offsets=narrow?{HTML:24,CSS:60,JS:87}:{HTML:31,CSS:79,JS:116};await shot('tab-'+name+'-before');await click({x:Math.round(codeHeader.left+offsets[name]*dpi),y:Math.round(codeHeader.top+19*dpi)});await delay(250);await shot('tab-'+name+'-after');};
 await key('grave',['Control']);await delay(450);
 if(process.env.GPUI_CODE_ASSIST_NARROW==='1'){
   const from={x:Math.round(codeHeader.left+3*dpi),y:Math.round(window.y+300*dpi)};
   await input({action:'drag',from,to:{x:Math.round(from.x+250*dpi),y:from.y}});await delay(300);
   const settings=JSON.parse(await readFile(join(process.env.DESEGNOS_DATA_DIR,'project-settings.json'),'utf8'));
   const w=settings.editorLayout?.codeWidth; assert.ok(w>=258&&w<=265,'actual min Code width '+w);
   codeHeader.left=codeRegion.left=window.x+window.width-(264+w)*dpi;narrow=true;
   await shot('code-assist-narrow');
 }
 await tab('CSS');
 const originalCss=await read();assert.ok(originalCss.includes('.unused-1999'),'actual >2000-line stylesheet');
 if(process.env.GPUI_CODE_ASSIST_SKIP_STRESS!=='1'){
    await end();
    const start=performance.now();await paste('\n/* stress-tail */');await input({action:'text',text:' ABCDEFGHIJKLMNO'});await delay(170);
    assert.ok((await read()).endsWith('/* stress-tail */ ABCDEFGHIJKLMNO'),'exact input after 2000 lines');console.log('2000-line actual edits/clipboard milliseconds',Math.round(performance.now()-start));
    await replace(originalCss);
 }
 const hasDiag=async(name)=>{const rows=await scan(name,codeHeader);return rows.some(w=>/^Line$/i.test(w.text))&&rows.some(w=>/^Col(?:[.,:]|$)/i.test(w.text));};
 const hasPopup=async(name)=>!!phrase(await scan(name,codeRegion),'Variables');
 const popup=async(label,name)=>wait(async()=>{const rows=await scan(name,codeRegion);return !!phrase(rows,'Variables')&&!!phrase(rows,label)},'completion '+label);
 const noPopup=async(name)=>assert.equal(await hasPopup(name),false,name);
 const noDiag=async(name)=>assert.equal(await hasDiag(name),false,name);
 if(process.env.GPUI_CODE_ASSIST_NARROW_PROBE==='1'){
    await key('a',['Control']);await input({action:'text',text:'.a{color:var(--Brand'});await delay(400);
    await popup('Brand Primary','narrow-brand-popup');await wait(()=>hasDiag('narrow-syntax-row'),'narrow diagnostics');
    await key('Return');assert.equal(await read(),'.a{color:var(--colour-'+pin.id+')','narrow 125% actual completion');
    await key('z',['Control']);await key('z',['Control']);
    assert.equal(await read(),originalCss,'narrow completion and typing both undo locally');
    assert.deepEqual(db(),before,'narrow Code never commits source');
    await shot('narrow-code-restored');console.log('PASS narrow 125% Code popup/diagnostic/actual insertion & local Undo');return;
 }

 if(process.env.GPUI_CODE_ASSIST_ONLY_OWNER!=='1'){
 await tab('HTML');const originalHtml=await read();
 const validHtml='<!doctype html><html><head><style>.x{content:"<div>"}</style></head><body><p>One<p>Two<img src=x><br><input><hr><svg><path d="M0 0"/></svg><script>if(1<2){console.log("</test>")}</script></body></html>';
 await replace(validHtml);await noDiag('valid-modern-html');
 await replace('<main><div title="unterminated');await wait(()=>hasDiag('invalid-html'),'HTML real parse diagnostic');
 await clickText('Line','jump-html-error');await paste('">Fixed</div></main>');
 assert.equal(await read(),'<main><div title="unterminated">Fixed</div></main>','diagnostic actual jump to EOF for unterminated attribute');
 await noDiag('html-error-cleared');
 await replace(originalHtml);await tab('CSS');
 const modern='@layer base{:root{--draft-gap:12px}.a{color:red;&:has(.b){color:blue}}}\n@container card (width > 300px){.a{display:grid}}\n@scope (.card){.b{color:green}}\n@media (400px <= width < 900px){.a{color:red}}';
 await replace(modern);await noDiag('valid-modern-css');
 await replace('.a{color:red}\n.b{ color red; }');await wait(()=>hasDiag('invalid-css'),'CSS parser warning');
 await clickText('Line','jump-css-error');await paste('/*jump*/');
 assert.equal(await read(),'.a{color:red}\n.b{ color/*jump*/ red; }','click-to-jump from actual Line 2 Col 10 matches precise parser location');

 await tab('JS');const originalJs=await read();await noDiag('js-no-css-error');await tab('CSS');
 await replace(':root{--draft-gap:12px}\n#proof{background:var(--Brand');
 await popup('Brand Primary','colour-completion');await shot('colour-dual-swatches');
 const swatchBounds={...codeRegion,tolerance:2};
 const [light,dark]=await pixelBounds([[170,68,136],[38,125,193]],swatchBounds);
 assert.ok(light?.width>=6&&dark?.width>=6,'actual Light and Dark token swatch halves');

 // Accept one token, then immediate Ctrl+Z must undo only that local edit.
 const prefix=':root{--draft-gap:12px}\n#proof{background:var(--Brand';
 await key('Return');await key('z',['Control']);assert.equal(await read(),prefix,'completion is one local undo step');
 await key('z',['Control','Shift']);assert.equal(await read(),':root{--draft-gap:12px}\n#proof{background:var(--colour-'+pin.id+')','one local redo inserts exact canonical variable');
 const fallback='.a{background:VAR(--Bra, red)}';
 await replace(fallback);await end();for(let i=0;i<7;i++)await key('Left');
 await popup('Brand Primary','fallback-popup');await key('Tab');
 assert.equal(await read(),'.a{background:VAR(--colour-'+pin.id+', red)}','case-insensitive partial and existing fallback/no extra close');
 await replace('.a{background:var(--Brand)}');await end();await key('Left');await key('Left');
 await popup('Brand Primary','escape-popup');await key('Escape');await delay(200);
 await noPopup('escape-closes-only-popup');assert.equal(await read(),'.a{background:var(--Brand)}','Escape preserves draft');
 await replace(':root{--draft-gap:12px}\n.a{margin:var(--draft');await popup('draft-gap','author-root-popup');await key('Return');
 assert.equal(await read(),':root{--draft-gap:12px}\n.a{margin:var(--draft-gap)','author root insertion');
 await replace('.a{margin:var(--Wide');await popup('Wide Gap','spacing-popup');await key('Tab');assert.equal(await read(),'.a{margin:var(--token-wide-gap)','Design Token canonical name');
 await replace(':root{--draft-gap:12px}\n.a{margin:var(--');await popup('Brand Primary','all-vars-popup');
 await key('Down');await key('Up');await key('Down');await key('Return');
 assert.equal(await read(),':root{--draft-gap:12px}\n.a{margin:var(--draft-gap)','ArrowUp/Down selects exact second named candidate');
 await replace('.a{margin:var(--Wide');await popup('Wide Gap','mouse-select-popup');await clickText('Wide Gap','mouse-token-entry');
 assert.equal(await read(),'.a{margin:var(--token-wide-gap)','mouse selection is same local edit');

 await replace('.a{font-size:var(--Headline-font-size');await popup('Headline','text-style-popup');await key('Return');
 assert.equal(await read(),'.a{font-size:var(--text-'+textStyle.id+'-font-size)','Text Style actual property');
 await replace('/* var(--Brand */');await end();for(let i=0;i<3;i++)await key('Left');await noPopup('comment-no-completion');
 await end();await key('Tab');assert.match(await read(),/^\/\* var\(--Brand \*\/\s+$/,'ordinary Code Tab still indents without popup');
 await replace('.a{content:"var(--Brand"}');await end();await key('Left');await key('Left');await noPopup('string-no-completion');
 await replace('.a{color:var(--Brand');await popup('Brand Primary','before-tab-change');await tab('JS');await noPopup('js-no-stale-popup');await noDiag('js-no-stale-diagnostic');await tab('CSS');
 }
 if(process.env.GPUI_CODE_ASSIST_OWNER==='1'){
    const desktopDraft=':root{--desktop-only:11px}\n.a{margin:var(--desktop';
    await replace(desktopDraft);await popup('desktop-only','desktop-owner-popup');
    const chooseLayout=async label=>{
      const rows=await scan('owner-layout-'+label,{left:window.x+window.width-264*dpi,top:window.y+window.height*.55,right:window.x+window.width-5,bottom:window.y+window.height-29});
      const row=rows.find(word=>word.text.toLowerCase().endsWith(label.toLowerCase()));
      assert.ok(row,'actual Layers artboard '+label);
      await input({action:'click',count:2,point:{x:Math.round(row.left+row.width/2),y:Math.round(row.top+row.height/2)}});await delay(500);
    };
    await chooseLayout('Phone');await tab('CSS');
    const phoneOriginal=await read();
    assert.ok(phoneOriginal.includes('--phone-only')&&!phoneOriginal.includes('--desktop-only'),'Phone never inherits Desktop Code buffer');
    await replace(':root{--phone-only:22px}\n.a{margin:var(--phone');await popup('phone-only','phone-owner-popup');
    await key('grave',['Control']);await delay(250);await noPopup('close-drawer-dismisses');
    await key('grave',['Control']);await delay(400);await noPopup('reopen-drawer-no-stale-popup');
    assert.equal(await read(),':root{--phone-only:22px}\n.a{margin:var(--phone');
    await replace(phoneOriginal);await chooseLayout('Desktop');await tab('CSS');
    assert.equal(await read(),desktopDraft,'Desktop retains own uncommitted draft, independent of Phone');
    // Actual project tabs; same colour UUID, different name & value and CSS.
    const globalClick=async(label,name)=>{let hit;await wait(async()=>!!(hit=phrase(await scan(name),label)),'actual '+label);
      await click({x:Math.round(hit.left+hit.width/2),y:Math.round(hit.top+hit.height/2)});await delay(400);};
    await end();await input({action:'text',text:'-'});await popup('desktop-only','before-other-project');
    await globalClick('Menu','owner-menu');await globalClick('Home','owner-home');await globalClick('Code assist second','owner-second');
    await delay(450);
    // The Code drawer remains open across a project switch; if it was
    // suppressed on Home, its active split reappears inside the new editor.
    await tab('CSS');const otherOriginal=await read();
    assert.ok(otherOriginal.includes('--other-only')&&!otherOriginal.includes('--desktop-only'),'new project owns independent Code state');
    await replace('.a{color:var(--Other');await popup('Other Brand','other-project-token-popup');
    const otherRows=await scan('other-owner-list',codeRegion);
    assert.ok(!phrase(otherRows,'Brand Primary'),'no old owner palette despite identical colour UUID');
    await key('Return');assert.equal(await read(),'.a{color:var(--colour-'+pin.id+')');
    await replace(otherOriginal);
    const strip={left:window.x+100*dpi,top:window.y,right:window.x+window.width-400*dpi,bottom:window.y+45*dpi};
    const firstRows=await scan('return-first-project',strip);
    const first=phrase(firstRows,'Code pane fixture');
    assert.ok(first,'actual first project tab visible in header');
    await click({x:Math.round(first.left+first.width/2),y:Math.round(first.top+first.height/2)});await delay(450);await tab('CSS');
    assert.equal(await read(),desktopDraft+'-','first project retains its exact local draft');
    await noPopup('return-project-no-old-popup');
 }

 // Restore a valid draft, apply only explicitly. Before Apply the committed
 // head and manifest must remain byte exact despite all local edits/undo.
 const final=cssBase.replace('#6783a6','var(--colour-'+pin.id+')');
 await replace(final);await noDiag('valid-final-css');assert.deepEqual(db(),before,'local draft/diagnostics/completion never commit project');
 await key('Return',['Control']);await delay(500);await key('s',['Control']);await delay(400);
 await key('grave',['Control']);await delay(350);
 await wait(async()=>{const [b]=await pixelBounds([[170,68,136]],{...full,tolerance:3});return b?.width>18},'applied canonical colour reaches actual canvas');
 assert.notDeepEqual(db().parts,before.parts,'only explicit Apply commits source');
 await shot('code-assistance-applied-proof');
 console.log('PASS real draft syntax diagnostics, jump, modern CSS/HTML, scoped token completion, local Undo/Redo, 2000-line edits, actual Apply');
}
