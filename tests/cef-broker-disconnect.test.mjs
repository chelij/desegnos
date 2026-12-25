// Regression: never turn the documented CEF broker EOF status into a blanket exception.
import assert from 'node:assert/strict';
import {expectedGpuBrokerDisconnect} from './native/gpui-cef-lifecycle.mjs';
const stage='Selecting reopened page', closing=new Set([stage,'Return Home']);
const row=(pid,role,originalParent)=>({pid,identity:`${pid}:123`,role,originalParent,nsPids:[pid],disabledSandbox:false});
const observed=[row(100,'browser',80),row(110,'zygote',100),row(120,'gpu-process',110),row(130,'broker',120)];
const zombie={...observed[3],ppid:852,state:'Z',exitStatus:256,seccomp:2,noNewPrivileges:1,stage,observedOffset:60};
const signals=[{sender:100,child:120,signal:15,stage,offset:30}];
const waits=[{process:'subprocess',parent:110,child:120,signal:15,code:0,stage,offset:70},
  {process:'worker',parent:80,child:100,signal:0,code:0,stage,offset:90}];
const check=(z=zombie,o=observed,w=waits,s=signals)=>expectedGpuBrokerDisconnect(z,o,w,s,closing);
assert.equal(check(),true,'Owned GPU shutdown socket close is documented');
for(const patch of [{role:'renderer'},{exitStatus:512},{state:'S'},{ppid:120},{stage:'Pan and zoom'},
  {observedOffset:20},{seccomp:0},{noNewPrivileges:0},{disabledSandbox:true},{identity:'130:456'}]){
  assert.equal(check({...zombie,...patch}),false,JSON.stringify(patch));
}
assert.equal(check(zombie,observed.slice(0,3)),false,'Untracked broker');
assert.equal(check(zombie,[...observed,{...row(120,'gpu-process',110),identity:'120:other'}]),false,'Ambiguous reused parent PID');
assert.equal(check(zombie,observed.map(r=>r.pid===120?{...r,role:'renderer'}:r)),false,'Wrong parent role');
assert.equal(check(zombie,observed.map(r=>r.pid===110?{...r,originalParent:99}:r)),false,'Wrong browser ownership');
assert.equal(check(zombie,observed,waits,[]),false,'No intentional GPU signal');
for(const patch of [{sender:101},{child:131},{signal:9},{stage:'Return Home'},{offset:80}]){
  assert.equal(check(zombie,observed,waits,[{...signals[0],...patch}]),false,JSON.stringify(patch));
}
assert.equal(check(zombie,observed,waits.slice(1)),false,'GPU not reaped');
assert.equal(check(zombie,observed,waits.slice(0,1)),false,'Browser not cleanly reaped');
for(const patch of [{signal:9},{parent:111},{code:1},{stage:'Return Home'},{offset:10}]){
  assert.equal(check(zombie,observed,[{...waits[0],...patch},waits[1]]),false,JSON.stringify(patch));
}
assert.equal(check(zombie,observed,[waits[0],{...waits[1],code:1}]),false,'Browser abnormal exit');

const cleanGpu={...waits[0],signal:0,offset:60};
const lateBrowser={...waits[1],stage:'Return Home',offset:100};
assert.equal(check(zombie,observed,[cleanGpu,lateBrowser]),true,'Exact owned signal followed by normal GPU exit and later clean browser reap');
assert.equal(check(zombie,observed,[cleanGpu,lateBrowser],[]),false,'Clean exit without intentional GPU signal cannot excuse broker');
assert.equal(check(zombie,observed,[cleanGpu,{...lateBrowser,stage:'Pan and zoom'}]),false,'Browser reap in unrelated active workflow');
assert.equal(check(zombie,observed,[cleanGpu,{...lateBrowser,offset:50}]),false,'Browser reaped before GPU');
for(const [sender,offset] of [[100,25],[120,40]]) {
  assert.equal(check(zombie,observed,waits,[...signals,{sender,child:130,signal:15,stage,offset}]),false,'Direct broker signal disqualifies EOF proof');
}
for(const pid of [100,110,120,130]) {
  assert.equal(check(zombie,observed.map(r=>r.pid===pid?{...r,disabledSandbox:true}:r)),false,'Sandbox-disabling flag in owned chain');
}

console.log('CEF broker audit: exact owned intentional GPU disconnect accepted; unrelated or premature exits remain failures.');
