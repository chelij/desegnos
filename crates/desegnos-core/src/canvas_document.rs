use crate::export::{
    BEHAVIOURS_FILE, ExportPlan, WebTarget, canvas_export_bundle_from_plan, check_bundle,
    plan_canvas_export, render_web_files,
};
use crate::{Element, Error, OutputType, Page, Project, Result, page_file};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub struct CanvasDocument {
    pub html: String,
    pub css: String,
    pub js: String,
    pub assets: BTreeMap<String, Arc<Vec<u8>>>,
}

pub use crate::layout_migration::document_projection::{
    LegacyLayoutProjection, prepare_document_layouts, prepare_document_projects,
};
pub(crate) use crate::layout_migration::document_projection::prepare_document_layout;

impl CanvasDocument {
    pub fn for_page(project: &Project, page: Uuid) -> Result<Self> {
        Self::compile(project, page, None, true)
    }

    pub fn for_editor_page(project: &Project, page: Uuid) -> Result<Self> {
        Self::for_page(project, page)?.for_editor_viewport(project.page(page)?, None)
    }

    pub fn for_editor_layout(project: &Project, page: Uuid, size: Uuid) -> Result<Self> {
        Self::compile(project, page, Some(size), true)?
            .for_editor_viewport(project.page(page)?, Some(size))
    }

    fn for_editor_viewport(mut self, page: &Page, size: Option<Uuid>) -> Result<Self> {
        if page.output == OutputType::Webpage {
            let active_size = size
                .and_then(|id| page.size(id))
                .unwrap_or_else(|| page.base_size());
            let fold = device_fold_height(page.output, active_size.width, active_size.height);
            if active_size.height > fold {
                self.css = rewrite_css_viewport_heights(&self.css, fold);
                self.html = rewrite_html_viewport_heights(&self.html, fold);
            }
        }
        self.for_appearance(page)
    }

    fn for_appearance(mut self, page: &Page) -> Result<Self> {
        if page.appearance.is_some() {
            let scheme = page.color_scheme();
            let variants = self
                .assets
                .iter()
                .filter_map(|(path, bytes)| {
                    let stem = path.strip_suffix(".svg")?;
                    if !self.html.contains(path) && !self.css.contains(path) {
                        return None;
                    }
                    let variant = crate::svg_validation::svg_for_scheme(bytes, scheme)?;
                    Some((path.clone(), format!("{stem}-{scheme}.svg"), variant))
                })
                .collect::<Vec<_>>();
            for (original, path, variant) in variants {
                self.html = self.html.replace(&original, &path);
                self.css = self.css.replace(&original, &path);
                self.assets.insert(path, Arc::new(variant));
            }
        }
        Ok(self)
    }

    pub(crate) fn single_page(project: &Project, page: Uuid) -> Result<Self> {
        Self::compile(project, page, None, false)
    }

    pub(crate) fn single_layout(project: &Project, page: Uuid, size: Uuid) -> Result<Self> {
        Self::compile(project, page, Some(size), false)
    }

    fn compile(project: &Project, page: Uuid, size: Option<Uuid>, linked_pages: bool) -> Result<Self> {
        let mut working = project.clone();
        let (_, files) = export_canvas(&mut working, page, size, linked_pages)?;
        let mut doc = Self::from_files(&page_file(working.page(page)?).to_lowercase(), files)?;
        apply_slide_deck_chrome(project, page, &mut doc);
        Ok(doc)
    }

    pub(crate) fn from_files(path: &str, files: BTreeMap<String, Vec<u8>>) -> Result<Self> {
        let mut assets = files
            .into_iter()
            .map(|(path, bytes)| (path, Arc::new(bytes)))
            .collect();
        Self::take_files(path, &mut assets).map(|mut document| {
            document.assets = assets;
            document
        })
    }

    fn take_files(path: &str, assets: &mut BTreeMap<String, Arc<Vec<u8>>>) -> Result<Self> {
        let mut text = |path: &str| -> Result<Option<String>> {
            assets
                .remove(path)
                .map(Arc::unwrap_or_clone)
                .map(String::from_utf8)
                .transpose()
                .map_err(|error| Error(format!("The canvas file {path} is not UTF-8: {error}")))
        };
        let html = text(path)?.ok_or_else(|| Error("The canvas page has no HTML.".into()))?;
        let css = text(&stylesheet(path))?.unwrap_or_default();
        let js = text(BEHAVIOURS_FILE)?.unwrap_or_default();
        Ok(Self {
            html,
            css,
            js,
            assets: BTreeMap::new(),
        })
    }

    pub const SCHEME: &str = "desegnos-canvas";
    pub const ORIGIN: &str = "desegnos-canvas://editor";
    pub const CSP: &str = "default-src 'none'; style-src desegnos-canvas: 'unsafe-inline'; script-src desegnos-canvas: 'unsafe-inline'; img-src desegnos-canvas: data: blob:; font-src desegnos-canvas: data:; frame-src desegnos-canvas:; form-action 'none'; base-uri 'none'";

    pub fn content_type(path: &str) -> &'static str {
        match path.rsplit('.').next().unwrap_or_default() {
            "html" => "text/html; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "js" => "text/javascript; charset=utf-8",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "svg" => "image/svg+xml",
            "woff" => "font/woff",
            "woff2" => "font/woff2",
            "ttf" => "font/ttf",
            "otf" => "font/otf",
            _ => "application/octet-stream",
        }
    }

    pub fn page_script(page: Uuid) -> String {
        format!("scripts/{}.js", page.simple())
    }

    pub fn patch_script(&self, page: Uuid) -> String {
        let mut code = self.js.clone();
        if let Some(script) = self.assets.get(&Self::page_script(page)) {
            code.push_str("\n;\n");
            code.push_str(&String::from_utf8_lossy(script));
        }
        code
    }

    pub fn file(&self, page_path: &str, requested: &str) -> Option<&[u8]> {
        if requested == page_path {
            Some(self.html.as_bytes())
        } else if requested == BEHAVIOURS_FILE {
            Some(self.js.as_bytes())
        } else if requested.strip_suffix(".css") == page_path.strip_suffix(".html")
            && requested.ends_with(".css")
        {
            Some(self.css.as_bytes())
        } else {
            self.assets.get(requested).map(|bytes| bytes.as_slice())
        }
    }
}

pub(crate) fn new_document_source(
    project: &Project, page: Uuid, size: Uuid,
) -> Result<crate::SharedPageCode> {
    let owner = project.page(page)?;
    let layout = owner.size(size).ok_or_else(|| Error("This layout no longer exists.".into()))?;
    crate::validation::ensure(layout.elements().is_empty()
        && layout.code().is_none_or(|code| code.html.trim().is_empty()),
        "A new document scaffold cannot replace existing artwork.")?;
    let js = layout.code().map_or_else(String::new, |code| code.js.clone());
    let path = page_file(owner).to_lowercase();
    let mut working = project.clone();
    let (_, files) = export_canvas_with_style_tokens(&mut working, page, Some(size), true, false)?;
    let CanvasDocument { html, css, .. } = CanvasDocument::from_files(&path, files)?;
    let code = crate::SharedPageCode::new(crate::PageCode { html, css, js });
    code.layer_index()?;
    Ok(code)
}

fn export_canvas(
    project: &mut Project,
    page: Uuid,
    size: Option<Uuid>,
    linked: bool,
) -> Result<(ExportPlan, BTreeMap<String, Vec<u8>>)> {
    export_canvas_with_style_tokens(project, page, size, linked, true)
}

pub(crate) fn export_canvas_with_style_tokens(
    project: &mut Project,
    page: Uuid,
    size: Option<Uuid>,
    linked: bool,
    materialize_style_tokens: bool,
) -> Result<(ExportPlan, BTreeMap<String, Vec<u8>>)> {
    let owner = project.page(page)?;
    let output = owner.output;
    let size = size.unwrap_or_else(|| owner.base_size_id());
    project.page_mut(page)?.output = OutputType::Webpage;
    let result = (|| {
        let mut pages = vec![page];
        if linked {
            pages.extend(
                project
                    .pages
                    .iter()
                    .filter(|other| other.id != page && other.included && other.output.needs_ai())
                    .map(|other| other.id),
            );
        }
        let plan = plan_canvas_export(project, &pages, Uuid::new_v4())?;
        let files = canvas_export_bundle_from_plan(
            project, &plan, WebTarget::Canvas { page, size, render_tints: linked, materialize_style_tokens },
        )?.files;
        Ok((plan, files))
    })();
    project.page_mut(page)?.output = output;
    result
}

