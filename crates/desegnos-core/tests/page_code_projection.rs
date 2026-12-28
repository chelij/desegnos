use desegnos_core::{
    Appearance, CanvasDocument, DocTransaction, ElementKind, LegacyLayoutProjection, PageCode,
    PathNode, Project, Rect, SharedPageCode, VectorPath, Viewport, empty_element,
};
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

#[test]
fn layer_index_is_actual_dom_metadata_and_cached_per_snapshot() {
    let (parent, a, nested, b, inert, page) = (id(1), id(2), id(3), id(4), id(5), id(6));
    let mut code = SharedPageCode::new(PageCode {
        html: format!(
            "<div class='desegnos-viewport'><main class='desegnos-page' data-d='{page}'>\
             <!-- <span data-d='{inert}'></span> -->\
             <section data-d='{parent}' aria-label='Hero'>\
               <span data-d='{a}' data-desegnos-id='{a}' hidden>First</span>\
               <div><svg data-d='{nested}'><circle cx='1' cy='1' r='1'/></svg></div>\
               <template><span data-d='{inert}'>Inactive</span></template>\
             </section><h2 data-desegnos-id='{b}'>Next</h2></main></div>",
        ),
        ..PageCode::default()
    });
    let old_code = code.clone();
    let index = code.layer_index().unwrap();
    assert!(Arc::ptr_eq(&index, &old_code.layer_index().unwrap()));
    assert_eq!(index.roots(), [parent, b]);
    assert_eq!(index.document_order(), [parent, a, nested, b]);
    let group = index.get(parent).unwrap();
    assert_eq!(group.children, [a, nested]);
    assert_eq!(group.name.as_deref(), Some("Hero"));
    assert_eq!(index.get(nested).unwrap().tag, "svg");
    assert_eq!(index.get(nested).unwrap().parent, Some(parent));
    assert!(index.get(a).unwrap().html_hidden);
    code.html = format!("<button data-d='{b}'>Only this document changed</button>");
    let changed = code.layer_index().unwrap();
    assert!(!Arc::ptr_eq(&index, &changed));
    assert_eq!(changed.roots(), [b]);
    assert_eq!(old_code.layer_index().unwrap().roots(), [parent, b]);

    for bad in [
        format!("<i data-d='{a}'></i><b data-desegnos-id='{a}'></b>"),
        format!("<i data-d='{a}' data-desegnos-id='{b}'></i>"),
        "<i data-d='invalid'></i>".into(),
    ] {
        code.html = bad;
        assert!(code.layer_index().is_err());
    }
}

#[test]
fn document_transaction_is_all_or_nothing_and_only_commits_its_input_snapshot() {
    let layer = id(1);
    let original = SharedPageCode::new(PageCode {
        html: format!("<p data-d='{layer}'>Café</p>"),
        css: "/* authored, don't reformat */\r\n.card { color: red; }\n@media (width:900px) { .grid { display:grid } }".into(),
        js: "console.log('untouched');".into(),
    });
    let offset = original.html.find("Café").unwrap();
    let range = offset..offset + "Café".len();
    let mut edit = DocTransaction::begin(&original);
    edit.replace_html(range.clone(), "Café", "Té").unwrap();
    edit.patch_css(
        &layer.to_string(),
        None,
        &BTreeMap::from([("color".into(), Some("blue".into()))]),
    );
    let committed = edit.commit(&original).unwrap();
    assert_eq!(committed.html, format!("<p data-d='{layer}'>Té</p>"));
    assert!(committed.css.starts_with(&original.css));
    assert!(committed.css.contains("color: blue"));
    assert_eq!(committed.js, original.js);
    assert_eq!(original.html, format!("<p data-d='{layer}'>Café</p>"));

    let mut rejected = DocTransaction::begin(&original);
    rejected.replace_html(range.clone(), "Café", "Té").unwrap();
    assert!(
        rejected
            .replace_html(range, "Café", "no partial commit")
            .is_err()
    );
    assert!(rejected.commit(&original).is_err());
    let mut diverged = original.clone();
    diverged.js.push_str("// new revision");
    assert!(DocTransaction::begin(&original).commit(&diverged).is_err());
    assert!(
        DocTransaction::begin(&original)
            .commit(&original)
            .unwrap()
            .same_snapshot(&original)
    );
}

#[test]
fn legacy_projection_validates_mixed_slots_and_preserves_actual_canvas_artwork() {
    let mut project = Project::new(
        "Projection".into(),
        Viewport {
            width: 900,
            height: 650,
        },
        Appearance::Light,
    )
    .unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let outline = [
        PathNode::corner(30., 40.),
        PathNode {
            x: 150.,
            y: 90.,
            in_handle: Some([100., 30.]),
            out_handle: Some([170., 110.]),
        },
        PathNode::corner(30., 140.),
    ];
    let (rect, vector) = VectorPath::from_world_nodes(&outline, true).unwrap();
    let mut native = empty_element(ElementKind::Path { path: vector }, rect);
    native.style.fill = Some("#aa2255".into());
    let layer = native.id;
    let authored = id(911);
    project.pages[0].sizes[0].legacy_elements_mut().push(native);
    let native_only = LegacyLayoutProjection::prepare(&project, page, size).unwrap();
    let native_canvas = CanvasDocument::for_editor_layout(&project, page, size).unwrap();
    assert_eq!(native_only.code.html, native_canvas.html);
    assert_eq!(native_only.code.css, native_canvas.css);
    assert!(native_only.code.layer_index().unwrap().get(layer).is_some());
    project.pages[0].sizes[0].legacy_elements_mut()[0].locked = true;
    let locked = LegacyLayoutProjection::prepare(&project, page, size).unwrap();
    assert_eq!(locked.code.layer_index().unwrap().get(layer).unwrap().editor_locked, Some(true));
    assert_eq!(locked.code.html.replace(" data-d-locked=\"true\"", ""), native_canvas.html);
    assert!(project.pages[0].sizes[0].code().is_none());
    project.pages[0].sizes[0].legacy_elements_mut()[0].locked = false;

    let css =
        "/* Keep these specific bytes */\r\narticle > .cta {  color: #12ab45; }\n@layer a,b;\n";
    let js = " /* keep UTF-8 🌷 */ console.log('Café');\r\n";
    project.pages[0].sizes[0].replace_file_code(Some(SharedPageCode::new(PageCode {
        html: format!(
            "<article data-d='{authored}'><b class='cta'>Keep my literal {layer}</b>\n\
             <template data-d=\"{layer}\" data-desegnos-model></template></article>"
        ),
        css: css.into(),
        js: js.into(),
    })));
    let pristine = project.clone();
    let prepared = LegacyLayoutProjection::prepare(&project, page, size).unwrap();
    let live = CanvasDocument::for_editor_layout(&project, page, size).unwrap();
    let entries = prepared.code.layer_index().unwrap();
    assert_eq!(entries.get(layer).unwrap().parent, Some(authored));
    let dom = dom_query::Document::from(prepared.code.html.as_str());
    assert!(
        dom.select(&format!("[data-d=\"{layer}\"] svg path"))
            .exists()
    );
    assert_eq!(prepared.code.html, live.html);
    // `prepared.code.css` preserves editable source without transient render-pass defaults;
    // `live.css` appends the lowest-priority page background layer for live canvas rendering.
    assert!(
        live.css.contains("@layer desegnos-page-background{:where(:root){color-scheme:light;}:where(body){background-color:#ffffff;}}"),
        "live canvas CSS must materialize default white page background: {}",
        live.css
    );
    let live_without_bg_layer = live
        .css
        .strip_prefix("@layer desegnos-page-background;\n")
        .unwrap_or(&live.css)
        .strip_suffix("\n@layer desegnos-page-background{:where(:root){color-scheme:light;}:where(body){background-color:#ffffff;}}\n")
        .unwrap_or(&live.css);
    assert_eq!(prepared.code.css, live_without_bg_layer);
    assert!(prepared.code.css.starts_with(css));
    assert!(!prepared.code.html.contains("data-desegnos-model>"));
    assert!(
        prepared
            .code
            .html
            .contains(&format!("Keep my literal {layer}"))
    );
    assert_eq!(prepared.code.js, js);
    assert_eq!(prepared.runtime_js, live.js);
    assert_eq!(prepared.assets, live.assets);
    assert_eq!(project, pristine);

    let source = project.pages[0].sizes[0].code_mut().unwrap();
    source.html.push_str(&format!(
        "<template data-desegnos-model data-d=\"{}\"></template>",
        id(912)
    ));
    let state = project.clone();
    let error = LegacyLayoutProjection::prepare(&project, page, size).unwrap_err();
    assert!(error.to_string().contains("cannot be expanded exactly"));
    assert_eq!(project, state);
}

#[test]
fn legacy_children_without_hooks_restore_to_their_original_document_parent() {
    use desegnos_core::{Command, ElementPatch, Rect, Session, empty_element};
    let mut project = Project::new(
        "Mixed parent".into(), Viewport { width: 900, height: 650 }, Appearance::Light,
    ).unwrap();
    let rect = Rect { x: 6., y: 7., width: 120., height: 40. };
    let mut parent = empty_element(ElementKind::Box, rect);
    parent.name = Some("Card".into());
    let parent_id = parent.id;
    let mut first = empty_element(ElementKind::Text, rect);
    first.text = "Recovered first".into();
    let mut second = empty_element(ElementKind::Text, rect);
    second.text = "Recovered second".into();
    let first_id = first.id;
    let second_id = second.id;
    let keep = empty_element(ElementKind::Text, rect);
    let keep_id = keep.id;
    parent.children = vec![first, second, keep];
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    project.pages[0].sizes[0].legacy_elements_mut().push(parent);
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(r#"<main><section data-d='{parent_id}' data-d-kind="box" data-d-name="Card"><span data-d='{keep_id}' data-d-kind="text">Keep</span></section></main>"#),
        css: "section { position: relative; } span { color: navy; }".into(),
        js: String::new(),
    }.into()));
    let canonical = desegnos_core::prepare_document_projects(&project).unwrap();
    let snapshot = canonical.pages[0].sizes[0].document_source().unwrap();
    assert_eq!(CanvasDocument::for_editor_layout(&project, page, size).unwrap(),
        CanvasDocument::for_editor_layout(&canonical, page, size).unwrap());
    let rows = desegnos_core::editor_layout_elements(&canonical, &canonical.pages[0], size);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].children.iter().map(|node| (node.id, node.visible)).collect::<Vec<_>>(),
        [(first_id, false), (second_id, false), (keep_id, true)]);
    assert_eq!(snapshot.dormant_layers()[&second_id].parent, Some(parent_id));
    let mut session = Session::new(canonical.clone()).unwrap();
    let show = |id| Command::UpdateElements { page_id: page, patches: vec![
        ElementPatch { id, size_id: Some(size), visible: Some(true), ..Default::default() }
    ] };
    let assert_order = |project: &Project, order: &[Uuid]| {
        let document = project.pages[0].sizes[0].document_source().unwrap();
        assert_eq!(document.layer_index().unwrap().get(parent_id).unwrap().children, order);
    };
    session.execute(0, show(second_id)).unwrap();
    assert_order(session.project(), &[second_id, keep_id]);
    session.execute(session.project().revision, show(first_id)).unwrap();
    assert_order(session.project(), &[first_id, second_id, keep_id]);
    session.undo().unwrap();
    assert_order(session.project(), &[second_id, keep_id]);
    session.undo().unwrap();
    assert_eq!(&session.project().pages, &canonical.pages);

    let bundle = canonical.capture_authored_copy(&[(page, size, parent_id)]).unwrap().unwrap();
    let (commands, copied) = canonical.plan_authored_paste(&bundle, page, size, None, 0.).unwrap();
    assert_eq!(commands.len(), 1);
    session.execute(session.project().revision, commands.into_iter().next().unwrap()).unwrap();
    let with_copy = session.project().pages[0].sizes[0].document_source().unwrap();
    let copied_parent = copied[0];
    let copied_children: Vec<_> = with_copy.dormant_layers().iter()
        .filter_map(|(&id, child)| (child.parent == Some(copied_parent)).then_some(id)).collect();
    assert_eq!(copied_children.len(), 2);
    assert!(copied_children.iter().all(|&id| id != first_id && id != second_id));
    assert!(copied_children.iter().all(|&id| with_copy.layer_index().unwrap().get(id).is_none()));
    assert_eq!(with_copy.dormant_layers()[&second_id].parent, Some(parent_id));
    session.undo().unwrap();
    assert_eq!(&session.project().pages, &canonical.pages);

    let mut dest = canonical.pages[0].sizes[0].clone();
    dest.id = Uuid::new_v4();
    dest.label = "Other".into();
    dest.width = 390;
    dest.replace_file_code(None);
    let dest_id = dest.id;
    session.execute(session.project().revision, Command::AddPageSize {
        page_id: page, size: dest, moves: vec![], reference: vec![],
    }).unwrap();
    let before_cut = session.project().clone();
    session.execute(session.project().revision, Command::MoveDocumentClipboard {
        bundle, page_id: page, size_id: dest_id, parent_id: None, offset: 0., offset_xy: None,
    }).unwrap();
    let source = session.project().page(page).unwrap().size(size).unwrap().document_source().unwrap();
    assert!(source.dormant_layers().is_empty());
    assert!(source.layer_index().unwrap().get(parent_id).is_none());
    let pasted = session.project().page(page).unwrap().size(dest_id).unwrap().document_source().unwrap();
    assert_eq!(pasted.dormant_layers()[&second_id].parent, Some(parent_id));
    assert!(pasted.layer_index().unwrap().get(second_id).is_none());
    session.undo().unwrap();
    assert_eq!(session.project().pages, before_cut.pages);
    session.undo().unwrap();
    assert_eq!(&session.project().pages, &canonical.pages);
    let mut target = canonical.pages[0].sizes[0].clone();
    target.id = Uuid::new_v4();
    let copy = desegnos_core::duplicate_layout(&canonical, page, size, target).unwrap();
    let code = copy.document_source().unwrap();
    let parent_copy = code.layer_index().unwrap().roots()[0];
    assert_ne!(parent_copy, parent_id);
    assert!(code.dormant_layers().values().all(|source| source.parent == Some(parent_copy)));
    session.execute(session.project().revision, Command::RemoveDocumentLayers { page_id: page, size_id: size,
        ids: vec![parent_id],
    }).unwrap();
    let live = session.project().pages[0].sizes[0].document_source().unwrap();
    assert!(live.dormant_layers().is_empty());
    assert!(live.layer_index().unwrap().get(parent_id).is_none());
    session.undo().unwrap();
    assert_eq!(&session.project().pages, &canonical.pages);
}

