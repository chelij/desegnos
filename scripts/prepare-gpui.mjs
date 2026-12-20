import {cp, mkdir, readFile, readdir, writeFile, access} from 'node:fs/promises';
import {join, resolve, dirname} from 'node:path';
import {fileURLToPath} from 'node:url';
import {runCommand} from './run.mjs';
import {toolchainEnvironment} from './toolchain.mjs';
import {homedir,tmpdir} from 'node:os';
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
  if(!source){await runCommand('cargo',['info','gpui@0.2.2'],{cwd:tmpdir(),env:toolchainEnvironment()});source=await find();}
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
  await patchSource(join(destination,'src',name),changes);
}

async function patchSource(path, changes) {
  const original=await readFile(path,'utf8');
  let updated=original;
  for(const [before,after] of changes) {
    if(updated.includes(after))continue;
    if(updated.split(before).length!==2)throw Error(`GPUI source changed: refusing an unmatched patch for ${path}`);
    updated=updated.replace(before,after);
  }
  if(updated!==original)await writeFile(path,updated);
}

// Keep gpui-component's native Find/Replace UI, but let a match scroll in
// either direction. Its directional cursor scroll prevented Find from wrapping.
const component = join(dirname(destination),'gpui-component');
const searchSource = join(component,'src/input/search.rs');
try { await access(searchSource); } catch {
  const registry = join(toolchainEnvironment().CARGO_HOME??join(homedir(),'.cargo'),'registry/src');
  async function locateComponent() {
    for (const index of await readdir(registry).catch(()=>[])) {
      const candidate = join(registry,index,'gpui-component-0.5.1');
      try { await access(join(candidate,'Cargo.toml')); return candidate; } catch {}
    }
  }
  let source = await locateComponent();
  if (!source) {
    await runCommand('cargo',['info','gpui-component@0.5.1'],{cwd:tmpdir(),env:toolchainEnvironment()});
    source = await locateComponent();
  }
  if (!source) throw Error('Could not find gpui-component 0.5.1 in the Cargo cache');
  await cp(source,component,{recursive:true});
}
await patchSource(searchSource, [
  [`        search_panel.update(cx, |this, _| {
            this.matcher.update(&text);
        });`, `        search_panel.update(cx, |this, cx| {
            this.matcher.update(&text);
            cx.notify();
        });`],
  [`        if let Some(visible_range_offset) = visible_range_offset {
            self.matcher
                .update_cursor_by_offset(visible_range_offset.start);
        }
        cx.notify();`, `        if let Some(visible_range_offset) = visible_range_offset {
            self.matcher
                .update_cursor_by_offset(visible_range_offset.start);
        }
        self.reveal(self.matcher.matched_ranges.get(self.matcher.current_match_ix).cloned(), cx);`],
  [`        if let Some(range) = self.matcher.next_back() {
            self.editor.update(cx, |state, cx| {
                state.scroll_to(range.start, Some(MoveDirection::Up), cx);
            });
        }
    }

    fn next(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(range) = self.matcher.next() {
            self.editor.update(cx, |state, cx| {
                state.scroll_to(range.end, Some(MoveDirection::Down), cx);
            });
        }`, `        let range = self.matcher.next_back();
        self.reveal(range, cx);
    }

    fn next(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.matcher.next();
        self.reveal(range, cx);
    }

    fn reveal(&mut self, range: Option<Range<usize>>, cx: &mut Context<Self>) {
        if let Some(range) = range {
            self.editor.update(cx, |state, cx| state.scroll_to(range.start, None, cx));
        }
        cx.notify();`],
]);

