// Deliberately recreate the historical double-store state for compatibility tests.
// This is not a document migration and is never called by the editor.
pub(crate) fn seed_hybrid_sources(project: &mut desegnos_core::Project) -> desegnos_core::Result<bool> {
    let mut generated = Vec::new();
    for page in &project.pages {
        for size in &page.sizes {
            if size.code().is_none() {
                generated.push((page.id, size.id, desegnos_core::generate_layout_code(project, page.id, size.id)?));
            }
        }
    }
    let changed = !generated.is_empty();
    for (page, size, code) in generated {
        let size = project.pages.as_mut().iter_mut()
            .find(|candidate| candidate.id == page)
            .and_then(|page| page.size_mut(size))
            .expect("the generated layout still exists");
        size.replace_file_code(Some(code.into()));
    }
    Ok(changed)
}