#[test]
fn unrepresented_legacy_artwork_is_recoverable_without_mounting_or_dropping_it() {
    use desegnos_core::{Command, ElementPatch, Session};
    let mut project = Project::new(
        "Old hybrid project".into(), Viewport { width: 900, height: 650 }, Appearance::Light,
    ).unwrap();
    let mut shape = desegnos_core::empty_element(
        ElementKind::Box, Rect { x: 12., y: 12., width: 20., height: 20. },
    );
    shape.name = Some("Forgotten native badge".into());
    let layer = shape.id;
    let keep = id(11341);
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    project.pages[0].sizes[0].legacy_elements_mut().push(shape);
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!("<main><span id='keep' data-d='{keep}'>Only the authored content is painted</span></main>"),
        css: "#keep{color:navy}".into(),
        js: "document.body.dataset.children = document.querySelector('main').children.length;".into(),
    }.into()));
    let before = project.clone();
    let original_output = CanvasDocument::for_editor_layout(&project,page,size).unwrap();
    let canonical = desegnos_core::prepare_document_projects(&project).unwrap();
    assert_eq!(project, before);
    let active = |s: &Session| s.project().pages[0].sizes[0].document_source().unwrap().clone();
    let code = canonical.pages[0].sizes[0].document_source().unwrap().clone();
    assert!(canonical.pages[0].sizes[0].elements().is_empty());
    assert_eq!(code.dormant_layers().keys().copied().collect::<Vec<_>>(), [layer]);
    assert!(code.layer_index().unwrap().get(layer).is_none());
    assert_eq!(CanvasDocument::for_editor_layout(&canonical,page,size).unwrap(),original_output);
    let layers = desegnos_core::editor_layout_elements(&canonical, &canonical.pages[0], size);
    assert_eq!(layers[0].id, layer);
    assert_eq!(layers[0].name.as_deref(), Some("Forgotten native badge"));
    assert!(!layers[0].visible);
    assert_eq!(layers[1].id, keep);
    let wire = serde_json::to_string(&code).unwrap();
    assert_eq!(serde_json::from_str::<SharedPageCode>(&wire).unwrap(), code);
    let mut smaller = canonical.pages[0].sizes[0].clone();
    smaller.id = Uuid::new_v4();
    smaller.width = 440;
    smaller.replace_file_code(None);
    let duplicated = desegnos_core::duplicate_layout(&canonical, page, size, smaller).unwrap();
    let independent = duplicated.document_source().unwrap();
    let (&id, fragment) = independent.dormant_layers().first_key_value().unwrap();
    assert_ne!(id, layer);
    assert!(fragment.html.contains(&id.to_string()));
    assert!(!fragment.html.contains(&layer.to_string()));
    assert!(independent.layer_index().unwrap().get(id).is_none());
    let mut collision = serde_json::to_value(&code).unwrap();
    collision["html"] = serde_json::Value::String(format!("<main><i data-d='{layer}'></i></main>"));
    assert!(serde_json::from_value::<SharedPageCode>(collision).is_err());

    let mut target = canonical.pages[0].clone();
    target.id = Uuid::new_v4();
    target.path = "/adapted-artwork".into();
    target.sizes[0].id = Uuid::new_v4();
    target.sizes[0].replace_file_code(None);
    let (target_page, target_size) = (target.id, target.base_size_id());
    let adapt = |selected_element_ids| Command::AdaptBoundaryToOutput {
        source_page_id: page, source_size_id: size, page: target.clone(), selected_element_ids,
    };
    let selected = canonical.apply(canonical.revision, adapt(vec![keep])).unwrap();
    let isolated = selected.page(target_page).unwrap().size(target_size).unwrap().document_source().unwrap();
    assert!(isolated.html.contains("Only the authored content is painted"));
    assert!(isolated.dormant_layers().is_empty(), "Do not copy hidden unrelated artwork into a selection-based adaptation");
    let full = canonical.apply(canonical.revision, adapt(vec![])).unwrap();
    let full_copy = full.page(target_page).unwrap().size(target_size).unwrap().document_source().unwrap();
    assert_eq!(full_copy.dormant_layers().len(), 1);
    assert!(!full_copy.has_dormant_hook(layer), "A full adaptation owns a separately remapped archive");
    assert!(canonical.apply(canonical.revision, adapt(vec![layer])).unwrap_err().to_string().contains("Show recovered layers"));
    assert_eq!(canonical.pages[0].sizes[0].document_source(), Some(&code));

    let mut session = Session::new(canonical).unwrap();
    let patch = |changes: ElementPatch| Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch { id: layer, size_id: Some(size), ..changes }],
    };
    let renamed = Some(Some("Recovered badge".to_owned()));
    session.execute(0, patch(ElementPatch { name: renamed, locked: Some(true), ..Default::default() })).unwrap();
    assert_eq!(CanvasDocument::for_editor_layout(session.project(),page,size).unwrap(),original_output);
    assert!(session.execute(session.project().revision, patch(ElementPatch { visible: Some(true), ..Default::default() })).is_err());
    session.execute(session.project().revision, patch(ElementPatch { locked:Some(false), ..Default::default() })).unwrap();
    let dormant = active(&session);
    session.execute(session.project().revision, patch(ElementPatch { visible: Some(true), ..Default::default() })).unwrap();
    let shown = active(&session);
    assert!(shown.dormant_layers().is_empty());
    assert_eq!(shown.layer_index().unwrap().get(layer).unwrap().name.as_deref(), Some("Recovered badge"));
    assert!(shown.css.starts_with(&dormant.css));
    assert_eq!(shown.js, dormant.js);
    session.undo().unwrap();
    assert_eq!(active(&session), dormant);
    session.redo().unwrap();
    assert_eq!(active(&session), shown);
    session.undo().unwrap();
    session.execute(session.project().revision, Command::RemoveElements { page_id: page, ids: vec![layer] }).unwrap();
    assert!(active(&session).dormant_layers().is_empty());
    assert_eq!(active(&session).html, dormant.html);
    session.undo().unwrap();
    assert_eq!(active(&session), dormant);

    let capture = session.project().capture_authored_copy(&[(page,size,layer)]).unwrap().unwrap();
    assert!(session.project().authored_clipboard_is_document_only(&capture));
    let (mut commands, copied) = session.project().plan_authored_paste(&capture, page, size, None, 16.).unwrap();
    assert_eq!(commands.len(), 1);
    assert_ne!(copied[0], layer);
    session.execute(session.project().revision, commands.remove(0)).unwrap();
    let with_copy = active(&session);
    assert_eq!(with_copy.html, dormant.html);
    assert_eq!(with_copy.css, dormant.css);
    assert_eq!(with_copy.dormant_layers().len(), 2);
    assert!(with_copy.dormant_layers()[&copied[0]].css.contains("@scope"));
    assert!(!with_copy.dormant_layers()[&copied[0]].html.contains(&layer.to_string()));
    session.execute(session.project().revision, Command::UpdateElements {
        page_id: page, patches: vec![ElementPatch {
            id: copied[0], size_id: Some(size), visible: Some(true), ..Default::default()
        }],
    }).unwrap();
    assert!(active(&session).layer_index().unwrap().get(copied[0]).is_some());
    assert!(active(&session).dormant_layers().contains_key(&layer));
    session.undo().unwrap();
    assert_eq!(active(&session), with_copy);
    session.undo().unwrap();
    assert_eq!(active(&session), dormant);

    let size_copy = duplicated.id;
    session.execute(session.project().revision, Command::DuplicatePageSize {
        page_id: page, source_size_id: size, size: duplicated, moves: vec![], reference: vec![],
    }).unwrap();
    let before_cut = session.project().clone();
    session.execute(session.project().revision, Command::MoveDocumentClipboard {
        bundle: capture, page_id: page, size_id: size_copy, parent_id: None, offset: 0., offset_xy: None,
    }).unwrap();
    assert!(active(&session).dormant_layers().is_empty());
    let target = session.project().page(page).unwrap().size(size_copy).unwrap().document_source().unwrap();
    assert!(target.dormant_layers().contains_key(&layer));
    assert!(target.layer_index().unwrap().get(layer).is_none());
    session.undo().unwrap();
    assert_eq!(session.project().pages, before_cut.pages);
    session.undo().unwrap();

    let mut blocked = session.project().clone();
    blocked.pages[0].sizes[0].code_mut().unwrap().css.push_str("\nmain > #keep:last-child{color:red}");
    let mut blocked = Session::new(blocked).unwrap();
    let base = active(&blocked);
    assert!(blocked.execute(blocked.project().revision, patch(ElementPatch {
        visible: Some(true), ..Default::default()
    })).is_err());
    assert_eq!(active(&blocked),base, "An unsafe restore must not consume the archived source.");
}

#[test]
fn js_only_code_draft_keeps_native_and_authored_model_roots_shared() {
    use desegnos_core::{CodeDraft, Command, LayoutCodeDraft, Rect, Session};
    let mut project = Project::new(
        "Hybrid script edits".into(),
        Viewport {
            width: 900,
            height: 650,
        },
        Appearance::Light,
    )
    .unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let native = empty_element(
        ElementKind::Box,
        Rect {
            x: 61.,
            y: 70.,
            width: 141.,
            height: 90.,
        },
    );
    let layer = native.id;
    project.pages[0].sizes[0].legacy_elements_mut().push(native);
    project.pages[0].sizes[0].replace_file_code(Some(
        PageCode {
            html: format!("<main><article data-d='{layer}'>Authored</article></main>"),
            css: "article {color:red;}".into(),
            js: "/* old */".into(),
        }
        .into(),
    ));
    let before = project.pages[0].sizes[0].elements().clone();
    let mut session = Session::new(project).unwrap();
    session
        .execute(
            session.project().revision,
            Command::ApplyCodeDrafts {
                layouts: vec![LayoutCodeDraft {
                    page_id: page,
                    size_id: size,
                    html: None,
                    css: None,
                    js: Some(CodeDraft {
                        expected: "/* old */".into(),
                        text: "/* new */".into(),
                    }),
                }],
            },
        )
        .unwrap();
    let layout = &session.project().pages[0].sizes[0];
    assert!(
        layout.elements().ptr_eq(&before),
        "a script must not recreate the element tree"
    );
    assert_eq!(layout.code().unwrap().js, "/* new */");
    session.undo().unwrap();
    assert!(session.project().pages[0].sizes[0].elements().ptr_eq(&before));
    assert_eq!(
        session.project().pages[0].sizes[0]
            .code()
            .unwrap()
            .js,
        "/* old */"
    );
}

#[test]
fn authored_lock_commits_to_document_and_reprojects_on_html_edit_and_undo() {
    use desegnos_core::{Command, ElementPatch, Rect, Session};

    let mut project = Project::new(
        "Lock projection".into(),
        Viewport { width: 900, height: 650 },
        Appearance::Light,
    ).unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let make = |x| empty_element(ElementKind::Box, Rect { x, y: 40., width: 130., height: 70. });
    let a = make(40.);
    let b = make(220.);
    let (a_id, b_id) = (a.id, b.id);
    let html = format!("<article data-d='{a_id}'><b>Café</b></article>\n<article data-d='{b_id}'>Other layer</article>");
    let css = "/* keep */\narticle { color:red }\r\n@layer a,b;";
    let js = "/* keep */\nwindow.title='Café';";
    project.pages[0].sizes[0].legacy_elements_mut().extend([a,b]);
    project.pages[0].sizes[0].replace_file_code(Some(PageCode { html: html.clone(), css: css.into(), js: js.into() }.into()));
    let mut session = Session::new(project).unwrap();
    let execute = |s: &mut Session, cmd| {
        s.execute(s.project().revision, cmd).unwrap();
    };
    let code = |s: &Session| s.project().pages[0].sizes[0].code().unwrap().as_ref().clone();
    let is_locked = |s: &Session, id| {
        if s.project().pages[0].sizes[0].document_source().is_some() {
            desegnos_core::document_layer_projection(s.project(),page,size,id).unwrap().locked
        } else {
            s.project().element(id).unwrap().1.locked
        }
    };
    let lock = Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch { id: a_id, locked: Some(true), size_id: Some(size), ..Default::default() }],
    };
    execute(&mut session, lock);
    let locked = code(&session);
    assert_eq!(locked.html, html.replacen("><b>Café", " data-d-locked=\"true\"><b>Café", 1));
    assert_eq!(locked.css, css);
    assert_eq!(locked.js, js);
    assert!(is_locked(&session,a_id));
    assert!(!is_locked(&session,b_id));
    session.undo().unwrap();
    assert_eq!(code(&session).html, html);
    assert!(!is_locked(&session,a_id));
    session.redo().unwrap();
    assert_eq!(code(&session), locked);
    let explicitly_unlocked = locked.html.replace("data-d-locked=\"true\"", "data-d-locked=\"false\"");
    execute(&mut session, Command::SetLayoutCode {
        page_id: page, size_id: size,
        code: PageCode { html: explicitly_unlocked, ..locked.clone() },
    });
    assert!(!is_locked(&session,a_id));
    assert!(!is_locked(&session,b_id));
    assert_eq!(code(&session).css, css);
    assert_eq!(code(&session).js, js);
    session.undo().unwrap();
    assert!(is_locked(&session,a_id));
    assert_eq!(code(&session), locked);
}

