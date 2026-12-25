use crate::{
    Result, model::Appearance, model::Brief, model::CanvasTemplate, model::GenerationMode,
    model::GridSettings, model::Project, model::ProjectStyles, model::SCHEMA_VERSION,
    model::Viewport, model::size_label,
};
use std::collections::BTreeMap;
use uuid::Uuid;

impl Project {
    pub fn new(name: String, viewport: Viewport, appearance: Appearance) -> Result<Self> {
        viewport.validate()?;
        let template = CanvasTemplate::Website;
        let mut project = Self::untitled_with_pages(name, appearance, template, template.pages())?;
        project.pages[0].sizes.truncate(1);
        let base = project.pages[0]
            .sizes
            .first_mut()
            .expect("website template has a size");
        base.width = viewport.width;
        base.height = viewport.height;
        base.label = size_label(viewport.width).into();
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        {
            let size = base.id;
            let page = project.home_page_id;
            crate::commands::initialize_new_document_layout(&mut project, page, size)?;
        }
        project.validate()?;
        Ok(project)
    }

    pub fn blank(name: String, appearance: Appearance) -> Result<Self> {
        Self::untitled(name, appearance, CanvasTemplate::Blank)
    }

    /// Production starters are new documents, not v14/v15 artwork to migrate.
    /// Empty artboards get their HTML and CSS directly from the boundary generator.
    pub fn untitled_document(
        name: String, appearance: Appearance, template: CanvasTemplate,
    ) -> Result<Self> {
        let mut project = Self::untitled_with_pages(name, appearance, template, template.document_pages())?;
        let scopes: Vec<_> = project.pages.iter().flat_map(|page|
            page.sizes.iter().map(move |size| (page.id, size.id))).collect();
        for (page, size) in scopes {
            crate::commands::initialize_new_document_layout(&mut project, page, size)?;
        }
        project.validate()?;
        Ok(project)
    }

    pub fn untitled(
        name: String,
        appearance: Appearance,
        template: CanvasTemplate,
    ) -> Result<Self> {
        #[cfg(feature = "legacy-layout-fixtures")]
        return Self::untitled_with_pages(name, appearance, template, template.pages());
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        Self::untitled_document(name, appearance, template)
    }

    fn untitled_with_pages(
        name: String, appearance: Appearance, template: CanvasTemplate, pages: Vec<crate::Page>,
    ) -> Result<Self> {
        let home_page_id = pages
            .first()
            .map(|page| page.id)
            .unwrap_or_else(Uuid::new_v4);
        let project = Self {
            schema_version: SCHEMA_VERSION,
            template,
            id: Uuid::new_v4(),
            name: name.trim().into(),
            revision: 0,
            appearance,
            show_grid: true,
            grid_settings: GridSettings::default(),
            ruler_guides: vec![],
            generation_mode: GenerationMode::Page,
            home_page_id,
            pages: pages.into(),
            brief: Brief::default(),
            imported_identity: None,
            pictures: BTreeMap::new(),
            reference: vec![],
            pointers: vec![],
            styles: ProjectStyles::default(),
            linked: BTreeMap::new(),
            requests: vec![],
            document_layer_notes: BTreeMap::new(),
            views: vec![],
            decisions: vec![],
            exceptions: vec![],
            applied_job_ids: vec![],
            latest_generation: None,
            last_export: None,
        };
        project.validate()?;
        Ok(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_production_starters_open_with_documents_and_no_model_artwork() {
        for template in [CanvasTemplate::Blank, CanvasTemplate::Website, CanvasTemplate::AppScreen,
            CanvasTemplate::SlideDeck, CanvasTemplate::SocialImage]
        {
            let project = Project::untitled_document("Untitled".into(), Appearance::Dark, template).unwrap();
            assert_eq!(project.revision, 0);
            assert_eq!(project.template, template);
            if template == CanvasTemplate::Blank { assert!(project.pages.is_empty()); }
            for page in &project.pages {
                for size in &page.sizes {
                    let code = size.document_source().expect("ordinary starter must have document source");
                    assert!(size.elements().is_empty());
                    assert!(code.layer_index().unwrap().roots().is_empty());
                    assert!(code.html.contains("desegnos-page"));
                    assert!(code.html.contains(&format!(r#"name="color-scheme" content="{}""#, page.color_scheme())), "{template:?}: {}", code.html);
                    let render = crate::CanvasDocument::for_editor_layout(&project, page.id, size.id).unwrap();
                    assert!(render.html.contains("desegnos-page"));
                    assert!(render.css.contains(&format!(" / {}", size.width)));
                }
            }
        }
    }
}