fn body_inner_html(html: &str) -> &str {
    let lower = html.to_ascii_lowercase();
    let Some(body_open) = lower.find("<body") else {
        return html;
    };
    let Some(open_end_rel) = html[body_open..].find('>') else {
        return html;
    };
    let start = body_open + open_end_rel + 1;
    let end = lower[start..].rfind("</body>").map_or(html.len(), |i| start + i);
    &html[start..end]
}

fn scope_master_slide_css(css: &str) -> String {
    let mut top_level = String::new();
    let mut scoped = String::new();
    let bytes = css.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if css[i..].to_ascii_lowercase().starts_with("@font-face") {
            let start = i;
            if let Some(open_rel) = css[i..].find('{') {
                let mut depth = 0usize;
                let mut end = css.len();
                for (off, ch) in css[i + open_rel..].char_indices() {
                    match ch {
                        '{' => depth += 1,
                        '}' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                end = i + open_rel + off + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                top_level.push_str(&css[start..end]);
                top_level.push('\n');
                i = end;
                continue;
            }
        }
        let ch = css[i..].chars().next().unwrap();
        scoped.push(ch);
        i += ch.len_utf8();
    }
    if scoped.trim().is_empty() {
        top_level
    } else {
        format!("{top_level}@scope (.desegnos-slide-master) {{\n{scoped}\n}}")
    }
}

fn apply_slide_deck_chrome(project: &Project, page_id: Uuid, doc: &mut CanvasDocument) {
    let Ok(page) = project.page(page_id) else {
        return;
    };
    if page.output != OutputType::Slide {
        return;
    }
    let settings = &project.styles.slide_deck;
    if let Some(master_id) = settings.master_page_id
        && master_id != page_id
        && let Ok(master) = project.page(master_id)
        && master.output == OutputType::Slide
    {
        let mut master_project = project.clone();
        if let Ok((_, files)) = export_canvas(&mut master_project, master_id, None, false)
            && let Ok(master_doc) = CanvasDocument::from_files(
                &page_file(master).to_lowercase(),
                files,
            )
        {
            let master_size = master.base_size();
            let master_w = master_size.width.max(1);
            let master_h = master_size.height.max(1);
            let master_inner = body_inner_html(&master_doc.html);
            let overlay = format!(
                "<div class=\"desegnos-slide-master\" aria-hidden=\"true\" style=\"position:fixed;left:0;top:0;width:{master_w}px;height:{master_h}px;pointer-events:none;z-index:-1;\">{master_inner}</div>"
            );
            let lower = doc.html.to_ascii_lowercase();
            if let Some(body_open) = lower.find("<body")
                && let Some(rel) = doc.html[body_open..].find('>')
            {
                doc.html.insert_str(body_open + rel + 1, &overlay);
            } else {
                doc.html.insert_str(0, &overlay);
            }
            if !master_doc.css.trim().is_empty() {
                let scoped_master = scope_master_slide_css(&master_doc.css);
                doc.css = format!("{scoped_master}\n{}", doc.css);
            }
            let raw_bg = if page.background.trim().is_empty() {
                "#ffffff"
            } else {
                page.background.trim()
            };
            let bg = if let Some(&pin_id) = project.styles.page_backgrounds.get(&page.id)
                && project.styles.colours.iter().any(|c| c.id == pin_id)
            {
                format!("var(--colour-{pin_id}, {raw_bg})")
            } else {
                raw_bg.to_owned()
            };
            doc.css.push_str(&format!(
                "\n/* desegnos-slide-master-layering */\n@layer desegnos-page-background{{:where(:root){{background-color:{bg};}}}}\nbody{{background:transparent!important;isolation:isolate;}}\n.desegnos-slide-master .desegnos-viewport{{margin:0!important;width:{master_w}px!important;max-width:{master_w}px!important;background:transparent!important;}}\n.desegnos-slide-master .desegnos-page{{background:transparent!important;min-height:{master_h}px!important;}}\nbody > .desegnos-viewport,body > .desegnos-viewport > .desegnos-page{{background:transparent!important;}}\n"
            ));
            for (path, bytes) in master_doc.assets {
                doc.assets.entry(path).or_insert(bytes);
            }
        }
    }
    if settings.show_slide_numbers {
        let slides = crate::export::slide_order(project);
        if let Some(pos) = slides.iter().position(|s| s.id == page_id) {
            let badge = format!(
                "<div class=\"desegnos-slide-number\" aria-hidden=\"true\" style=\"position:fixed;right:16px;bottom:12px;font-family:system-ui,sans-serif;font-size:14px;color:#64748b;pointer-events:none;z-index:9999;\">{} / {}</div>",
                pos + 1,
                slides.len()
            );
            let lower = doc.html.to_ascii_lowercase();
            if let Some(body_close) = lower.rfind("</body>") {
                doc.html.insert_str(body_close, &badge);
            } else {
                doc.html.push_str(&badge);
            }
        }
    }
}

#[derive(Default, PartialEq, Eq)]
struct PageAssets {
    pictures: BTreeSet<Uuid>,
    fonts: BTreeSet<(String, u16, bool)>,
}
impl PageAssets {
    fn collect(project: &Project, page: &Page) -> Self {
        fn visit(elements: &[Element], assets: &mut PageAssets) {
            for elem in elements {
                if let Some(id) = elem.image {
                    assets.pictures.insert(id);
                }
                let style = &elem.style.text_style;
                assets
                    .fonts
                    .insert((style.font_family.clone(), style.weight, style.italic));
                visit(&elem.children, assets);
            }
        }
        let mut assets = Self::default();
        for size in &page.sizes {
            if let Some(code) = size.code() {
                assets.pictures.extend(code.referenced_picture_ids());
            }
            if size.document_source().is_none() {
                visit(
                    &crate::elements::resolve_layout_elements(project, page, size.id),
                    &mut assets,
                );
            }
        }
        assets
    }
}

enum AssetSourceWitness {
    Document,
    Legacy(Weak<Vec<Element>>),
}

struct ActiveLayoutWitness {
    id: Uuid,
    source: AssetSourceWitness,
    code_pictures: BTreeSet<Uuid>,
}

fn active_page_witnesses(page: &Page) -> Vec<ActiveLayoutWitness> {
    use crate::LayoutArtwork;
    page.sizes.iter().map(|size| {
        let (source, code) = match size.artwork() {
            LayoutArtwork::Document(code) => (AssetSourceWitness::Document, Some(code)),
            LayoutArtwork::Compatibility { roots, code } =>
                (AssetSourceWitness::Legacy(roots.witness()), code),
        };
        ActiveLayoutWitness {
            id: size.id,
            source,
            code_pictures: code.map(|code| code.referenced_picture_ids().clone()).unwrap_or_default(),
        }
    }).collect()
}

fn active_page_matches_witnesses(page: &Page, witnesses: &[ActiveLayoutWitness]) -> bool {
    use crate::LayoutArtwork;
    page.sizes.len() == witnesses.len() && page.sizes.iter().zip(witnesses).all(|(size, witness)| {
        let code = match (size.artwork(), &witness.source) {
            (LayoutArtwork::Document(code), AssetSourceWitness::Document) => Some(code),
            (LayoutArtwork::Compatibility { roots, code }, AssetSourceWitness::Legacy(elements))
                if roots.matches_witness(elements) => code,
            _ => return false,
        };
        size.id == witness.id && code.map_or_else(
            || witness.code_pictures.is_empty(),
            |code| code.referenced_picture_ids() == &witness.code_pictures,
        )
    })
}

fn pointer_touches(pointer: &crate::Pointer, page_id: Uuid) -> bool {
    pointer.source_endpoint().0 == page_id
        || pointer
            .target_endpoint()
            .is_some_and(|(page, _)| page == page_id)
}

fn resolve_canvas_behaviours(
    project: &Project,
    plan: &ExportPlan,
) -> BTreeMap<Uuid, crate::export::ExportBehaviour> {
    let Some(record) = project.last_export.as_ref() else {
        return BTreeMap::new();
    };
    if record.behaviours.is_empty() || project.pointers.is_empty() {
        return BTreeMap::new();
    }
    project
        .pointers
        .iter()
        .filter(|pointer| {
            pointer.kind == crate::PointerKind::Change && !pointer.has_builtin_web_action()
                && !pointer.is_broken(project)
                && record.pointers.contains_key(&pointer.id)
                && plan
                    .pages
                    .iter()
                    .any(|page| pointer_touches(pointer, page.page_id))
        })
        .filter_map(|pointer| {
            record
                .behaviours
                .get(&pointer.id)
                .filter(|code| {
                    code.fingerprint == crate::export::behaviour_fingerprint(project, pointer)
                })
                .map(|code| (pointer.id, code.clone()))
        })
        .collect()
}

struct EditorSnapshot {
    active: Uuid,
    layout: Uuid,
    active_artwork: Vec<ActiveLayoutWitness>,
    project: Uuid,
    pages: crate::SharedPages,
    styles: crate::ProjectStyles,
    linked: BTreeMap<Uuid, crate::LinkedDefinition>,
    pictures: BTreeMap<Uuid, crate::PictureData>,
    imported_identity: Option<crate::identity::ImportedIdentity>,
    pointers: Vec<crate::Pointer>,
    behaviours: BTreeMap<Uuid, crate::export::ExportBehaviour>,
    behaviours_js: Option<Arc<Vec<u8>>>,
    page_assets: PageAssets,
    plan: ExportPlan,
    assets: BTreeMap<String, Arc<Vec<u8>>>,
}

impl EditorSnapshot {
    fn matches(&self, project: &Project, active: &Page, layout: Uuid) -> bool {
        self.active == active.id
            && self.layout == layout
            && self.project == project.id
            && self.styles == project.styles
            && self.linked == project.linked
            && self.pictures == project.pictures
            && self.imported_identity == project.imported_identity
            && self.pointers == project.pointers
            && self.pages.len() == project.pages.len()
            && self
                .pages
                .iter()
                .zip(&project.pages)
                .all(|(previous, current)| {
                    if current.id == active.id {
                        previous.id == active.id
                            && previous.path == active.path
                            && previous.output == current.output
                    } else {
                        previous == current
                    }
                })
    }
}

#[derive(Default)]
pub struct EditorCanvasCompiler {
    previous: Option<EditorSnapshot>,
}

impl EditorCanvasCompiler {
    pub fn compile(&mut self, project: Project, id: Uuid) -> Result<CanvasDocument> {
        self.compile_inner(project, id, None)
    }

    pub fn compile_layout(&mut self, project: Project, id: Uuid, size: Uuid) -> Result<CanvasDocument> {
        self.compile_inner(project, id, Some(size))
    }

    fn compile_inner(
        &mut self,
        mut project: Project,
        id: Uuid,
        size: Option<Uuid>,
    ) -> Result<CanvasDocument> {
        let page = project.page(id)?;
        let layout = size.unwrap_or_else(|| page.base_size_id());
        if page.size(layout).is_none() {
            return Err(Error("The rendered layout no longer exists.".into()));
        }
        let target = WebTarget::Canvas {
            page: id, size: layout, render_tints: true, materialize_style_tokens: true,
        };
        let path = page_file(page).to_lowercase();
        if let Some(previous) = self.previous.as_mut()
            && previous.matches(&project, page, layout)
            && (active_page_matches_witnesses(page, &previous.active_artwork)
                || PageAssets::collect(&project, page) == previous.page_assets)
            && resolve_canvas_behaviours(&project, &previous.plan) == previous.behaviours
        {
            let output = page.output;
            project.page_mut(id)?.output = OutputType::Webpage;
            let mut files = BTreeMap::new();
            let render_result = render_web_files(
                &project,
                &previous.plan,
                &previous.behaviours,
                &[],
                &mut files,
                target,
                Some(id),
            );
            project.page_mut(id)?.output = output;
            render_result?;
            let script = CanvasDocument::page_script(id);
            let mut assets = previous.assets.clone();
            assets.remove(&script);
            for (path, bytes) in files {
                if assets.get(&path).is_none_or(|current| **current != bytes) {
                    assets.insert(path, Arc::new(bytes));
                }
            }
            if let Some(js) = &previous.behaviours_js {
                assets.insert(BEHAVIOURS_FILE.into(), js.clone());
            }
            check_bundle(&assets, |bytes| bytes.len())?;
            let mut document = CanvasDocument::take_files(&path, &mut assets)?;
            previous.assets = assets.clone();
            let page = project.page(id)?;
            previous.active_artwork = active_page_witnesses(page);
            document.assets = assets;
            apply_slide_deck_chrome(&project, id, &mut document);
            return document.for_editor_viewport(project.page(id)?, Some(layout));
        }

        self.previous = None;
        let (mut plan, files) = export_canvas(&mut project, id, Some(layout), true)?;
        let mut document = CanvasDocument::from_files(&path, files)?;
        let page = project.page(id)?;
        let behaviours = resolve_canvas_behaviours(&project, &plan);
        let behaviours_js =
            (!document.js.is_empty()).then(|| Arc::new(document.js.as_bytes().to_vec()));

        let page_assets = PageAssets::collect(&project, page);
        let active_artwork = active_page_witnesses(page);
        let assets = document.assets.clone();
        apply_slide_deck_chrome(&project, id, &mut document);
        document = document.for_editor_viewport(project.page(id)?, Some(layout))?;
        let active_page = project.page_mut(id)?;
        active_page.sizes.clear();
        plan.markdown = String::new();
        plan.schema = serde_json::Value::Null;
        self.previous = Some(EditorSnapshot {
            active: id,
            layout,
            active_artwork,
            project: project.id,
            pages: project.pages,
            styles: project.styles,
            linked: project.linked,
            pictures: project.pictures,
            imported_identity: project.imported_identity,
            pointers: project.pointers,
            behaviours,
            behaviours_js,
            page_assets,
            plan,
            assets,
        });
        Ok(document)
    }
}

fn stylesheet(path: &str) -> String {
    format!("{}.css", path.trim_end_matches(".html"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, CanvasTemplate};

    #[test]
    fn mixed_document_transition_rejects_returning_any_existing_document_to_legacy() {
        let mut before = Project::new("Mixed".into(), crate::Viewport { width: 900, height: 600 }, Appearance::Light).unwrap();
        let mut phone = before.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.label = "Phone".into();
        phone.width = 390;
        phone.height = 844;
        before.pages[0].sizes[0].replace_file_code(Some(crate::PageCode {
            html: "<main>Original</main>".into(), ..Default::default()
        }.into()));
        before.pages[0].sizes.push(phone);
        assert!(!before.has_only_document_layouts());

        let mut next = before.clone();
        next.pages[0].sizes[1].legacy_elements_mut().push(crate::empty_element(crate::ElementKind::Box,
            crate::Rect { x: 20., y: 20., width: 80., height: 90. }));
        assert!(before.validate_document_artwork_transition(&next, false).is_ok());
        next.pages[0].sizes[0].replace_file_code(None);
        assert!(before.validate_document_artwork_transition(&next, false).is_err());
        next.pages[0].sizes.remove(0);
        assert!(before.validate_document_artwork_transition(&next, false).is_ok());
    }

    #[test]
    fn document_tints_keep_independent_pin_ids_exact_strength_and_blur_after_detach() {
        let mut legacy = Project::untitled(
            "Pinned filters".into(), Appearance::Light, CanvasTemplate::Website,
        ).unwrap();
        let page = legacy.home_page_id;
        let layout = legacy.pages[0].base_size_id();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        for (id, name) in [(first, "Primary"), (second, "Secondary")] {
            legacy.styles.colours.push(crate::ColourStyle { id, name: name.into(), value: "#176aba".into() });
        }
        let mut ids = Vec::new();
        let mut layer_ids = Vec::new();
        for (i, pin) in [Some(first), Some(second), None].into_iter().enumerate() {
            let mut layer = crate::empty_element(crate::ElementKind::Box, crate::Rect {
                x: i as f64 * 100. + 20., y: 80., width: 80., height: 75.,
            });
            layer.style.fill = Some("#ff6347".into());
            layer.style.color_filter = Some(crate::ColorFilter {
                kind: crate::ColorFilterKind::tint_from_hex("#176aba").unwrap(), strength: 0.72,
            });
            layer.style.layer_blur = 1.25;
            layer.style.references.tint = pin;
            ids.push(crate::web_codegen::pinned_tint_id(&layer.style)
                .unwrap_or_else(|| layer.style.color_filter.unwrap().tint_id().unwrap()));
            layer_ids.push(layer.id);
            legacy.pages[0].sizes[0].legacy_elements_mut().push(layer);
        }
        let mut session = crate::Session::new(prepare_document_projects(&legacy).unwrap()).unwrap();
        let rendered = |session: &crate::Session| {
            let doc = CanvasDocument::for_editor_layout(session.project(), page, layout).unwrap();
            for id in &ids {
                assert!(doc.css.contains(&format!("url(#{id}) blur(calc(1.25 * var(--desegnos-unit)))")));
            }
            doc
        };
        let initial = rendered(&session);
        let layer_id = layer_ids[0];
        let inspector = |p: &Project| crate::document_layer_projection(p, page, layout, layer_id).unwrap().style;
        let mut value = inspector(session.project());
        assert_eq!(value.references.tint, Some(first));
        assert_eq!(value.color_filter.unwrap().strength, 0.72);
        let change = |state: &mut crate::Session, strength| {
            let mut style = inspector(state.project());
            style.color_filter.as_mut().unwrap().strength = strength;
            state.execute(state.project().revision, crate::Command::UpdateElements {
                page_id: page, patches: vec![crate::ElementPatch {
                    id: layer_id, size_id: Some(layout), style: Some(style), ..Default::default()
                }],
            }).unwrap();
        };
        change(&mut session, 0.);
        value = inspector(session.project());
        assert_eq!(value.color_filter.unwrap().strength, 0.);
        assert_eq!(value.references.tint, Some(first));
        let source = session.project().page(page).unwrap().size(layout).unwrap().code().unwrap();
        let chain = crate::resolve_element_css_property_from_shared_code_for_width(source, layer_id, "filter", 1440.).unwrap();
        assert!(!chain.contains("url(") && chain.contains("blur("), "{chain}");
        change(&mut session, 0.35);
        assert_eq!(inspector(session.project()).color_filter.unwrap().strength, 0.35);
        let source = session.project().page(page).unwrap().size(layout).unwrap().code().unwrap();
        let chain = crate::resolve_element_css_property_from_shared_code_for_width(source, layer_id, "filter", 1440.).unwrap();
        assert!(chain.contains("desegnos-tint-pin-") && chain.contains("blur("), "{chain}");
        for _ in 0..2 { session.undo().unwrap(); }
        assert_eq!(rendered(&session).html, initial.html);
        let current = |doc: &CanvasDocument, id: &str| {
            dom_query::Document::from(doc.html.as_str())
                .select(&format!("[id=\"{id}\"] feColorMatrix")).first().attr("values").unwrap().to_string()
        };
        for id in &ids[1..] { assert_eq!(current(&initial, &ids[0]), current(&initial, id)); }
        session.execute(session.project().revision, crate::Command::UpdateColourStyle {
            style: crate::ColourStyle { id: first, name: "Primary".into(), value: "#d11e61".into() },
        }).unwrap();
        let recoloured = rendered(&session);
        assert_ne!(current(&initial, &ids[0]), current(&recoloured, &ids[0]));
        for id in &ids[1..] { assert_eq!(current(&initial, id), current(&recoloured, id)); }

        session.execute(session.project().revision, crate::Command::RemoveColourStyle { id: first }).unwrap();
        let detached_doc = CanvasDocument::for_editor_layout(session.project(), page, layout).unwrap();
        for id in &ids {
            assert!(detached_doc.css.contains(&format!("url(#{id}) blur(calc(1.25 * var(--desegnos-unit)))")));
        }
        for id in &ids { assert_eq!(current(&detached_doc, id), current(&recoloured, id)); }
        let dom = dom_query::Document::from(detached_doc.html.as_str());
        assert!(!dom.select(&format!("[id=\"{}\"][data-desegnos-pinned-tint]", ids[0])).exists());
        assert!(dom.select(&format!("[id=\"{}\"][data-desegnos-pinned-tint]", ids[1])).exists());
        assert_eq!(
            dom.select(&format!("[id=\"{}\"]", ids[0])).first()
                .attr("data-desegnos-tint-literal").as_deref(),
            Some("#d11e61")
        );
        session.undo().unwrap();
        assert_eq!(rendered(&session).html, recoloured.html);
        session.undo().unwrap();
        assert_eq!(rendered(&session).html, initial.html);
    }

    #[test]
    fn inline_rich_pin_preview_recolour_and_remove_preserve_source_and_other_text(){
        let mut project=Project::untitled("Rich inline token".into(),Appearance::Light,CanvasTemplate::Website).unwrap();
        let page=project.home_page_id;
        let layout=project.pages[0].base_size_id();
        let id=Uuid::new_v4();
        let pin=Uuid::new_v4();
        let style=crate::ColourStyle{id:pin,name:"Accent".into(),value:"#ac27da".into()};
        project.styles.colours.push(style.clone());
        let html=format!(r#"<!doctype html><p data-d="{id}" data-d-kind="text">Before <span style="color:var(--colour-{pin})">selected</span> after — var(--colour-{pin})</p>"#);
        let code=crate::PageCode{html:html.clone(),css:"p{font:20px Arial}".into(),js:String::new()};
        project.pages[0].sizes[0].replace_file_code(Some(code.clone().into()));
        let candidate=prepare_document_projects(&project).unwrap();
        let mut session=crate::Session::new(candidate).unwrap();
        let rendered=|session:&crate::Session|CanvasDocument::for_editor_layout(session.project(),page,layout).unwrap();
        assert!(rendered(&session).css.contains(&format!("--colour-{pin}:#ac27da;")));
        let mut changed=style.clone();changed.value="#118866".into();
        session.execute(session.project().revision,crate::Command::UpdateColourStyle{style:changed}).unwrap();
        assert!(rendered(&session).css.contains(&format!("--colour-{pin}:#118866;")));
        let saved=|session:&crate::Session|session.project().page(page).unwrap().size(layout).unwrap().code().unwrap().html.clone();
        assert_eq!(saved(&session),html);
        session.execute(session.project().revision,crate::Command::RemoveColourStyle{id:pin}).unwrap();
        assert_eq!(saved(&session),html.replacen(&format!("color:var(--colour-{pin})"),"color:#118866",1));
        session.undo().unwrap();
        assert_eq!(saved(&session),html);
        assert!(rendered(&session).css.contains(&format!("--colour-{pin}:#118866;")));
    }

    #[test]
    fn hybrid_projection_preserves_live_pinned_tokens_across_recolour_and_undo() {
        let mut project = Project::untitled(
            "Responsive tokens".into(), Appearance::Light, CanvasTemplate::Website,
        ).unwrap();
        let page = project.home_page_id;
        let desktop = project.pages[0].base_size_id();
        let pin = Uuid::new_v4();
        let style = crate::ColourStyle { id: pin, name: "Accent".into(), value: "#176aba".into() };
        project.styles.colours.push(style.clone());
        let mut shape = crate::empty_element(crate::ElementKind::Box, crate::Rect {
            x: 20., y: 80., width: 110., height: 80.,
        });
        shape.style.references.fill = Some(pin);
        let id = shape.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(shape.clone());
        let mut phone = project.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.width = 390;
        phone.label = "Phone".into();
        phone.legacy_elements_mut()[0].id = Uuid::new_v4();
        let phone_id = phone.id;
        project.pages[0].sizes.push(phone);
        let authored = format!(
            ":where(:root){{--token-accent:#2e5917;--local-space:13px;}}
             @media (min-width:500px) {{main {{background:var(--colour-{pin},#000);gap:var(--local-space);}}}}"
        );
        let script = format!(r#"document.querySelector('[data-d="{id}"]').addEventListener("click", e=>e.currentTarget.classList.toggle("open"));"#);
        project.pages[0].sizes[0].replace_file_code(Some(crate::PageCode {
            html: format!(r#"<!doctype html><main><template data-d="{id}" data-desegnos-model></template></main>"#),
            css: authored.clone(),
            js: script.clone(),
        }.into()));
        let candidate = prepare_document_projects(&project).unwrap();
        let old = CanvasDocument::for_editor_layout(&project, page, desktop).unwrap();
        let migrated = CanvasDocument::for_editor_layout(&candidate, page, desktop).unwrap();
        assert!(old.patch_script(page).contains(&script));
        assert_eq!(old.patch_script(page), migrated.patch_script(page));
        let code = candidate.pages[0].sizes[0].code().unwrap();
        assert!(code.css.starts_with(&authored));
        assert!(!code.css.contains(&format!("--colour-{pin}:")), "fallback belongs to the render, not source");
        let paint = |p: &Project, layout, value: &str| {
            let doc = CanvasDocument::for_editor_layout(p, page, layout).unwrap();
            assert!(doc.css.contains(&format!("--colour-{pin}:{value}")), "pin must update for {layout}");
            if layout == desktop {
                assert!(doc.css.contains(&authored));
                assert!(doc.css.contains("--token-accent:#2e5917"));
            }
        };
        for source in [project, candidate] {
            let mut session = crate::Session::new(source).unwrap();
            for layout in [desktop, phone_id] { paint(session.project(), layout, "#176aba"); }
            let mut new_style = style.clone();
            new_style.value = "#d11e61".into();
            session.execute(session.project().revision, crate::Command::UpdateColourStyle {
                style: new_style,
            }).unwrap();
            for layout in [desktop, phone_id] { paint(session.project(), layout, "#d11e61"); }
            session.undo().unwrap();
            for layout in [desktop, phone_id] { paint(session.project(), layout, "#176aba"); }
        }
    }

    #[test]
    fn code_only_picture_reference_invalidates_warm_canvas_bundle() {
        let mut project = Project::untitled(
            "Document pictures".into(), Appearance::Light, CanvasTemplate::Website,
        ).unwrap();
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        let mut make_svg = |fill: &str| {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="{fill}"/></svg>"#);
            let picture = crate::PictureData::from_bytes("image/svg+xml", svg.into_bytes()).unwrap();
            let id = picture.content_id();
            project.pictures.insert(id, picture);
            format!("assets/{}.svg", id.simple())
        };
        let first = make_svg("red");
        let second = make_svg("blue");
        let mut source = crate::SharedPageCode::new(crate::PageCode {
            css: format!(r#"body{{background:url("./{first}")}}"#),
            ..crate::PageCode::default()
        });
        project.pages[0].sizes[0].replace_file_code(Some(source.clone()));
        let mut compiler = EditorCanvasCompiler::default();
        let one = compiler.compile_layout(project.clone(), page, size).unwrap();
        assert!(one.assets.contains_key(&first));
        assert!(!one.assets.contains_key(&second));

        source.css = format!(r#"body{{background:url("./{second}")}}"#);
        project.pages[0].sizes[0].replace_file_code(Some(source));
        let two = compiler.compile_layout(project.clone(), page, size).unwrap();
        assert!(!two.assets.contains_key(&first));
        assert!(two.assets.contains_key(&second));
        assert_eq!(two, CanvasDocument::for_editor_layout(&project, page, size).unwrap());
    }

    fn fixture() -> (Project, Uuid, Uuid, Uuid, String) {
        let mut project = Project::untitled(
            "Linked canvas".into(),
            Appearance::Light,
            CanvasTemplate::Website,
        )
        .unwrap();
        let active = project.home_page_id;
        let linked = Uuid::new_v4();
        let picture = Uuid::new_v4();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><style>rect{fill:red}@media (prefers-color-scheme: dark){rect{fill:blue}}</style><rect width="16" height="16"/></svg>"#;
        project.pictures.insert(
            picture,
            crate::PictureData::from_bytes("image/svg+xml", svg.as_bytes().to_vec()).unwrap(),
        );
        let svg_path = format!("assets/{}.svg", picture.simple());
        let mut other = project.pages[0].clone();
        other.id = linked;
        other.path = "/Some/Route".into();
        for size in &mut other.sizes {
            size.id = Uuid::new_v4();
        }
        other.sizes[0].replace_file_code(Some((crate::PageCode {
            html: format!(
                r#"<html><head></head><body><img src="{svg_path}"><iframe src="index.html"></iframe>Elsewhere</body></html>"#
            ),
            css: "body{background:green}".into(),
            js: "document.body.dataset.linked = 'true'".into(),
        }).into()));
        let mut image = crate::element_edit::empty_element(
            crate::ElementKind::Image,
            crate::Rect {
                x: 4.,
                y: 6.,
                width: 16.,
                height: 16.,
            },
        );
        image.image = Some(picture);
        other.sizes[0].legacy_elements_mut().push(image);
        project.pages.push(other);
        (project, active, linked, picture, svg_path)
    }

    fn equal_to_full(
        compiler: &mut EditorCanvasCompiler,
        project: &Project,
        active: Uuid,
    ) -> CanvasDocument {
        let expected = CanvasDocument::for_editor_page(project, active).unwrap();
        let candidate = compiler.compile(project.clone(), active).unwrap();
        assert_eq!(candidate, expected);
        candidate
    }

    #[test]
    fn switching_layouts_rekeys_the_editor_compiler_without_emitting_a_public_shell() {
        let mut project = Project::new(
            "Independent canvas".into(),
            crate::Viewport { width: 1440, height: 900 },
            Appearance::Light,
        ).unwrap();
        let page_id = project.home_page_id;
        let page = &mut project.pages[0];
        let desktop = page.base_size_id();
        let mut mobile = page.base_size().clone();
        mobile.id = Uuid::new_v4();
        mobile.width = 390;
        mobile.replace_file_code(Some((crate::PageCode {
            html: "<body>Mobile only</body>".into(),
            css: "body{background:purple}".into(),
            js: "document.body.dataset.mobile = 'yes'".into(),
        }).into()));
        let mobile_id = mobile.id;
        page.sizes.push(mobile);
        page.sizes[0].replace_file_code(Some((crate::PageCode {
            html: "<body>Desktop only</body>".into(),
            css: "body{background:green}".into(),
            js: "document.body.dataset.desktop = 'yes'".into(),
        }).into()));

        let mut compiler = EditorCanvasCompiler::default();
        for (id, label, script) in [
            (desktop, "Desktop only", "dataset.desktop"),
            (mobile_id, "Mobile only", "dataset.mobile"),
            (desktop, "Desktop only", "dataset.desktop"),
        ] {
            let expected = CanvasDocument::for_editor_layout(&project, page_id, id).unwrap();
            let actual = compiler.compile_layout(project.clone(), page_id, id).unwrap();
            assert_eq!(actual, expected);
            assert!(actual.html.contains(label));
            assert!(!actual.html.contains("desegnos-layout-"));
            assert!(actual.patch_script(page_id).contains(script));
        }

        project.pages[0].sizes[0].code_mut().unwrap().js.clear();
        let edited = compiler.compile_layout(project.clone(), page_id, desktop).unwrap();
        assert_eq!(edited, CanvasDocument::for_editor_layout(&project, page_id, desktop).unwrap());
        assert!(!edited.assets.contains_key(&CanvasDocument::page_script(page_id)));
        assert!(compiler.previous.as_ref().unwrap().pages[0].sizes.is_empty());
    }

    #[test]
    fn document_asset_witness_uses_source_dependencies_not_empty_model_identity() {
        let mut project = Project::untitled_document(
            "Source cache".into(), Appearance::Light, CanvasTemplate::Website,
        ).unwrap();
        let witnesses = active_page_witnesses(&project.pages[0]);
        assert!(witnesses.iter().all(|entry| matches!(entry.source, AssetSourceWitness::Document)));
        project.pages[0].sizes[0].code_mut().unwrap().css.push_str("\nmain{background:navy}");
        assert!(active_page_matches_witnesses(&project.pages[0], &witnesses));

        let image = Uuid::new_v4();
        let path = crate::export::picture_export_path_for_mime(image, Some("image/png"));
        project.pages[0].sizes[0].code_mut().unwrap().css
            .push_str(&format!("main{{background-image:url('{path}')}}"));
        assert!(!active_page_matches_witnesses(&project.pages[0], &witnesses));
        project.pages[0].sizes[0].replace_file_code(None);
        assert!(!active_page_matches_witnesses(&project.pages[0], &witnesses));
    }

    #[test]
    fn active_edit_reuses_exact_linked_route_bytes_and_supports_script_removal() {
        let (mut project, active, linked, _, svg_path) = fixture();
        let linked_path = page_file(project.page(linked).unwrap()).to_lowercase();
        let mut link = crate::element_edit::empty_element(
            crate::ElementKind::Embed,
            crate::Rect {
                x: 12.,
                y: 14.,
                width: 120.,
                height: 80.,
            },
        );
        link.url = Some(project.page(linked).unwrap().path.clone());
        project.pages[0].sizes[0].legacy_elements_mut().push(link);
        let mut compiler = EditorCanvasCompiler::default();
        let first = equal_to_full(&mut compiler, &project, active);
        assert!(
            first
                .html
                .contains(&format!("data-desegnos-embed-src=\"{linked_path}\""))
        );
        assert!(
            first
                .assets
                .contains_key(&CanvasDocument::page_script(linked))
        );
        assert!(first.assets.contains_key(&svg_path));
        assert!(
            String::from_utf8_lossy(&first.assets[&linked_path]).contains("src=\"index.html\"")
        );
        let snapshot = compiler.previous.as_ref().unwrap();
        assert!(snapshot.pages[0].sizes.is_empty());

        project.revision += 1;
        project.pages[0].sizes[0].replace_file_code(Some((crate::PageCode {
            html: format!(
                r#"<html><head></head><body><a href="{linked_path}">Updated</a></body></html>"#
            ),
            css: "body{background:purple}".into(),
            js: "document.body.dataset.active = 'true'".into(),
        }).into()));
        project.pages[0].sizes[0].legacy_elements_mut()[0].rect = crate::Rect {
            x: 1.,
            y: 2.,
            width: 60.,
            height: 40.,
        };
        let second = equal_to_full(&mut compiler, &project, active);
        assert!(second.html.contains("Updated"));
        assert!(second.patch_script(active).contains("dataset.active"));
        assert!(Arc::ptr_eq(
            &first.assets[&linked_path],
            &second.assets[&linked_path]
        ));
        assert!(Arc::ptr_eq(
            &first.assets[&svg_path],
            &second.assets[&svg_path]
        ));

        project.pages[0].sizes[0].code_mut().unwrap().js.clear();
        let third = equal_to_full(&mut compiler, &project, active);
        assert!(
            !third
                .assets
                .contains_key(&CanvasDocument::page_script(active))
        );
        assert!(Arc::ptr_eq(
            &first.assets[&linked_path],
            &third.assets[&linked_path]
        ));
    }

    #[test]
    fn editor_cache_refreshes_other_pages_asset_usage_and_appearance() {
        let (mut project, active, linked, picture, svg_path) = fixture();
        let linked_path = page_file(project.page(linked).unwrap()).to_lowercase();
        let mut compiler = EditorCanvasCompiler::default();
        let first = equal_to_full(&mut compiler, &project, active);

        project.pages[1].sizes[0].code_mut().unwrap().html = "<body>Changed other route</body>".into();
        let second = equal_to_full(&mut compiler, &project, active);
        assert_ne!(first.assets[&linked_path], second.assets[&linked_path]);

        let mut image = crate::element_edit::empty_element(
            crate::ElementKind::Image,
            crate::Rect {
                x: 1.,
                y: 2.,
                width: 16.,
                height: 16.,
            },
        );
        image.image = Some(picture);
        project.pages[0].sizes[0].legacy_elements_mut().push(image);
        project.pages[0].appearance = Some(Appearance::Dark);
        let dark = equal_to_full(&mut compiler, &project, active);
        let stem = svg_path.strip_suffix(".svg").unwrap();
        assert!(dark.html.contains(&format!("{stem}-dark.svg")));
        assert!(!Arc::ptr_eq(
            &second.assets[&linked_path],
            &dark.assets[&linked_path]
        ));

        project.pages[0].appearance = Some(Appearance::Light);
        let light = equal_to_full(&mut compiler, &project, active);
        assert!(light.html.contains(&format!("{stem}-light.svg")));
        assert!(!light.assets.contains_key(&format!("{stem}-dark.svg")));
        assert!(Arc::ptr_eq(
            &dark.assets[&linked_path],
            &light.assets[&linked_path]
        ));

        project.pages[0].sizes[0].legacy_elements_mut()[0].style.text_style.font_family = "serif".into();
        let font = equal_to_full(&mut compiler, &project, active);
        assert!(!Arc::ptr_eq(
            &light.assets[&linked_path],
            &font.assets[&linked_path]
        ));
        project.pages[0].path = "/new-active".into();
        let active_route = equal_to_full(&mut compiler, &project, active);
        assert!(!Arc::ptr_eq(
            &font.assets[&linked_path],
            &active_route.assets[&linked_path]
        ));
        assert_eq!(
            active_route.file("new-active.html", "new-active.html"),
            Some(active_route.html.as_bytes())
        );
        assert!(active_route.file("new-active.html", "index.html").is_none());

        project.pages[1].included = false;
        let excluded = equal_to_full(&mut compiler, &project, active);
        assert!(excluded.file("new-active.html", &linked_path).is_none());
        project.pages[1].included = true;
        project.pages[1].path = "/new/path".into();
        let renamed = equal_to_full(&mut compiler, &project, active);
        assert!(renamed.file("new-active.html", &linked_path).is_none());
        assert!(
            renamed
                .file("new-active.html", &page_file(project.page(linked).unwrap()))
                .is_some()
        );
    }

    #[test]
    fn active_page_is_compiled_even_when_excluded_from_export() {
        let mut project =
            Project::untitled("Canvas".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
        let page = &mut project.pages[0];
        page.included = false;
        let id = page.id;
        let path = page_file(page);
        let document = CanvasDocument::for_page(&project, id).unwrap();
        let css_path = stylesheet(&path);
        assert!(document.html.contains(&format!("href=\"{css_path}\"")));
        assert_eq!(
            document.file(&path, &css_path),
            Some(document.css.as_bytes())
        );
        assert!(document.file(&path, "../secrets").is_none());
    }

    #[test]
    fn editor_cache_reuses_and_invalidates_with_imported_identity() {
        let (mut project, active, linked, _, _) = fixture();
        let linked_path = page_file(project.page(linked).unwrap()).to_lowercase();
        project.imported_identity = Some(crate::identity::ImportedIdentity {
            source_name: "brand.zip".into(),
            source_sha256: "a".repeat(64),
            summary: "Brand guide".into(),
            assets: vec![],
            photos: vec![],
            content: vec![],
            pages: vec![],
        });
        let mut compiler = EditorCanvasCompiler::default();
        let first = equal_to_full(&mut compiler, &project, active);
        assert!(compiler.previous.is_some());

        project.pages[0].sizes[0].replace_file_code(Some((crate::PageCode {
            html: "<body>Updated with identity</body>".into(),
            css: "body{color:navy}".into(),
            js: String::new(),
        }).into()));
        let second = equal_to_full(&mut compiler, &project, active);
        assert!(second.html.contains("Updated with identity"));
        assert!(Arc::ptr_eq(
            &first.assets[&linked_path],
            &second.assets[&linked_path]
        ));

        project.imported_identity.as_mut().unwrap().summary = "Revised guide".into();
        let third = equal_to_full(&mut compiler, &project, active);
        assert!(!Arc::ptr_eq(
            &second.assets[&linked_path],
            &third.assets[&linked_path]
        ));
    }

    #[test]
    fn editor_cache_reuses_and_invalidates_with_behaviours() {
        let (mut project, active, linked, _, _) = fixture();
        let linked_path = page_file(project.page(linked).unwrap()).to_lowercase();
        let button = crate::element_edit::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 10.,
                y: 10.,
                width: 80.,
                height: 32.,
            },
        );
        let button_id = button.id;
        let unrelated = crate::element_edit::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 120.,
                y: 10.,
                width: 60.,
                height: 32.,
            },
        );
        project.pages[0].sizes[0].legacy_elements_mut().push(button);
        project.pages[0].sizes[0].legacy_elements_mut().push(unrelated);
        let pointer = crate::Pointer {
            id: Uuid::new_v4(),
            from: crate::PointerSource::Element {
                page_id: active,
                size_id: None,
                element_id: button_id,
            },
            to: crate::PointerTarget::Element {
                page_id: active,
                size_id: None,
                element_id: button_id,
            },
            comment: "Toggle state".into(),
            kind: crate::PointerKind::Change,
            wiring: None,
            play: None,
            play_comment: String::new(),
        };
        let pointer_id = pointer.id;
        project.pointers.push(pointer.clone());
        let fingerprint = crate::export::behaviour_fingerprint(&project, &pointer);
        project.last_export = Some(crate::ExportRecord {
            id: Uuid::new_v4(),
            project_id: project.id,
            version: 1,
            destination: "out".into(),
            exported_at: String::new(),
            pages: vec![],
            pointers: BTreeMap::from([(
                pointer_id,
                crate::ExportedPointer {
                    fingerprint: fingerprint.clone(),
                    comment: "Toggle state".into(),
                },
            )]),
            behaviours: BTreeMap::from([(
                pointer_id,
                crate::export::ExportBehaviour {
                    accepted_revision: project.revision,
                    fingerprint,
                    js: "window.__desegnosToggle = 1;".into(),
                },
            )]),
        });

        let mut compiler = EditorCanvasCompiler::default();
        let first = equal_to_full(&mut compiler, &project, active);
        assert!(first.js.contains("window.__desegnosToggle = 1;"));
        assert!(compiler.previous.is_some());

        project.pages[0].sizes[0].legacy_elements_mut()[1].rect.x += 25.;
        let second = equal_to_full(&mut compiler, &project, active);
        assert_eq!(second.js, first.js);
        assert!(Arc::ptr_eq(
            &first.assets[&linked_path],
            &second.assets[&linked_path]
        ));

        project
            .last_export
            .as_mut()
            .unwrap()
            .behaviours
            .get_mut(&pointer_id)
            .unwrap()
            .js = "window.__desegnosToggle = 2;".into();
        let third = equal_to_full(&mut compiler, &project, active);
        assert!(third.js.contains("window.__desegnosToggle = 2;"));
        assert!(!Arc::ptr_eq(
            &second.assets[&linked_path],
            &third.assets[&linked_path]
        ));

        project.pages[0].sizes[0].legacy_elements_mut()[0].kind = crate::ElementKind::Button;
        let fourth = equal_to_full(&mut compiler, &project, active);
        assert!(fourth.js.is_empty());
        assert!(!Arc::ptr_eq(
            &third.assets[&linked_path],
            &fourth.assets[&linked_path]
        ));
    }

    #[test]
    fn sibling_layout_asset_use_invalidates_warm_plan_with_identity_and_behaviours() {
        let (mut project, active, linked, _, _) = fixture();
        let linked_path = page_file(project.page(linked).unwrap()).to_lowercase();

        let sibling_pic = Uuid::new_v4();
        let sibling_svg =
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><circle cx="4" cy="4" r="3" fill="teal"/></svg>"#;
        project.pictures.insert(
            sibling_pic,
            crate::PictureData::from_bytes("image/svg+xml", sibling_svg.as_bytes().to_vec())
                .unwrap(),
        );
        let sibling_asset = format!("assets/{}.svg", sibling_pic.simple());

        let desktop = project.pages[0].base_size_id();
        let mut mobile = project.pages[0].base_size().clone();
        mobile.id = Uuid::new_v4();
        mobile.width = 390;
        let mobile_id = mobile.id;
        project.pages[0].sizes.push(mobile);

        let button = crate::element_edit::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 8.,
                y: 8.,
                width: 64.,
                height: 28.,
            },
        );
        let button_id = button.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(button);

        project.imported_identity = Some(crate::identity::ImportedIdentity {
            source_name: "kit.zip".into(),
            source_sha256: "b".repeat(64),
            summary: "Kit".into(),
            assets: vec![],
            photos: vec![],
            content: vec![],
            pages: vec![],
        });
        let pointer = crate::Pointer {
            id: Uuid::new_v4(),
            from: crate::PointerSource::Element {
                page_id: active,
                size_id: Some(desktop),
                element_id: button_id,
            },
            to: crate::PointerTarget::Element {
                page_id: active,
                size_id: Some(desktop),
                element_id: button_id,
            },
            comment: "Ping".into(),
            kind: crate::PointerKind::Change,
            wiring: None,
            play: None,
            play_comment: String::new(),
        };
        let pointer_id = pointer.id;
        project.pointers.push(pointer.clone());
        let fingerprint = crate::export::behaviour_fingerprint(&project, &pointer);
        project.last_export = Some(crate::ExportRecord {
            id: Uuid::new_v4(),
            project_id: project.id,
            version: 1,
            destination: "out".into(),
            exported_at: String::new(),
            pages: vec![],
            pointers: BTreeMap::from([(
                pointer_id,
                crate::ExportedPointer {
                    fingerprint: fingerprint.clone(),
                    comment: "Ping".into(),
                },
            )]),
            behaviours: BTreeMap::from([(
                pointer_id,
                crate::export::ExportBehaviour {
                    accepted_revision: project.revision,
                    fingerprint,
                    js: "window.__siblingParity = 1;".into(),
                },
            )]),
        });

        let mut compiler = EditorCanvasCompiler::default();
        let cold_first = CanvasDocument::for_editor_layout(&project, active, desktop).unwrap();
        let warm_first = compiler
            .compile_layout(project.clone(), active, desktop)
            .unwrap();
        assert_eq!(warm_first, cold_first);
        assert!(!warm_first.assets.contains_key(&sibling_asset));

        let mut img = crate::element_edit::empty_element(
            crate::ElementKind::Image,
            crate::Rect {
                x: 4.,
                y: 4.,
                width: 8.,
                height: 8.,
            },
        );
        img.image = Some(sibling_pic);
        project
            .pages[0]
            .sizes
            .iter_mut()
            .find(|s| s.id == mobile_id)
            .unwrap()
            .legacy_elements_mut()
            .push(img);

        let cold_second = CanvasDocument::for_editor_layout(&project, active, desktop).unwrap();
        let warm_second = compiler
            .compile_layout(project.clone(), active, desktop)
            .unwrap();
        assert_eq!(warm_second, cold_second);
        assert!(warm_second.assets.contains_key(&sibling_asset));
        assert!(!Arc::ptr_eq(
            &warm_first.assets[&linked_path],
            &warm_second.assets[&linked_path]
        ));
    }

    #[test]
    fn editor_compiler_renders_slide_chrome_and_image_layouts_on_cold_and_warm_passes() {
        let mut deck = Project::untitled(
            "Slide Deck".into(),
            Appearance::Light,
            CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let master_id = deck.pages[0].id;
        let slide2_id = deck.pages[1].id;
        let slide2_size = deck.pages[1].sizes[0].id;
        let mut master_badge = crate::element_edit::empty_element(
            crate::ElementKind::Text,
            crate::Rect {
                x: 32.,
                y: 24.,
                width: 240.,
                height: 36.,
            },
        );
        master_badge.text = "MASTER-HEADER".into();
        deck.pages[0].sizes[0].legacy_elements_mut().push(master_badge);
        deck.styles.slide_deck.master_page_id = Some(master_id);
        deck.styles.slide_deck.show_slide_numbers = true;

        let mut compiler = EditorCanvasCompiler::default();
        let cold = CanvasDocument::for_editor_layout(&deck, slide2_id, slide2_size).unwrap();
        let warm1 = compiler
            .compile_layout(deck.clone(), slide2_id, slide2_size)
            .unwrap();
        assert_eq!(warm1, cold);
        assert!(warm1.html.contains("desegnos-slide-master"));
        assert!(warm1.html.contains("MASTER-HEADER"));
        assert!(warm1.html.contains("desegnos-slide-number"));
        assert!(warm1.html.contains("2 / 3"));

        let mut box_el = crate::element_edit::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 100.,
                y: 120.,
                width: 200.,
                height: 120.,
            },
        );
        box_el.style.fill = Some("#2266cc".into());
        deck.pages[1].sizes[0].legacy_elements_mut().push(box_el);
        let cold2 = CanvasDocument::for_editor_layout(&deck, slide2_id, slide2_size).unwrap();
        let warm2 = compiler
            .compile_layout(deck.clone(), slide2_id, slide2_size)
            .unwrap();
        assert_eq!(warm2, cold2);
        assert!(warm2.html.contains("desegnos-slide-master"));
        assert!(warm2.html.contains("desegnos-slide-number"));

        let mut social = Project::untitled(
            "Social".into(),
            Appearance::Light,
            CanvasTemplate::SocialImage,
        )
        .unwrap();
        let img_page = social.pages[0].id;
        let img_size = social.pages[0].sizes[0].id;
        let cold_img = CanvasDocument::for_editor_layout(&social, img_page, img_size).unwrap();
        let warm_img = compiler
            .compile_layout(social.clone(), img_page, img_size)
            .unwrap();
        assert_eq!(warm_img, cold_img);
        assert!(!warm_img.html.contains("desegnos-slide-master"));
        assert!(!warm_img.html.contains("desegnos-slide-number"));
        social.pages[0].sizes[0].legacy_elements_mut().push(crate::element_edit::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 40.,
                y: 40.,
                width: 120.,
                height: 120.,
            },
        ));
        let cold_img2 = CanvasDocument::for_editor_layout(&social, img_page, img_size).unwrap();
        let warm_img2 = compiler
            .compile_layout(social, img_page, img_size)
            .unwrap();
        assert_eq!(warm_img2, cold_img2);
    }

    #[test]
    fn des392_editor_canvas_caps_webpage_viewport_height_units_to_device_fold() {
        let mut site = Project::untitled(
            "Fold height hero".into(),
            Appearance::Light,
            CanvasTemplate::Website,
        )
        .unwrap();
        let page_id = site.pages[0].id;
        let desktop_id = site.pages[0].sizes[0].id;
        let phone_id = site.pages[0].sizes[2].id;
        site.pages[0].sizes[0].width = 1440;
        site.pages[0].sizes[0].height = 4200;
        site.pages[0].sizes[2].width = 390;
        site.pages[0].sizes[2].height = 3500;

        let authored_html = r#"<main class="desegnos-page"><style>.inline-hero { min-height: 100svh; }</style><section data-d="00000000-0000-0000-0000-000000000392" class="hero-100vh" style="height: calc(100dvh - 72px)"><p>100vh in prose stays untouched</p></section></main>"#;
        let authored_css = r#"/* keep 100vh in comments */
:root { --100vh: 50lvh; --hero-100vh: "100vh"; }
.hero-100vh { min-height: 100vh; background-image: url(hero-100vh.png); margin-top: -10vh; }"#;
        for idx in [0usize, 2usize] {
            site.pages[0].sizes[idx].replace_legacy_elements(Vec::new().into());
            site.pages[0].sizes[idx].replace_file_code(Some(
                crate::PageCode {
                    html: authored_html.into(),
                    css: authored_css.into(),
                    js: String::new(),
                }
                .into(),
            ));
        }

        let desktop_doc = CanvasDocument::for_editor_layout(&site, page_id, desktop_id).unwrap();
        assert!(desktop_doc.css.contains("/* keep 100vh in comments */"));
        assert!(desktop_doc.css.contains("--100vh: 450px;"));
        assert!(desktop_doc.css.contains("--hero-100vh: \"100vh\";"));
        assert!(desktop_doc.css.contains(".hero-100vh { min-height: 900px;"));
        assert!(desktop_doc.css.contains("url(hero-100vh.png)"));
        assert!(desktop_doc.css.contains("margin-top: -90px;"));
        assert!(desktop_doc.html.contains(".inline-hero { min-height: 900px; }"));
        assert!(desktop_doc.html.contains("height: calc(900px - 72px)"));
        assert!(desktop_doc.html.contains("<p>100vh in prose stays untouched</p>"));

        let mut compiler = EditorCanvasCompiler::default();
        let warm_phone = compiler
            .compile_layout(site.clone(), page_id, phone_id)
            .unwrap();
        assert!(warm_phone.css.contains("min-height: 844px;"));
        assert!(warm_phone.css.contains("--100vh: 422px;"));
        assert!(warm_phone.html.contains("height: calc(844px - 72px)"));

        // Stored PageCode and standalone Website export keep genuine browser vh/svh/dvh/lvh units.
        assert!(
            site.pages[0].sizes[0]
                .document_source()
                .unwrap()
                .css
                .contains("min-height: 100vh;")
        );
        let exported = crate::direct_export_bundle(&site, &[]).unwrap();
        let exported_all = exported
            .files
            .values()
            .map(|b| String::from_utf8_lossy(b))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(exported_all.contains("100vh"), "standalone website export must preserve 100vh");
    }
}

pub fn device_fold_height(output: OutputType, width: u32, artboard_height: u32) -> u32 {
    let height = artboard_height.max(1);
    match output {
        OutputType::Webpage => {
            let nominal = if width < 600 {
                844
            } else if width < 900 {
                1024
            } else {
                900
            };
            height.min(nominal)
        }
        OutputType::Slide | OutputType::Image => height,
    }
}

fn is_css_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b >= 0x80
}

fn format_fold_px(px_val: f64) -> String {
    let rounded = (px_val * 10_000.0).round() / 10_000.0;
    if (rounded - rounded.round()).abs() < 1e-6 {
        format!("{}px", rounded.round() as i64)
    } else {
        let s = format!("{rounded:.4}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        format!("{trimmed}px")
    }
}

fn parse_css_number_at(bytes: &[u8], start: usize) -> Option<(f64, usize)> {
    let mut i = start;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let digits_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - digits_start;
    let mut frac_digits = 0usize;
    if i < bytes.len() && bytes[i] == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()
    {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - frac_start;
    }
    if int_digits == 0 && frac_digits == 0 {
        return None;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut exp_i = i + 1;
        if exp_i < bytes.len() && (bytes[exp_i] == b'+' || bytes[exp_i] == b'-') {
            exp_i += 1;
        }
        let exp_digits = exp_i;
        while exp_i < bytes.len() && bytes[exp_i].is_ascii_digit() {
            exp_i += 1;
        }
        if exp_i > exp_digits {
            i = exp_i;
        }
    }
    let raw = std::str::from_utf8(&bytes[start..i]).ok()?;
    let val = raw.parse::<f64>().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some((val, i))
}

fn match_vh_unit_at(bytes: &[u8], start: usize) -> Option<usize> {
    let rem = &bytes[start..];
    let unit_len = if rem.len() >= 3
        && matches!(rem[0].to_ascii_lowercase(), b's' | b'd' | b'l')
        && rem[1].eq_ignore_ascii_case(&b'v')
        && rem[2].eq_ignore_ascii_case(&b'h')
    {
        3
    } else if rem.len() >= 2
        && rem[0].eq_ignore_ascii_case(&b'v')
        && rem[1].eq_ignore_ascii_case(&b'h')
    {
        2
    } else {
        return None;
    };
    let end = start + unit_len;
    if end < bytes.len() && is_css_ident_byte(bytes[end]) {
        return None;
    }
    Some(end)
}

fn contains_ascii_vh(text: &str) -> bool {
    text.as_bytes()
        .windows(2)
        .any(|w| w[0].eq_ignore_ascii_case(&b'v') && w[1].eq_ignore_ascii_case(&b'h'))
}

fn rewrite_css_viewport_heights(css: &str, fold_height: u32) -> String {
    if !contains_ascii_vh(css) {
        return css.to_owned();
    }
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut last_copied = 0usize;
    let mut i = 0usize;
    let fold = f64::from(fold_height);
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if i + 4 <= bytes.len()
            && (i == 0 || !is_css_ident_byte(bytes[i - 1]))
            && bytes[i..i + 4].eq_ignore_ascii_case(b"url(")
        {
            i += 4;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'\'' || bytes[i] == b'"') {
                continue;
            }
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == b')' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if (i == 0 || !is_css_ident_byte(bytes[i - 1]))
            && let Some((num, num_end)) = parse_css_number_at(bytes, i)
            && let Some(unit_end) = match_vh_unit_at(bytes, num_end)
        {
            out.push_str(&css[last_copied..i]);
            out.push_str(&format_fold_px(num * fold / 100.0));
            i = unit_end;
            last_copied = i;
            continue;
        }
        i += 1;
    }
    if last_copied == 0 {
        return css.to_owned();
    }
    out.push_str(&css[last_copied..]);
    out
}

fn rewrite_html_viewport_heights(html: &str, fold_height: u32) -> String {
    if !contains_ascii_vh(html) {
        return html.to_owned();
    }
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut last_copied = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"<!--") {
            if let Some(rel) = html[i + 4..].find("-->") {
                i += 4 + rel + 3;
            } else {
                break;
            }
            continue;
        }
        if bytes[i + 1..].first().is_some_and(|b| *b == b'/' || *b == b'!' || *b == b'?') {
            if let Some(rel) = html[i..].find('>') {
                i += rel + 1;
            } else {
                break;
            }
            continue;
        }
        let name_start = i + 1;
        let mut name_end = name_start;
        while name_end < bytes.len()
            && (bytes[name_end].is_ascii_alphanumeric()
                || bytes[name_end] == b'-'
                || bytes[name_end] == b':')
        {
            name_end += 1;
        }
        if name_end == name_start {
            i += 1;
            continue;
        }
        let tag_name = &html[name_start..name_end];
        let mut cursor = name_end;
        while cursor < bytes.len() && bytes[cursor] != b'>' {
            while cursor < bytes.len()
                && (bytes[cursor].is_ascii_whitespace() || bytes[cursor] == b'/')
            {
                cursor += 1;
            }
            if cursor >= bytes.len() || bytes[cursor] == b'>' {
                break;
            }
            let attr_start = cursor;
            while cursor < bytes.len()
                && !bytes[cursor].is_ascii_whitespace()
                && bytes[cursor] != b'='
                && bytes[cursor] != b'>'
                && bytes[cursor] != b'/'
            {
                cursor += 1;
            }
            let attr_name = &html[attr_start..cursor];
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'=' {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                    let quote = bytes[cursor];
                    cursor += 1;
                    let val_start = cursor;
                    while cursor < bytes.len() && bytes[cursor] != quote {
                        cursor += 1;
                    }
                    let val_end = cursor;
                    if cursor < bytes.len() {
                        cursor += 1;
                    }
                    if attr_name.eq_ignore_ascii_case("style") {
                        let raw_val = &html[val_start..val_end];
                        let rewritten = rewrite_css_viewport_heights(raw_val, fold_height);
                        if rewritten != raw_val {
                            out.push_str(&html[last_copied..val_start]);
                            out.push_str(&rewritten);
                            last_copied = val_end;
                        }
                    }
                } else {
                    while cursor < bytes.len()
                        && !bytes[cursor].is_ascii_whitespace()
                        && bytes[cursor] != b'>'
                    {
                        cursor += 1;
                    }
                }
            }
        }
        if cursor >= bytes.len() {
            break;
        }
        let tag_close = cursor + 1;
        if tag_name.eq_ignore_ascii_case("script") {
            let lower_rest = html[tag_close..].to_ascii_lowercase();
            if let Some(end_rel) = lower_rest.find("</script") {
                i = tag_close + end_rel;
                if let Some(gt) = html[i..].find('>') {
                    i += gt + 1;
                }
                continue;
            }
            break;
        }
        if tag_name.eq_ignore_ascii_case("style") {
            let lower_rest = html[tag_close..].to_ascii_lowercase();
            if let Some(end_rel) = lower_rest.find("</style") {
                let css_start = tag_close;
                let css_end = tag_close + end_rel;
                let raw_css = &html[css_start..css_end];
                let rewritten = rewrite_css_viewport_heights(raw_css, fold_height);
                if rewritten != raw_css {
                    out.push_str(&html[last_copied..css_start]);
                    out.push_str(&rewritten);
                    last_copied = css_end;
                }
                i = css_end;
                if let Some(gt) = html[i..].find('>') {
                    i += gt + 1;
                }
                continue;
            }
            break;
        }
        i = tag_close;
    }
    if last_copied == 0 {
        return html.to_owned();
    }
    out.push_str(&html[last_copied..]);
    out
}
