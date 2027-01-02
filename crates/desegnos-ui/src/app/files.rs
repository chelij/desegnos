use super::*;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

pub(super) fn display_user_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

pub(super) fn read_picture(path: &Path) -> anyhow::Result<(String, u32, u32)> {
    let bytes = read_file(path)?;
    let mime = if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("svg"))
    {
        "image/svg+xml"
    } else {
        image::guess_format(&bytes)?.to_mime_type()
    };
    let uri = desegnos_core::limits::image_data_uri(mime, &bytes);
    let (width, height) =
        Project::picture_dimensions(&uri).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (_, stored) =
        Project::prepare_picture(&uri, desegnos_core::limits::DEFAULT_PICTURE_WIDTH)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok((stored, width, height))
}
fn read_file(path: &Path) -> anyhow::Result<Vec<u8>> {
    let mut bytes = vec![];
    std::fs::File::open(path)?
        .take(desegnos_core::limits::MAX_REQUEST_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= desegnos_core::limits::MAX_REQUEST_FILE_BYTES,
        "That file is too large."
    );
    Ok(bytes)
}
pub(super) fn has_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "avif" | "bmp" | "ico" | "tif" | "tiff"
            )
        })
}

enum Dropped {
    Picture(String, u32, u32, String, String),
    Text(String),
}

fn is_replaceable_image_slot_in_project(project: &Project, hit: &Hit) -> bool {
    if matches!(hit.element.kind, ElementKind::Image) {
        return true;
    }
    if !matches!(hit.element.kind, ElementKind::Box) {
        return false;
    }
    if !hit.element.children.is_empty() || !hit.element.text.trim().is_empty() {
        return false;
    }
    if hit.element.image.is_some() {
        return true;
    }
    let Some(layout) = project.page(hit.page).ok().and_then(|p| p.size(hit.size)) else {
        return false;
    };
    let Some(code) = layout.document_source() else {
        return true;
    };
    let Ok(index) = code.layer_index() else {
        return false;
    };
    let Some(entry) = index.get(hit.element.id) else {
        return false;
    };
    if !matches!(entry.tag.as_str(), "div" | "figure")
        || !entry.children.is_empty()
        || !entry.text.trim().is_empty()
    {
        return false;
    }
    if !matches!(
        desegnos_core::authored_editable_text(&code.html, hit.element.id, true),
        desegnos_core::AuthoredTextStatus::Editable(ref text) if text.trim().is_empty()
    ) {
        return false;
    }
    let lens = desegnos_core::CascadeLens::for_project(project, code, f64::from(layout.width));
    lens.get(hit.element.id, desegnos_core::CascadeState::Default, "background-image")
        .or_else(|| lens.get(hit.element.id, desegnos_core::CascadeState::Default, "background"))
        .is_some_and(|decl| decl.resolved_value.to_ascii_lowercase().contains("url("))
}

pub(super) fn image_drop_target_in(
    project: &Project,
    hits: &[Hit],
    world: (f64, f64),
    is_locked: impl Fn(&Hit) -> bool,
) -> Option<(Uuid, Uuid, Uuid)> {
    hits.iter()
        .rev()
        .find(|h| {
            h.editable
                && h.painted
                && !is_locked(h)
                && is_replaceable_image_slot_in_project(project, h)
                && h.contains_world(world)
        })
        .map(|h| (h.page, h.element.id, h.size))
}

fn replace_picture_command(
    (page, id, size): (Uuid, Uuid, Uuid),
    uri: String,
    source_path: Option<String>,
) -> Command {
    Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id,
            picture_data_uri: Some(uri),
            image_source: Some(source_path),
            size_id: Some(size),
            ..Default::default()
        }],
    }
}

impl AppView {
    pub(super) fn image_drop_target_at(&self, world: (f64, f64)) -> Option<(Uuid, Uuid, Uuid)> {
        image_drop_target_in(
            self.session.project(),
            &self.hits,
            world,
            |h| self.request_locks_layer(h.page, h.size, h.element.id),
        )
    }

