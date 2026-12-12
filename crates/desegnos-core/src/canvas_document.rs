use crate::export::{
    BEHAVIOURS_FILE, ExportPlan, WebTarget, canvas_export_bundle_from_plan, check_bundle,
    plan_export, render_web_files,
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

impl CanvasDocument {
    pub fn for_page(project: &Project, page: Uuid) -> Result<Self> {
        Self::compile(project, page, None, true)
    }

    pub fn for_editor_page(project: &Project, page: Uuid) -> Result<Self> {
        Self::for_page(project, page)?.for_appearance(project.page(page)?)
    }

    pub fn for_editor_layout(project: &Project, page: Uuid, size: Uuid) -> Result<Self> {
        Self::compile(project, page, Some(size), true)?.for_appearance(project.page(page)?)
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
        // Static boundaries are compiled as Webpages, without changing the caller.
        let mut project = project.clone();
        let (_, files) = export_canvas(&mut project, page, size, linked_pages)?;
        Self::from_files(&page_file(project.page(page)?).to_lowercase(), files)
    }

    fn from_files(path: &str, files: BTreeMap<String, Vec<u8>>) -> Result<Self> {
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

    /// Shared origin and policy for the sandboxed editor and static capture.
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

    // WebKit executes the linked files on first load. The editor uses the same
    // programs when its in-place HTML patch replaces nodes with listeners.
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

fn export_canvas(
    project: &mut Project,
    page: Uuid,
    size: Option<Uuid>,
    linked: bool,
) -> Result<(ExportPlan, BTreeMap<String, Vec<u8>>)> {
    let output = project.page(page)?.output;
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
        let plan = plan_export(project, &pages, Uuid::new_v4())?;
        let files = canvas_export_bundle_from_plan(project, &plan, WebTarget::Canvas { page, size })?.files;
        Ok((plan, files))
    })();
    project.page_mut(page)?.output = output;
    result
}

// Font and picture dependencies must not change when retaining a byte-for-byte
// identical shared asset table. Anything less constrained takes the full path.
#[derive(Default, PartialEq, Eq)]
struct PageAssets {
    pictures: BTreeSet<Uuid>,
    fonts: BTreeSet<(String, u16, bool)>,
}
impl PageAssets {
    fn collect(project: &Project, page: &Page, layout: Option<Uuid>) -> Self {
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
            if layout.is_none_or(|id| size.id == id) {
                visit(&crate::resolve_for_size(project, page, size.id), &mut assets);
            }
        }
        assets
    }
}

struct EditorSnapshot {
    active: Uuid,
    layout: Option<Uuid>,
    active_elements: Weak<Vec<Element>>,
    active_sizes: Vec<Uuid>,
    project: Uuid,
    pages: Vec<Page>,
    styles: crate::ProjectStyles,
    linked: BTreeMap<Uuid, crate::LinkedDefinition>,
    pictures: BTreeMap<Uuid, Arc<str>>,
    page_assets: PageAssets,
    plan: ExportPlan,
    assets: BTreeMap<String, Arc<Vec<u8>>>,
}

impl EditorSnapshot {
    fn matches(&self, project: &Project, active: &Page, layout: Option<Uuid>) -> bool {
        self.active == active.id
            && self.layout == layout
            && self.project == project.id
            && self.styles == project.styles
            && self.linked == project.linked
            && self.pictures == project.pictures
            && self.pages.len() == project.pages.len()
            && self
                .pages
                .iter()
                .zip(&project.pages)
                .all(|(previous, current)| {
                    if current.id == active.id {
                        previous.id == active.id && previous.path == active.path
                    } else {
                        previous == current
                    }
                })
    }
}

