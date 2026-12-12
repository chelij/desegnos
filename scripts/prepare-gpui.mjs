import {cp, mkdir, readFile, readdir, writeFile, access} from 'node:fs/promises';
import {join, resolve, dirname} from 'node:path';
import {fileURLToPath} from 'node:url';
import {runCommand} from './run.mjs';
import {toolchainEnvironment} from './toolchain.mjs';
import {homedir} from 'node:os';
import {patchWaylandSeat} from './gpui-wayland-seat.mjs';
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

const platformPath=join(destination,'src/platform.rs');
const scaleExport=`#[cfg(all(target_os = "linux", feature = "x11"))]
static X11_APPLICATION_UI_SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();

/// Sets an app-specific UI multiplier before the Linux X11 backend is initialized.
#[cfg(all(target_os = "linux", feature = "x11"))]
pub fn set_x11_application_ui_scale(factor: f32) {
    if (0.9..=1.5).contains(&factor) {
        let _ = X11_APPLICATION_UI_SCALE.set(factor);
    }
}

`;
const platformSource=await readFile(platformPath,'utf8');
const platformAnchor="/// Return which compositor we're guessing we'll use.";
if(!platformSource.includes(scaleExport)){
  if(!platformSource.includes(platformAnchor))throw Error('GPUI source changed: missing X11 scale hook');
  await writeFile(platformPath,platformSource.replace(platformAnchor,scaleExport+platformAnchor));
}
const scaleOriginal='        let scale_factor = get_scale_factor(&xcb_connection, &resource_database, x_root_index);';
const scalePatched=scaleOriginal+`
        // An explicit environment override retains its existing, absolute meaning.
        let scale_factor = if std::env::var_os(GPUI_X11_SCALE_FACTOR_ENV).is_some_and(|value| !value.is_empty()) {
            scale_factor
        } else {
            scale_factor * crate::platform::X11_APPLICATION_UI_SCALE.get().copied().unwrap_or(1.0)
        };`;
const scaleClient=await readFile(clientPath,'utf8');
if(!scaleClient.includes(scalePatched)){
  if(!scaleClient.includes(scaleOriginal))throw Error('GPUI source changed: missing X11 scale calculation');
  await writeFile(clientPath,scaleClient.replace(scaleOriginal,scalePatched));
}

const manifestPath=join(destination,'Cargo.toml');
const manifest=await readFile(manifestPath,'utf8');
const portal="[target.'cfg(any(target_os = \"linux\", target_os = \"freebsd\"))'.dependencies.ashpd]\nversion = \"0.11\"";
if(manifest.includes(portal))await writeFile(manifestPath,manifest.replace(portal,portal.replace('"0.11"','"0.12"')));

const resolvedManifest=await readFile(manifestPath,'utf8');
const maintainedManifest=resolvedManifest.replace('version = "=0.10.0"','version = "0.10"');
if(maintainedManifest!==resolvedManifest)await writeFile(manifestPath,maintainedManifest);

const taffyPath=join(destination,'src/taffy.rs');
const taffy=await readFile(taffyPath,'utf8');
const explicitFloats=taffy.replace('minmax(length(0.0), fr(1.0))','minmax(length(0.0_f32), fr(1.0_f32))');
if(explicitFloats!==taffy)await writeFile(taffyPath,explicitFloats);

const bladeShaderPath=join(destination,'src/platform/blade/shaders.wgsl');
const bladeShader=await readFile(bladeShaderPath,'utf8');
const originalPolySample=`fn fs_poly_sprite(input: PolySpriteVarying) -> @location(0) vec4<f32> {
    let sample = textureSample(t_sprite, s_sprite, input.tile_position);`;
