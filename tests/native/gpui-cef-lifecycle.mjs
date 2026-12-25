// Run through the real launcher: node tests/native/gpui-editor.mjs --entry --cef-lifecycle [--dark] [--hardware]
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {existsSync, readFileSync, readlinkSync, readdirSync} from 'node:fs';
import {readdir, stat, writeFile} from 'node:fs/promises';
import {dirname, join} from 'node:path';
import {promisify} from 'node:util';
import {setTimeout as delay} from 'node:timers/promises';

const exec = promisify(execFile);
const sigterm = 15, namespaceSigtermExit = 256-sigterm;
const first = [224,61,49], edited = [34,148,232], second = [37,209,129], marker = [254,227,43];

// Chromium 156's sandbox syscall broker intentionally exits with code 1
// when its client's IPC socket closes (EOF/ECONNRESET), not only on error.
// https://raw.githubusercontent.com/chromium/chromium/156.0.8078.129/sandbox/linux/syscall_broker/broker_process.cc#L81-L89
// https://raw.githubusercontent.com/chromium/chromium/156.0.8078.129/sandbox/linux/syscall_broker/broker_host.cc#L564-L595
// Accept only a tracked orphaned broker from the *exact* GPU process that
// its own outgoing browser intentionally terminated and its zygote reaped
// during the same closing step (its clean browser reap may be drained later).
// Do not excuse unrelated broker errors or alter
// the worker's sandbox, actual process handling, or other exit checks.
export function expectedGpuBrokerDisconnect(zombie, observed, waits, signals, closing) {
  if (zombie.role!=='broker'||zombie.exitStatus!==(1<<8)||zombie.state!=='Z'||
      zombie.disabledSandbox||zombie.seccomp!==2||zombie.noNewPrivileges!==1||
      !closing.has(zombie.stage)||!Number.isSafeInteger(zombie.observedOffset)) return false;
  const unique = pid => {
    const matches=observed.filter(row=>row.pid===pid);
    return matches.length===1?matches[0]:undefined;
  };
  const broker=unique(zombie.pid);
  if (!broker||broker.identity!==zombie.identity||broker.role!=='broker'||
      broker.nsPids.length!==1||broker.disabledSandbox||broker.originalParent===zombie.ppid) return false;
  const gpu=unique(broker.originalParent);
  if (!gpu||gpu.role!=='gpu-process'||gpu.nsPids.length!==1||gpu.disabledSandbox) return false;
  const zygote=unique(gpu.originalParent);
  const browser=zygote&&unique(zygote.originalParent);
  if (!zygote||zygote.role!=='zygote'||zygote.nsPids.length!==1||zygote.disabledSandbox||
      !browser||browser.role!=='browser'||browser.nsPids.length!==1||browser.disabledSandbox) return false;
  const sameStage = row=>row.stage===zombie.stage&&Number.isSafeInteger(row.offset);
  const stopped=signals.find(row=>sameStage(row)&&row.sender===browser.pid&&
    row.child===gpu.pid&&row.signal===sigterm&&row.offset<=zombie.observedOffset);
  if (!stopped||signals.some(row=>row.child===broker.pid)) return false;
  // The GPU can handle its requested shutdown and exit 0 instead of dying
  // from SIGTERM (observed in the real launcher). Both require the exact
  // successful audited signal from its own browser, never just a clean exit.
  const gpuReap=waits.find(row=>sameStage(row)&&row.process==='subprocess'&&
    row.parent===zygote.pid&&row.child===gpu.pid&&[sigterm,0].includes(row.signal)&&row.code===0&&row.offset>=stopped.offset);
  if (!gpuReap) return false;
  // A browser wait can be delivered just after the next closing marker.
  // Require the exact owned clean reap in audited order, not an arbitrary
  // worker with a clean exit in a completely different workflow phase.
  return waits.some(row=>closing.has(row.stage)&&Number.isSafeInteger(row.offset)&&row.process==='worker'&&
    row.parent===browser.originalParent&&row.child===browser.pid&&row.code===0&&row.signal===0&&row.offset>=gpuReap.offset);
}