#[test]
fn document_placement_commits_one_layout_and_one_undo_without_an_element_tree() {
    use desegnos_core::{Command, DocumentPlacement, Rect, Session};
    let project = Project::new("Geometry".into(), Viewport { width: 900, height: 600 }, Appearance::Light).unwrap();
    let page = project.pages[0].id;
    let desktop = project.pages[0].base_size_id();
    let (first, second, locked, translated) = (id(101), id(102), id(103), id(105));
    let unrelated = concat!(
        "/* retain exact bytes */\r\n@layer base{.unrelated{background:conic-gradient(red,blue)}}\n",
        "@keyframes keep { from{opacity:.24} to { opacity:0.87 } }\n",
        "@media (width < 900px) { .unrelated { background:repeating-linear-gradient(45deg,red 0 4px,blue 4px 8px) } }\r\n",
        "@container (width > 12rem) { @supports (display:grid) { main > .unrelated + i ~ b:nth-child(2) ",
        "{background:linear-gradient(var(--token), red), radial-gradient(circle, yellow, blue);animation:keep 1.2s steps(2,end)} } }\n",
    );
    let code = PageCode {
        html: format!("<main><div class='first' data-d='{first}'>Café</div><div data-desegnos-id='{second}'>Second</div><section data-d='{locked}' data-d-locked='true'>Locked</section><div data-d='{translated}'>Translated by author</div></main>"),
        css: format!("{unrelated}.first {{ width:100px; height:40px; }}\n.first:hover {{ translate: 0 -2px; }}\n[data-d='{translated}'] {{ translate: 9px 5px; }}\n"),
        js: "document.querySelector('.first').dataset.loaded = 'yes';".into(),
    };
    let mut session = Session::new(project).unwrap();
    let rev = session.project().revision;
    session.execute(rev, Command::SetLayoutCode { page_id: page, size_id: desktop, code: code.clone() }).unwrap();
    session.end_history_step();
    let layout_code = |session: &Session| {
        let layout = session.project().page(page).unwrap().size(desktop).unwrap();
        assert!(layout.elements().is_empty());
        layout.code().cloned().unwrap()
    };
    let rect = Rect { x: 20.0, y: 40.0, width: 100.0, height: 40.0 };
    let placement = |id| DocumentPlacement {
        id, before: rect,
        after: Rect { x: 39.0, y: 29.0, width: 124.0, ..rect },
    };
    let place = |placements| Command::PlaceDocumentLayers {
        page_id: page, size_id: desktop, placements,
    };
    let original = layout_code(&session);
    let revision = session.project().revision;
    assert!(session.execute(revision, place(vec![placement(first), placement(locked)])).is_err());
    assert!(session.execute(revision, place(vec![placement(first), placement(id(104))])).is_err());
    assert!(session.execute(revision, place(vec![placement(first), placement(first)])).is_err());
    // The first draft movement must not publish if the second encounters
    // authored translate, even if that rule uses a pure data-d selector.
    let error = session.execute(revision, place(vec![placement(first), placement(translated)])).unwrap_err();
    assert!(error.to_string().contains("uses CSS translate"), "{error}");
    assert_eq!(layout_code(&session), original);
    assert_eq!(session.project().revision, revision);

    session.execute(revision, place(vec![placement(first), placement(second)])).unwrap();
    let edited = layout_code(&session);
    assert_eq!(edited.html, code.html);
    assert_eq!(edited.js, code.js);
    assert!(edited.css.starts_with(&code.css));
    assert!(edited.css.contains("left:19px!important"));
    assert!(edited.css.contains("translate:19px -11px!important"));
    assert!(edited.css.contains("width:124px!important"));
    session.undo().unwrap();
    assert_eq!(layout_code(&session), original);
    session.redo().unwrap();
    assert_eq!(layout_code(&session), edited);
}

#[test]
fn pure_document_tool_results_never_create_a_runtime_element_tree() {
    use desegnos_core::{Command, ElementPatch, Rect, Session, editor_layout_elements};
    let project = Project::new("Document".into(), Viewport { width: 900, height: 600 }, Appearance::Light).unwrap();
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();
    let id = id(2026);
    let mut session = Session::new(project).unwrap();
    let authored = PageCode {
        html: "<!doctype html><html><body><main><!-- unchanged --></main></body></html>".into(),
        css: "/* retained */\r\nmain {position:relative;width:100%;height:600px}".into(),
        js: "// unchanged source script".into(),
    };
    session.execute(0, Command::SetLayoutCode { page_id, size_id, code: authored.clone() }).unwrap();
    let rect = Rect { x: 190., y: 130., width: 250., height: 65. };
    let mut draft = empty_element(ElementKind::Button, rect);
    draft.id = id;
    draft.text = "Save 🌷".into();
    let apply = |session: &mut Session, command| session.execute(session.project().revision, command).unwrap();
    apply(&mut session, Command::InsertElements {
        page_id, size_id: Some(size_id), parent_id: None, index: 0,
        elements: vec![draft], picture_data_uri: None,
    });
    let get_code = |session: &Session| {
        let page = session.project().page(page_id).unwrap();
        let size = page.size(size_id).unwrap();
        assert!(size.elements().is_empty());
        size.code().cloned().unwrap()
    };
    let inserted = get_code(&session);
    assert!(inserted.html.contains("Save 🌷"));
    assert!(inserted.html.contains("<!-- unchanged -->"));
    assert!(inserted.css.starts_with(&authored.css));
    assert_eq!(inserted.js, authored.js);
    assert!(!inserted.html.contains("data-desegnos-model"));
    let page = session.project().page(page_id).unwrap();
    let view = editor_layout_elements(session.project(), page, size_id);
    assert_eq!(view.len(), 1);
    assert_eq!(view[0].id, id);
    assert_eq!(view[0].kind, ElementKind::Button);
    assert_eq!(view[0].text, "Save 🌷");
    apply(&mut session, Command::UpdateElements { page_id, patches: vec![ElementPatch {
        id, size_id: Some(size_id), locked: Some(true), name: Some(Some("Publish".into())),
        text: Some("Publish ✓".into()), ..Default::default()
    }] });
    let edited = get_code(&session);
    assert!(edited.html.contains("Publish ✓"));
    assert_eq!(edited.layer_index().unwrap().get(id).unwrap().editor_locked, Some(true));
    assert_eq!(edited.layer_index().unwrap().get(id).unwrap().name.as_deref(), Some("Publish"));
    session.undo().unwrap();
    assert_eq!(get_code(&session), inserted);
    apply(&mut session, Command::RemoveDocumentLayers { page_id, size_id, ids: vec![id] });
    assert!(!get_code(&session).html.contains("Save 🌷"));
    session.undo().unwrap();
    assert_eq!(get_code(&session), inserted);
}

#[test]
fn candidate_conversion_keeps_payload_and_does_not_mutate_legacy_project() {
    let mut legacy = Project::new(
        "Document conversion".into(), Viewport { width: 900, height: 600 }, Appearance::Light,
    ).unwrap();
    let page_id = legacy.pages[0].id;
    let size_id = legacy.pages[0].base_size_id();
    let rect = desegnos_core::Rect { x: 44., y: 70., width: 135., height: 82. };
    let mut box_layer = empty_element(ElementKind::Box, rect);
    box_layer.name = Some("Retained label".into());
    box_layer.locked = true;
    box_layer.style.fill = Some("#406e83".into());
    let id = box_layer.id;
    legacy.pages[0].sizes[0].replace_legacy_elements(vec![box_layer].into());
    let before = legacy.clone();
    let converted = desegnos_core::prepare_document_projects(&legacy).unwrap();
    assert_eq!(legacy, before);
    let layout = converted.page(page_id).unwrap().size(size_id).unwrap();
    assert!(layout.elements().is_empty());
    let code = layout.code().unwrap();
    assert!(!code.html.contains("data-desegnos-model"));
    let index = code.layer_index().unwrap();
    assert_eq!(index.get(id).unwrap().name.as_deref(), Some("Retained label"));
    assert_eq!(index.get(id).unwrap().editor_locked, Some(true));
    let old_render = CanvasDocument::for_editor_layout(&legacy, page_id, size_id).unwrap();
    let new_render = CanvasDocument::for_editor_layout(&converted, page_id, size_id).unwrap();
    assert_eq!(old_render.css, new_render.css);
    assert_eq!(old_render.js, new_render.js);
    assert_eq!(old_render.assets, new_render.assets);
}

#[test]
fn linked_document_candidates_keep_shared_text_and_local_overrides_atomic() {
    use desegnos_core::{Command, ComponentOverrides, DocumentComponentIndex, ElementPatch, Rect, Session};
    let mut legacy = Project::new(
        "Shared component".into(), Viewport { width: 900, height: 600 }, Appearance::Light,
    ).unwrap();
    let page_id = legacy.pages[0].id;
    let size_id = legacy.pages[0].base_size_id();
    let definition = id(120);
    let [first_pin, same_hex_pin] = [id(124), id(125)];
    for (id, name) in [(first_pin, "Primary ink"), (same_hex_pin, "Same hex")] {
        legacy.styles.colours.push(desegnos_core::ColourStyle { id, name: name.into(), value: "#bb2200".into() });
    }
    let rect = desegnos_core::Rect { x: 40., y: 70., width: 110., height: 65. };
    let mut master = empty_element(ElementKind::Button, Rect { x: 0., y: 0., ..rect });
    master.id = id(121);
    master.text = "Master text".into();
    master.style.fill = Some("#2255aa".into());
    legacy.linked.insert(definition, desegnos_core::LinkedDefinition {
        id: definition, name: "Action component".into(), master,
    });
    let (first, second) = (id(122), id(123));
    let mut left = empty_element(ElementKind::Box, rect);
    left.id = first;
    left.link = Some(definition);
    let mut right = left.clone();
    right.id = second;
    right.rect.x = 280.;
    right.meta.component_overrides.text = Some("Local label".into());
    right.meta.component_overrides.fill = Some("#a52266".into());
    legacy.pages[0].sizes[0].replace_legacy_elements(vec![left, right].into());

    let candidate = desegnos_core::prepare_document_projects(&legacy).unwrap();
    let mut session = Session::new(candidate).unwrap();
    let sources = |session: &Session| {
        let size = session.project().page(page_id).unwrap().size(size_id).unwrap();
        assert!(size.elements().is_empty());
        size.code().cloned().unwrap()
    };
    let initial = sources(&session);
    assert!(initial.html.contains("Master text") && initial.html.contains("Local label"));
    let apply = |session: &mut Session, command| session.execute(session.project().revision, command).unwrap();
    let mut style = desegnos_core::editor_layout_elements(session.project(), &session.project().pages[0], size_id)
        .into_iter().find(|layer| layer.id == first).unwrap().style;
    style.fill = Some("#227733".into());
    style.text_style.color = "#bb2200".into();
    apply(&mut session, Command::UpdateElements { page_id, patches: vec![ElementPatch {
        id:first, size_id: Some(size_id), style: Some(style), ..Default::default()
    }] });
    let colours = desegnos_core::editor_layout_elements(session.project(), &session.project().pages[0], size_id);
    assert_eq!(colours[0].style.fill.as_deref(), Some("#227733"));
    assert_eq!(colours[1].style.fill.as_deref(), Some("#a52266"));
    assert!(colours.iter().all(|layer| layer.style.text_style.color == "#bb2200"));
    assert_eq!(session.project().linked[&definition].master.style.fill.as_deref(), Some("#227733"));
    let mut pinned = colours[0].style.clone();
    pinned.references.text_colour = Some(first_pin);
    apply(&mut session, Command::UpdateElements { page_id, patches: vec![ElementPatch {
        id:first, size_id: Some(size_id), style: Some(pinned), ..Default::default()
    }] });
    let views = desegnos_core::editor_layout_elements(session.project(), &session.project().pages[0], size_id);
    assert!(views.iter().all(|layer| layer.style.references.text_colour == Some(first_pin)));
    apply(&mut session, Command::UpdateColourStyle {
        style: desegnos_core::ColourStyle { id: first_pin, name: "Primary ink".into(), value: "#bb6633".into() },
    });
    let rendered = CanvasDocument::for_editor_layout(session.project(), page_id, size_id).unwrap();
    assert!(rendered.css.contains(&format!("--colour-{first_pin}:#bb6633")));
    assert!(rendered.css.contains(&format!("--colour-{same_hex_pin}:#bb2200")));
    for _ in 0..3 { session.undo().unwrap(); }
    assert_eq!(sources(&session), initial);
    apply(&mut session, Command::UpdateElements { page_id, patches: vec![ElementPatch {
        id: first, size_id: Some(size_id), text: Some("Shared revision ✓".into()), ..Default::default()
    }] });
    let shared = sources(&session);
    assert!(shared.html.contains("Shared revision ✓") && shared.html.contains("Local label"));
    assert_eq!(session.project().linked[&definition].master.text, "Shared revision ✓");
    assert_eq!(shared.css, initial.css);

    apply(&mut session, Command::SetComponentOverrides {
        page_id, size_id, element_id: first, slot_id: None, picture_data_uri: None,
        overrides: ComponentOverrides { text: Some("Only first".into()), ..Default::default() },
    });
    let local = sources(&session);
    let index = DocumentComponentIndex::for_layout(session.project(), page_id, size_id).unwrap();
    assert_eq!(index.instance(first).unwrap().overrides.text.as_deref(), Some("Only first"));
    assert!(local.html.contains("Only first") && local.html.contains("Local label"));
    assert_eq!(session.project().linked[&definition].master.text, "Shared revision ✓");
    apply(&mut session, Command::ResetComponentOverrides { page_id, size_id, element_id: first });
    assert_eq!(sources(&session), shared);
    session.undo().unwrap();
    assert_eq!(sources(&session), local);
    apply(&mut session, Command::UnlinkElements { ids: vec![first] });
    let detached = sources(&session);
    assert!(detached.html.contains("Only first") && detached.html.contains("Local label"));
    let index = DocumentComponentIndex::for_layout(session.project(), page_id, size_id).unwrap();
    assert!(index.instance(first).is_none() && index.instance(second).is_some());
    session.undo().unwrap();
    assert_eq!(sources(&session), local);
}