await patchSource(join(component,'src/input/state.rs'), [
  [`    /// The deferred scroll offset to apply on next layout.
    pub(crate) deferred_scroll_offset: Option<Point<Pixels>>,`, `    /// The deferred scroll offset to apply on next layout.
    pub(crate) deferred_scroll_offset: Option<Point<Pixels>>,
    /// Position queued for \`scroll_position_to_top\` before first layout.
    pub(crate) deferred_scroll_to_top: Option<Position>,`],
  [`            deferred_scroll_offset: None,`, `            deferred_scroll_offset: None,
            deferred_scroll_to_top: None,`],
  [`        self.move_to(offset, None, cx);
        self.update_preferred_column();
        self.focus(window, cx);
    }`, `        self.move_to(offset, None, cx);
        self.update_preferred_column();
        self.focus(window, cx);
    }

    /// Scroll the viewport so the given (0-based) [\`Position\`] is aligned to the top.
    pub fn scroll_position_to_top(
        &mut self,
        position: impl Into<Position>,
        cx: &mut Context<Self>,
    ) {
        let position: Position = position.into();
        let Some(last_layout) = self.last_layout.as_ref() else {
            self.deferred_scroll_to_top = Some(position);
            cx.notify();
            return;
        };
        self.deferred_scroll_to_top = None;
        let offset = self.text.position_to_offset(&position);
        let point = self.text.offset_to_point(offset);
        let line_height = last_layout.line_height;
        let mut row_offset_y = px(0.);
        for (ix, wrap_line) in self.text_wrapper.lines.iter().enumerate() {
            if ix == point.row {
                break;
            }
            row_offset_y += wrap_line.height(line_height);
        }
        let mut scroll_offset = self.scroll_handle.offset();
        scroll_offset.x = px(0.);
        scroll_offset.y = (-row_offset_y).min(px(0.));
        self.deferred_scroll_offset = Some(scroll_offset);
        cx.notify();
    }`],
]);

await patchSource(join(component,'src/input/element.rs'), [
  [`            state.update_scroll_offset(Some(prepaint.cursor_scroll_offset), cx);
            state.deferred_scroll_offset = None;

            cx.notify();`, `            state.update_scroll_offset(Some(prepaint.cursor_scroll_offset), cx);
            state.deferred_scroll_offset = None;
            if let Some(pos) = state.deferred_scroll_to_top.take() {
                state.scroll_position_to_top(pos, cx);
            }

            cx.notify();`],
]);

await patchSource(join(destination,'src/app.rs'), [
  [`    pub fn has_active_drag(&self) -> bool {
        self.active_drag.is_some()
    }`, `    pub fn has_active_drag(&self) -> bool {
        self.active_drag.is_some()
    }

    /// Returns true if the active drag payload has type \`T\`.
    pub fn has_active_drag_of<T: 'static>(&self) -> bool {
        self.active_drag
            .as_ref()
            .is_some_and(|drag| drag.value.as_ref().type_id() == TypeId::of::<T>())
    }`],
]);

await patchSource(join(destination,'src/platform/linux/x11/client.rs'), [
  [`pub struct Xdnd {
    other_window: xproto::Window,
    drag_type: u32,
    retrieved: bool,
    position: Point<Pixels>,
}`, `pub struct Xdnd {
    other_window: xproto::Window,
    drag_type: u32,
    retrieved: bool,
    position: Point<Pixels>,
    paths: Option<crate::ExternalPaths>,
}`],
  [`                } else if event.type_ == state.atoms.XdndDrop {
                    xdnd_send_finished(
                        &state.xcb_connection,
                        &state.atoms,
                        event.window,
                        state.xdnd_state.other_window,
                    );
                    let position = state.xdnd_state.position;
                    drop(state);
                    window
                        .handle_input(PlatformInput::FileDrop(FileDropEvent::Submit { position }));
                    self.0.borrow_mut().xdnd_state = Xdnd::default();
                }`, `                } else if event.type_ == state.atoms.XdndDrop {
                    xdnd_send_finished(
                        &state.xcb_connection,
                        &state.atoms,
                        event.window,
                        state.xdnd_state.other_window,
                    );
                    let position = state.xdnd_state.position;
                    let paths = state.xdnd_state.paths.take();
                    drop(state);
                    if let Some(paths) = paths {
                        window.handle_input(PlatformInput::FileDrop(FileDropEvent::Entered {
                            position,
                            paths,
                        }));
                    }
                    window
                        .handle_input(PlatformInput::FileDrop(FileDropEvent::Submit { position }));
                    self.0.borrow_mut().xdnd_state = Xdnd::default();
                }`],
  [`                if let Ok(file_list) = str::from_utf8(&reply.value) {
                    let paths: SmallVec<[_; 2]> = file_list
                        .lines()
                        .filter_map(|path| Url::parse(path).log_err())
                        .filter_map(|url| url.to_file_path().log_err())
                        .collect();
                    let input = PlatformInput::FileDrop(FileDropEvent::Entered {
                        position: state.xdnd_state.position,
                        paths: crate::ExternalPaths(paths),
                    });`, `                if let Ok(file_list) = str::from_utf8(&reply.value) {
                    let paths: SmallVec<[_; 2]> = file_list
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty() && !line.starts_with('#'))
                        .filter_map(|path| Url::parse(path).log_err())
                        .filter_map(|url| url.to_file_path().log_err())
                        .collect();
                    let external = crate::ExternalPaths(paths);
                    state.xdnd_state.paths = Some(external.clone());
                    let input = PlatformInput::FileDrop(FileDropEvent::Entered {
                        position: state.xdnd_state.position,
                        paths: external,
                    });`],
]);