    pub(super) fn drop_files(
        &mut self,
        paths: Vec<PathBuf>,
        point: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.cache.remove("file-drop-target").is_some() {
            cx.notify();
        }
        if self.modal.is_some() || self.preview_cef.is_some() {
            return;
        }
        if let Some(composer_key) = self.request_composer_at_point(point) {
            self.drop_files_on_request_composer(composer_key, paths, cx);
            return;
        }
        let project = self.session.project().id;
        let session_id = self.workspace["history"]["sessionId"].clone();
        let location = transform::camera_world(self.camera, point);
        cx.spawn(async move|app,cx|{
            let result=cx.background_executor().spawn(async move{
                let mut files=vec![];
                for path in paths.into_iter().take(32){
                    let file_name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let bytes=read_file(&path).map_err(|_| anyhow::anyhow!("Could not read {file_name}."))?;
                    if image::guess_format(&bytes).is_ok()||path.extension().is_some_and(|s|s.eq_ignore_ascii_case("svg")){
                        let(uri,w,h)=read_picture(&path)?;
                        let full_path = display_user_path(&path);
                        files.push(Dropped::Picture(uri,w,h,file_name,full_path));
                    }else{
                        let text=String::from_utf8(bytes).map_err(|_| anyhow::anyhow!(
                            "{file_name} is not a supported image or plain text file."
                        ))?;
                        anyhow::ensure!(text.chars().count()<=desegnos_core::limits::MAX_PROMPT_CHARS,"That text is too long for a canvas note. Attach it as request context.");
                        files.push(Dropped::Text(text));
                    }
                }Ok::<_,anyhow::Error>(files)
            }).await;
            let _=app.update(cx,|s,cx|{if s.session.project().id!=project || s.workspace["history"]["sessionId"]!=session_id{return;}match result{Ok(files)=>{let single_drop=files.len()==1;for(index,file)in files.into_iter().enumerate(){let offset_location=(location.0+index as f64*24.,location.1+index as f64*24.);match file{Dropped::Picture(uri,w,h,name,source_path)=>{if single_drop&&index==0&&let Some(target)=s.image_drop_target_at(location){s.replace_picture_on(target,uri,Some(source_path),cx);}else{s.place_external_picture_spatial(uri,w,h,&name,Some(source_path),Some(offset_location),None,cx);}},Dropped::Text(text)=>{s.place_external_text_or_url_spatial(text,Some(offset_location),None,cx);}}}},Err(e)=>{s.error=Some(format!("Couldn't import those files: {e}"));cx.notify();}}});
        }).detach();
    }

    fn replace_picture_on(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        uri: String,
        source_path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.execute(replace_picture_command(target, uri, source_path), cx);
        self.set_selected_element(target);
        self.boundary = Some((target.0, target.2));
    }