/// One previous editor bundle. Non-web exports and static captures still use
/// the ordinary compiler. Moving the caller's snapshot avoids cloning it again.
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
        let independent = project.schema_version != crate::layout_migration::LEGACY_LAYOUT_SCHEMA_VERSION;
        let layout = size.or_else(|| independent.then(|| page.base_size_id()));
        let layout_size = layout.map(|id| page.size(id).ok_or_else(|| Error("The rendered layout no longer exists.".into()))).transpose()?;
        let active_roots = if independent {
            &layout_size.expect("independent page layout").elements
        } else {
            &page.elements
        };
        let active_sizes: Vec<_> = page.sizes.iter()
            .filter(|size| layout.is_none_or(|id| size.id == id))
            .map(|size| size.id)
            .collect();
        let target = WebTarget::Canvas { page: id, size: layout };
        let path = page_file(page).to_lowercase();
        let cacheable = project.imported_identity.is_none()
            && project
                .last_export
                .as_ref()
                .is_none_or(|export| export.behaviours.is_empty());
        if let Some(previous) = self.previous.as_mut()
            && cacheable
            && previous.matches(&project, page, layout)
            && ((previous.active_sizes == active_sizes
                && active_roots.matches_witness(&previous.active_elements))
                || PageAssets::collect(&project, page, layout) == previous.page_assets)
        {
            let mut files = BTreeMap::new();
            render_web_files(
                &project,
                &previous.plan,
                &BTreeMap::new(),
                &[],
                &mut files,
                target,
                Some(id),
            )?;
            let script = CanvasDocument::page_script(id);
            let mut assets = previous.assets.clone();
            assets.remove(&script);
            for (path, bytes) in files {
                if assets.get(&path).is_none_or(|current| **current != bytes) {
                    assets.insert(path, Arc::new(bytes));
                }
            }
            check_bundle(&assets, |bytes| bytes.len())?;
            let mut document = CanvasDocument::take_files(&path, &mut assets)?;
            previous.assets = assets.clone();
            previous.active_elements = active_roots.witness();
            previous.active_sizes = active_sizes;
            document.assets = assets;
            return document.for_appearance(page);
        }

        self.previous = None;
        let (mut plan, files) = export_canvas(&mut project, id, layout, true)?;
        let mut document = CanvasDocument::from_files(&path, files)?;
        let page = project.page(id)?;
        if !cacheable {
            return document.for_appearance(page);
        }

        // Retain the linked pages, not an extra version of the active page's
        // potentially large source or element tree.
        let page_assets = PageAssets::collect(&project, page, layout);
        let active_elements = if independent {
            page.size(layout.expect("independent page layout"))
                .expect("validated layout").elements.witness()
        } else {
            page.elements.witness()
        };
        let assets = document.assets.clone();
        document = document.for_appearance(page)?;
        let active_page = project.page_mut(id)?;
        active_page.elements = Default::default();
        active_page.code = None;
        active_page.sizes.clear();
        plan.markdown = String::new();
        plan.schema = serde_json::Value::Null;
        self.previous = Some(EditorSnapshot {
            active: id,
            layout,
            active_elements,
            active_sizes,
            project: project.id,
            pages: project.pages,
            styles: project.styles,
            linked: project.linked,
            pictures: project.pictures,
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

    fn fixture() -> (Project, Uuid, Uuid, Uuid, String) {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let mut project = Project::untitled(
            "Linked canvas".into(),
            Appearance::Light,
            CanvasTemplate::Website,
        )
        .unwrap();
        // The old linked/override behavior is still the schema-v14 comparison oracle.
        project.schema_version = crate::layout_migration::LEGACY_LAYOUT_SCHEMA_VERSION;
        let active = project.home_page_id;
        let linked = Uuid::new_v4();
        let picture = Uuid::new_v4();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><style>rect{fill:red}@media (prefers-color-scheme: dark){rect{fill:blue}}</style><rect width="16" height="16"/></svg>"#;
        project.pictures.insert(
            picture,
            Arc::from(format!(
                "data:image/svg+xml;base64,{}",
                STANDARD.encode(svg),
            )),
        );
        let svg_path = format!("assets/{}.svg", picture.simple());
        let mut other = project.pages[0].clone();
        other.id = linked;
        other.path = "/Some/Route".into();
        for size in &mut other.sizes {
            size.id = Uuid::new_v4();
        }
        other.code = Some(crate::PageCode {
            html: format!(
                r#"<html><head></head><body><img src="{svg_path}"><iframe src="index.html"></iframe>Elsewhere</body></html>"#
            ),
            css: "body{background:green}".into(),
            js: "document.body.dataset.linked = 'true'".into(),
        });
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
        other.elements.push(image);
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
        mobile.code = Some(crate::PageCode {
            html: "<body>Mobile only</body>".into(),
            css: "body{background:purple}".into(),
            js: "document.body.dataset.mobile = 'yes'".into(),
        });
        let mobile_id = mobile.id;
        page.sizes.push(mobile);
        page.sizes[0].code = Some(crate::PageCode {
            html: "<body>Desktop only</body>".into(),
            css: "body{background:green}".into(),
            js: "document.body.dataset.desktop = 'yes'".into(),
        });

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

        project.pages[0].sizes[0].code.as_mut().unwrap().js.clear();
        let edited = compiler.compile_layout(project.clone(), page_id, desktop).unwrap();
        assert_eq!(edited, CanvasDocument::for_editor_layout(&project, page_id, desktop).unwrap());
        assert!(!edited.assets.contains_key(&CanvasDocument::page_script(page_id)));
        assert!(compiler.previous.as_ref().unwrap().pages[0].sizes.is_empty());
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
        project.pages[0].elements.push(link);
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
        assert!(snapshot.pages[0].elements.is_empty());
        assert!(snapshot.pages[0].code.is_none());

        project.revision += 1;
        project.pages[0].code = Some(crate::PageCode {
            html: format!(
                r#"<html><head></head><body><a href="{linked_path}">Updated</a></body></html>"#
            ),
            css: "body{background:purple}".into(),
            js: "document.body.dataset.active = 'true'".into(),
        });
        let narrow = project.pages[0].sizes.last().unwrap().id;
        project.pages[0].elements[0].overrides.insert(
            narrow,
            crate::ElementOverride {
                rect: Some(crate::Rect {
                    x: 1.,
                    y: 2.,
                    width: 60.,
                    height: 40.,
                }),
                ..Default::default()
            },
        );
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

        project.pages[0].code.as_mut().unwrap().js.clear();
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

        // The same revision/preview can arrive as a different snapshot.
        project.pages[1].code.as_mut().unwrap().html = "<body>Changed other route</body>".into();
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
        project.pages[0].elements.push(image);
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

        project.pages[0].elements[0].style.text_style.font_family = "serif".into();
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
}