#[test]
fn document_semantics_edit_and_read_the_same_html_without_storing_a_layer_tree() {
    use desegnos_core::{Command, Session, editor_layout_elements};
    let (image, anchor, heading) = (id(720), id(721), id(722));
    let mut project = Project::new("Semantic layers".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let initial = SharedPageCode::new(PageCode {
        html: format!(r#"<main><img data-d="{image}" src="s.svg" alt="Old"><a data-d="{anchor}" href="/download">Get it</a><div data-d="{heading}">Title</div></main>"#),
        css: format!("div[data-d=\"{heading}\"] {{color:#387}}\r\n/* exact bytes */ .other{{outline:solid 1px}}"),
        js: "window.keep = 'Café';".into(),
    });
    project.pages[0].sizes[0].replace_file_code(Some(initial.clone()));
    let mut session = Session::new(project).unwrap();
    let change = |element_id, html_tag, alt_text, link_new_tab| Command::UpdateElementSemantics {
        page_id: page, size_id: size, element_id, html_tag, alt_text, link_new_tab,
    };
    session.execute(session.project().revision, change(image, None, Some(Some("Pink & blue".into())), None)).unwrap();
    session.execute(session.project().revision, change(anchor, None, None, Some(true))).unwrap();
    session.execute(session.project().revision, change(heading, Some(Some("h2".into())), None, None)).unwrap();
    let project = session.project();
    let p = project.page(page).unwrap();
    let layout = p.size(size).unwrap();
    let code = layout.code().unwrap();
    assert!(layout.elements().is_empty());
    assert!(code.html.contains("alt=\"Pink &amp; blue\""));
    assert!(code.html.contains("target=\"_blank\" rel=\"noopener noreferrer\""));
    assert!(code.html.contains(&format!("<h2 data-d=\"{heading}\">Title</h2>")));
    assert!(code.css.ends_with("/* exact bytes */ .other{outline:solid 1px}"));
    assert_eq!(code.js, initial.js);
    let layers = editor_layout_elements(project, p, size);
    assert_eq!(layers[0].meta.alt_text.as_deref(), Some("Pink & blue"));
    assert!(layers[1].meta.link_new_tab);
    assert_eq!(layers[2].meta.html_tag.as_deref(), Some("h2"));
    for _ in 0..3 { session.undo().unwrap(); }
    assert_eq!(session.project().page(page).unwrap().size(size).unwrap().code(), Some(&initial));
}

#[test]
fn insert_routes_to_the_owning_layout_and_external_edits_cannot_stage_a_shadow() {
    use desegnos_core::{CanvasTemplate, Command, Session};
    let mut project = Project::untitled("Mixed layouts".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
    let page = project.home_page_id;
    let desktop = project.pages[0].sizes[0].id;
    let phone = project.pages[0].sizes.last().unwrap().id;
    project.pages[0].size_mut(desktop).unwrap().replace_file_code(Some(SharedPageCode::new(PageCode {
        html: "<main>Keep me</main>".into(), css: String::new(), js: String::new(),
    })));
    let mut session = Session::new(project.clone()).unwrap();
    let element = empty_element(ElementKind::Box, desegnos_core::Rect {
        x: 10., y: 20., width: 60., height: 40.,
    });
    let insert = |size_id| Command::InsertElements {
        page_id: page, parent_id: None, index: 0, elements: vec![element.clone()], size_id,
        picture_data_uri: None,
    };
    assert!(session.execute(project.revision, insert(None)).is_err());
    session.execute(project.revision, insert(Some(desktop))).unwrap();
    let active = session.project().page(page).unwrap().size(desktop).unwrap();
    assert!(active.elements().is_empty());
    assert!(active.document_source().unwrap().layer_index().unwrap().get(element.id).is_some());
    session.undo().unwrap();
    assert_eq!(session.project().pages, project.pages);
    let mut session = Session::new(project.clone()).unwrap();
    // A directly proposed snapshot must obey the same per-layout boundary
    // even though it did not pass through the command writer.
    let mut shadow = project.clone();
    shadow.pages[0].size_mut(desktop).unwrap().legacy_elements_mut().push(element.clone());
    assert!(session.commit_external_edit_with_checkpoint(project.revision, shadow, "Blocked shadow", |_,_| {
        panic!("Cannot persist an external edit which reinstalls a legacy tree")
    }).is_err());
    let mut missing_document = project.clone();
    missing_document.pages[0].size_mut(desktop).unwrap().replace_file_code(None);
    assert!(session.commit_external_edit(project.revision, missing_document, "Blocked missing source").is_err());
    assert_eq!(session.project(), &project);
    session.execute(project.revision, insert(Some(phone))).unwrap();
    assert_eq!(session.project().page(page).unwrap().size(desktop), project.page(page).unwrap().size(desktop));
    assert_eq!(session.project().page(page).unwrap().size(phone).unwrap().elements()[0].id, element.id);
    session.undo().unwrap();
    assert_eq!(session.project().pages, project.pages);
}

#[test]
fn existing_document_project_never_publishes_a_legacy_shadow_after_an_edit() {
    use desegnos_core::{Command, Session};
    let mut original = Project::new("One source".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page_id = original.home_page_id;
    let size_id = original.pages[0].base_size_id();
    let blank = SharedPageCode::new(PageCode {
        html: String::new(), css: "/* keep */\r\nbody {margin:0}".into(),
        js:"window.keep = 1;".into(),
    });
    original.pages[0].sizes[0].replace_file_code(Some(blank.clone()));
    let mut session = Session::new(original.clone()).unwrap();
    let layer = empty_element(ElementKind::Box, desegnos_core::Rect {
        x: 15., y: 25., width: 95., height: 55.,
    });
    let mut shadow = original.clone();
    shadow.pages[0].sizes[0].legacy_elements_mut().push(layer.clone());
    assert!(session.commit_external_edit_with_checkpoint(original.revision, shadow, "legacy snapshot", |_,_| {
        panic!("A rejected legacy edit must not reach the checkpoint")
    }).is_err());
    assert_eq!(session.project(), &original);

    let layer_id = layer.id;
    session.execute(original.revision, Command::InsertElements {
        page_id, size_id: Some(size_id), parent_id: None, index: 0,
        elements: vec![layer], picture_data_uri: None,
    }).unwrap();
    assert!(session.project().has_only_document_layouts());
    let code = session.project().page(page_id).unwrap().base_size().code().unwrap();
    assert!(code.layer_index().unwrap().get(layer_id).is_some());
    assert!(code.css.contains(&blank.css));
    assert_eq!(code.js, blank.js);
    session.undo().unwrap();
    assert_eq!(session.project().page(page_id).unwrap().base_size().code(), Some(&blank));
}

#[test]
fn deleting_a_document_pin_freezes_svg_paint_without_rewriting_literal_source() {
    use desegnos_core::{Command, Session};
    let (pin, other, vector) = (id(850), id(851), id(852));
    let mut project = Project::new("Detach colour".into(),
        Viewport { width: 900, height: 550 }, Appearance::Light).unwrap();
    for (id, name) in [(pin, "First"), (other, "Identical but separate")] {
        project.styles.colours.push(desegnos_core::ColourStyle { id, name: name.into(), value: "#176aba".into() });
    }
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let original = SharedPageCode::new(PageCode {
        html: format!(r#"<main><svg data-d="{vector}" data-d-kind="path" viewBox="0 0 100 100"><path fill="var(--colour-{pin})" stroke="var(--colour-{other})" d="M 0 0 L 100 0 L 50 100 Z"/></svg><div style="color:var( --colour-{pin}, var(--fallback))">Literal var(--colour-{pin})</div><script>const literal='var(--colour-{pin})';</script></main>"#),
        css: format!(r#"/* var(--colour-{pin}) */ .a{{color:var(--colour-{pin});content:"var(--colour-{pin})"}}"#),
        js: format!("window.keep = 'var(--colour-{pin})';"),
    });
    project.pages[0].sizes[0].replace_file_code(Some(original.clone()));
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::RemoveColourStyle { id:pin }).unwrap();
    let code = session.project().page(page).unwrap().base_size().code().unwrap();
    assert!(code.html.contains(&format!(r##"fill="#176aba" stroke="var(--colour-{other})""##)));
    assert!(code.html.contains(r##"style="color:#176aba""##));
    assert!(code.html.contains(&format!("Literal var(--colour-{pin})")));
    assert!(code.html.contains(&format!("const literal='var(--colour-{pin})'")));
    assert!(code.css.contains("color:#176aba"));
    assert!(code.css.contains(&format!("/* var(--colour-{pin}) */")));
    assert!(code.css.contains(&format!(r#"content:"var(--colour-{pin})""#)));
    assert_eq!(code.js, original.js);
    assert_eq!(code.layer_index().unwrap().roots(), [vector]);
    session.undo().unwrap();
    assert_eq!(session.project().page(page).unwrap().size(size).unwrap().code(), Some(&original));
}

#[test]
fn document_boundary_resize_changes_only_scaffolding_and_undoes_atomically() {
    use desegnos_core::{BoundaryKind, CanvasTemplate, Command, Session};
    let mut project = Project::untitled("Document resize".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let sibling = project.pages[0].sizes[1].id;
    let author = "/* keep original CSS */\r\n@media (min-width: 810px) { .art {height:321px;overflow:hidden} }";
    let prepared = desegnos_core::prepare_document_projects(&project).unwrap();
    project = prepared;
    let width = project.pages[0].sizes[0].width;
    let old_height = project.pages[0].sizes[0].height;
    let code = project.pages[0].sizes[0].code_mut().unwrap();
    code.css.push_str(author);
    code.js.push_str("window.keep = 'Café';");
    let exact = code.clone();
    let other = project.pages[0].sizes[1].clone();
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::UpdatePageSize {
        page_id: page, size_id: size, label: None,
        width: Some(813), height: Some(613), kind: Some(BoundaryKind::Screen),
        moves: vec![], reference: vec![],
    }).unwrap();
    let p = session.project().page(page).unwrap();
    let edited = p.size(size).unwrap();
    let updated = edited.document_source().unwrap().clone();
    assert_eq!((edited.width, edited.height), (813, 613));
    assert!(updated.css.contains("calc(100cqw / 813)"));
    assert!(updated.css.contains("height:calc(613 * var(--desegnos-unit))"));
    assert!(updated.css.contains("overflow:auto"));
    assert!(updated.css.ends_with(author));
    assert_eq!(updated.html, exact.html);
    assert_eq!(updated.js, exact.js);
    assert_eq!(p.size(sibling).unwrap(), &other);
    session.undo().unwrap();
    let p = session.project().page(page).unwrap();
    let reverted = p.size(size).unwrap();
    assert_eq!((reverted.width, reverted.height), (width, old_height));
    assert_eq!(reverted.document_source(), Some(&exact));
    session.redo().unwrap();
    let p = session.project().page(page).unwrap();
    assert_eq!(p.size(size).unwrap().document_source(), Some(&updated));
    assert_eq!(p.size(sibling).unwrap(), &other);
}

#[test]
fn a_bad_document_hook_keeps_the_previous_source_and_the_user_draft_uncommitted() {
    use desegnos_core::{CodeDraft, Command, LayoutCodeDraft, Session};
    let mut project = Project::new("Document hook safety".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    let layer = id(3701);
    let good = SharedPageCode::new(PageCode {
        html: format!("<main><button data-d='{layer}'>Keep me</button></main>"),
        css: "button { color: rebeccapurple }".into(),
        js: "console.log('keep');".into(),
    });
    project.pages[0].sizes[0].replace_file_code(Some(good.clone()));
    let mut session = Session::new(project).unwrap();
    let original = session.project().clone();
    let history = session.history().position;
    for bad_html in [
        good.html.replace("</main>", &format!("<i data-desegnos-id='{layer}'>Duplicate</i></main>")),
        good.html.replace(&layer.to_string(), "not-an-editor-id"),
    ] {
        let command = Command::ApplyCodeDrafts {
            layouts: vec![LayoutCodeDraft {
                page_id, size_id,
                html: Some(CodeDraft { expected: good.html.clone(), text: bad_html }),
                css: Some(CodeDraft { expected: good.css.clone(), text: "button{color:green}".into() }),
                js: None,
            }],
        };
        assert!(session.execute(original.revision, command).is_err());
        assert_eq!(session.project(), &original);
        assert_eq!(session.history().position, history);
    }
}

#[test]
fn migration_preserves_author_visibility_in_selectors_scripts_and_alias_collisions() {
    let mut project = Project::new("Hidden badge".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let mut badge = empty_element(ElementKind::Box, Rect { x:10., y:10., width:50., height:30. });
    badge.visible = false;
    let layer = badge.id;
    project.pages[0].sizes[0].legacy_elements_mut().push(badge);
    let raw_html = format!("<main><div data-d='{layer}' style='display:none'>Dormant</div><b>Visible label</b></main>");
    let raw_css = "b { background:#176aba } [data-d-visible='false'] + b { background:#e11b27 }";
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: raw_html.clone(), css: raw_css.into(), js: String::new(),
    }.into()));
    let source = project.pages[0].sizes[0].code().cloned().unwrap();
    for (html, css, js) in [
        (raw_html.clone(), raw_css.to_owned(), String::new()),
        (raw_html.clone(), "@media print{ [data-d-visible='false'] + b { color:red } }".into(), String::new()),
        (raw_html.clone(), r#"[data-d-\76 isible] + b { color:red }"#.into(), String::new()),
        (format!("<style>{raw_css}</style>{raw_html}"), String::new(), String::new()),
        (raw_html.clone(), String::new(), "window.hidden = document.querySelector('main div').dataset.dVisible;".into()),
    ] {
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {html,css,js:js.clone()}.into()));
        let original = project.clone();
        let converted = desegnos_core::prepare_document_projects(&project).unwrap();
        let document = converted.page(page).unwrap().size(size).unwrap().document_source().unwrap();
        let rendered = dom_query::Document::from(document.html.as_str());
        let hook = rendered.select(&format!("[data-d='{}']", layer));
        assert!(hook.attr("data-d-visible").is_none(), "The author must still see an absent legacy marker");
        assert_eq!(hook.attr("data-desegnos-editor-visible").as_deref(), Some("false"));
        assert_eq!(document.js, js);
        assert_eq!(project, original);
        // When both names are authored, take the editor-only visibility
        // from document metadata rather than introducing either HTML marker.
        project.pages[0].sizes[0].code_mut().unwrap().css
            .push_str(" [data-desegnos-editor-visible='false'] + b { padding: 6px }");
        let original = project.clone();
        let updated=desegnos_core::prepare_document_projects(&project).unwrap();
        let source=updated.page(page).unwrap().size(size).unwrap().document_source().unwrap();
        assert_eq!(source.private_layer_metadata()[&layer].visible,Some(false));
        let rendered=dom_query::Document::from(source.html.as_str());
        let hook=rendered.select(&format!("[data-d='{layer}']"));
        assert!(hook.attr("data-d-visible").is_none());
        assert!(hook.attr("data-desegnos-editor-visible").is_none());
        assert!(source.layer_index().unwrap().get(layer).unwrap().html_hidden);
        assert_eq!(project, original);
    }
    project.pages[0].sizes[0].replace_file_code(Some(source));
    // Already-authored metadata is not a migration change, even if CSS uses it.
    project.pages[0].sizes[0].code_mut().unwrap().html =
        raw_html.replace(" style=", " data-d-visible='false' style=");
    let candidate = desegnos_core::prepare_document_projects(&project).unwrap();
    let active = candidate.page(page).unwrap().size(size).unwrap().document_source().unwrap();
    assert!(active.css.contains(raw_css));
    assert!(active.layer_index().unwrap().get(layer).unwrap().html_hidden);
}

#[test]
fn migration_must_not_silently_ungroup_an_existing_legacy_layer() {
    let mut project = Project::new("Legacy logical Group".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let frame = Rect { x:20., y:30., width:250., height:180. };
    let mut group = empty_element(ElementKind::Group, frame);
    group.name = Some("Legacy group".into());
    let mut label = empty_element(ElementKind::Box, Rect { x:25., y:20., width:75., height:30. });
    label.name = Some("Grouped label".into());
    let (parent, child) = (group.id,label.id);
    group.children.push(label);
    let layout = &mut project.pages[0].sizes[0];
    layout.legacy_elements_mut().push(group);
    layout.replace_file_code(Some(PageCode {
        html: format!("<main><div data-d='{parent}'></div><div data-d='{child}'></div></main>"),
        css: "main > div + div { background:#175cb1; }".into(),
        js: String::new(),
    }.into()));
    let original = project.clone();
    let ready = desegnos_core::prepare_document_projects(&project).unwrap();
    let code = ready.pages[0].sizes[0].document_source().unwrap();
    let index = code.layer_index().unwrap();
    assert_eq!(index.get(child).unwrap().parent, None);
    assert_eq!(index.editor_parent(child), Some(parent));
    assert_eq!(code.logical_groups(), &BTreeMap::from([(parent, vec![child])]));
    let dom = dom_query::Document::from(code.html.as_str());
    assert_eq!(dom.select("main > div + div").attr("data-d").as_deref(), Some(child.to_string().as_str()));
    assert_eq!(project, original);

    // Nearest tagged parents can agree despite different real DOM parents.
    project.pages[0].sizes[0].code_mut().unwrap().html =
        format!("<main><div data-d='{parent}'></div><aside><div data-d='{child}'></div></aside></main>");
    let split = project.clone();
    let ready=desegnos_core::prepare_document_projects(&project).unwrap();
    let code=ready.pages[0].sizes[0].document_source().unwrap();
    assert_eq!(code.layer_index().unwrap().editor_parent(child),Some(parent));
    assert_eq!(code.logical_groups(),&BTreeMap::from([(parent,vec![child])]));
    let dom=dom_query::Document::from(code.html.as_str());
    assert!(dom.select(&format!("main > aside > [data-d='{child}']")).exists());
    assert_eq!(code.css,split.pages[0].sizes[0].code().unwrap().css);
    assert_eq!(project, split);

    // A missing group hook also cannot be reconstructed without guessing
    // where to place an authored wrapper and what it would change.
    project.pages[0].sizes[0].code_mut().unwrap().html =
        format!("<main><div data-d='{child}'></div></main>");
    let missing = project.clone();
    let error = desegnos_core::prepare_document_projects(&project).unwrap_err().to_string();
    assert!(error.contains("Legacy group") && error.contains("no corresponding editable document layer"), "{error}");
    assert_eq!(project, missing);

    // Correctly nested source remains migratable, including hidden nodes.
    project.pages[0].sizes[0].code_mut().unwrap().html =
        format!("<main><div data-d='{parent}'><div data-d='{child}' hidden></div></div></main>");
    let ready = desegnos_core::prepare_document_projects(&project).unwrap();
    let index = ready.pages[0].sizes[0].document_source().unwrap().layer_index().unwrap();
    assert_eq!(index.get(child).unwrap().parent, Some(parent));
}

#[test]
fn migration_rejects_an_authored_reparent_of_legacy_siblings() {
    let mut project = Project::new(
        "Legacy siblings".into(),
        Viewport { width: 900, height: 650 },
        Appearance::Light,
    ).unwrap();
    let frame = Rect { x: 20., y: 30., width: 250., height: 180. };
    let mut outer = empty_element(ElementKind::Group, frame);
    outer.name = Some("Outer".into());
    let mut group = empty_element(ElementKind::Group, frame);
    group.name = Some("Nested controls".into());
    let mut label = empty_element(ElementKind::Box, frame);
    label.name = Some("Independent badge".into());
    let (outer_id, group_id, label_id) = (outer.id, group.id, label.id);
    outer.children.extend([group, label]);
    let layout = &mut project.pages[0].sizes[0];
    layout.legacy_elements_mut().push(outer);
    let authored_label = format!("<div data-d='{label_id}'>Badge</div>");
    let authored_wrapper = "<section class='authored-wrapper'>";
    layout.replace_file_code(Some(PageCode {
        html: format!("<main><div data-d='{outer_id}'><div data-d='{group_id}' style='display:contents'>{authored_label}</div></div></main>"),
        css: String::new(),
        js: String::new(),
    }.into()));
    let original = project.clone();
    let error = desegnos_core::prepare_document_projects(&original).unwrap_err().to_string();
    assert!(error.contains("Independent badge") && error.contains("Outer"), "{error}");
    assert_eq!(project, original);
    // An untagged presentation wrapper doesn't change the editor parent.
    project.pages[0].sizes[0].code_mut().unwrap().html =
        format!("<main><div data-d='{outer_id}'><div data-d='{group_id}'></div>{authored_wrapper}{authored_label}</section></div></main>");
    let migrated = desegnos_core::prepare_document_projects(&project).unwrap();
    let index = migrated.pages[0].sizes[0].document_source().unwrap().layer_index().unwrap();
    assert_eq!(index.get(label_id).unwrap().parent, Some(outer_id));
}

#[test]
fn document_clipboard_carries_selected_picture_bytes_across_projects() {
    use desegnos_core::{CanvasDocument, Command, PictureData, Session};
    let mut source = Project::new("Source".into(), Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = source.pages[0].id;
    let size = source.pages[0].base_size_id();
    let layer = Uuid::new_v4();
    let outside = Uuid::new_v4();
    let mut create = |colour| {
        let markup = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="{colour}"/></svg>"#);
        let picture = PictureData::from_bytes("image/svg+xml", markup.into_bytes()).unwrap();
        let id = picture.content_id();
        source.pictures.insert(id, picture);
        (id, format!("assets/{}.svg", id.simple()))
    };
    let (image, img_path) = create("teal");
    let (background, bg_path) = create("blue");
    let (on_click, click_path) = create("orange");
    let (unrelated, outside_path) = create("red");
    let css = format!(".card{{position:absolute;left:20px;top:40px;width:100px;height:80px;background-image:url('{bg_path}')}}");
    let js = format!("document.querySelector('#art')?.addEventListener('click',()=>{{document.querySelector('#art img').src='{click_path}'}});");
    source.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(r#"<div data-d="{layer}" id="art" class="card"><img src="{img_path}"></div><img data-d="{outside}" src="{outside_path}">"#),
        css, js,
    }.into()));
    let bundle = source.capture_authored_copy(&[(page, size, layer)]).unwrap().unwrap();
    for id in [image, background, on_click] {
        assert!(bundle["pictures"].get(id.to_string()).is_some(), "missing picture {id}");
    }
    assert!(bundle["pictures"].get(unrelated.to_string()).is_none());
    assert_eq!(bundle["pictures"].as_object().unwrap().len(), 3);
    let alt = source.prepare_document_drag_copy(page, size, None, &[layer]).unwrap();
    assert_eq!(alt.roots().len(), 1, "an existing picture isn't an asset insertion during Alt-drag");

    let target = Project::new("Destination".into(), Viewport { width: 600, height: 500 }, Appearance::Light).unwrap();
    let target = desegnos_core::prepare_document_projects(&target).unwrap();
    let page = target.pages[0].id;
    let size = target.pages[0].base_size_id();
    let (commands, ids) = target.plan_authored_paste(&bundle, page, size, None, 24.).unwrap();
    let mut session = Session::new(target.clone()).unwrap();
    for command in commands {
        session.execute(session.project().revision, command).unwrap();
    }
    assert_eq!(ids.len(), 1);
    let pasted = session.project();
    let document = CanvasDocument::for_editor_layout(pasted, page, size).unwrap();
    for (id, path) in [(image, img_path), (background, bg_path), (on_click, click_path)] {
        assert_eq!(pasted.pictures.get(&id), source.pictures.get(&id));
        assert_eq!(document.assets[&path].as_slice(), source.pictures[&id].bytes());
    }
    assert!(!pasted.pictures.contains_key(&unrelated));
    session.undo().unwrap();
    assert_eq!(session.project().pages, target.pages);
    assert!(session.project().pictures.is_empty());
    session.redo().unwrap();
    assert_eq!(session.project().pictures.len(), 3);

    let blank = Project::new("Native blank destination".into(), Viewport { width: 600, height: 500 }, Appearance::Light).unwrap();
    let blank_page = blank.pages[0].id;
    let blank_size = blank.pages[0].base_size_id();
    let (commands, _) = blank.plan_authored_paste(&bundle, blank_page, blank_size, None, 16.).unwrap();
    let [paste]: [Command; 1] = commands.try_into().unwrap();
    let changed = blank.apply(blank.revision, Command::SetLayoutCode {
        page_id: blank_page, size_id: blank_size,
        code: PageCode { html: "<main>Do not overwrite</main>".into(), ..Default::default() },
    }).unwrap();
    assert!(changed.apply(changed.revision, paste.clone()).unwrap_err().0.contains("no longer blank"));
    let mut destination = Session::new(blank.clone()).unwrap();
    destination.execute(blank.revision, paste).unwrap();
    assert_eq!(destination.project().pictures.len(), 3);
    assert!(destination.project().has_only_document_layouts());
    destination.undo().unwrap();
    assert_eq!(destination.project().pages, blank.pages);
    assert!(destination.project().pictures.is_empty());

    // Exact same-layout cut/restore cannot rely on the live picture table:
    // the cut may remove the last reference to the selected image.
    let restore = source.capture_authored_cut(source.pages[0].id, source.pages[0].base_size_id(), &[layer]).unwrap().unwrap();
    let mut cut = Session::new(source.clone()).unwrap();
    cut.execute(source.revision, Command::RemoveElements { page_id: source.pages[0].id, ids: vec![layer] }).unwrap();
    assert!(!cut.project().pictures.contains_key(&image));
    cut.execute(cut.project().revision, restore).unwrap();
    assert_eq!(cut.project().pictures, source.pictures);
    assert_eq!(cut.project().pages, source.pages);
}

#[test]
fn document_move_and_resize_refuse_partial_geometry_when_authored_rules_win() {
    use desegnos_core::{Command, DocumentPlacement, Session};
    let mut project = Project::new("Group movement".into(), Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let first = id(997);
    let other = id(998);
    let rect = Rect { x: 20., y: 30., width: 80., height: 65. };
    for (html_style, rules, after, property) in [
        (" style='translate:none!important'", "", Rect { x: 60., y: 49., ..rect }, "translate"),
        ("", "@media (min-width:800px){#authored{width:80px!important}}", Rect { width: 110., ..rect }, "width"),
        ("", "@layer base{#authored{max-height:65px!important}}", Rect { height: 123., ..rect }, "max-height"),
        (" style='left:20px!important;position:relative'", "#authored:hover{translate:0 -2px}", Rect { x: 60., ..rect }, "left"),
    ] {
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!("<main><div data-d='{first}'></div><div data-d='{other}' id='authored'{html_style}></div></main>"),
            css: rules.into(),
            js: String::new(),
        }.into()));
        let mut session = Session::new(project.clone()).unwrap();
        let originals = session.project().pages.clone();
        let command = Command::PlaceDocumentLayers {
            page_id: page, size_id: size,
            placements: [first, other].map(|id| DocumentPlacement { id, before: rect, after }).to_vec(),
        };
        let error = session.execute(0, command).unwrap_err().to_string();
        assert!(error.contains(property), "{error}");
        assert_eq!(session.project().pages, originals);
        assert_eq!(session.project().revision, 0);
        assert_eq!(session.history().position, 0);
    }
}

#[test]
fn document_placement_cascade_gate_keeps_positioned_hover_and_inactive_media() {
    use desegnos_core::{Command, DocumentPlacement, Session};
    let mut project = Project::new("Responsive position".into(), Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let layer = id(1000);
    let original = PageCode {
        html: format!("<main><div data-d='{layer}' id='anchor'></div></main>"),
        css: ":root{--base:30px}#anchor{position:absolute;left:var(--base);top:20px;width:80px;height:60px;max-width:140px!important;min-width:55px!important}#anchor:hover{translate:0 -2px}@media(max-width:500px){#anchor{width:17px!important}}".into(),
        js: String::new(),
    };
    project.pages[0].sizes[0].replace_file_code(Some(original.clone().into()));
    let mut session = Session::new(project).unwrap();
    let before = Rect { x:30., y:20., width:80., height:60. };
    let after = Rect { x:70., y:39., width:110., ..before };
    session.execute(0, Command::PlaceDocumentLayers { page_id: page, size_id: size,
        placements: vec![DocumentPlacement { id: layer, before, after }],
    }).unwrap();
    let code = session.project().page(page).unwrap().size(size).unwrap().code().unwrap();
    assert!(code.css.starts_with(&original.css));
    assert_eq!(code.html, original.html);
    assert!(code.css.contains("left:calc((var(--base)) + 40px)!important"), "{}",code.css);
    assert!(code.css.contains("width:110px!important"));
    session.undo().unwrap();
    assert_eq!(session.project().page(page).unwrap().size(size).unwrap().code().map(|source| source.as_ref()), Some(&original));
}

#[test]
fn measured_document_drag_accepts_subpixel_geometry_after_css_parsing() {
    use desegnos_core::{Command, DocumentPlacement};
    let mut project = Project::new("Fractional geometry".into(), Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let layer = id(1001);
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!("<main><div data-d='{layer}'></div></main>"),
        ..Default::default()
    }.into()));
    let before = Rect { x: 25., y: 35., width: 80., height: 60. };
    let after = Rect { x: 148.456789, y: 66.612345, width: 155.341567, ..before };
    let edited = project.apply(0, Command::PlaceDocumentLayers { page_id: page, size_id: size,
        placements: vec![DocumentPlacement { id: layer, before, after }],
    }).unwrap();
    let code = edited.pages[0].sizes[0].code().unwrap();
    assert!(code.css.contains("width:155.341567px!important"));
}

#[test]
fn flat_editor_group_snapshot_is_non_rendering_and_delete_is_atomic() {
    use desegnos_core::{Command, DocumentPlacement, Session};
    let mut project = Project::new("Flat editor group".into(), Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let (group, left, right, peer) = (id(1041), id(1042), id(1043), id(1044));
    let authored = PageCode {
        html: format!("<main id='ordinary'><div id='folder' data-d='{group}' data-d-kind='group'></div><i id='left' data-d='{left}'></i><i id='right' data-d='{right}'></i><button id='peer' data-d='{peer}'>Keep</button></main>"),
        css: "#folder{display:contents}#left,#right{position:absolute;width:70px;height:50px}#left{left:20px;top:20px}#right{left:100px;top:20px}#peer{color:navy}".into(),
        js: "document.querySelector('#peer')?.addEventListener('click',()=>document.title='still wired');".into(),
    };
    project.pages[0].sizes[0].replace_file_code(Some(authored.clone().into()));
    let rendered = CanvasDocument::for_editor_layout(&project, page, size).unwrap();
    let memberships = BTreeMap::from([(group, vec![left, right])]);
    let code = SharedPageCode::new(authored.clone()).with_logical_groups(memberships.clone()).unwrap();
    let index = code.layer_index().unwrap();
    assert_eq!(index.get(left).unwrap().parent, None);
    assert!(index.get(group).unwrap().children.is_empty());
    assert_eq!(index.editor_parent(left), Some(group));
    assert_eq!(index.logical_members(group), Some([left, right].as_slice()));
    assert_eq!(index.editor_parent(peer), None);
    let wire = serde_json::to_vec(&code).unwrap();
    let decoded: SharedPageCode = serde_json::from_slice(&wire).unwrap();
    assert_eq!(decoded, code);
    project.pages[0].sizes[0].replace_file_code(Some(decoded));
    assert_eq!(CanvasDocument::for_editor_layout(&project, page, size).unwrap(), rendered);
    let projected = desegnos_core::editor_layout_elements(&project, project.page(page).unwrap(), size);
    assert_eq!(projected.iter().map(|e| e.id).collect::<Vec<_>>(), [group,peer]);
    assert_eq!(projected[0].children.iter().map(|e| e.id).collect::<Vec<_>>(), [left,right]);

    let mut target = project.pages[0].clone();
    let new_page = Uuid::new_v4();
    let new_layout = Uuid::new_v4();
    target.id = new_page;
    target.path = "/selected-flat-group".into();
    target.sizes[0].id = new_layout;
    target.sizes[0].replace_file_code(None);
    let group_only = project.apply(0, Command::AdaptBoundaryToOutput {
        source_page_id: page, source_size_id: size, page: target,
        selected_element_ids: vec![group],
    }).unwrap();
    let detached = group_only.page(new_page).unwrap().size(new_layout).unwrap().document_source().unwrap();
    let expected = [r#"id="folder""#, r#"id="left""#, r#"id="right""#];
    assert!(expected.iter().all(|selector| detached.html.contains(selector)), "{}", detached.html);
    assert!(!detached.html.contains(r#"id="peer""#));
    let (&copied_group, copied_members) = detached.logical_groups().first_key_value().unwrap();
    assert_ne!(copied_group, group);
    assert!(copied_members.iter().all(|id| *id != left && *id != right));
    let detached_index = detached.layer_index().unwrap();
    assert!(copied_members.iter().all(|&id| detached_index.editor_parent(id) == Some(copied_group)));
    assert_eq!(project.pages[0].sizes[0].code().unwrap(), &code);

    let bundle = project.capture_authored_copy(&[(page, size, group)]).unwrap().unwrap();
    assert_eq!(Project::authored_clipboard_selection(&bundle), [group]);
    assert!(project.capture_authored_cut(page, size, &[left]).is_err());
    let mut session = Session::new(project.clone()).unwrap();
    let active_request = Arc::new(desegnos_core::RequestLayerLock::new(page,size));
    assert_eq!(active_request.add(session.project(), &[left]), [left]);
    session.protect_request_layers(&active_request);
    assert!(session.execute(0, Command::RemoveElements { page_id:page, ids:vec![group] }).is_err());
    assert_eq!(session.project().revision, 0);
    drop(active_request);
    let get = |s: &Session| s.project().pages[0].sizes[0].code().cloned().unwrap();
    let rect = Rect { x:20., y:20., width:70., height:50. };
    let move_command = |roots: &[Uuid]| Command::PlaceDocumentLayers {
        page_id: page, size_id: size,
        placements: roots.iter().map(|&id| DocumentPlacement {
            id, before: rect, after: Rect { x:60., y:39., ..rect },
        }).collect(),
    };
    assert!(session.execute(0, move_command(&[group])).is_err());
    session.execute(0, move_command(&[left,right])).unwrap();
    let moved = get(&session);
    assert_eq!(moved.logical_groups(), &memberships);
    assert_eq!(moved.html, authored.html);
    assert_eq!(moved.js, authored.js);
    assert_eq!(moved.css.matches("translate:40px 19px").count(), 2);
    session.undo().unwrap();
    assert_eq!(get(&session), code);
    session.redo().unwrap();
    assert_eq!(get(&session), moved);
    let execute_delete = |s: &mut Session, layer| s.execute(s.project().revision, Command::RemoveElements { page_id: page, ids: vec![layer] }).unwrap();
    execute_delete(&mut session, left);
    let remaining = get(&session);
    assert_eq!(remaining.logical_groups()[&group], [right]);
    assert!(remaining.layer_index().unwrap().get(left).is_none());
    session.undo().unwrap();
    assert_eq!(get(&session), moved);
    execute_delete(&mut session, group);
    let deleted = get(&session);
    assert!(deleted.logical_groups().is_empty());
    for removed in [group, left, right] {
        assert!(deleted.layer_index().unwrap().get(removed).is_none());
    }
    assert!(deleted.layer_index().unwrap().get(peer).is_some());
    assert_eq!(deleted.js, authored.js);
    session.undo().unwrap();
    assert_eq!(get(&session), moved);
    session.redo().unwrap();
    assert_eq!(get(&session), deleted);
}

#[test]
fn logical_membership_rejects_corrupt_edges_and_source_replacement_cannot_drop_it() {
    use desegnos_core::{Command, Session};
    let mut project = Project::new("Protected membership".into(), Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let (group, a, b) = (id(1051), id(1052), id(1053));
    let html = format!("<main><div data-d='{group}' data-d-kind='group' data-d-locked='true'></div><i data-d='{a}'></i><i data-d='{b}'></i></main>");
    let plain = SharedPageCode::new(PageCode {html:html.clone(), ..Default::default()});
    for bad in [vec![a,a], vec![group], vec![id(99999)]] {
        assert!(plain.clone().with_logical_groups(BTreeMap::from([(group,bad)])).is_err());
    }
    let mut different_parent = plain.clone();
    different_parent.html = html.replace(&format!("<i data-d='{b}'></i>"),&format!("<section><i data-d='{b}'></i></section>"));
    // Untagged wrappers are independent containing blocks, not other
    // editor layers. Logical membership does not move their DOM nodes.
    let separate=different_parent.clone().with_logical_groups(BTreeMap::from([(group,vec![a,b])])).unwrap();
    assert!(separate.layer_index().unwrap().locked_by_ancestry(b));
    assert!(dom_query::Document::from(separate.html.as_str()).select(&format!("section > [data-d='{b}']")).exists());
    // A different tagged ancestor is still a genuine ownership conflict.
    different_parent.html=different_parent.html.replace("<section>",&format!("<section data-d='{}'>",id(1054)));
    assert!(different_parent.with_logical_groups(BTreeMap::from([(group,vec![a,b])])).is_err());
    let exact = plain.with_logical_groups(BTreeMap::from([(group,vec![a,b])])).unwrap();
    assert!(exact.layer_index().unwrap().locked_by_ancestry(a));
    project.pages[0].sizes[0].replace_file_code(Some(exact.clone()));
    let mut session = Session::new(project).unwrap();
    let surviving = PageCode {html:html.clone(), css:"i{color:mintcream}".into(),js:"// safe".into()};
    session.execute(0, Command::SetLayoutCode {page_id:page,size_id:size,code:surviving.clone()}).unwrap();
    let accepted = session.project().pages[0].sizes[0].code().cloned().unwrap();
    assert_eq!(accepted.logical_groups(), exact.logical_groups());
    let mut broken = surviving;
    broken.html = html.replace(&format!("<i data-d='{a}'></i>"),"");
    let revision = session.project().revision;
    assert!(session.execute(revision, Command::SetLayoutCode {page_id:page,size_id:size,code:broken}).is_err());
    assert_eq!(session.project().revision, revision);
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap(), &accepted);
    assert!(session.execute(revision, Command::RemoveElements {page_id:page,ids:vec![a]}).is_err());
}

#[test]
fn flat_group_clipboard_remaps_members_css_and_listener_references_and_cuts_atomically() {
    use desegnos_core::{Command, Session};
    let mut project = Project::new("Flat clipboard".into(), Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let (group, left, right, peer) = (id(1061), id(1062), id(1063), id(1064));
    let author = PageCode {
        html: format!("<main id='ordinary'><div id='folder' data-d='{group}' data-d-kind='catalogue-folder'></div><button id='first' data-d='{left}' aria-controls='second'>First</button><i id='second' data-d='{right}'>Second</i><button id='peer' data-d='{peer}'>Keep</button></main>"),
        css: "#folder{display:contents}#first,#second{position:absolute;width:70px;height:50px}#first{left:20px;top:20px}#second{left:100px;top:20px}#first + #second{color:teal}#peer{color:navy}".into(),
        js: "document.querySelector('#first')?.addEventListener('click',()=>{document.getElementById('second').textContent='second';});".into(),
    };
    let groups = BTreeMap::from([(group, vec![left,right])]);
    project.pages[0].sizes[0].replace_file_code(Some(SharedPageCode::new(author.clone())
        .with_private_layer_metadata(BTreeMap::from([(group,desegnos_core::PrivateLayerProperties {
            kind:Some("group".into()), visible:Some(true), logical_hidden:Some(false),
            ..Default::default()
        })])).unwrap().with_logical_groups(groups.clone()).unwrap()));
    let code_for = |s: &Session, layout| s.project().page(page).unwrap().size(layout).unwrap().document_source().unwrap().clone();
    let mut target = project.pages[0].sizes[0].clone();
    target.id = Uuid::new_v4();
    let dest = target.id;
    target.label = "Target fixture".into();
    target.width = 640;
    target.replace_file_code(None);
    project.pages[0].sizes.push(target);
    let bundle = project.capture_authored_copy(&[(page,size,group)]).unwrap().unwrap();
    assert_eq!(bundle["items"].as_array().unwrap().len(),3);
    assert_eq!(Project::authored_clipboard_selection(&bundle), [group]);
    let mut unsafe_context = project.clone();
    let changed = unsafe_context.pages[0].sizes[0].code_mut().unwrap();
    // A significant nonselected paint dependency on the selected siblings.
    // Refuse insertion instead of silently repainting this untagged node.
    changed.html = author.html.replace("<button id='peer'", "<span id='untagged-target'></span><button id='peer'");
    changed.css.push_str("#second + #untagged-target{color:green}");
    let unsafe_bundle=unsafe_context.capture_authored_copy(&[(page,size,group)]).unwrap().unwrap();
    assert!(unsafe_context.plan_authored_paste(&unsafe_bundle,page,size,None,24.)
        .unwrap_err().0.contains("untagged authored content"));
    let changed = unsafe_context.pages[0].sizes[0].code_mut().unwrap();
    changed.html = author.html.clone();
    changed.css = author.css.clone();
    changed.js = author.js.replace("getElementById('second')","getElementById(window.dynamicTarget)");
    let dynamic_bundle=unsafe_context.capture_authored_copy(&[(page,size,group)]).unwrap().unwrap();
    assert!(unsafe_context.plan_authored_paste(&dynamic_bundle,page,size,None,24.)
        .unwrap_err().0.contains("listener could not be remapped safely"));

    let mut session = Session::new(project.clone()).unwrap();
    let (commands, selected) = project.plan_authored_paste(&bundle,page,size,None,24.).unwrap();
    assert_eq!(selected.len(),1);
    let copied_group=selected[0];
    assert_ne!(copied_group,group);
    let [command]: [Command;1]=commands.try_into().unwrap();
    session.execute(0,command).unwrap();
    let pasted = code_for(&session,size);
    let members=&pasted.logical_groups()[&copied_group];
    assert_eq!(pasted.logical_groups()[&group],[left,right]);
    assert_eq!(pasted.private_layer_metadata()[&copied_group].kind.as_deref(),Some("group"));
    assert_eq!(pasted.private_layer_metadata()[&copied_group].logical_hidden,Some(false));
    assert_eq!(pasted.private_layer_metadata()[&copied_group].visible,Some(true));
    assert!(pasted.html.contains("catalogue-folder"));
    assert_eq!(members.len(),2);
    assert!(members.iter().all(|id| *id != left && *id != right));
    let dom = dom_query::Document::from(pasted.html.as_str());
    let actual_id = |id| dom.select(&format!("[data-d='{id}']")).attr("id").unwrap().to_string();
    let new_left=actual_id(members[0]);
    let new_right=actual_id(members[1]);
    assert_eq!(dom.select(&format!("#{new_left}")).attr("aria-controls").as_deref(), Some(new_right.as_str()));
    assert!(pasted.css.contains(&format!("#{new_left} + #{new_right}")));
    assert!(pasted.js.contains(&format!("querySelector(\"#{new_left}\")")));
    assert!(pasted.js.contains(&format!("getElementById(\"{new_right}\")")));
    assert_eq!(pasted.js.matches(".textContent='second'").count(),2);
    assert_eq!(pasted.css.matches("translate:24px 24px").count(),2);
    assert!(pasted.js.contains(&author.js));
    assert!(pasted.css.starts_with(&author.css));
    if let Some(dir) = std::env::var_os("GROUP_CLIPBOARD_PROBE_DIR") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::write(dir.join("art.html"), &pasted.html).unwrap();
        std::fs::write(dir.join("art.css"), &pasted.css).unwrap();
        std::fs::write(dir.join("art.js"), &pasted.js).unwrap();
        std::fs::write(dir.join("cloned.json"), serde_json::to_vec(&[new_left, new_right]).unwrap()).unwrap();
    }
    session.undo().unwrap();
    assert_eq!(code_for(&session,size).logical_groups(),&groups);
    assert_eq!(code_for(&session,size).html,author.html);

    let rev=session.project().revision;
    let partial=session.project().capture_authored_copy(&[(page,size,left)]).unwrap().unwrap();
    let cut = |bundle| Command::MoveDocumentClipboard { bundle,page_id:page,size_id:dest,parent_id:None,offset:0.,offset_xy:Some([40.,19.]) };
    assert!(session.execute(rev,cut(partial)).unwrap_err().to_string().contains("entire logical group"));
    assert_eq!(session.project().revision,rev);
    session.execute(rev,cut(bundle)).unwrap();
    let moved=code_for(&session,dest);
    assert_eq!(moved.logical_groups(), &groups);
    assert_eq!(moved.private_layer_metadata()[&group].logical_hidden,Some(false));
    assert_eq!(moved.private_layer_metadata()[&group].visible,Some(true));
    assert!(moved.html.contains("aria-controls=\"second\""));
    assert!(moved.js.contains("getElementById('second')"));
    assert_eq!(moved.css.matches("translate:40px 19px").count(),2);
    let old=code_for(&session,size);
    assert!(old.logical_groups().is_empty());
    assert!(old.layer_index().unwrap().get(group).is_none());
    assert!(old.layer_index().unwrap().get(peer).is_some());
    session.undo().unwrap();
    assert_eq!(code_for(&session,size).logical_groups(),&groups);
    assert_eq!(code_for(&session,size).html,author.html);
    assert!(session.project().pages[0].sizes[1].code().is_none());
    session.redo().unwrap();
    assert_eq!(code_for(&session,dest),moved);
}

#[test]
fn logical_group_painted_anchor_follows_members_through_move_copy_and_cut() {
    use desegnos_core::{Command, DocumentPlacement, Session};
    let (group, member, peer) = (id(1091), id(1092), id(1093));
    for width in [960, 500] {
        let mut project = Project::new("Painted group".into(), Viewport { width, height: 650 }, Appearance::Light).unwrap();
        let page = project.pages[0].id;
        let size = project.pages[0].base_size_id();
        let membership = BTreeMap::from([(group, vec![member])]);
        let original = SharedPageCode::new(PageCode {
            html: format!("<main><div id='paint' data-d='{group}' data-d-kind='group'></div><i id='label' data-d='{member}'></i><i id='peer' data-d='{peer}'></i></main>"),
            css: "#paint,#label{position:absolute;width:80px;height:40px}#paint{left:20px;top:35px;background:purple}#label{left:150px;top:40px}#paint + #label{background:teal}#peer{position:absolute;left:285px;top:80px;width:60px;height:40px;background:navy}@media(max-width:600px){#paint{display:contents!important}}".into(),
            js: "document.querySelector('#paint')?.addEventListener('click',()=>document.querySelector('#label').classList.toggle('on'));".into(),
        }).with_logical_groups(membership.clone()).unwrap();
        project.pages[0].sizes[0].replace_file_code(Some(original.clone()));
        let mut session = Session::new(project).unwrap();
        let current = |s: &Session| s.project().pages[0].sizes[0].document_source().unwrap().clone();
        let verify_position = |doc: &SharedPageCode, id, moved: bool| {
            assert_eq!(doc.css.contains(&format!("/* desegnos-position:{id} */")), moved, "width: {width}, CSS: {}", doc.css);
        };
        let roots = if width > 600 { vec![group, member] } else { vec![member] };
        let before = Rect { x: 0., y: 0., width: 80., height: 40. };
        let movement = Command::PlaceDocumentLayers {
            page_id: page, size_id: size,
            placements: roots.into_iter().map(|id| DocumentPlacement {
                id, before, after: Rect { x: 40., y: 19., ..before },
            }).collect(),
        };
        session.execute(0, movement).unwrap();
        let moved = current(&session);
        assert_eq!(moved.html, original.html);
        assert_eq!(moved.js, original.js);
        verify_position(&moved, group, width > 600);
        verify_position(&moved, member, true);
        session.undo().unwrap();
        assert_eq!(current(&session), original);
        session.redo().unwrap();
        assert_eq!(current(&session), moved);

        let bundle = session.project().capture_authored_copy(&[(page, size, group)]).unwrap().unwrap();
        let (commands, selected) = session.project().plan_authored_paste(&bundle, page, size, None, 24.).unwrap();
        let [command]: [Command; 1] = commands.try_into().unwrap();
        session.execute(session.project().revision, command).unwrap();
        let copied = current(&session);
        let copied_group = selected[0];
        let copied_member = copied.logical_groups()[&copied_group][0];
        verify_position(&copied, copied_group, width > 600);
        verify_position(&copied, copied_member, true);
        verify_position(&copied, group, width > 600);
        verify_position(&copied, member, true);
        assert_eq!(copied.css.matches("translate:64px 43px").count(), if width > 600 { 2 } else { 1 });
        let index = copied.layer_index().unwrap();
        assert_eq!(index.get(copied_group).unwrap().parent, index.get(copied_member).unwrap().parent);
        assert!(index.get(copied_group).unwrap().children.is_empty());
        assert!(copied.js.contains(&original.js));
        session.undo().unwrap();
        assert_eq!(current(&session), moved);
        session.undo().unwrap();
        assert_eq!(current(&session), original);

        let cut = session.project().capture_authored_copy(&[(page, size, group)]).unwrap().unwrap();
        session.execute(session.project().revision, Command::MoveDocumentClipboard {
            bundle: cut, page_id: page, size_id: size, parent_id: None, offset: 0., offset_xy: Some([40., 19.]),
        }).unwrap();
        assert_eq!(current(&session), moved);
        session.undo().unwrap();
        assert_eq!(current(&session), original);

        let mixed = session.project().prepare_document_drag_copy(page, size, None, &[peer, group]).unwrap();
        assert_eq!(mixed.roots().len(), 2);
        assert_eq!(mixed.motion_pairs().last(), Some(&(peer, mixed.roots()[1])));
        assert!(mixed.motion_pairs().iter().any(|&(source, _)| source == member));
        let drag = session.project().prepare_document_drag_copy(page, size, None, &[group]).unwrap();
        let copied_group = drag.roots()[0];
        assert_eq!(drag.motion_pairs().len(), if width > 600 { 2 } else { 1 });
        assert_eq!(drag.motion_pairs().contains(&(group, copied_group)), width > 600);
        assert!(drag.command(session.project(), vec![]).is_err());
        let placements = drag.motion_pairs().iter().map(|&(_, id)| DocumentPlacement {
            id, before, after: Rect { x: 45., y: 21., ..before },
        }).collect();
        let duplicate = drag.command(session.project(), placements).unwrap().unwrap();
        // Keep membership through the actual command/RPC wire type too.
        let duplicate = serde_json::from_value(serde_json::to_value(duplicate).unwrap()).unwrap();
        session.execute(session.project().revision, duplicate).unwrap();
        let alt_copied = current(&session);
        assert_eq!(alt_copied.logical_groups()[&group], [member]);
        let copied_member = alt_copied.logical_groups()[&copied_group][0];
        verify_position(&alt_copied, copied_group, width > 600);
        verify_position(&alt_copied, copied_member, true);
        verify_position(&alt_copied, member, false);
        assert!(alt_copied.js.contains(&original.js));
        session.undo().unwrap();
        assert_eq!(current(&session), original);
        session.redo().unwrap();
        assert_eq!(current(&session), alt_copied);
        session.undo().unwrap();

        let ungroup = Command::StructureDocumentLayers {
            page_id: page, size_id: size,
            edit: desegnos_core::DocumentStructure::Ungroup { group_id: group, rects: BTreeMap::new() },
        };
        session.execute(session.project().revision, ungroup).unwrap();
        let ungrouped = current(&session);
        assert!(ungrouped.logical_groups().is_empty());
        assert_eq!(ungrouped.html, original.html);
        assert_eq!(ungrouped.css, original.css);
        assert_eq!(ungrouped.js, original.js);
        let owner = session.project().page(page).unwrap();
        let layers = desegnos_core::editor_layout_elements(session.project(), owner, size);
        assert!(layers.iter().all(|layer| layer.children.is_empty()));
        assert!(layers.iter().any(|layer| layer.id == group && layer.kind == ElementKind::Box));
        assert_eq!(ungrouped.layer_index().unwrap().editor_parent(member), None);
        session.undo().unwrap();
        assert_eq!(current(&session), original);
        session.redo().unwrap();
        assert_eq!(current(&session), ungrouped);
    }
}

#[test]
fn old_unhooked_clipboard_slots_archive_without_shifting_authored_siblings() {
    use desegnos_core::{CanvasDocument, ElementKind, Rect, empty_element};
    let mut project=Project::new("Clipboard slot migration".into(),Viewport { width:900,height:650 },Appearance::Light).unwrap();
    let page=project.home_page_id;
    let size=project.pages[0].base_size_id();
    let mut lost=empty_element(ElementKind::Text,Rect { x:20.,y:60.,width:100.,height:40. });
    lost.text="Unpainted previous clipboard text".into();
    let lost_id=lost.id;
    let kept=empty_element(ElementKind::Button,Rect { x:190.,y:60.,width:100.,height:40. });
    let kept_id=kept.id;
    project.pages[0].sizes[0].replace_legacy_elements(vec![lost,kept].into());
    let raw=PageCode {
        html:format!(r#"<!doctype html><body><main><template data-desegnos-model="{lost_id}"></template><button id="kept" data-d="{kept_id}">Keep this</button></main></body>"#),
        css:"main > button:nth-child(2){color:#833aa1} main > button:nth-child(1){color:#000}".into(),
        js:"document.querySelector('#kept').onclick=()=>document.title='Clicked'".into(),
    };
    project.pages[0].sizes[0].replace_file_code(Some(raw.clone().into()));
    let old=CanvasDocument::for_editor_layout(&project,page,size).unwrap();
    assert!(old.html.contains("data-desegnos-model"));
    let migrated=desegnos_core::prepare_document_projects(&project).unwrap();
    let current=migrated.pages[0].sizes[0].document_source().unwrap();
    assert!(current.html.contains(&format!(r#"<template data-desegnos-model="{lost_id}"></template><button"#)));
    assert!(migrated.pages[0].sizes[0].elements().is_empty());
    assert!(current.layer_index().unwrap().get(lost_id).is_none());
    assert!(current.dormant_layers()[&lost_id].html.contains("Unpainted previous clipboard text"));
    assert!(current.layer_index().unwrap().get(lost_id).is_none());
    assert_eq!(current.css,raw.css);
    assert_eq!(current.js,raw.js);
    assert_eq!(desegnos_core::resolve_element_css_property_from_shared_code_for_width(
        current,kept_id,"color",900.).as_deref(),Some("#833aa1"));

    // Authored uses of the obsolete attribute cannot be silently removed.
    let mut observed=raw;
    observed.css.push_str("template[data-desegnos-model] + button { color:red; }");
    project.pages[0].sizes[0].replace_file_code(Some(observed.clone().into()));
    let ready=desegnos_core::prepare_document_projects(&project).unwrap();
    assert!(ready.has_only_document_layouts());
    let document=ready.pages[0].sizes[0].document_source().unwrap();
    assert!(document.html.contains(&format!(r#"<template data-desegnos-model="{lost_id}">"#)));
    assert_eq!(document.css,observed.css);
    assert_eq!(desegnos_core::resolve_element_css_property_from_shared_code_for_width(document,kept_id,"color",900.).as_deref(),Some("#ff0000"));
    assert!(document.dormant_layers()[&lost_id].html.contains("Unpainted previous clipboard text"));
    assert_eq!(project.pages[0].sizes[0].code().map(|source| source.as_ref()),Some(&observed));
    let mut session=desegnos_core::Session::new(ready).unwrap();
    // A new active editor hook must *not* be accepted as an inert template.
    let mut unsafe_source=(*session.project().pages[0].sizes[0].document_source().unwrap().as_ref()).clone();
    unsafe_source.html.push_str(&format!(r#"<template data-d="{lost_id}" data-desegnos-model></template>"#));
    assert!(session.execute(session.project().revision,desegnos_core::Command::SetLayoutCode {
        page_id:page,size_id:size,code:unsafe_source
    }).is_err());
}

#[test]
fn nested_logical_groups_keep_physical_ancestry_across_paint_copy_delete_and_undo() {
    use desegnos_core::{Command, DocumentStructure, ElementPatch, Session};
    let mut project = Project::new("Nested editor group".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let [outer, inner, a, b, c, peer] = [2011, 2012, 2013, 2014, 2015, 2016].map(id);
    let groups = BTreeMap::from([(outer, vec![inner, c]), (inner, vec![a, b])]);
    let plain = SharedPageCode::new(PageCode {
        html: format!("<main><div id='outer' data-d='{outer}' data-d-kind='group'></div><div id='inner' data-d='{inner}' data-d-kind='group'></div><i id='a' data-d='{a}'></i><i id='b' data-d='{b}'></i><i id='c' data-d='{c}'></i><i id='peer' data-d='{peer}'></i></main>"),
        css: "#outer,#inner{display:contents}i{position:absolute;top:20px;width:55px;height:40px}#a{left:20px}#b{left:100px}#c{left:180px}#peer{left:300px}".into(),
        js: String::new(),
    });
    let cycle = BTreeMap::from([(outer, vec![inner, c]), (inner, vec![outer, a, b])]);
    assert!(plain.clone().with_logical_groups(cycle).unwrap_err().0.contains("cyclic"));
    project.pages[0].sizes[0].replace_file_code(Some(plain.clone()));
    let baseline = CanvasDocument::for_editor_layout(&project, page, size).unwrap();
    let source = plain.with_logical_groups(groups.clone()).unwrap();
    let mut legacy = project.clone();
    let layer = |kind, id| {
        let mut layer = empty_element(kind, Rect { x:20., y:20., width:55., height:40. });
        layer.id = id;
        layer
    };
    let mut outer_model = layer(ElementKind::Group, outer);
    let mut inner_model = layer(ElementKind::Group, inner);
    inner_model.children = vec![layer(ElementKind::Box, a), layer(ElementKind::Box, b)];
    outer_model.children = vec![inner_model, layer(ElementKind::Box, c)];
    legacy.pages[0].sizes[0].replace_legacy_elements(vec![outer_model, layer(ElementKind::Box, peer)].into());
    let migrated = desegnos_core::prepare_document_projects(&legacy).unwrap();
    assert_eq!(migrated.pages[0].sizes[0].document_source().unwrap().logical_groups(), &groups);
    assert!(migrated.pages[0].sizes[0].elements().is_empty());
    assert_eq!(migrated.pages[0].sizes[0].document_source().unwrap()
        .layer_index().unwrap().get(a).unwrap().parent, None);
    project.pages[0].sizes[0].replace_file_code(Some(source.clone()));
    let index = source.layer_index().unwrap();
    assert_eq!(index.logical_paint_roots(outer), [outer, inner, a, b, c]);
    assert_eq!(index.get(a).unwrap().parent, None);
    assert_eq!(index.editor_parent(a), Some(inner));
    assert_eq!(index.editor_parent(inner), Some(outer));
    assert_eq!(CanvasDocument::for_editor_layout(&project, page, size).unwrap(), baseline);
    let layers = desegnos_core::editor_layout_elements(&project, project.page(page).unwrap(), size);
    assert_eq!(layers.iter().map(|el| el.id).collect::<Vec<_>>(), [outer, peer]);
    assert_eq!(layers[0].children[0].children.iter().map(|el| el.id).collect::<Vec<_>>(), [a, b]);
    let bundle = project.capture_authored_copy(&[(page, size, outer)]).unwrap().unwrap();
    assert_eq!(bundle["items"].as_array().unwrap().len(), 5);
    assert_eq!(Project::authored_clipboard_selection(&bundle), [outer]);
    let (commands, pasted) = project.plan_authored_paste(&bundle, page, size, None, 24.).unwrap();
    let [command]: [Command; 1] = commands.try_into().unwrap();
    let drag = project.prepare_document_drag_copy(page, size, None, &[outer]).unwrap();
    assert_eq!(drag.motion_pairs().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [a, b, c]);
    let mut adapted = project.pages[0].clone();
    let target = Uuid::new_v4();
    let target_size = Uuid::new_v4();
    adapted.id = target;
    adapted.path = "/nested-adapt".into();
    adapted.sizes[0].id = target_size;
    adapted.sizes[0].replace_file_code(None);
    let detached = project.apply(0, Command::AdaptBoundaryToOutput {
        source_page_id:page,source_size_id:size,page:adapted,selected_element_ids:vec![outer]
    }).unwrap();
    let document = detached.page(target).unwrap().size(target_size).unwrap().document_source().unwrap();
    assert_eq!(document.layer_index().unwrap().document_order().len(), 5);
    assert_eq!(document.logical_groups().len(), 2);
    assert!(!document.html.contains(r#"id="peer""#));
    let mut session = Session::new(project).unwrap();
    let read = |session: &Session| session.project().pages[0].sizes[0].document_source().unwrap().clone();
    session.execute(0, command).unwrap();
    let copied = read(&session);
    assert_eq!(copied.layer_index().unwrap().logical_paint_roots(pasted[0]).len(), 5);
    assert_eq!(copied.css.matches("translate:24px 24px").count(), 3);
    session.undo().unwrap();
    assert_eq!(read(&session), source);
    session.redo().unwrap();
    assert_eq!(read(&session), copied);
    session.undo().unwrap();
    let apply = |s: &mut Session, command| s.execute(s.project().revision, command).unwrap();
    apply(&mut session, Command::MoveDocumentClipboard {bundle:bundle.clone(), page_id:page,
        size_id:size,parent_id:None,offset:0.,offset_xy:Some([46.,27.])});
    let cut=read(&session);
    assert_eq!(cut.logical_groups(), &groups);
    assert_eq!(cut.html,source.html);
    assert_eq!(cut.css.matches("translate:46px 27px").count(),3);
    session.undo().unwrap();
    assert_eq!(read(&session),source);
    apply(&mut session, Command::UpdateElements {page_id:page, patches:vec![
        ElementPatch {id:outer,size_id:Some(size),visible:Some(false),..Default::default()}
    ]});
    let hidden = CanvasDocument::for_editor_layout(session.project(), page, size).unwrap();
    for target in [outer, inner, a, b, c] {
        assert!(hidden.css.contains(&format!("[data-d=\"{target}\"]")));
    }
    assert!(!hidden.css.contains(&format!("[data-d=\"{peer}\"]")));
    session.undo().unwrap();
    apply(&mut session, Command::StructureDocumentLayers {page_id:page,size_id:size,
        edit:DocumentStructure::Ungroup {group_id:inner,rects:BTreeMap::new()}});
    let ungrouped = read(&session);
    assert_eq!(ungrouped.html, source.html);
    assert_eq!(ungrouped.logical_groups(), &BTreeMap::from([(outer, vec![a, b, c])]));
    session.undo().unwrap();
    assert_eq!(read(&session), source);
    apply(&mut session, Command::RemoveElements {page_id:page, ids:vec![outer]});
    let deleted = read(&session);
    assert!(deleted.logical_groups().is_empty());
    assert_eq!(deleted.layer_index().unwrap().document_order(), [peer]);
    session.undo().unwrap();
    assert_eq!(read(&session), source);
}

#[test]
fn large_mixed_project_opens_safe_layouts_without_mutating_blocked_source() {
    let viewport=Viewport {width:900,height:650};
    let mut legacy=Project::new("Large mixed project".into(),viewport,Appearance::Light).unwrap();
    let template=legacy.pages[0].clone();
    for i in 0..=14 {
        if i>0 {
            let mut page=template.clone();
            page.id=Uuid::new_v4();
            page.name=format!("Artboard {i}");
            page.path=format!("/artboard-{i}");
            page.sizes[0].id=Uuid::new_v4();
            page.sizes[0].x=f64::from(i)*1000.;
            legacy.pages.push(page);
        }
        let rect=Rect {x:40.,y:60.,width:200.,height:90.};
        let mut layer=empty_element(if i==13 {ElementKind::Embed} else {ElementKind::Text},rect);
        if i==13 {
            layer.url=Some("https://example.invalid/legacy".into());
            legacy.pages[i as usize].sizes[0].replace_file_code(Some(PageCode {
                html:format!(r#"<main><iframe data-d="{}" sandbox="allow-same-origin" src="https://example.invalid/legacy" srcdoc="&lt;p&gt;Local preview&lt;/p&gt;"></iframe></main>"#,layer.id),
                css:"iframe{width:200px;height:90px}".into(),
                js:String::new(),
            }.into()));
        } else if i==14 {
            layer.visible=false;
            layer.text="Preserve author stylesheet".into();
            legacy.pages[i as usize].sizes[0].replace_file_code(Some(PageCode{
                html:format!(r#"<main><h2 data-d="{}" id="still-hidden" style="display:none">Preserve author stylesheet</h2><b>Adjacent</b></main>"#,layer.id),
                css:"#still-hidden{display:none!important}[data-d-visible]+b{background:navy}[data-desegnos-editor-visible]+b{background:magenta}".into(),
                js:String::new(),
            }.into()));
        } else {
            layer.text=format!("Origin {i}");
        }
        legacy.pages[i as usize].sizes[0].legacy_elements_mut().push(layer);
    }
    legacy.validate().unwrap();
    let untouched=legacy.clone();
    let active=desegnos_core::prepare_document_open(&legacy).expect("eligible batch must exceed the per-layout retry limit");
    for i in 0..13 {
        let page=&active.pages[i];
        let layout=&page.sizes[0];
        let document=layout.document_source().unwrap();
        assert!(layout.elements().is_empty());
        assert!(document.html.contains(&format!("Origin {i}")));
        assert!(!document.html.contains(&format!("Origin {}",i+1)));
        let before=CanvasDocument::for_editor_layout(&legacy,page.id,layout.id).unwrap();
        let after=CanvasDocument::for_editor_layout(&active,page.id,layout.id).unwrap();
        assert_eq!(before.css,after.css);
        assert_eq!(before.js,after.js);
    }
    for i in [13,14] {
        assert_eq!(active.pages[i].sizes[0],untouched.pages[i].sizes[0]);
    }
    assert_eq!(active.pointers,untouched.pointers);
    assert_eq!(legacy,untouched);
}
