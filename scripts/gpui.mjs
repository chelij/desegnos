import {spawn} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import {toolchainEnvironment} from './toolchain.mjs';
import {runCommand} from './run.mjs';
import {xvfbEnvironment} from './xvfb.mjs';

const root=fileURLToPath(new URL('../',import.meta.url));
const args=process.argv.slice(2);
const command=['dev','build'].includes(args[0])?args.shift():'dev';
const options=new Set(args);
const allowed=new Set(['--release','--hardware','--software','--no-build','--interactive']);
for(const option of options)if(!allowed.has(option))throw Error(`Unknown option: ${option}. Use --release, --hardware, --software or --no-build.`);
const release=options.has('--release');
const software=options.has('--software');
const gpuFailure=/(NoSupportedDeviceFound|Unable to init GPU context|Failed to initialize X11 client)/;
function launch(binary,environment){
  return new Promise((resolve,reject)=>{
    let gpu=false;
    const child=spawn(binary,[],{cwd:root,env:environment,stdio:['inherit','inherit','pipe']});
    const forward=signal=>child.kill(signal);
    process.on('SIGINT',forward);process.on('SIGTERM',forward);
    child.stderr.on('data',chunk=>{
      const text=chunk.toString();
      process.stderr.write(chunk);
      if(gpuFailure.test(text))gpu=true;
    });
    child.once('error',reject);
    child.once('exit',(code,signal)=>{
      process.off('SIGINT',forward);process.off('SIGTERM',forward);
      if(signal)console.error(`Desegnos stopped (${signal}).`);
      resolve({code:code??1,gpu});
    });
  });
}
try{
  await import('./prepare-gpui.mjs');
  if(!options.has('--no-build'))await runCommand('cargo',['build','-p','desegnos-ui','-p','desegnos-desktop',...(release?['--release','--features','custom-protocol']:[])],{cwd:root});
  if(command==='build')process.exit(0);
  const suffix=process.platform==='win32'?'.exe':'';
  const binary=join(root,'target',release?'release':'debug',`desegnos-gpui${suffix}`);
  const native=join(root,'target',release?'release':'debug',`desegnos${suffix}`);
  const environment=target=>{
    const env=xvfbEnvironment(toolchainEnvironment(),target);
    env.WEBKIT_DISABLE_DMABUF_RENDERER='1';
    env.DESEGNOS_NATIVE_BINARY=native;
    if(target){env.LIBGL_ALWAYS_SOFTWARE='1';env.GALLIUM_DRIVER='llvmpipe';}
    return env;
  };
  let result;
  if(software){
    result=await launch(binary,environment(true));
  }else{
    result=await launch(binary,environment(false));
    if(result.code!==0&&result.gpu){
      console.error('Desegnos could not create a GPU context. Retrying with software rendering; run `npm run desktop -- --software` to skip this next time.');
      result=await launch(binary,environment(true));
    }
  }
  process.exitCode=result.code;
}catch(error){console.error(error.message);process.exitCode=error.exitCode??1;}