const clampedPolySample=`fn fs_poly_sprite(input: PolySpriteVarying) -> @location(0) vec4<f32> {
    let tile = b_poly_sprites[input.sprite_id].tile;
    let origin = vec2<f32>(tile.bounds.origin);
    let size = vec2<f32>(tile.bounds.size);
    let atlas_size = vec2<f32>(textureDimensions(t_sprite, 0));
    let first_texel = (origin + vec2<f32>(0.5)) / atlas_size;
    let last_texel = (origin + size - vec2<f32>(0.5)) / atlas_size;
    let sample = textureSample(t_sprite, s_sprite, clamp(input.tile_position, first_texel, last_texel));`;
if(!bladeShader.includes(clampedPolySample)) {
  if(!bladeShader.includes(originalPolySample))throw Error('GPUI source changed: refusing an unmatched atlas sampling patch');
  await writeFile(bladeShaderPath,bladeShader.replace(originalPolySample,clampedPolySample));
}

async function patchGpuiFile(name, changes) {
  const path=join(destination,'src',name);
  const original=await readFile(path,'utf8');
  let updated=original;
  for(const [before,after] of changes) {
    if(updated.includes(after))continue;
    if(updated.split(before).length!==2)throw Error(`GPUI source changed: refusing an unmatched ${name} patch`);
    updated=updated.replace(before,after);
  }
  if(updated!==original)await writeFile(path,updated);
}

await patchGpuiFile('platform/blade/blade_atlas.rs', [
  [
    '    uploads: Vec<PendingUpload>,',
    `    uploads: Vec<PendingUpload>,
    retired_pending: Vec<AtlasTextureId>,
    retired_submitted: Vec<AtlasTextureId>,`,
  ],
  [
    '            uploads: Vec::new(),',
    `            uploads: Vec::new(),
            retired_pending: Vec::new(),
            retired_submitted: Vec::new(),`,
  ],
  [
    `    pub fn get_texture_info(&self, id: AtlasTextureId) -> BladeTextureInfo {
        let lock = self.0.lock();
        let texture = &lock.storage[id];
        BladeTextureInfo {
            raw_view: texture.raw_view,
        }
    }`,
    `    // Called after submitting the current scene and waiting for the preceding one.
    pub fn reclaim_retired(&self) {
        let mut lock = self.0.lock();
        for id in std::mem::take(&mut lock.retired_submitted) {
            if let Some(mut texture) = lock.storage[id.kind].textures[id.index as usize].take() {
                texture.destroy(&lock.gpu);
                lock.storage[id.kind].free_list.push(id.index as usize);
            }
        }
        lock.retired_submitted = std::mem::take(&mut lock.retired_pending);
    }

    pub fn get_texture_info(&self, id: AtlasTextureId) -> BladeTextureInfo {
        let mut lock = self.0.lock();
        let texture = &lock.storage[id];
        let raw_view = texture.raw_view;
        // A retained scene can still present an old slot. Track that use in the
        // current submission, so its fence also protects the texture.
        if texture.live_atlas_keys == 0
            && let Some(index) = lock.retired_submitted.iter().position(|retired| *retired == id)
        {
            lock.retired_submitted.swap_remove(index);
            lock.retired_pending.push(id);
        }
        BladeTextureInfo { raw_view }
    }`,
  ],
  [
    `        if let Some(mut texture) = texture_slot.take() {
            texture.decrement_ref_count();
            if texture.is_unreferenced() {
                lock.storage[id.kind]
                    .free_list
                    .push(texture.id.index as usize);
                texture.destroy(&lock.gpu);
            } else {
                *texture_slot = Some(texture);
            }
        }`,
    `        if let Some(texture) = texture_slot.as_mut() {
            texture.decrement_ref_count();
            if texture.is_unreferenced() {
                lock.retired_pending.push(id);
            }
        }`,
  ],
  [
    '                .find_map(|texture| texture.allocate(size))',
    `                .filter(|texture| texture.live_atlas_keys != 0)
                .find_map(|texture| texture.allocate(size))`,
  ],
  [
    `        gpu.destroy_texture(self.raw);
        gpu.destroy_texture_view(self.raw_view);`,
    `        gpu.destroy_texture_view(self.raw_view);
        gpu.destroy_texture(self.raw);`,
  ],
]);