    pub(super) fn export_selection_file(
        &mut self,
        format: &str,
        scale: u8,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hit) = self.hit() else {
            return;
        };
        let is_svg = format.eq_ignore_ascii_case("svg");
        let scale = scale.clamp(1, 3);
        let (page,size,layer)=(hit.page,hit.size,hit.element.id);
        let project=self.session.project().clone();
        let document=project.page(page).ok().and_then(|page| page.size(size))
            .is_some_and(|layout| layout.document_source().is_some());
        let stem = export_file_stem(&hit.element);
        let suggested = if is_svg {
            if scale > 1 {
                format!("{stem}@{scale}x.svg")
            } else {
                format!("{stem}.svg")
            }
        } else if scale > 1 {
            format!("{stem}@{scale}x.png")
        } else {
            format!("{stem}.png")
        };
        let dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let picker = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |app, cx| {
            let Ok(Ok(Some(path))) = picker.await else {
                return;
            };
            let result = cx.background_executor().spawn(async move {
                let (bytes,raster)=match (document,is_svg) {
                    (true,true) => desegnos_desktop::document_selection_svg(&project,page,size,layer,scale),
                    (true,false) => desegnos_desktop::document_selection_png(&project,page,size,layer,scale).map(|b|(b,false)),
                    (false,true) => desegnos_core::element_svg_scaled(&project,page,size,layer,scale)
                        .map(|s|(s.into_bytes(),false)).map_err(|e|e.to_string()),
                    (false,false) => desegnos_core::element_png(&project,page,size,layer,scale)
                        .map(|b|(b,false)).map_err(|e|e.to_string()),
                }?;
                std::fs::write(&path,&bytes).map(|()|(path,raster)).map_err(|e|e.to_string())
            }).await;
            let _ = app.update(cx, |s, cx| match result {
                Ok((written,raster)) => {
                    let file_name = written
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let detail=if raster { " (SVG with embedded raster image)" } else { "" };
                    s.set_notice(&format!("Exported {file_name}{detail}."),false,cx);
                }
                Err(err) => {
                    s.set_notice(&format!("Couldn't export selection: {err}"), true, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn export_selection_section(
        &mut self,
        el: &Element,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = crate::theme::tokens(cx);
        let open = self
            .cache
            .get("property:export-selection-open")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut container = div()
            .id(SharedString::from(format!("props-export-selection-{}", el.id)))
            .w_full()
            .pt(px(crate::theme::SPACE_3))
            .mt(px(crate::theme::SPACE_2))
            .border_t_1()
            .border_color(t.border_soft)
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .child(
                div().w_full().flex().child(
                    crate::ui::dock_action("export-selection-toggle", "Export selection…", cx)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.cache
                                .insert("property:export-selection-open".into(), json!(!open));
                            cx.notify();
                        })),
                ),
            );
        if !open {
            return container.into_any_element();
        }
        let format = self
            .cache
            .get("export-selection-format")
            .and_then(Value::as_str)
            .unwrap_or("png")
            .to_owned();
        let scale = self
            .cache
            .get("export-selection-scale")
            .and_then(Value::as_u64)
            .unwrap_or(2)
            .clamp(1, 3) as u8;
        let raster_svg=self.hit().is_some_and(|hit| self.session.project().page(hit.page)
            .ok().and_then(|page| page.size(hit.size))
            .is_some_and(|layout| layout.document_source().is_some()));
        let fmt_choices = [("png", "PNG"), ("svg", "SVG")];
        let active_fmt = fmt_choices.iter().position(|(k, _)| format == *k).unwrap_or(0);
        let (fmt_handles, fmt_disabled) = self.roving_handles(
            "export-selection-fmt",
            &["png", "svg"],
            active_fmt,
            &[false, false],
            cx,
        );
        let mut format_track = crate::ui::segmented_track(cx);
        for (idx, (key, label)) in fmt_choices.into_iter().enumerate() {
            let selected = format == key;
            let btn = crate::ui::segmented_button(
                format!("export-selection-fmt-{key}"),
                label,
                selected,
                crate::theme::CONTROL_SM - 2.,
                cx,
            )
            .min_w(px(34.))
            .px(px(crate::theme::SPACE_2))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.cache
                    .insert("export-selection-format".into(), json!(key));
                cx.notify();
            }));
            format_track = format_track.child(Self::attach_roving_keys(
                btn,
                idx,
                fmt_handles.clone(),
                fmt_disabled.clone(),
                move |s, target, _, cx| {
                    s.cache.insert(
                        "export-selection-format".into(),
                        json!(fmt_choices[target].0),
                    );
                    cx.notify();
                },
                cx,
            ));
        }
        let mut row = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(crate::theme::SPACE_2))
            .child(format_track);
        if format != "svg" || raster_svg {
            let scale_choices = [1u8, 2, 3];
            let active_scale = scale_choices.iter().position(|&f| scale == f).unwrap_or(1);
            let (scale_handles, scale_disabled) = self.roving_handles(
                "export-selection-scale",
                &["1x", "2x", "3x"],
                active_scale,
                &[false, false, false],
                cx,
            );
            let mut scale_track = crate::ui::segmented_track(cx);
            for (idx, factor) in scale_choices.into_iter().enumerate() {
                let selected = scale == factor;
                let btn = crate::ui::segmented_button(
                    format!("export-selection-scale-{factor}x"),
                    format!("{factor}×"),
                    selected,
                    crate::theme::CONTROL_SM - 2.,
                    cx,
                )
                .min_w(px(28.))
                .px(px(crate::theme::SPACE_1))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.cache
                        .insert("export-selection-scale".into(), json!(factor));
                    cx.notify();
                }));
                scale_track = scale_track.child(Self::attach_roving_keys(
                    btn,
                    idx,
                    scale_handles.clone(),
                    scale_disabled.clone(),
                    move |s, target, _, cx| {
                        s.cache.insert(
                            "export-selection-scale".into(),
                            json!(scale_choices[target]),
                        );
                        cx.notify();
                    },
                    cx,
                ));
            }
            row = row.child(scale_track);
        }
        let format_for_export = format.clone();
        row = row.child(
            crate::ui::primary_small("export-selection-run", "Export", cx).on_click(cx.listener(
                move |s, _, window, cx| {
                    s.export_selection_file(&format_for_export, scale, window, cx);
                },
            )),
        );
        container = container.child(row);
        if raster_svg && format == "svg" {
            container=container.child(div().text_xs().text_color(t.muted)
                .child("SVG embeds a PNG for document layers."));
        }
        container.into_any_element()
    }
}

