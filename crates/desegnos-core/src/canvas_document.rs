use crate::{Error, OutputType, Project, Result, direct_export_bundle, page_file};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::export::BEHAVIOURS_FILE;

#[derive(Debug, PartialEq, Eq)]
pub struct CanvasDocument {
    pub html: String,
    pub css: String,
    pub js: String,
    pub assets: BTreeMap<String, Vec<u8>>,
}

impl CanvasDocument {
    pub fn for_page(project: &Project, page: Uuid) -> Result<Self> {
        Self::compile(project, page, true)
    }

    pub fn for_editor_page(project: &Project, page: Uuid) -> Result<Self> {
        let mut document = Self::for_page(project, page)?;
        let page = project.page(page)?;
        if page.appearance.is_some() {
            let scheme = page.color_scheme();
            let variants = document
                .assets
                .iter()
                .filter_map(|(path, bytes)| {
                    let stem = path.strip_suffix(".svg")?;
                    if !document.html.contains(path) && !document.css.contains(path) {
                        return None;
                    }
                    let variant = crate::svg_validation::svg_for_scheme(bytes, scheme)?;
                    Some((path.clone(), format!("{stem}-{scheme}.svg"), variant))
                })
                .collect::<Vec<_>>();
            for (original, path, variant) in variants {
                document.html = document.html.replace(&original, &path);
                document.css = document.css.replace(&original, &path);
                document.assets.insert(path, variant);
            }
        }
        Ok(document)
    }

    pub(crate) fn single_page(project: &Project, page: Uuid) -> Result<Self> {
        Self::compile(project, page, false)
    }

    fn compile(project: &Project, page: Uuid, linked_pages: bool) -> Result<Self> {
        // Compile static boundaries as browser documents too. Only the clone changes
        // output type, and the selected page owns its canonical filename in this bundle.
        let mut browser_project = project.clone();
        browser_project.page_mut(page)?.output = OutputType::Webpage;
        let project = &browser_project;
        let mut pages = vec![page];
        if linked_pages {
            pages.extend(
                project
                    .pages
                    .iter()
                    .filter(|other| other.id != page && other.included && other.output.needs_ai())
                    .map(|other| other.id),
            );
        }
        let path = page_file(project.page(page)?).to_lowercase();
        let css_path = stylesheet(&path);
        let mut assets = direct_export_bundle(project, &pages)?.files;
        let mut text = |path: &str| -> Result<Option<String>> {
            assets
                .remove(path)
                .map(String::from_utf8)
                .transpose()
                .map_err(|error| Error(format!("The canvas file {path} is not UTF-8: {error}")))
        };
        let html = text(&path)?.ok_or_else(|| Error("The canvas page has no HTML.".into()))?;
        let css = text(&css_path)?.unwrap_or_default();
        let js = text(BEHAVIOURS_FILE)?.unwrap_or_default();
        Ok(Self {
            html,
            css,
            js,
            assets,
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
            self.assets.get(requested).map(Vec::as_slice)
        }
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