// Keep the native palette, let a picker emit None, emit hover previews, and
// pin named project colours. Other gpui-component callers keep default behavior.
await patchSource(join(component,'src/color_picker.rs'), [
  [`pub enum ColorPickerEvent {
    Change(Option<Hsla>),
}`, `pub enum ColorPickerEvent {
    Change(Option<Hsla>),
    /// A pinned Project colour swatch was clicked, identified by its index in \`pinned_colors\`.
    ChangePinned(usize, Hsla),
    /// Live hover preview: \`Some(Some(color))\` previews \`color\`, \`Some(None)\` previews clearing
    /// the colour, and \`None\` ends preview (pointer left picker or picker closed).
    Hover(Option<Option<Hsla>>),
}`],
  [`    hovered_color: Option<Hsla>,
    state: Entity<InputState>,`, `    hovered_color: Option<Hsla>,
    preview_active: bool,
    state: Entity<InputState>,`],
  [`            hovered_color: None,
            state,`, `            hovered_color: None,
            preview_active: false,
            state,`],
  ['impl ColorPickerState {', `fn parse_picker_hex(value: &str) -> Option<Hsla> {
    let digits = value.trim().trim_start_matches('#');
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    if matches!(digits.len(), 3 | 4) {
        let expanded: String = digits.chars().flat_map(|c| [c, c]).collect();
        Hsla::parse_hex(&expanded).ok()
    } else {
        Hsla::parse_hex(digits).ok()
    }
}

impl ColorPickerState {`],
  ['        let state = cx.new(|cx| InputState::new(window, cx));',
   '        let state = cx.new(|cx| InputState::new(window, cx).placeholder("#000000"));'],
  [`                    if let Ok(color) = Hsla::parse_hex(value.as_str()) {
                        this.hovered_color = Some(color);
                    }`, `                    if let Some(color) = parse_picker_hex(value.as_str()) {
                        this.hovered_color = Some(color);
                        if this.open {
                            this.emit_hover(Some(Some(color)), cx);
                        }
                    }`],
  ['if let Ok(color) = Hsla::parse_hex(&val) {',
   'if let Some(color) = parse_picker_hex(&val) {'],
  [`    fn on_escape(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            cx.propagate();
        }

        self.open = false;
        if self.hovered_color != self.value {
            let color = self.value;
            self.hovered_color = color;
            if let Some(color) = color {
                self.state.update(cx, |input, cx| {
                    input.set_value(color.to_hex(), window, cx);
                });
            }
        }
        cx.notify();
    }

    fn on_confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        cx.notify();
    }

    fn toggle_picker(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        cx.notify();
    }`, `    pub fn is_open(&self) -> bool {
        self.open
    }

    fn emit_hover(&mut self, next: Option<Option<Hsla>>, cx: &mut Context<Self>) {
        if next.is_some() {
            self.preview_active = true;
            cx.emit(ColorPickerEvent::Hover(next));
        } else if self.preview_active {
            self.preview_active = false;
            cx.emit(ColorPickerEvent::Hover(None));
        }
    }

    fn on_escape(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            cx.propagate();
        }

        self.open = false;
        self.emit_hover(None, cx);
        if self.hovered_color != self.value {
            self.update_value(self.value, false, window, cx);
        }
        cx.notify();
    }

    fn on_confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        if !self.open {
            self.emit_hover(None, cx);
        }
        cx.notify();
    }

    fn toggle_picker(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        if self.open {
            self.state.focus_handle(cx).focus(window);
        } else {
            self.emit_hover(None, cx);
        }
        cx.notify();
    }

    fn select_pinned(
        &mut self,
        index: usize,
        color: Hsla,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_value(Some(color), false, window, cx);
        self.preview_active = false;
        cx.emit(ColorPickerEvent::ChangePinned(index, color));
        cx.notify();
    }`],
  [`        if emit {
            cx.emit(ColorPickerEvent::Change(value));
        }`, `        if emit {
            self.preview_active = false;
            cx.emit(ColorPickerEvent::Change(value));
        }`],
  ['    pub fn value(&self) -> Option<Hsla> {', `    pub fn set_optional_value(
        &mut self,
        value: Option<Hsla>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_value(value, false, window, cx);
    }

    pub fn value(&self) -> Option<Hsla> {`],
  ['    featured_colors: Option<Vec<Hsla>>,', `    pinned_colors: Vec<(SharedString, Hsla)>,
    featured_colors: Option<Vec<Hsla>>,
    none_hint: Option<SharedString>,`],
  ['            featured_colors: None,', `            pinned_colors: Vec::new(),
            featured_colors: None,
            none_hint: None,`],
  ['    pub fn featured_colors(mut self, colors: Vec<Hsla>) -> Self {', `    /// Pin project/named colours at the top of the colour picker.
    pub fn pinned_colors(mut self, colors: Vec<(SharedString, Hsla)>) -> Self {
        self.pinned_colors = colors;
        self
    }

    pub fn featured_colors(mut self, colors: Vec<Hsla>) -> Self {`],
  [`    fn render_item(
        &self,
        color: Hsla,
        clickable: bool,
        window: &mut Window,
        _: &mut App,
    ) -> Stateful<Div> {
        let state = self.state.clone();
        div()
            .id(SharedString::from(format!("color-{}", color.to_hex())))
            .h_5()
            .w_5()
            .bg(color)
            .border_1()
            .border_color(color.darken(0.1))
            .when(clickable, |this| {
                this.hover(|this| {
                    this.border_color(color.darken(0.3))
                        .bg(color.lighten(0.1))
                        .shadow_xs()
                })
                .active(|this| this.border_color(color.darken(0.5)).bg(color.darken(0.2)))
                .on_mouse_move(window.listener_for(&state, move |state, _, window, cx| {
                    state.hovered_color = Some(color);
                    state.state.update(cx, |input, cx| {
                        input.set_value(color.to_hex(), window, cx);
                    });
                    cx.notify();
                }))
                .on_click(window.listener_for(
                    &state,
                    move |state, _, window, cx| {
                        state.update_value(Some(color), true, window, cx);
                        state.open = false;
                        cx.notify();
                    },
                ))`, `    pub fn allow_none(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.none_hint = Some(tooltip.into());
        self
    }

    fn render_item(
        &self,
        color: Hsla,
        clickable: bool,
        id_prefix: &str,
        tooltip: Option<SharedString>,
        pinned_index: Option<usize>,
        window: &mut Window,
        _: &mut App,
    ) -> Stateful<Div> {
        let state = self.state.clone();
        div()
            .id(SharedString::from(format!("{id_prefix}-{}", color.to_hex())))
            .h_5()
            .w_5()
            .bg(color)
            .border_1()
            .border_color(color.darken(0.1))
            .when_some(tooltip, |this, tip| {
                this.tooltip(move |_, cx| cx.new(|_| Tooltip::new(tip.clone())).into())
            })
            .when(clickable, |this| {
                this.hover(|this| {
                    this.border_color(color.darken(0.3))
                        .bg(color.lighten(0.1))
                        .shadow_xs()
                })
                .active(|this| this.border_color(color.darken(0.5)).bg(color.darken(0.2)))
                .on_mouse_move(window.listener_for(&state, move |state, _, window, cx| {
                    if state.hovered_color != Some(color) || !state.preview_active {
                        state.hovered_color = Some(color);
                        state.state.update(cx, |input, cx| {
                            input.set_value(color.to_hex(), window, cx);
                        });
                        state.emit_hover(Some(Some(color)), cx);
                        cx.notify();
                    }
                }))
                .on_click(window.listener_for(
                    &state,
                    move |state, _, window, cx| {
                        if let Some(index) = pinned_index {
                            state.select_pinned(index, color, window, cx);
                        } else {
                            state.update_value(Some(color), true, window, cx);
                        }
                        state.open = false;
                        cx.notify();
                    },
                ))`],
  [`            .gap_3()
            .child(
                h_flex().gap_1().children(
                    featured_colors
                        .iter()
                        .map(|color| self.render_item(*color, true, window, cx)),
                ),
            )
            .child(Divider::horizontal())
            .child(
                v_flex()
                    .gap_1()
                    .children(color_palettes().iter().map(|sub_colors| {
                        h_flex().gap_1().children(
                            sub_colors
                                .iter()
                                .rev()
                                .map(|color| self.render_item(*color, true, window, cx)),
                        )
                    })),
            )`, `            .gap_3()
            .when_some(self.none_hint.clone(), |this, hint| {
                let label = if hint.as_ref().starts_with("Delete") || hint.as_ref().starts_with("Remove") {
                    hint.clone()
                } else {
                    SharedString::from("None")
                };
                this.child(Button::new("color-picker-none")
                    .small()
                    .label(label)
                    .tooltip(hint)
                    .on_hover(window.listener_for(&state, |state, hovered: &bool, _, cx| {
                        if *hovered {
                            state.emit_hover(Some(None), cx);
                        }
                    }))
                    .on_click(window.listener_for(&state, |state, _, window, cx| {
                        state.open = false;
                        state.focus_handle.focus(window);
                        state.update_value(None, true, window, cx);
                    })))
            })
            .child({
                let hovered = state.read(cx).hovered_color;
                let swatch_bg = hovered.unwrap_or_else(gpui::transparent_black);
                let swatch_border = hovered
                    .map(|color| color.darken(0.2))
                    .unwrap_or(cx.theme().border);
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .bg(swatch_bg)
                            .flex_shrink_0()
                            .border_1()
                            .border_color(swatch_border)
                            .size_5()
                            .rounded(cx.theme().radius),
                    )
                    .child(Input::new(&state.read(cx).state).small())
            })
            .child(Divider::horizontal())
            .when(!self.pinned_colors.is_empty(), |this| {
                this.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Project colours"),
                        )
                        .child(
                            h_flex().flex_wrap().gap_1().children(
                                self.pinned_colors.iter().enumerate().map(|(index, (tip, color))| {
                                    self.render_item(
                                        *color,
                                        true,
                                        &format!("pinned-{index}"),
                                        Some(tip.clone()),
                                        Some(index),
                                        window,
                                        cx,
                                    )
                                }),
                            ),
                        ),
                )
                .child(Divider::horizontal())
            })
            .child(
                h_flex().gap_1().children(
                    featured_colors
                        .iter()
                        .enumerate()
                        .map(|(index, color)| {
                            self.render_item(
                                *color,
                                true,
                                &format!("featured-{index}"),
                                None,
                                None,
                                window,
                                cx,
                            )
                        }),
                ),
            )
            .child(Divider::horizontal())
            .child(
                v_flex()
                    .gap_1()
                    .children(color_palettes().iter().map(|sub_colors| {
                        h_flex().gap_1().children(
                            sub_colors
                                .iter()
                                .rev()
                                .map(|color| {
                                    self.render_item(*color, true, "color", None, None, window, cx)
                                }),
                        )
                    })),
            )`],
  [`            .when_some(state.read(cx).hovered_color, |this, hovered_color| {
                this.child(Divider::horizontal()).child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .bg(hovered_color)
                                .flex_shrink_0()
                                .border_1()
                                .border_color(hovered_color.darken(0.2))
                                .size_5()
                                .rounded(cx.theme().radius),
                        )
                        .child(Input::new(&state.read(cx).state).small()),
                )
            })`, ``],
  [`                                .size_with(self.size)
                                .when_some(state.value,`, `                                .size_with(self.size)
                                .when(self.none_hint.is_some() && state.value.is_none(), |this| {
                                    this.bg(gpui::transparent_black())
                                        .border_color(gpui::transparent_black())
                                        .shadow_none()
                                })
                                .when_some(state.value,`],
  [`                                div()
                                    .occlude()`, `                                div()
                                    .id("color-picker-popover")
                                    .occlude()`],
  [`                                    .bg(cx.theme().popover)
                                    .text_color(cx.theme().popover_foreground)
                                    .child(self.render_colors(window, cx))`, `                                    .bg(cx.theme().popover)
                                    .text_color(cx.theme().popover_foreground)
                                    .on_hover(window.listener_for(&self.state, |state, hovered: &bool, _, cx| {
                                        if !*hovered {
                                            state.emit_hover(None, cx);
                                        }
                                    }))
                                    .child(self.render_colors(window, cx))`],
]);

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