await patchGpuiFile('platform/blade/blade_renderer.rs', [
  [
    `        self.wait_for_gpu();
        self.last_sync_point = Some(sync_point);`,
    `        self.wait_for_gpu();
        self.atlas.reclaim_retired();
        self.last_sync_point = Some(sync_point);`,
  ],
]);

await patchGpuiFile('platform.rs', [[
  `    fn remove(&self, key: &AtlasKey);
}`,
  `    fn remove(&self, key: &AtlasKey);
    fn request_upload_trim(&self) {}
}`,
]]);
await patchGpuiFile('window.rs', [[
  '    /// Removes an image from the sprite atlas.',
  `    /// Release idle image upload buffers without removing live images.
    pub fn request_atlas_upload_trim(&self) {
        self.sprite_atlas.request_upload_trim();
    }

    /// Removes an image from the sprite atlas.`,
]]);
await patchGpuiFile('platform/blade/blade_atlas.rs', [
  ['    retired_submitted: Vec<AtlasTextureId>,', `    retired_submitted: Vec<AtlasTextureId>,
    upload_trim_requested: bool,
    copied_uploads_this_frame: bool,`],
  ['            retired_submitted: Vec::new(),', `            retired_submitted: Vec::new(),
            upload_trim_requested: false,
            copied_uploads_this_frame: false,`],
  ['        lock.flush(gpu_encoder);', `        lock.copied_uploads_this_frame = !lock.uploads.is_empty();
        lock.flush(gpu_encoder);`],
  ['    fn remove(&self, key: &AtlasKey) {', `    fn request_upload_trim(&self) {
        self.0.lock().upload_trim_requested = true;
    }

    fn remove(&self, key: &AtlasKey) {`],
  ['    pub(crate) fn destroy(&self) {',
   `    // The preceding submission has completed. Do not release memory
    // referenced by either the current submission or the next one.
    pub fn reclaim_upload_belt(&self) {
        let mut lock = self.0.lock();
        if lock.upload_trim_requested && !lock.copied_uploads_this_frame && lock.uploads.is_empty() {
            lock.upload_trim_requested = false;
            let state = &mut *lock;
            state.upload_belt.destroy(&state.gpu);
        }
    }

    pub(crate) fn destroy(&self) {`],
]);
await patchGpuiFile('platform/blade/blade_renderer.rs', [[
  '        self.last_sync_point = Some(sync_point);',
  `        self.last_sync_point = Some(sync_point);
        self.atlas.reclaim_upload_belt();`,
]]);

await patchWaylandSeat(patchGpuiFile);

const windowSourcePath = join(destination,'src/window.rs');
const windowSource = await readFile(windowSourcePath,'utf8');
const occlusionAnchor = '    /// Creates a new painting layer for the specified bounds.';
const occlusionMethod = `    /// Returns the input-blocking bounds of deferred popovers during paint.
    #[cfg(target_os = "linux")]
    pub fn deferred_occlusion_bounds(&self) -> impl Iterator<Item = Bounds<Pixels>> + '_ {
        self.invalidator.debug_assert_paint();
        self.next_frame.deferred_draws.iter().flat_map(|draw| {
            let range = draw.prepaint_range.start.hitboxes_index..draw.prepaint_range.end.hitboxes_index;
            self.next_frame.hitboxes[range].iter().filter_map(|hitbox| {
                matches!(hitbox.behavior, HitboxBehavior::BlockMouse)
                    .then(|| hitbox.bounds.intersect(&hitbox.content_mask.bounds))
            })
        })
    }

`;
if (!windowSource.includes(occlusionMethod)) {
  if (windowSource.split(occlusionAnchor).length !== 2) throw Error('GPUI source changed: missing popover bounds hook');
  await writeFile(windowSourcePath,windowSource.replace(occlusionAnchor,occlusionMethod+occlusionAnchor));
}