function processRow(pid) {
  try {
    const stat = readFileSync(`/proc/${pid}/stat`, 'utf8');
    const end = stat.lastIndexOf(')');
    const fields = stat.slice(end+2).split(' '); // Starts at field 3, state.
    const comm = stat.slice(stat.indexOf('(')+1,end);
    const argv = readFileSync(`/proc/${pid}/cmdline`,'utf8');
    const status = readFileSync(`/proc/${pid}/status`, 'utf8');
    const kib = field => Number(status.match(new RegExp(`^${field}:\\s+(\\d+)`,'m'))?.[1] ?? 0);
    return {
      pid, identity:`${pid}:${fields[19]}`, ppid:Number(fields[1]),
      nsPids:(status.match(/^NSpid:\s+([^\n]+)/m)?.[1] ?? String(pid)).trim().split(/\s+/).map(Number),
      rssKiB:kib('VmRSS'), anonKiB:kib('RssAnon'), fileKiB:kib('RssFile'), shmemKiB:kib('RssShmem'),
      backend:argv.includes('--gpui-backend'),
      seccomp:kib('Seccomp'), noNewPrivileges:kib('NoNewPrivs'),
      disabledSandbox:argv.split('\0').some(arg=>arg==='--no-sandbox'||arg==='--disable-seccomp-filter-sandbox'),
      state:fields[0], exitStatus:fields[49] === undefined ? null : Number(fields[49]),
      comm, runTemp:argv.match(/--user-data-dir=([^\s\0]+)/)?.[1],
      utility:argv.match(/--utility-sub-type=([^\s\0]+)/)?.[1], role:comm.startsWith('desegnos-cef') ?
        (argv.match(/(?:^|[\s\0])--type=([^\s\0]+)/)?.[1] ?? (argv ? 'browser' : 'unknown')) : null,
    };
  } catch (error) {
    if (!['ENOENT','ESRCH','EACCES','EPERM'].includes(error.code)) throw error;
    return null;
  }
}

function processTree(pid) {
  const queue = [pid], seen = new Set(), rows = [];
  while (queue.length) {
    const next = queue.shift();
    if (seen.has(next)) continue;
    seen.add(next);
    const row = processRow(next);
    if (!row) continue;
    rows.push(row);
    try {
      for (const tid of readdirSync(`/proc/${next}/task`)) {
        try {
          const children = readFileSync(`/proc/${next}/task/${tid}/children`, 'utf8').trim();
          if (children) queue.push(...children.split(/\s+/).map(Number));
        } catch (error) {
          if (!['ENOENT','ESRCH','EACCES','EPERM'].includes(error.code)) throw error;
        }
      }
    } catch (error) {
      if (!['ENOENT','ESRCH','EACCES','EPERM'].includes(error.code)) throw error;
    }
  }
  return rows;
}

// Optional diagnosis for the owned editor only: mapping sizes, not mapped data.
function mappingTotals(pid) {
  const rows = new Map();
  let total;
  for (const line of readFileSync(`/proc/${pid}/smaps`,'utf8').split('\n')) {
    const mapping = line.match(/^[\da-f]+-[\da-f]+\s+([rwxps-]+)\s+[\da-f]+\s+[\da-f:]+\s+\d+(?:\s+(.*))?$/i);
    if (mapping) {
      const path = mapping[2]?.replace(/ \(deleted\)$/,'');
      const key = path?.startsWith('/') ? path.split('/').at(-1)
        : path || (mapping[1].endsWith('s') ? '(anonymous shared)' : '(anonymous private)');
      total = rows.get(key) ?? {maps:0,rssKiB:0,pssKiB:0,anonymousKiB:0,privateDirtyKiB:0,sharedDirtyKiB:0};
      total.maps++;
      rows.set(key,total);
    } else if (total) {
      const value = line.match(/^(Rss|Pss|Anonymous|Private_Dirty|Shared_Dirty):\s+(\d+) kB$/);
      const field = value && {Rss:'rssKiB',Pss:'pssKiB',Anonymous:'anonymousKiB',Private_Dirty:'privateDirtyKiB',Shared_Dirty:'sharedDirtyKiB'}[value[1]];
      if (field) total[field] += Number(value[2]);
    }
  }
  return [...rows].sort((a,b)=>b[1].rssKiB-a[1].rssKiB).slice(0,30);
}