fn export_file_stem(element: &Element) -> String {
    let raw = element
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| element.kind.label());
    let mut stem = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            stem.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !stem.is_empty() {
            stem.push('-');
            prev_dash = true;
        }
    }
    let stem = stem.trim_matches('-');
    if stem.is_empty() {
        "layer".to_owned()
    } else {
        stem.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{image_drop_target_in, replace_picture_command};
    use crate::app::{ElementHandle, Hit};
    use desegnos_core::{
        Appearance, ElementKind, ElementLayout, ElementShadow, Project, Rect, Session,
        StackAlign, StackDirection, StackJustify, Viewport, empty_element,
    };
    use std::io::Cursor;
    use uuid::Uuid;

    fn test_png_uri() -> String {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 128, 255, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        desegnos_core::limits::image_data_uri("image/png", &bytes)
    }

    fn hit_for(page: Uuid, size: Uuid, element: desegnos_core::Element) -> Hit {
        let rect = element.rect;
        Hit {
            page,
            size,
            element: ElementHandle::owned(element),
            rect,
            parent: None,
            index: 0,
            painted: true,
            editable: true,
            visual: None,
        }
    }

    #[test]
    fn image_drop_target_accepts_image_and_box_and_replaces_in_place() {
        let mut project = Project::new(
            "DropTarget".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;

        let mut img_el = empty_element(
            ElementKind::Image,
            Rect {
                x: 20.,
                y: 20.,
                width: 120.,
                height: 80.,
            },
        );
        img_el.style.radius = 10.;
        let img_id = img_el.id;

        let mut box_el = empty_element(
            ElementKind::Box,
            Rect {
                x: 200.,
                y: 20.,
                width: 140.,
                height: 100.,
            },
        );
        box_el.style.radius = 16.;
        box_el.style.shadow = ElementShadow {
            x: 0.,
            y: 4.,
            blur: 12.,
            spread: 0.,
            color: Some("#00000033".into()),
            color_style: None,
            inset: false,
        };
        box_el.layout = ElementLayout::Stack {
            direction: StackDirection::Column,
            gap: 8.,
            padding: 12.,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        let box_id = box_el.id;

        let text_el = empty_element(
            ElementKind::Text,
            Rect {
                x: 400.,
                y: 20.,
                width: 100.,
                height: 30.,
            },
        );

        project = project
            .apply(
                project.revision,
                desegnos_core::Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![img_el.clone()],
                    picture_data_uri: Some(test_png_uri()),
                    size_id: Some(size_id),
                },
            )
            .unwrap();
        project.pages[0].sizes[0].legacy_elements_mut().push(box_el.clone());
        project.pages[0].sizes[0].legacy_elements_mut().push(text_el.clone());

        let hits = vec![
            hit_for(page_id, size_id, img_el.clone()),
            hit_for(page_id, size_id, box_el.clone()),
            hit_for(page_id, size_id, text_el),
        ];

        assert_eq!(
            image_drop_target_in(&project, &hits, (50., 50.), |_| false),
            Some((page_id, img_id, size_id))
        );
        assert_eq!(
            image_drop_target_in(&project, &hits, (250., 50.), |_| false),
            Some((page_id, box_id, size_id))
        );
        assert_eq!(image_drop_target_in(&project, &hits, (450., 30.), |_| false), None);

        let mut session = Session::new(project).unwrap();
        let uri = test_png_uri();
        for target_id in [img_id, box_id] {
            let cmd = replace_picture_command(
                (page_id, target_id, size_id),
                uri.clone(),
                Some("/tmp/photo.png".into()),
            );
            session.execute(session.project().revision, cmd).unwrap();
        }

        let (_, updated_img) = session.project().element(img_id).unwrap();
        assert!(updated_img.image.is_some());
        assert_eq!(updated_img.id, img_id);
        assert_eq!(updated_img.rect, img_el.rect);
        assert_eq!(updated_img.style.radius, 10.);

        let (_, updated_box) = session.project().element(box_id).unwrap();
        assert!(updated_box.image.is_some());
        assert_eq!(updated_box.id, box_id);
        assert_eq!(updated_box.rect, box_el.rect);
        assert_eq!(updated_box.style.radius, 16.);
        assert_eq!(updated_box.style.shadow, box_el.style.shadow);
        assert_eq!(updated_box.layout, box_el.layout);

        session.undo().unwrap();
        let (_, reverted_box) = session.project().element(box_id).unwrap();
        assert_eq!(reverted_box.image, None);
    }

    #[test]
    fn des391_document_sections_and_cards_do_not_hijack_image_file_drops() {
        let mut project = Project::new(
            "DocDrop".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let section_id = Uuid::from_u128(0x3910_0001);
        let nav_id = Uuid::from_u128(0x3910_0002);
        let img_id = Uuid::from_u128(0x3910_0003);
        let photo_box_id = Uuid::from_u128(0x3910_0004);
        project.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: format!(
                    r#"<main class="desegnos-page"><nav data-d="{nav_id}"><a>Home</a></nav><section data-d="{section_id}" class="hero"><h1>Welcome</h1><img data-d="{img_id}" src="assets/a.png"/><div data-d="{photo_box_id}" class="photo-slot"></div></section></main>"#
                ),
                css: r#".photo-slot { background-image: url("assets/bg.jpg"); }"#.into(),
                js: String::new(),
            }
            .into(),
        ));

        let mut nav_el = empty_element(
            ElementKind::Box,
            Rect { x: 0., y: 0., width: 1440., height: 80. },
        );
        nav_el.id = nav_id;
        let mut section_el = empty_element(
            ElementKind::Box,
            Rect { x: 0., y: 80., width: 1440., height: 600. },
        );
        section_el.id = section_id;
        let mut img_el = empty_element(
            ElementKind::Image,
            Rect { x: 800., y: 120., width: 400., height: 300. },
        );
        img_el.id = img_id;
        let mut photo_box_el = empty_element(
            ElementKind::Box,
            Rect { x: 100., y: 400., width: 200., height: 150. },
        );
        photo_box_el.id = photo_box_id;

        let hits = vec![
            hit_for(page_id, size_id, nav_el),
            hit_for(page_id, size_id, section_el),
            hit_for(page_id, size_id, img_el),
            hit_for(page_id, size_id, photo_box_el),
        ];

        assert_eq!(
            image_drop_target_in(&project, &hits, (200., 40.), |_| false),
            None,
            "dropping onto <nav> must place a new <img>, not fail trying to replace <nav>"
        );
        assert_eq!(
            image_drop_target_in(&project, &hits, (300., 200.), |_| false),
            None,
            "dropping onto <section class='hero'> must place a new <img>, not wallpaper the section"
        );
        assert_eq!(
            image_drop_target_in(&project, &hits, (900., 200.), |_| false),
            Some((page_id, img_id, size_id)),
            "dropping directly onto <img> must still replace the image"
        );
        assert_eq!(
            image_drop_target_in(&project, &hits, (150., 450.), |_| false),
            Some((page_id, photo_box_id, size_id)),
            "dropping onto a childless leaf photo-slot div with url() background-image replaces it"
        );
    }
}
