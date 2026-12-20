import {spawn} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import {toolchainEnvironment} from './toolchain.mjs';
import {runCommand} from './run.mjs';
import {xvfbEnvironment} from './xvfb.mjs';
import {prepareCef} from './prepare-cef.mjs';

const root=fileURLToPath(new URL('../',import.meta.url));
const args=process.argv.slice(2);
const command=['dev','build'].includes(args[0])?args.shift():'dev';
const options=new Set(args);
const allowed=new Set(['--release','--hardware','--software','--no-build','--interactive']);
for(const option of options)if(!allowed.has(option))throw Error(`Unknown option: ${option}. Use --release, --hardware, --software or --no-build.`);
const release=options.has('--release');
const software=options.has('--software');
function launch(binary,launchArgs,environment){
  return new Promise((resolve,reject)=>{
    const child=spawn(binary,launchArgs,{cwd:root,env:environment,stdio:'inherit'});
    const forward=signal=>child.kill(signal);
    process.on('SIGINT',forward);process.on('SIGTERM',forward);
    child.once('error',reject);
    child.once('exit',(code,signal)=>{
      process.off('SIGINT',forward);process.off('SIGTERM',forward);
      if(signal)console.error(`Desegnos stopped (${signal}).`);
      resolve({code:code??1});
    });
  });
}
try{
  await import('./prepare-gpui.mjs');
  const env=toolchainEnvironment();
  const target=env.CARGO_BUILD_TARGET;
  const metadata=JSON.parse(await runCommand('cargo',['metadata','--offline','--no-deps','--format-version','1'],{cwd:root,env,capture:true}));
  const directory=join(metadata.target_directory,...(target?[target]:[]),release?'release':'debug');
  if(!options.has('--no-build')){
    await prepareCef({destination:join(directory,'cef'), env});
    await runCommand('cargo',['build','-p','desegnos-ui','-p','desegnos-desktop',...(release?['--release']:[])],{cwd:root,env});
  }
  if(command==='build')process.exit(0);
  const suffix=(target ? target.includes('windows') : process.platform==='win32')?'.exe':'';
  const binary=join(directory,`desegnos-gpui${suffix}`);
  const native=join(directory,`desegnos${suffix}`);
  const linuxEntry=process.platform==='linux' && (!target || target.includes('linux'));
  const entry=linuxEntry?native:binary;
  const environment=target=>{
    const base=toolchainEnvironment();
    const wayland=process.platform==='linux' && base.DESEGNOS_NATIVE_WAYLAND==='1'
      && (base.WAYLAND_DISPLAY || base.WAYLAND_SOCKET);
    const env=xvfbEnvironment(base,target);
    if(wayland) {
      for(const name of ['WAYLAND_DISPLAY','WAYLAND_SOCKET','QT_QPA_PLATFORM']) {
        if(base[name]) env[name]=base[name]; else delete env[name];
      }
      env.GDK_BACKEND='wayland';
      env.XDG_SESSION_TYPE='wayland';
    }
    env.WEBKIT_DISABLE_DMABUF_RENDERER='1';
    env.DESEGNOS_NATIVE_BINARY=native;
    if(target){env.LIBGL_ALWAYS_SOFTWARE='1';env.GALLIUM_DRIVER='llvmpipe';}
    if(linuxEntry){
      if(target)env.DESEGNOS_SOFTWARE_RENDERING='1';
      else delete env.DESEGNOS_SOFTWARE_RENDERING;
    }
    return env;
  };
  const launchArgs=linuxEntry && software ? ['--software'] : [];
  const result=await launch(entry,launchArgs,environment(software));
  process.exitCode=result.code;
}catch(error){console.error(error.message);process.exitCode=error.exitCode??1;}
