// Run the actual native editor and its existing project/AI service host.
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
const allowed=new Set(['--release','--hardware','--no-build','--interactive']);
for(const option of options)if(!allowed.has(option))throw Error(`Unknown option: ${option}. Use --release, --hardware or --no-build.`);
const release=options.has('--release');
try{
  await import('./prepare-gpui.mjs');
  if(!options.has('--no-build'))await runCommand('cargo',['build','-p','desegnos-ui','-p','desegnos-desktop',...(release?['--release','--features','custom-protocol']:[])],{cwd:root});
  if(command==='build')process.exit(0);
  const env=xvfbEnvironment(toolchainEnvironment(),!options.has('--hardware'));
  // Keep the working Linux startup path explicit; hardware rendering is opt-in
  // until the user's Vulkan/WebKit driver combination has been verified.
  env.WEBKIT_DISABLE_DMABUF_RENDERER='1';
  if(!options.has('--hardware')){env.LIBGL_ALWAYS_SOFTWARE='1';env.GALLIUM_DRIVER='llvmpipe';}
  const suffix=process.platform==='win32'?'.exe':'';
  const binary=join(root,'target',release?'release':'debug',`desegnos-gpui${suffix}`);
  env.DESEGNOS_NATIVE_BINARY=join(root,'target',release?'release':'debug',`desegnos${suffix}`);
  const child=spawn(binary,[],{cwd:root,env,stdio:'inherit'});
  const forward=signal=>child.kill(signal);
  process.on('SIGINT',forward);process.on('SIGTERM',forward);
  process.exitCode=await new Promise((resolve,reject)=>{child.once('error',reject);child.once('exit',(code,signal)=>{if(signal)console.error(`Desegnos stopped (${signal}).`);resolve(code??1);});});
}catch(error){console.error(error.message);process.exitCode=error.exitCode??1;}
