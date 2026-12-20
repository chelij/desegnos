// Automated save -> reopen -> export -> Desktop/Phone Chromium audit for a .desegnos site.
// Always operates on a safe SQLite online-backup snapshot; never modifies the source project.
// Usage: node scripts/verify-desegnos-site.mjs [path/to/site.desegnos] [--release]
import assert from 'node:assert/strict';
import {execFile,spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdir,mkdtemp,readdir,readFile,stat,writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {createInterface} from 'node:readline';
import {basename,extname,join,resolve,sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';
import {createPrivateXdg,desktopState,checkDesktop,stopGroup,exit as childExit} from './native-guard.mjs';
import {resolveXvfbRun,resolveDbusRunSession,xvfbEnvironment} from './xvfb.mjs';

const exec = promisify(execFile);
const root = fileURLToPath(new URL('../',import.meta.url));
const defaultSite = '/home/cheli/Documents/Desegnos/desegnos-home.desegnos';
const mimeTypes = {
  '.html':'text/html; charset=utf-8','.css':'text/css; charset=utf-8','.js':'text/javascript; charset=utf-8',
  '.mjs':'text/javascript; charset=utf-8','.json':'application/json; charset=utf-8','.svg':'image/svg+xml',
  '.png':'image/png','.jpg':'image/jpeg','.jpeg':'image/jpeg','.webp':'image/webp','.gif':'image/gif',
  '.ico':'image/x-icon','.woff2':'font/woff2','.woff':'font/woff','.ttf':'font/ttf','.otf':'font/otf',
};

function parseArgs(argv) {
  let site = defaultSite, release = false, isolated = false;
  for (const arg of argv.slice(2)) {
    if (arg === '--isolated') isolated = true;
    else if (arg === '--release') release = true;
    else if (!arg.startsWith('--')) site = resolve(arg);
  }
  return {site,release,isolated};
}

async function sqliteBackup(source, destination) {
  await exec('python3',['-c',`
import sqlite3, sys
from pathlib import Path
src_path, dst_path = sys.argv[1], sys.argv[2]
src = sqlite3.connect(Path(src_path).as_uri() + '?mode=ro&immutable=0', uri=True, timeout=10)
dst = sqlite3.connect(dst_path)
try:
    src.backup(dst)
finally:
    dst.close()
    src.close()
`,source,destination],{timeout:30000});
}

function summarizeProject(project) {
  return project.pages.map(page => ({
    id:page.id, name:page.name, path:page.path, output:page.output, included:page.included,
    sizes:(page.sizes ?? []).map(size => ({
      id:size.id, label:size.label, width:size.width, height:size.height,
      elements:(size.elements ?? []).length,
      htmlBytes:(size.code?.html ?? '').length,
      cssBytes:(size.code?.css ?? '').length,
      jsBytes:(size.code?.js ?? '').length,
    })),
  }));
}

async function listHtmlPages(dir, prefix = '') {
  const found = [];
  for (const entry of await readdir(dir,{withFileTypes:true})) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    const full = join(dir,entry.name);
    if (entry.isDirectory()) found.push(...await listHtmlPages(full,rel));
    else if (entry.name.endsWith('.html')) found.push(rel);
  }
  return found.sort();
}

async function serveDirectory(exportRoot) {
  const resolvedRoot = resolve(exportRoot);
  const server = createServer(async (req, res) => {
    try {
      const urlPath = decodeURIComponent(new URL(req.url,'http://127.0.0.1').pathname);
      const target = resolve(resolvedRoot,'.' + (urlPath.endsWith('/') ? urlPath + 'index.html' : urlPath));
      if (!target.startsWith(resolvedRoot + sep) && target !== resolvedRoot) {
        res.writeHead(404).end();
        return;
      }
      const data = await readFile(target);
      res.writeHead(200,{
        'Content-Type':mimeTypes[extname(target).toLowerCase()] ?? 'application/octet-stream',
        'Cache-Control':'no-store',
      }).end(data);
    } catch {
      res.writeHead(404).end();
    }
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  return {server, origin:`http://127.0.0.1:${server.address().port}`};
}

async function startChromium(folder) {
  const profile = await mkdtemp(join(folder,'chromium-'));
  const env = {...process.env};
  for (const key of ['DISPLAY','WAYLAND_DISPLAY','WAYLAND_SOCKET','XAUTHORITY','DBUS_SESSION_BUS_ADDRESS']) delete env[key];
  for (const [key,name] of [['XDG_RUNTIME_DIR','runtime'],['XDG_CACHE_HOME','cache'],['XDG_CONFIG_HOME','config'],['XDG_DATA_HOME','data']]) {
    env[key] = join(profile,name);
    await mkdir(env[key],{mode:0o700});
  }
  const child = spawn(process.env.DESEGNOS_CHROMIUM ?? 'chromium',[
    '--headless','--no-first-run','--no-default-browser-check','--disable-background-networking',
    '--disable-component-update','--disable-sync','--disable-extensions','--disable-gpu','--hide-scrollbars',
    '--password-store=basic','--remote-debugging-pipe',`--user-data-dir=${profile}`,
  ],{env,stdio:['ignore','ignore','pipe','pipe','pipe']});
  const pending = new Map();
  const listeners = new Map();
  let serial = 0, buffer = '', stderr = '';
  const closed = new Promise(resolve => child.once('close',resolve));
  const fail = error => {
    for (const entry of pending.values()) {clearTimeout(entry.timer); entry.reject(error);}
    pending.clear();
  };
  child.stderr.on('data',chunk => {stderr += chunk;});
  child.on('error',fail);
  child.on('exit',(code,signal) => fail(Error(`Chromium exited (${code ?? signal}): ${stderr.trim()}`)));
  child.stdio[4].on('data',chunk => {
    buffer += chunk.toString('utf8');
    let end;
    while ((end = buffer.indexOf('\0')) !== -1) {
      const msg = JSON.parse(buffer.slice(0,end));
      buffer = buffer.slice(end + 1);
      if (msg.id) {
        const entry = pending.get(msg.id);
        if (entry) {
          pending.delete(msg.id);
          clearTimeout(entry.timer);
          msg.error ? entry.reject(Error(msg.error.message)) : entry.resolve(msg.result);
        }
      } else if (msg.method) {
        for (const fn of listeners.get(msg.method) ?? []) fn(msg.params,msg.sessionId);
      }
    }
  });
  const send = (method, params = {}, sessionId = undefined) => new Promise((resolve, reject) => {
    const id = ++serial;
    const timer = setTimeout(() => {pending.delete(id); reject(Error(`Chromium timed out on ${method}`));},25000);
    pending.set(id,{resolve,reject,timer});
    const payload = sessionId ? {id,method,params,sessionId} : {id,method,params};
    child.stdio[3].write(`${JSON.stringify(payload)}\0`);
  });
  const on = (method, fn) => {
    if (!listeners.has(method)) listeners.set(method,new Set());
    listeners.get(method).add(fn);
    return () => listeners.get(method)?.delete(fn);
  };
  const stop = async () => {
    if (child.exitCode === null && !child.killed) {
      try {await send('Browser.close');} catch {}
      child.kill('SIGTERM');
    }
    await closed;
  };
  return {send,on,stop};
}

async function auditViewport(browser, {origin, pageRel, width, height, label, screenshotPath, exportRoot}) {
  const {targetId} = await browser.send('Target.createTarget',{url:'about:blank'});
  const {sessionId} = await browser.send('Target.attachToTarget',{targetId,flatten:true});
  const consoleErrors = [], pageExceptions = [], failedRequests = [];
  const urlsById = new Map();
  const offs = [
    browser.on('Runtime.consoleAPICalled',(p,sid) => {
      if (sid === sessionId && p.type === 'error') {
        consoleErrors.push(p.args.map(a => a.value ?? a.description ?? '').join(' '));
      }
    }),
    browser.on('Runtime.exceptionThrown',(p,sid) => {
      if (sid === sessionId) pageExceptions.push(p.exceptionDetails?.exception?.description ?? p.exceptionDetails?.text ?? 'Exception');
    }),
    browser.on('Network.requestWillBeSent',(p,sid) => {
      if (sid === sessionId) urlsById.set(p.requestId,p.request.url);
    }),
    browser.on('Network.responseReceived',(p,sid) => {
      if (sid === sessionId && p.response.status >= 400 && p.response.url.startsWith(origin)) {
        failedRequests.push({url:p.response.url,status:p.response.status});
      }
    }),
    browser.on('Network.loadingFailed',(p,sid) => {
      if (sid === sessionId && !p.canceled) {
        const url = urlsById.get(p.requestId) ?? p.requestId;
        if (url.startsWith(origin)) failedRequests.push({url,error:p.errorText});
      }
    }),
  ];
  try {
    await browser.send('Page.enable',{},sessionId);
    await browser.send('Runtime.enable',{},sessionId);
    await browser.send('Network.enable',{},sessionId);
    await browser.send('Emulation.setDeviceMetricsOverride',{
      width,height,deviceScaleFactor:1,mobile:width <= 500,
    },sessionId);
    const loaded = new Promise(resolve => {
      const off = browser.on('Page.loadEventFired',(_,sid) => {if (sid === sessionId) {off(); resolve();}});
    });
    await browser.send('Page.navigate',{url:`${origin}/${pageRel}`},sessionId);
    await loaded;
    await browser.send('Runtime.evaluate',{
      expression:'document.fonts ? document.fonts.ready.then(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))) : Promise.resolve()',
      awaitPromise:true,
    },sessionId);

    const {result} = await browser.send('Runtime.evaluate',{
      returnByValue:true,
      expression:`(() => {
        const doc = document.documentElement;
        const body = document.body;
        const imgs = [...document.querySelectorAll('img')].map(img => ({
          src: img.getAttribute('src') || '',
          complete: img.complete,
          naturalWidth: img.naturalWidth,
          naturalHeight: img.naturalHeight,
        }));
        const brokenImages = imgs.filter(i => !i.complete || i.naturalWidth === 0);
        const anchors = [...document.querySelectorAll('a[href]')].map(a => a.getAttribute('href') || '');
        const textLen = (body?.innerText || '').trim().length;
        return {
          title: document.title,
          innerWidth: window.innerWidth,
          scrollWidth: Math.max(doc.scrollWidth, body ? body.scrollWidth : 0),
          scrollHeight: Math.max(doc.scrollHeight, body ? body.scrollHeight : 0),
          overflowPx: Math.max(0, Math.max(doc.scrollWidth, body ? body.scrollWidth : 0) - window.innerWidth),
          imageCount: imgs.length,
          brokenImages,
          textLength: textLen,
          anchors,
        };
      })()`,
    },sessionId);
    const metrics = result.value;

    const brokenLocalLinks = [];
    for (const href of metrics.anchors) {
      if (!href || href.startsWith('#') || /^(?:https?:|mailto:|tel:|javascript:)/i.test(href)) continue;
      const clean = href.split(/[?#]/)[0];
      if (!clean) continue;
      const resolved = resolve(exportRoot, clean.startsWith('/') ? '.' + clean : clean);
      try {await stat(resolved);} catch {brokenLocalLinks.push(href);}
    }

    const {data} = await browser.send('Page.captureScreenshot',{
      format:'png',captureBeyondViewport:true,fromSurface:true,
    },sessionId);
    await writeFile(screenshotPath,Buffer.from(data,'base64'));

    return {
      page:pageRel, viewport:label, width, height,
      title:metrics.title,
      scrollWidth:metrics.scrollWidth,
      scrollHeight:metrics.scrollHeight,
      overflowPx:metrics.overflowPx,
      textLength:metrics.textLength,
      imageCount:metrics.imageCount,
      brokenImages:metrics.brokenImages,
      brokenLocalLinks,
      consoleErrors,
      pageExceptions,
      failedRequests,
      screenshot:screenshotPath,
    };
  } finally {
    for (const off of offs) off();
    try {await browser.send('Target.closeTarget',{targetId});} catch {}
  }
}

const args = parseArgs(process.argv);
if (!args.isolated) {
  await mkdir(join(root,'test-results'),{recursive:true});
  const evidence = await mkdtemp(join(root,'test-results/site-audit-'));
  const scratch = join(evidence,'session');
  await mkdir(scratch);
  const before = await desktopState();
  const env = xvfbEnvironment({
    ...process.env,
    SITE_AUDIT_EVIDENCE:evidence,
    SITE_AUDIT_SOURCE:args.site,
    SITE_AUDIT_RELEASE:args.release ? '1' : '0',
    DESEGNOS_DESKTOP_DISPLAY:process.env.DISPLAY ?? '',
    WEBKIT_DISABLE_DMABUF_RENDERER:'1',
  });
  await createPrivateXdg(scratch,env);
  env.DESEGNOS_DATA_DIR = join(scratch,'app-data');
  const child = spawn(resolveXvfbRun(),[
    '-d','-e',join(evidence,'xvfb.log'),'-s','-screen 0 1600x1100x24',
    resolveDbusRunSession(),'--','node',fileURLToPath(import.meta.url),'--isolated',
  ],{cwd:root,env,stdio:'inherit',detached:true});
  let code;
  try {code = await childExit(child);}
  finally {
    await stopGroup(child.pid);
    await writeFile(join(evidence,'desktop-check.json'),JSON.stringify(await checkDesktop(before),null,2));
  }
  console.log(`Audit evidence: ${evidence}`);
  process.exitCode = code;
} else {
  assert.match(process.env.DISPLAY,/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
  const evidence = process.env.SITE_AUDIT_EVIDENCE;
  const sourcePath = process.env.SITE_AUDIT_SOURCE;
  const profile = process.env.SITE_AUDIT_RELEASE === '1' ? 'release' : 'debug';
  const binary = join(root,'target',profile,'desegnos');
  const snapshotPath = join(evidence,basename(sourcePath));
  const exportDir = join(evidence,'export');
  const shotsDir = join(evidence,'screenshots');
  await mkdir(exportDir,{recursive:true});
  await mkdir(shotsDir,{recursive:true});

  console.log(`1. Snapshotting ${sourcePath} (read-only SQLite backup)...`);
  await sqliteBackup(sourcePath,snapshotPath);

  const backend = spawn(binary,['--gpui-backend'],{env:process.env,stdio:['pipe','pipe','inherit']});
  const pending = new Map();
  let serial = 0;
  createInterface({input:backend.stdout}).on('line',line => {
    try {
      const value = JSON.parse(line);
      const done = pending.get(value.id);
      if (done) {pending.delete(value.id); value.error ? done.reject(value.error) : done.resolve(value.value);}
    } catch {}
  });
  const call = (command, params = {}) => new Promise((resolve, reject) => {
    const id = ++serial;
    const timer = setTimeout(() => {pending.delete(id); reject(Error(`Timeout on ${command}`));},30000);
    pending.set(id,{resolve:v => {clearTimeout(timer); resolve(v);},reject:e => {clearTimeout(timer); reject(e);}});
    backend.stdin.write(JSON.stringify({id,command,args:params}) + '\n');
  });

  let openedSummary, reopenedSummary, exportResult;
  try {
    console.log('2. Opening snapshot, testing Save -> Reopen round-trip, and exporting...');
    const opened = await call('open_project',{path:snapshotPath});
    openedSummary = summarizeProject(opened.project);
    const saved = await call('save_project_checked',{saveAs:false});
    assert.equal(saved.status,'saved',`Expected saved status, got ${JSON.stringify(saved)}`);
    const reopened = await call('open_project',{path:snapshotPath});
    reopenedSummary = summarizeProject(reopened.project);
    assert.deepEqual(reopenedSummary,openedSummary,'Save -> Reopen changed project pages, layouts, or code lengths');

    exportResult = await call('prepare_export',{
      projectId:reopened.project.id,
      revision:reopened.project.revision,
      destination:exportDir,
      pageIds:[],
      preview:false,
      buildBehaviours:false,
    });
    assert.equal(exportResult.status,'ready',`Export failed: ${JSON.stringify(exportResult)}`);
  } finally {
    backend.kill('SIGTERM');
  }

  const exportedPath = exportResult.result.path;
  const htmlPages = await listHtmlPages(exportedPath);
  assert.ok(htmlPages.length > 0,'Export produced no HTML pages');
  console.log(`3. Auditing ${htmlPages.length} exported page(s) in Chromium at Desktop (1440x900) and Phone (390x844)...`);

  const {server, origin} = await serveDirectory(exportedPath);
  const browser = await startChromium(evidence);
  const audits = [];
  const failures = [];
  try {
    const viewports = [
      {label:'desktop',width:1440,height:900},
      {label:'phone',width:390,height:844},
    ];
    for (const pageRel of htmlPages) {
      for (const vp of viewports) {
        const slug = pageRel.replace(/[/.]/g,'-');
        const shot = join(shotsDir,`${slug}-${vp.label}-${vp.width}.png`);
        const entry = await auditViewport(browser,{
          origin,pageRel,width:vp.width,height:vp.height,label:vp.label,screenshotPath:shot,exportRoot:exportedPath,
        });
        audits.push(entry);
        if (entry.overflowPx > 1) failures.push(`${pageRel} [${vp.label}]: horizontal overflow ${entry.overflowPx}px`);
        if (entry.brokenImages.length) failures.push(`${pageRel} [${vp.label}]: ${entry.brokenImages.length} broken image(s)`);
        if (entry.brokenLocalLinks.length) failures.push(`${pageRel} [${vp.label}]: broken local links: ${entry.brokenLocalLinks.join(', ')}`);
        if (entry.consoleErrors.length) failures.push(`${pageRel} [${vp.label}]: console errors: ${entry.consoleErrors.join(' | ')}`);
        if (entry.pageExceptions.length) failures.push(`${pageRel} [${vp.label}]: exceptions: ${entry.pageExceptions.join(' | ')}`);
        if (entry.failedRequests.length) failures.push(`${pageRel} [${vp.label}]: failed requests: ${JSON.stringify(entry.failedRequests)}`);
        if (entry.textLength === 0) failures.push(`${pageRel} [${vp.label}]: empty page text`);
      }
    }
  } finally {
    await browser.stop();
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }

  const report = {
    source:sourcePath,
    exportedPath,
    pages:reopenedSummary,
    audits,
    failures,
  };
  await writeFile(join(evidence,'audit-report.json'),JSON.stringify(report,null,2));

  console.log('\nPages & layouts:');
  for (const page of reopenedSummary) {
    const sizes = page.sizes.map(s => `${s.label} ${s.width}x${s.height} (${s.elements} els, ${s.htmlBytes}B HTML, ${s.cssBytes}B CSS)`).join(', ');
    console.log(`  - ${page.name} (${page.path}): ${sizes}`);
  }
  console.log('\nBrowser audit:');
  for (const a of audits) {
    console.log(`  - ${a.page} [${a.viewport} ${a.width}px]: overflow=${a.overflowPx}px, imgs=${a.imageCount} (broken=${a.brokenImages.length}), errors=${a.consoleErrors.length + a.pageExceptions.length}, 404s=${a.failedRequests.length}, shot=${basename(a.screenshot)}`);
  }

  if (failures.length) {
    console.error('\nFAILURES:');
    for (const f of failures) console.error(`  - ${f}`);
    process.exitCode = 1;
  } else {
    console.log('\nPASS: Save -> Reopen -> Export -> Desktop & Phone Chromium audit succeeded.');
  }
}
