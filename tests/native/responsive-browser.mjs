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

async function localExport(entry) {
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
        'Content-Security-Policy': "default-src 'self'; script-src 'none'; style-src 'self' 'unsafe-inline'; object-src 'none'; frame-src 'self'",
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
    modelId:node.dataset.d, paint:css.backgroundColor, shellScripts:doc.scripts.length,
    outerWidth,width,
    integerInnerWidth:view.innerWidth,
  };
}

const rgb = hex => `rgb(${hex.slice(1).match(/../g).map(x=>parseInt(x,16)).join(', ')})`;

export async function verifyResponsiveBreakpoints(folder, entry, layouts) {
  const sorted = [...layouts].sort((a,b)=>a.width-b.width);
  const browser = await startBrowser(folder);
  let local;
  try {
    local = await localExport(entry);
    const {targetId} = await browser.call('Target.createTarget',{url:'about:blank'});
    const {sessionId} = await browser.call('Target.attachToTarget',{targetId,flatten:true});
    const call = (method,params) => browser.call(method,params,sessionId);
    const evaluate = async expression => {
      const reply = await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
      assert.ok(!reply.exceptionDetails,JSON.stringify(reply.exceptionDetails));
      return reply.result.value;
    };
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
      assert.equal(actual.shellScripts,0);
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
  } finally {
    if (local) {
      local.server.close();
      local.server.closeAllConnections();
    }
    await browser.stop();
  }
}