const fatalStderr = /^(?!CEF_(?:WAIT|SIGNAL) ).*(?:stack smashing|stack protector|\bSIG(?:ABRT|SEGV|KILL|ILL|BUS|TERM)\b|segmentation fault|core dumped|check failed|\bFATAL\b|(?:cef|renderer|subprocess|gpu process|zygote|worker).*(?:terminated|abnormal|crash|killed|(?:exit|died).*(?:status|code|signal))).*$/gim;

async function waitFor(read, message, timeout=6000) {
  const until = Date.now()+timeout;
  do {
    const result = await read();
    if (result) return result;
    await delay(80);
  } while (Date.now()<until);
  assert.fail(message);
}

export async function verifyCefLifecycle({folder,child,editorPid,input,shot,key,window:{x,y,width,height},stderr}) {
  const tmp = process.env.TMPDIR;
  assert.ok(Buffer.byteLength(tmp)>107,'Use an inherited TMPDIR longer than the Linux Unix-socket path budget');
  const theme = process.env.GPUI_EDITOR_THEME ?? 'light';
  const renderer = process.env.DESEGNOS_HARDWARE_RENDERING==='1' ? 'hardware' : 'software';
  const memory = {}, maps = {};
  let sandbox = null;
  const stages = [];
  const mark = name => {
    stages.push({name,offset:stderr().length});
    console.log(`CEF lifecycle: ${name}`);
  };
  const stageAt = offset => stages.findLast(s=>s.offset<=offset)?.name ?? 'startup';
  const seen = new Map(), abnormal = new Map(), workerRoots = new Set();
  const scan = () => {
    const rows = processTree(child.pid);
    for (const known of seen.values()) {
      if (rows.some(row=>row.identity===known.identity)) continue;
      const row = processRow(known.pid);
      if (row?.identity===known.identity) rows.push(row);
    }
    for (const row of rows) if (row.role) {
      if (row.runTemp?.endsWith('/.cef-profile')) workerRoots.add(dirname(row.runTemp));
      const role = row.role === 'unknown' ? seen.get(row.identity)?.role ?? row.role : row.role;
      const previous = seen.get(row.identity);
      seen.set(row.identity, {...row,role,utility:row.utility ?? previous?.utility,
        disabledSandbox:row.disabledSandbox||!!previous?.disabledSandbox,
        // Keep the observed ownership and namespace even after a child is reparented.
        originalParent:previous?.originalParent ?? row.ppid, firstStage:previous?.firstStage ?? stages.at(-1)?.name});
      if (row.state === 'Z' && row.exitStatus && !abnormal.has(row.identity))
        abnormal.set(row.identity,{...row,role,stage:stages.at(-1)?.name,observedOffset:stderr().length});
    }
    return rows;
  };
  const monitor = setInterval(scan, 20).unref();
  const roots = async () => {
    const inherited = (await readdir(tmp)).filter(name=>
      /^(desegnos-osr-|\.?org\.chromium\.Chromium\.)/.test(name)).map(name=>join(tmp,name));
    return [...new Set([...inherited,...[...workerRoots].filter(path=>existsSync(path))])];
  };
  const workerRows = () => scan().filter(row=>row.role);
  const strayWorkers = () => {
    const actual = [];
    for (const entry of readdirSync('/proc')) {
      if (!/^\d+$/.test(entry)) continue;
      try {
        if (!readFileSync(`/proc/${entry}/comm`,'utf8').startsWith('desegnos-cef')) continue;
      } catch (error) {
        if (!['ENOENT','ESRCH','EACCES','EPERM'].includes(error.code)) throw error;
        continue;
      }
      const row = processRow(Number(entry));
      if (row?.runTemp && (row.runTemp.startsWith(tmp+'/') || workerRoots.has(dirname(row.runTemp)))) actual.push(row);
    }
    return actual;
  };
  const waits = () => Array.from(stderr().matchAll(/^CEF_WAIT (\w+) parent=(\d+) child=(\d+) exit=(\d+) signal=(\d+) process=(\w+)$/gm),
    row=>{
      const [,call,parent,child,code,signal,process] = row;
      return {call,parent:Number(parent),child:Number(child),code:Number(code),signal:Number(signal),process,stage:stageAt(row.index),offset:row.index};
    });
  const signals = () => Array.from(stderr().matchAll(/^CEF_SIGNAL sender=(\d+) child=(\d+) signal=(\d+)$/gm),
    row=>({sender:Number(row[1]),child:Number(row[2]),signal:Number(row[3]),stage:stageAt(row.index),offset:row.index}));

  const assessExit = () => {
    const allWaits = waits();
    const allSignals = signals();
    const known = new Map([...seen.values()].map(row=>[row.pid,row]));
    const browsers = new Set(allWaits.filter(row=>row.process==='worker').map(row=>row.child));
    const closing = new Set(['Selecting initial page','Switching page','Return Home','Close last project',
      'Selecting reopened page','Quit via window protocol']);
    const waitObserved = allWaits.filter(row=>row.code||row.signal);
    const expectedKind = new Set(['gpu-process','renderer','utility']);
    const owner = pid => {
      const visited = new Set();
      while (pid>0 && !visited.has(pid)) {
        if (browsers.has(pid)) return pid;
        visited.add(pid);
        pid = known.get(pid)?.originalParent ?? 0;
      }
    };
    const wasIntentionallyStopped = (pid, stage) => {
      const row = known.get(pid);
      if (!expectedKind.has(row?.role)) return false;
      return allSignals.some(event=>event.signal===sigterm && event.child===pid &&
        closing.has(event.stage) && event.stage===stage && owner(pid)===event.sender);
    };
    // Chromium POSIX Process::Terminate deliberately sends SIGTERM during browser
    // teardown. Its PID-namespace init translates signal N to exit code 256-N.
    // Never forgive a raw signal or synthetic exit code unless this exact child
    // received SIGTERM from its own outgoing CEF browser in the closing step.
    // https://raw.githubusercontent.com/chromium/chromium/156.0.8078.129/base/process/process_posix.cc
    // https://raw.githubusercontent.com/chromium/chromium/156.0.8078.129/sandbox/linux/services/namespace_sandbox.h
    const intentionalWait = wait => {
      if (wait.process!=='subprocess' || !((wait.signal===sigterm && !wait.code) ||
          (wait.code===namespaceSigtermExit && !wait.signal))) return false;
      return allSignals.some(event => {
        if (!wasIntentionallyStopped(event.child,wait.stage)) return false;
        const row = known.get(event.child);
        const parent = known.get(row.originalParent);
        if (row.pid===wait.child && row.nsPids.length===1) return true;
        if (!parent) return false;
        const parentDepth = parent.nsPids.length;
        return row.nsPids[parentDepth-1]===wait.child &&
          parent.nsPids.at(-1)===wait.parent;
      });
    };
    const expectedWaits = waitObserved.filter(intentionalWait);
    const observed=[...seen.values()];
    const expectedBrokerDisconnects=[...abnormal.values()].filter(zombie=>
      expectedGpuBrokerDisconnect(zombie,observed,allWaits,allSignals,closing));
    const brokerIds=new Set(expectedBrokerDisconnects.map(row=>row.identity));
    return {
      expectedWaits,expectedBrokerDisconnects,
      unexpectedWaits:waitObserved.filter(wait=>!intentionalWait(wait)),
      unexpectedZombies:[...abnormal.values()].filter(zombie=>
        !brokerIds.has(zombie.identity)&&
        !([sigterm,namespaceSigtermExit << 8].includes(zombie.exitStatus) && wasIntentionallyStopped(zombie.pid,zombie.stage))),
    };
  };

  const mib = kb=>Math.round(kb/1024*100)/100;
  const rss = () => {
    const rows = processTree(child.pid);
    const details = new Map();
    for (const row of rows) {
      const name = row.role ? 'cef' : row.backend ? 'backend' :
        row.pid===editorPid ? 'editor' : row.pid===child.pid ? 'launcher' : 'other';
      const total = details.get(name) ?? {count:0,rssKiB:0,anonKiB:0,fileKiB:0,shmemKiB:0};
      total.count += 1;
      for (const key of ['rssKiB','anonKiB','fileKiB','shmemKiB']) total[key] += row[key];
      details.set(name,total);
    }
    return {
      total:mib(rows.reduce((sum,row)=>sum+row.rssKiB,0)),
      byRole:Object.fromEntries([...details].map(([name,t])=>[name,
        {count:t.count,rssMiB:mib(t.rssKiB),anonMiB:mib(t.anonKiB),fileMiB:mib(t.fileKiB),shmemMiB:mib(t.shmemKiB)}])),
    };
  };
  const sampleMemory = async name => {
    // Sum launcher/editor/backend and their descendants. Shared pages may be counted twice.
    const samples = [];
    for (let i=0;i<5;i++) { samples.push(rss()); if (i<4) await delay(100); }
    samples.sort((a,b)=>a.total-b.total);
    memory[name] = {medianMiB:samples[2].total,minMiB:samples[0].total,
      maxMiB:samples.at(-1).total,byRole:samples[2].byRole};
    if (process.env.DESEGNOS_CEF_LIFECYCLE_SMAPS==='1') maps[name]=mappingTotals(editorPid);
  };
  const click = (p,count=1)=>input({action:'click',point:p,count});
  const ui = async (name,word,region) => {
    const png = join(folder,name+'.png');
    await shot(name);
    const [l,t,r,b] = region;
    const cropped = join(folder,name+'-ocr.png');
    await exec('python3',['-c',`
from PIL import Image
import sys
src,out,*coords=sys.argv[1:]
im=Image.open(src).crop(tuple(map(int,coords)))
im.resize((im.width*2,im.height*2)).save(out)
`,png,cropped,...region.map(String)]);
    const {stdout} = await exec('tesseract',[cropped,'stdout','--psm','11','tsv']);
    const match = stdout.split('\n').map(line=>line.split('\t')).find(c=>word.test(c[11]?.trim() ?? ''));
    assert.ok(match, `Couldn't locate ${word} in ${png}`);
    const found={x:l+Math.round((Number(match[6])+Number(match[8])/2)/2),
      y:t+Math.round((Number(match[7])+Number(match[9])/2)/2)};
    assert.ok(found.x<r && found.y<b);
    return found;
  };
  const art = async colors => JSON.parse((await exec('python3',['-c',`
import json,os,sys
from PIL import ImageGrab
x,y,w,h=map(int,sys.argv[1:5])
colors=[tuple(c) for c in json.loads(sys.argv[5])]
im=ImageGrab.grab(xdisplay=os.environ['DISPLAY']).convert('RGB')
result={}
for row in range(y+140,y+h-100,5):
    for col in range(x+100,x+w-275,5):
        c=im.getpixel((col,row))
        if c in colors:
            l,t,r,b=result.get(c,(col,row,col,row))
            result[c]=(min(l,col),min(t,row),max(r,col),max(b,row))
print(json.dumps([{'x':(a[0]+a[2])//2,'y':(a[1]+a[3])//2,'width':a[2]-a[0]}
                  if (a:=result.get(c)) else None for c in colors]))
`,...([x,y,width,height,JSON.stringify(colors)].map(String))])).stdout);
  const waitColor = color => waitFor(async()=> (await art([color]))[0],`Live CEF color ${color} never appeared`);
  const open = async name => {
    await click(await ui(name,/^Lifecycle$/,[x+105,y+305,x+830,y+615]));
    await waitFor(async()=>/Lifecycle probe/.test((await input({action:'inspect'})).window.title),'Fixture did not open');
    await waitFor(()=>{
      assert.doesNotMatch(stderr(),/Socket path too long/,'A long inherited TMPDIR must not crash CEF');
      return workerRows().some(row=>row.role==='browser'&&row.state!=='Z');
    },'CEF did not start');
  };
  const selectPage = async (name,word,color) => {
    const row = await ui(name,word,[x+width-262,y+Math.floor(height*.65),x+width-5,y+height-28]);
    await click(row,2); // The Layers row focuses that artboard and fits its bounds.
    const paint = await waitColor(color);
    await waitFor(()=>workerRows().filter(row=>row.ppid===editorPid && row.role==='browser').length===1,
      'Only the current page may keep a CEF browser alive');
    return paint;
  };
  const clean = async stage => {
    await waitFor(async()=> !workerRows().length && !strayWorkers().length && !(await roots()).length,`${stage} left CEF PIDs or canvas temp directories`);
  };
  const ended = new Promise((resolve,reject)=>{
    child.once('error',reject);
    child.once('close',(code,signal)=>resolve({code,signal}));
  });
  let result, passed = false;
  try {
    assert.equal((await input({action:'inspect'})).window.title,'Desegnos');
    await clean('Fresh Home');
    await sampleMemory('freshHome');
    mark('Opening fixture');
    await open('home-launch');
    mark('Selecting initial page');
    await selectPage('page-one',/^Desktop$/,first);
    sandbox = await waitFor(()=>{
      const rows = workerRows();
      assert.ok(rows.every(row=>!row.disabledSandbox),'CEF was launched with sandbox-disabling flags');
      const browser = rows.find(row=>row.role==='browser'&&row.ppid===editorPid);
      const renderer = rows.find(row=>row.role==='renderer'&&row.nsPids.length>1
        &&row.seccomp===2&&row.noNewPrivileges===1);
      if (!browser || !renderer) return false;
      return {browser:readlinkSync(`/proc/${browser.pid}/exe`),
        renderer:{pid:renderer.pid,nsPids:renderer.nsPids,seccomp:renderer.seccomp,noNewPrivileges:renderer.noNewPrivileges}};
    },'Live CEF renderer did not enter a sandboxed PID namespace');
    const privateRoot = await waitFor(()=>[...workerRoots].find(path=>existsSync(path)),
      'No private worker directory was observed');
    assert.ok(!privateRoot.startsWith(tmp+'/'),'CEF still used the oversized temp path');
    const permissions = await stat(privateRoot);
    assert.equal(permissions.uid,process.getuid());
    assert.equal(permissions.mode & 0o777,0o700,'The short fallback must keep worker files private');
    await sampleMemory('openProject');
    mark('Pan and zoom');
    await key('h'); // Pan tool through its documented shortcut, not a stale toolbar row.
    const anchor = await waitColor(marker);
    await input({action:'wheel',point:anchor,direction:'up',count:13,modifiers:['Control']});
    const zoomed = await waitFor(async()=>{
      const [paint] = await art([marker]);
      return paint?.width>anchor.width*1.35 && paint;
    },'Control-wheel did not enlarge the live CEF marker');
    await input({action:'drag',from:zoomed,to:{x:zoomed.x+82,y:zoomed.y+54}});
    await waitFor(async()=>{
      const [paint] = await art([marker]);
      return paint?.x>zoomed.x+55 && paint?.y>zoomed.y+32;
    },'The hand-tool pan did not move the live CEF marker');
    await key('v');
    // Edit the authored CSS in the actual Code pane. A different color must
    // appear in CEF, proving the command really applied instead of typing into canvas.
    mark('Editing CSS');
    const code = await ui('status-code',/^Code$/,[x+70,y+height-27,x+width-95,y+height]);
    await click(code);
    await delay(350);
    await key('a',['Control']);
    await input({action:'text',text:'html,body{margin:0;background:#2294e8}main{height:900px}'});
    await key('Return',['Control']);
    await waitColor(edited);
    await click(code);
    await key('s',['Control']);
    mark('Switching page');
    await selectPage('second-page',/^Second$/,second);
    mark('Return Home');
    await key('n',['Control']);
    await waitFor(async()=> (await input({action:'inspect'})).window.title==='Desegnos','Return Home did not complete');
    await clean('Return Home');
    await sampleMemory('returnedHome');
    await delay(5000); // Give idle graphics/resource cleanup time to finish.
    await sampleMemory('settledHome');
    const retired = new Set(seen.keys());
    mark('Reopen fixture');
    await open('home-reopen');
    mark('Selecting reopened page');
    await selectPage('reopened-page-one',/^Desktop$/,edited);
    assert.ok(workerRows().some(row=>row.role==='browser' && !retired.has(row.identity)),
      'Reopening must start a new CEF process');
    mark('Close last project');
    // Close the actual tab (not the Home command, which intentionally keeps it open).
    await click(await ui('last-project-menu',/^Menu$/,[x,y,x+width,y+50]));
    await delay(260);
    await click(await ui('last-project-close',/^Close$/,[x,y+45,x+width,y+460]));
    await waitFor(async()=> (await input({action:'inspect'})).window.title==='Desegnos','Last tab did not close');
    await clean('Close last project');
    await sampleMemory('closedLastProject');
    mark('Reopen fixture');
    await open('home-after-last-close');
    mark('Selecting reopened page');
    await selectPage('reopened-after-last-close',/^Desktop$/,edited);
    mark('Quit via window protocol');
    await input({action:'close'});
    result = await waitFor(()=>Promise.race([ended,delay(60,false)]),'Launcher did not quit normally');
    await clean('Quitting editor');
    console.log(`CEF lifecycle RSS (${theme}): ${JSON.stringify(memory)}`);
    assert.deepEqual(result,{code:0,signal:null},'Application launcher exited abnormally');
    const reaped = new Set(waits().filter(row=>row.process==='worker').map(row=>row.child));
    const browsers = [...seen.values()].filter(row=>row.role==='browser' && row.originalParent===editorPid);
    assert.ok(reaped.size>=2,'The editor must reap at least one CEF browser per visit');
    assert.ok(browsers.every(row=>reaped.has(row.pid)),'An observed CEF browser was not reaped by its editor');
    assert.ok(waits().some(row=>row.process==='subprocess'),'CEF child reaping was not observed by the Linux wait-status audit');
    const {unexpectedWaits,unexpectedZombies,expectedBrokerDisconnects} = assessExit();
    console.log(`CEF lifecycle documented broker disconnects: ${expectedBrokerDisconnects.length}`);
    assert.deepEqual(unexpectedWaits,[],'CEF parent reaped abnormal child exit or signal');
    assert.deepEqual(unexpectedZombies,[],'Observed abnormal CEF process wait status');
    assert.deepEqual(stderr().match(fatalStderr) ?? [],[],'CEF/process termination warning in app stderr');
    assert.ok(memory.freshHome.maxMiB<=512 && memory.settledHome.maxMiB<=512,'Home exceeded the 512 MiB empty-editor budget');
    passed = true;
  } finally {
    if (!result) await shot('lifecycle-incomplete').catch(()=>{});
    clearInterval(monitor);
    const remaining = workerRows(), directories = await roots();
    await writeFile(join(folder,'cef-lifecycle.json'),JSON.stringify({
      passed,theme,renderer,memory,maps,sandbox,exit:result,observedCef:[...seen.values()],abnormal:[...abnormal.values()],
      inheritedTempBytes:Buffer.byteLength(tmp),workerRoots:[...workerRoots],
      remaining,directories,waits:waits(),signals:signals(),...assessExit(),strayWorkers:strayWorkers(),stderrWarnings:stderr().match(fatalStderr) ?? [],
    },null,2));
  }
}
