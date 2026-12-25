// Headless Chromium tests the actual exported CSS on a synthetic loopback site.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdir,mkdtemp,readFile,writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {dirname,extname,join,resolve,sep} from 'node:path';

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const extension = {'.html':'text/html', '.css':'text/css', '.js':'text/javascript'};
const harness = '<!doctype html><meta charset="UTF-8"><style>body{margin:0}iframe{display:block;border:0;height:360px}</style><iframe title="Responsive browser test viewport"></iframe>';

async function localExport(entry, {allowScripts = false} = {}) {
  const root = dirname(resolve(entry));
  const server = createServer(async (req, res) => {
    try {
      const path = decodeURIComponent(new URL(req.url,'http://127.0.0.1').pathname);
      const file = resolve(root,'.'+path);
      if (!file.startsWith(root+sep)) {
        res.writeHead(404).end();
        return;
      }
      const content = path === '/__responsive_probe__' ? harness : await readFile(file);
      res.writeHead(200, {
        'Content-Type': extension[extname(file)] ?? (path === '/__responsive_probe__' ? 'text/html' : 'application/octet-stream'),
        // JavaScript in the exported page cannot participate in width changes.
        'Content-Security-Policy': `default-src 'self'; script-src ${allowScripts ? "'self'" : "'none'"}; style-src 'self' 'unsafe-inline'; object-src 'none'; frame-src 'self'`,
        'Cache-Control': 'no-store',
      }).end(content);
    } catch {
      res.writeHead(404).end();
    }
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  return {server, url:`http://127.0.0.1:${server.address().port}`};
}

async function startBrowser(folder) {
  const profile = await mkdtemp(join(folder,'responsive-browser-'));
  const env = {...process.env};
  for (const key of ['DISPLAY','WAYLAND_DISPLAY','WAYLAND_SOCKET','XAUTHORITY','DBUS_SESSION_BUS_ADDRESS']) delete env[key];
  for (const [key,name] of [['XDG_RUNTIME_DIR','runtime'],['XDG_CACHE_HOME','cache'],['XDG_CONFIG_HOME','config'],['XDG_DATA_HOME','data']]) {
    env[key] = join(profile,name);
    await mkdir(env[key],{mode:0o700});
  }
  const child = spawn(process.env.DESEGNOS_CHROMIUM ?? 'chromium', [
    '--headless','--no-first-run','--no-default-browser-check','--disable-background-networking',
    '--disable-component-update','--disable-sync','--disable-extensions','--disable-gpu',
    '--password-store=basic','--remote-debugging-pipe',`--user-data-dir=${profile}`,
  ], {env,stdio:['ignore','ignore','pipe','pipe','pipe']});
  const pending = new Map();
  let serial = 0, buffer = '', stderr = '';
  const closed = new Promise(resolve => child.once('close',resolve));
  const fail = error => {
    for (const promise of pending.values()) {
      clearTimeout(promise.timeout);
      promise.reject(error);
    }
    pending.clear();
  };
  child.on('error', fail);
  child.on('close', code => fail(Error(`Chromium exited ${code}`)));
  child.stderr.setEncoding('utf8').on('data', text => { stderr += text; });
  child.stdio[3].on('error', fail);
  child.stdio[4].setEncoding('utf8').on('data', text => {
    buffer += text;
    for (let end; (end=buffer.indexOf('\0'))>=0;) {
      const message = JSON.parse(buffer.slice(0,end));
      buffer = buffer.slice(end+1);
      const promise = pending.get(message.id);
      if (!promise) continue;
      pending.delete(message.id);
      clearTimeout(promise.timeout);
      if (message.error) promise.reject(Error(message.error.message));
      else promise.resolve(message.result);
    }
  });
  const call = (method,params={},sessionId) => new Promise((resolve,reject) => {
    const id = ++serial;
    const timeout = setTimeout(() => {
      pending.delete(id);
      reject(Error(`Chromium timed out during ${method}`));
    },10000);
    pending.set(id,{resolve,reject,timeout});
    child.stdio[3].write(JSON.stringify({id,method,params,sessionId})+'\0');
  });
  return {call,async stop() {
    if (child.exitCode === null && child.signalCode === null) {
      try { await Promise.race([call('Browser.close'),sleep(700)]); }
      catch {} // Some Chromium builds close the pipe before sending the reply.
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGTERM');
    }
    await Promise.race([closed,sleep(1500)]);
    if (child.exitCode === null && child.signalCode === null) {
      child.kill('SIGKILL');
      await closed;
    }
    await writeFile(join(folder,'responsive-browser.log'),stderr);
  }};
}

async function waitFor(read, message) {
  const deadline = Date.now()+6500;
  do {
    const result = await read();
    if (result) return result;
    await sleep(30);
  } while (Date.now() < deadline);
  assert.fail(message);
}

// Runs through the DevTools inspector, not through a script in the website.
function inspect(nested) {
  const containing = nested ? document.querySelector('iframe') : null;
  const doc = nested ? containing?.contentDocument : document;
  const view = doc?.defaultView;
  if (!doc || !view || doc.readyState !== 'complete' || !doc.querySelector('.desegnos-layout')) return null;
  const siteFrames = [...doc.querySelectorAll('iframe.desegnos-layout')];
  const shown = siteFrames.filter(frame=>{
    const style = view.getComputedStyle(frame);
    return frame.getClientRects().length && style.display !== 'none' && style.visibility === 'visible';
  });
  const width = doc.documentElement.getBoundingClientRect().width;
  const outerWidth = containing?.getBoundingClientRect().width ?? null;
  if (shown.length !== 1) return {count:shown.length,width,outerWidth};
  const live = shown[0];
  const node = live.contentDocument?.querySelector('#shared-headline');
  if (!node || live.contentDocument?.readyState !== 'complete') return null;
  const css = live.contentWindow.getComputedStyle(node);
  return {
    count:shown.length, frames:siteFrames.length, title:live.title, authoredText:node.textContent,
    sameSemanticId:live.contentDocument.querySelectorAll('#shared-headline').length,
    modelId:node.dataset.d, paint:css.backgroundColor,
    outerWidth,width,
    integerInnerWidth:view.innerWidth,
  };
}

const rgb = hex => `rgb(${hex.slice(1).match(/../g).map(x=>parseInt(x,16)).join(', ')})`;

export async function withExport(folder, entry, {allowScripts}, check) {
  const browser = await startBrowser(folder);
  let local;
  try {
    local = await localExport(entry, {allowScripts});
    const {targetId} = await browser.call('Target.createTarget',{url:'about:blank'});
    const {sessionId} = await browser.call('Target.attachToTarget',{targetId,flatten:true});
    const call = (method,params) => browser.call(method,params,sessionId);
    const evaluate = async expression => {
      const reply = await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
      assert.ok(!reply.exceptionDetails,JSON.stringify(reply.exceptionDetails));
      return reply.result.value;
    };
    return await check({call, evaluate, local});
  } finally {
    if (local) {
      local.server.close();
      local.server.closeAllConnections();
    }
    await browser.stop();
  }
}

export async function verifyResponsiveBreakpoints(folder, entry, layouts) {
  const sorted = [...layouts].sort((a,b)=>a.width-b.width);
  return withExport(folder, entry, {allowScripts: false}, async ({call, evaluate, local}) => {
    const resize = width => call('Emulation.setDeviceMetricsOverride',{width,height:360,deviceScaleFactor:1,mobile:false});
    const records = [];
    const sample = async (requested,nested) => {
      if (nested) {
        await evaluate(`document.querySelector('iframe').style.width='${requested}px'`);
      } else await resize(requested);
      // Width and style may be one layout update behind, and a newly visible
      // lazy iframe may load asynchronously. Do not wait away real overlap.
      const actual = await waitFor(async ()=>{
        const row = await evaluate(`(${inspect})(${nested})`);
        const aperture = nested ? row?.outerWidth : row?.width;
        return aperture === requested ? row : null;
      },`Chromium did not expose the ${requested}px viewport (${nested ? 'nested' : 'top-level'})`);
      assert.equal(actual.count,1,`Exactly one layout must be visible at ${requested}px`);
      assert.equal(actual.frames,sorted.length);
      assert.ok(Math.abs(actual.width-requested)<1,`Inner viewport width drift at ${requested}px: ${actual.width}`);
      const expected = sorted.findLast(layout=>actual.width >= layout.width) ?? sorted[0];
      assert.equal(actual.title,expected.label,`Layout at ${requested}px, effective CSS width ${actual.width}px`);
      assert.equal(actual.authoredText,expected.text);
      assert.equal(actual.sameSemanticId,1,'The repeated semantic id is unique within the selected layout');
      assert.equal(actual.modelId,expected.modelId,'The same semantic id resolves to this layout’s model UUID');
      assert.equal(actual.paint,rgb(expected.color),'Authored #shared-headline styling must not leak across layouts');
      records.push({requested,nested,...actual});
    };

    await resize(sorted[0].width-1);
    await call('Page.navigate',{url:`${local.url}/${entry.split(sep).at(-1)}`});
    for (const {width} of sorted) {
      for (const offset of [-1,0,1]) await sample(width+offset,false);
    }
    // Also resize back across both edges in the same page without reloading.
    for (const {width} of [...sorted].reverse()) await sample(width-1,false);
    await resize(sorted.at(-1).width+100);
    await call('Page.navigate',{url:`${local.url}/__responsive_probe__`});
    await waitFor(()=>evaluate("Boolean(document.querySelector('iframe[title=\"Responsive browser test viewport\"]'))"),'Nested browser harness did not load');
    await evaluate(`document.querySelector('iframe').src='/${entry.split(sep).at(-1)}'`);
    for (const {width} of sorted) {
      for (const offset of [-.75,-.25,0,.25,.75]) await sample(width+offset,true);
    }
    const fractional = records.filter(row=>row.nested && row.requested % 1 !== 0);
    const exposesFractionalInnerViewport = fractional.some(row=>row.width%1!==0);
    assert.ok(fractional.every(row=>row.outerWidth===row.requested));
    if (exposesFractionalInnerViewport) {
      assert.ok(fractional.every(row=>row.width===row.requested),'Mixed fractional handling across breakpoints');
    } else {
      assert.ok(fractional.every(row=>row.width===Math.floor(row.requested) || row.width===Math.ceil(row.requested)));
    }
    await writeFile(join(folder,'responsive-breakpoints.json'),JSON.stringify({exposesFractionalInnerViewport,records},null,2));
    return {checks:records.length,exposesFractionalInnerViewport};
  });
}

export async function readExportedLayerBox(folder, entry, width, id) {
  assert.match(id, /^[0-9a-f-]{36}$/);
  return withExport(folder, entry, {allowScripts: false}, async ({call, evaluate, local}) => {
    await call('Emulation.setDeviceMetricsOverride',{width,height:900,deviceScaleFactor:1,mobile:false});
    await call('Page.navigate',{url:`${local.url}/${entry.split(sep).at(-1)}`});
    return waitFor(()=>evaluate(`(() => {
        if (document.readyState !== 'complete') return null;
        const frame = [...document.querySelectorAll('iframe.desegnos-layout')].find(frame=>frame.offsetWidth);
        const doc = frame ? frame.contentDocument : document;
        if (doc?.readyState !== 'complete') return null;
        const node = doc.querySelector('[data-d="${id}"]');
        if (!node) return null;
        for (const animation of node.getAnimations()) animation.cancel();
        const {x,y,width,height} = node.getBoundingClientRect();
        return {x,y,width,height};
      })()`),'An added request layer did not render in the export');
  });
}

// The canonical route owns URL state, not an individual layout's private file.
export async function verifyResponsiveNavigation(folder, entry, destination) {
  return withExport(folder, entry, {allowScripts: true}, async ({call, evaluate, local}) => {
    const resize = width => call('Emulation.setDeviceMetricsOverride',{width,height:360,deviceScaleFactor:1,mobile:false});
    const query = '?name=Zo%C3%AB&next=%2Fbilling';
    const path = '/'+entry.split(sep).at(-1);
    const visible = `[...document.querySelectorAll('iframe.desegnos-layout')].find(f=>f.offsetWidth)`;
    const read = (nodeSelector, label) => waitFor(async () => {
      const row = await evaluate(`(() => {
        const frame = ${visible};
        const child = frame?.contentWindow;
        const node = frame?.contentDocument?.querySelector(${JSON.stringify(nodeSelector)});
        if (!node || node.ownerDocument.readyState !== 'complete') return null;
        return {label:frame.title, y:node.getBoundingClientRect().top, outerPath:location.pathname,
          outerQuery:location.search, innerQuery:child.location.search, innerHash:child.location.hash,
          startup:child.startupRoute};
      })()`);
      return row?.label === label ? row : null;
    }, `Unable to read ${nodeSelector} in the ${label} layout`);
    const records = [];
    for (const [width,label] of [[1440,'Desktop'],[390,'Mobile']]) {
      await resize(width);
      // Use a fresh document even on the second sample at the same canonical URL.
      await call('Page.navigate',{url:'about:blank'});
      await call('Page.navigate',{url:local.url+path+query+'#faq'});
      const row = await read('#faq', label);
      assert.equal(row.outerPath,path);
      assert.equal(row.outerQuery,query);
      assert.equal(row.innerQuery,query);
      assert.equal(row.innerHash,'#faq');
      assert.deepEqual(row.startup,[query,'#faq'],'Author script must get the URL on its first run');
      assert.ok(Math.abs(row.y) < 2, `Deep link must scroll the ${label} section to the top: ${row.y}`);
      records.push({width,...row});
    }
    await resize(1440);
    const switched = await read('#faq','Desktop');
    assert.ok(Math.abs(switched.y) < 2, 'The newly visible layout must also scroll to the requested section');
    await resize(390);
    await read('#faq','Mobile');
    await evaluate(`(${visible}).contentDocument.querySelector('#contact button').click()`);
    const confirmation = await read('#confirmation','Mobile');
    assert.equal(confirmation.outerPath, '/'+destination);
    assert.equal(confirmation.outerQuery,'?name=Fixture');
    assert.equal(confirmation.innerQuery,'?name=Fixture');
    await resize(1440);
    const resized = await read('#confirmation','Desktop');
    assert.equal(resized.outerPath, confirmation.outerPath);
    assert.equal(resized.innerQuery, confirmation.innerQuery);
    await writeFile(join(folder,'responsive-navigation.json'),JSON.stringify({records,switched,confirmation,resized},null,2));
  });
}

// Read the exported copy, not the live editor DOM. Both authored instances
// must retain their unique hook, rendered geometry, and original behavior.
export async function verifyAuthoredEditExport(folder, entry, buttons, moved) {
  return withExport(folder, entry, {allowScripts: true}, async ({call, evaluate, local}) => {
    const check=async(width,label,body)=>{
      await call('Emulation.setDeviceMetricsOverride',{width,height:900,deviceScaleFactor:1,mobile:false});
      await call('Page.navigate',{url:local.url+'/'+entry.split(sep).at(-1)});
      return waitFor(()=>evaluate(`(() => {
        const frame=[...document.querySelectorAll('iframe.desegnos-layout')].find(f=>f.offsetWidth);
        const doc=frame?.contentDocument;
        if (frame?.title!==${JSON.stringify(label)} || doc?.readyState!=='complete') return null;
        const rectangle=node=>{
          const {x,y,width,height}=node.getBoundingClientRect();
          return {x,y,width,height};
        };
        const find=id=>doc.querySelector('[data-d="'+id+'"],[data-desegnos-id="'+id+'"]');
        ${body}
      })()`),'Responsive authored export did not render '+label);
    };
    const actual=await check(1440,'Desktop',`
      const originals=${JSON.stringify(buttons.map(button=>button.id))}.map(find);
      if (originals.some(node=>!node)) return null;
      ${moved?`if (find(${JSON.stringify(moved.id)})) throw Error("The moved layer is still rendered on its old Desktop layout.");`:''}
      return originals.map(node=>{
        doc.title='Before click';
        node.click();
        return {tag:node.localName, label:node.textContent.trim(), semanticId:node.id,
          fill:doc.defaultView.getComputedStyle(node).backgroundColor, clicked:doc.title==='clicked',
          rect:rectangle(node)};
      });
    `);
    for(let i=0;i<buttons.length;i++){
      const row=actual[i];
      assert.ok(row,'The active Desktop must render both saved authored buttons');
      assert.equal(row.tag,'button');
      assert.equal(row.label,'Ship it');
      assert.equal(row.fill,'rgb(229, 27, 169)');
      assert.equal(row.clicked,true,'Both exported buttons must have the authored click handler');
      if (buttons[i].rect) {
        for(const field of ['x','y','width','height']){
          assert.ok(Math.abs(row.rect[field]-buttons[i].rect[field])<1,JSON.stringify(row));
        }
      } else {
        assert.ok(row.rect.width>280 && row.rect.height>135,JSON.stringify(row));
      }
    }
    assert.ok(actual.every(row=>row.semanticId));
    assert.notEqual(actual[0].semanticId,actual[1].semanticId,'Copied markup needs a unique DOM ID as well as a new layer ID');
    if (!moved) return;
    const mobile=await check(390,'Phone',`
      const node=find(${JSON.stringify(moved.id)});
      return node && {rect:rectangle(node),fill:doc.defaultView.getComputedStyle(node).backgroundColor};
    `);
    assert.deepEqual(mobile,{rect:moved.rect,fill:'rgb(128, 0, 255)'});
  });
}

export async function verifyDownload(folder, entry, width, id) {
  const downloadPath = await mkdtemp(join(folder,'downloads-'));
  await withExport(folder, entry, {allowScripts: true}, async ({call, evaluate, local}) => {
    await call('Browser.setDownloadBehavior',{behavior:'allow',downloadPath});
    await call('Emulation.setDeviceMetricsOverride',{width,height:900,deviceScaleFactor:1,mobile:false});
    await call('Page.navigate',{url:local.url+'/'+entry.split(sep).at(-1)});
    const point = await waitFor(()=>evaluate(`(() => {
      const frame = [...document.querySelectorAll('iframe.desegnos-layout')].find(f=>f.offsetWidth);
      const doc = frame ? frame.contentDocument : document;
      if (doc?.readyState !== 'complete') return null;
      const button = doc.querySelector('button[data-d="${id}"]');
      if (!button) return null;
      const box = button.getBoundingClientRect(), offset = frame?.getBoundingClientRect();
      return {x:(offset?.x ?? 0)+box.x+box.width/2,y:(offset?.y ?? 0)+box.y+box.height/2};
    })()`),'The exported button was missing');
    for (const type of ['mousePressed','mouseReleased']) {
      await call('Input.dispatchMouseEvent',{type,...point,button:'left',clickCount:1});
    }
    const bytes = await waitFor(()=>readFile(join(downloadPath,'sample.txt')).catch(error=>{
      if (error.code !== 'ENOENT') throw error;
    }),'Clicking the exported button did not download sample.txt');
    assert.deepEqual(bytes,Buffer.from('Design sample'));
  });
}
