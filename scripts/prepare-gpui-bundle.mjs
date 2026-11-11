// Build the native frontend before Tauri bundles the existing service host and GPUI sidecar.
import {cp,mkdir,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {runCommand} from './run.mjs';
import {toolchainEnvironment} from './toolchain.mjs';
const root=fileURLToPath(new URL('../',import.meta.url)),env=toolchainEnvironment();
await import('./prepare-gpui.mjs');
const target=env.CARGO_BUILD_TARGET;
await runCommand('cargo',['build','-p','desegnos-ui','--release',...(target?['--target',target]:[])],{cwd:root,env});
const metadata=JSON.parse(await runCommand('cargo',['metadata','--no-deps','--format-version','1'],{cwd:root,env,capture:true}));
const host=target??(await runCommand('rustc',['-vV'],{env,capture:true})).match(/^host: (.+)$/m)?.[1];
if(!host)throw Error('Could not determine the native bundle target');
const suffix=host.includes('windows')?'.exe':'';
const directory=join(root,'target','gpui-sidecar');
await mkdir(directory,{recursive:true});
await cp(join(metadata.target_directory,...(target?[target]:[]),'release',`desegnos-gpui${suffix}`),join(directory,`desegnos-gpui-${host}${suffix}`));
// The overlay is generated into ignored build output and used only by packaging.
await writeFile(join(directory,'tauri.gpui.conf.json'),JSON.stringify({bundle:{externalBin:[join(directory,'desegnos-gpui')]}}));
