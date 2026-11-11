// Keep upstream source out of Git; apply the pinned release's X11 compatibility fixes.
import {cp, mkdir, readFile, readdir, writeFile, access} from 'node:fs/promises';
import {join, resolve, dirname} from 'node:path';
import {fileURLToPath} from 'node:url';
import {runCommand} from './run.mjs';
import {toolchainEnvironment} from './toolchain.mjs';
import {homedir} from 'node:os';
const root=resolve(dirname(fileURLToPath(import.meta.url)),'..');
const original=`impl rwh::HasWindowHandle for X11Window {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        unimplemented!()
    }
}`;
const patched=`impl rwh::HasWindowHandle for X11Window {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let id = NonZeroU32::new(self.0.x_window).ok_or(rwh::HandleError::Unavailable)?;
        let handle = rwh::XlibWindowHandle::new(id.get().into());
        // The X11 window is owned by self and remains live for this borrow.
        Ok(unsafe { rwh::WindowHandle::borrow_raw(handle.into()) })
    }
}`;

const destination=join(root,'.tools/gpui-prototype/gpui');
const path=join(destination,'src/platform/linux/x11/window.rs');
let existing='';try{existing=await readFile(path,'utf8');}catch{}
if(!existing.includes(patched)) {
  const registry=join(toolchainEnvironment().CARGO_HOME??join(homedir(),'.cargo'),'registry/src');
  async function find(){for(const index of await readdir(registry)){const candidate=join(registry,index,'gpui-0.2.2');try{await access(candidate);return candidate;}catch{}}}
  let source;try{source=await find();}catch{}
  if(!source){await runCommand('cargo',['info','gpui@0.2.2'],{cwd:'/tmp'});source=await find();}
  if(!source)throw Error('Could not find the published gpui 0.2.2 source in the Cargo cache');
  const text=await readFile(join(source,'src/platform/linux/x11/window.rs'),'utf8');
  if(!text.includes(original))throw Error('GPUI source changed: refusing to apply an unmatched X11 patch');
  await mkdir(dirname(destination),{recursive:true});
  await cp(source,destination,{recursive:true});
  await writeFile(path,text.replace(original,patched));
}

// Synchronous X11 queries during setup can move MapNotify/Expose into XCB's
// userspace queue, leaving its socket unreadable when the event loop begins.
// Drain that queue once so presentation starts without a mouse event.
const clientPath=join(destination,'src/platform/linux/x11/client.rs');
const originalRun='        event_loop.run(None, &mut self.clone(), |_| {}).log_err();';
const patchedRun=`        // Drain setup events already buffered inside XCB before polling its socket.
        let connection = self.0.borrow().xcb_connection.clone();
        self.process_x11_events(&connection).log_err();
        event_loop.run(None, &mut self.clone(), |_| {}).log_err();`;
const client=await readFile(clientPath,'utf8');
if(!client.includes(patchedRun)) {
  if(!client.includes(originalRun))throw Error('GPUI source changed: refusing an unmatched X11 startup patch');
  await writeFile(clientPath,client.replace(originalRun,patchedRun));
}

// GPUI's async-std portal and Tauri/rfd's Tokio portal cannot share ashpd 0.11
// features in a workspace build. The next API-compatible portal release keeps
// the two hosts' runtime selections independent.
const manifestPath=join(destination,'Cargo.toml');
const manifest=await readFile(manifestPath,'utf8');
const portal="[target.'cfg(any(target_os = \"linux\", target_os = \"freebsd\"))'.dependencies.ashpd]\nversion = \"0.11\"";
if(manifest.includes(portal))await writeFile(manifestPath,manifest.replace(portal,portal.replace('"0.11"','"0.12"')));

// The old exact macOS patch-version pin also prevents workspace resolution on
// Linux after newer TLS packages require the maintained 0.10 patch release.
const resolvedManifest=await readFile(manifestPath,'utf8');
const maintainedManifest=resolvedManifest.replace('version = "=0.10.0"','version = "0.10"');
if(maintainedManifest!==resolvedManifest)await writeFile(manifestPath,maintainedManifest);

// Keep the published layout code compatible with the pinned compiler's explicit float rules.
const taffyPath=join(destination,'src/taffy.rs');
const taffy=await readFile(taffyPath,'utf8');
const explicitFloats=taffy.replace('minmax(length(0.0), fr(1.0))','minmax(length(0.0_f32), fr(1.0_f32))');
if(explicitFloats!==taffy)await writeFile(taffyPath,explicitFloats);
