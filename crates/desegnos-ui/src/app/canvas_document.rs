use anyhow::{Context as _, Result};
use desegnos_core::{Project, direct_export_bundle, page_file};
use std::collections::BTreeMap;
use uuid::Uuid;

const BEHAVIOURS: &str = "behaviours.js";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct CanvasDocument {
    pub(super) html: String,
    pub(super) css: String,
    pub(super) js: String,
    pub(super) assets: BTreeMap<String, Vec<u8>>,
}

impl CanvasDocument {
    pub(super) fn for_page(project: &Project, page: Uuid) -> Result<Self> {
        // Use the existing public entry point to web_codegen until the canvas exporter lands.
        // Put the active page first so the exporter's filename collision handling gives it
        // the unnumbered filename.
        let mut pages = vec![page];
        pages.extend(
            project
                .pages
                .iter()
                .filter(|other| other.id != page && other.included && other.output.needs_ai())
                .map(|other| other.id),
        );
        let path = page_file(project.page(page)?).to_lowercase();
        let css_path = stylesheet(&path);
        let mut assets = direct_export_bundle(project, &pages)?.files;
        let mut text = |path: &str| -> Result<Option<String>> {
            assets
                .remove(path)
                .map(String::from_utf8)
                .transpose()
                .map_err(Into::into)
        };
        let html = text(&path)?.context("The canvas page has no HTML")?;
        let css = text(&css_path)?.context("The canvas page has no stylesheet")?;
        let js = text(BEHAVIOURS)?.unwrap_or_default();
        Ok(Self {
            html,
            css,
            js,
            assets,
        })
    }

    pub(super) fn file(&self, page_path: &str, requested: &str) -> Option<&[u8]> {
        if requested == page_path {
            Some(self.html.as_bytes())
        } else if requested == BEHAVIOURS {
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
    use desegnos_core::{Appearance, CanvasTemplate};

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
