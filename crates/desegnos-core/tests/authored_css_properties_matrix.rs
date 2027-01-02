use std::collections::{BTreeMap, BTreeSet};

use desegnos_core::{
    AppearOnScroll, Appearance, BoundaryKind, BrowserContainer, BrowserLayerContainers, CascadeLens,
    CascadeState, CascadeWriter, ColourStyle, Command, DocumentComponentIndex, DocumentStrokeEdit,
    DocumentStructure, Element, ElementKind, ElementLayout, ElementMeta, ElementPatch,
    ElementShadow, ElementStyle, EntranceEasing, EntrancePreset, FillOverlay, PageCode, PageSize, Project, Rect,
    Session, SharedPageCode, StrokeSides, TextStyle, TokenEntry, Viewport,
    document_mask_rectangle_for_project, editor_layout_elements, patch_fill_overlay_for_project,
    read_appear_on_scroll, read_fill_overlays_for_project, reorder_fill_overlay,
    replace_css_pattern_color, set_document_stroke,
};
use uuid::Uuid;

fn exec(session: &mut Session, cmd: Command) -> desegnos_core::Result<()> {
    let rev = session.project().revision;
    session.execute(rev, cmd).map(|_| ())
}

fn two_layout_session(desktop_html: String, desktop_css: String) -> (Session, Uuid, Uuid, Uuid) {
    let mut project = Project::new(
        "Corpus Matrix".into(),
        Viewport {
            width: 1440,
            height: 900,
        },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let accent_id = Uuid::from_u128(0x3500_c010_0001);
    project.styles.colours.push(ColourStyle {
        id: accent_id,
        name: "Brand Accent".into(),
        value: "#6366f1".into(),
    });
    project.styles.tokens.radii.push(TokenEntry {
        id: Uuid::from_u128(0x3500_7001),
        name: "pill".into(),
        value: "16px".into(),
    });
    project.styles.tokens.spacing.push(TokenEntry {
        id: Uuid::from_u128(0x3500_7002),
        name: "card-pad".into(),
        value: "24px".into(),
    });

    project.pages[0].sizes[0].replace_file_code(Some(
        PageCode {
            html: desktop_html,
            css: desktop_css,
            js: String::new(),
        }
        .into(),
    ));

    let mut session = Session::new(project).expect("session");
    let phone = Uuid::new_v4();
    let phone_size = PageSize::new_document(phone, "Phone".into(), 390, 844, BoundaryKind::Page, 1600.0, 0.0);
    exec(
        &mut session,
        Command::AddPageSize {
            page_id: page,
            size: phone_size,
            moves: vec![],
            reference: vec![],
        },
    )
    .expect("add phone layout");
    (session, page, desktop, phone)
}

fn layout_code(session: &Session, page: Uuid, size: Uuid) -> PageCode {
    (**session
        .project()
        .page(page)
        .unwrap()
        .size(size)
        .unwrap()
        .code()
        .unwrap())
    .clone()
}

fn find_layer_style(session: &Session, page_id: Uuid, size_id: Uuid, id: Uuid) -> ElementStyle {
    let page = session.project().page(page_id).unwrap();
    let els = editor_layout_elements(session.project(), page, size_id);
    fn find(els: &[desegnos_core::Element], id: Uuid) -> Option<ElementStyle> {
        for el in els {
            if el.id == id {
                return Some(el.style.clone());
            }
            if let Some(found) = find(&el.children, id) {
                return Some(found);
            }
        }
        None
    }
    find(&els, id).unwrap_or_else(|| panic!("layer {id} not found"))
}

fn assert_undo_redo_and_phone_isolation(
    session: &mut Session,
    page: Uuid,
    desktop: Uuid,
    phone: Uuid,
    before_desktop: &PageCode,
    before_phone: &PageCode,
    label: &str,
) {
    let after_desktop = layout_code(session, page, desktop);
    let after_phone = layout_code(session, page, phone);
    assert_eq!(
        &after_phone, before_phone,
        "[{label}] desktop edit must not leak into sibling Phone layout"
    );
    assert_ne!(
        &after_desktop, before_desktop,
        "[{label}] edit must change Desktop PageCode"
    );
    session
        .undo()
        .unwrap_or_else(|e| panic!("[{label}] undo failed: {e}"));
    assert_eq!(
        &layout_code(session, page, desktop),
        before_desktop,
        "[{label}] 1-step Undo must restore exact initial PageCode"
    );
    session
        .redo()
        .unwrap_or_else(|e| panic!("[{label}] redo failed: {e}"));
    assert_eq!(
        &layout_code(session, page, desktop),
        &after_desktop,
        "[{label}] 1-step Redo must restore post-edit PageCode"
    );
}

#[test]
fn des350_authored_css_corpus_properties_roundtrip_matrix() {
    {
        let id = Uuid::from_u128(0x3501_0001);
        let html = format!(r#"<main><section data-d="{id}" class="dots">Grid</section></main>"#);
        let css = ".dots { background-color: #0b1120; background-image: radial-gradient(#334155 1px, transparent 1px); background-size: 24px 24px; }".into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        let before_desktop = layout_code(&session, page, desktop);
        let before_phone = layout_code(&session, page, phone);

        let mut style = find_layer_style(&session, page, desktop, id);
        style.opacity = 0.8;
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id,
                    style: Some(style),
                    ..Default::default()
                }],
            },
        )
        .expect("opacity edit on dotted-grid section must succeed");
        let after = layout_code(&session, page, desktop);
        assert!(after
            .css
            .contains("radial-gradient(#334155 1px, transparent 1px)"));
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_desktop,
            &before_phone,
            "dotted-grid opacity",
        );

        let before_solid = layout_code(&session, page, desktop);
        let mut style = find_layer_style(&session, page, desktop, id);
        style.fill = Some("#1e293b".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id,
                    style: Some(style),
                    ..Default::default()
                }],
            },
        )
        .expect("base fill edit on dotted-grid must succeed");
        let after_solid = layout_code(&session, page, desktop);
        assert!(
            after_solid.css.contains("#1e293b")
                && !after_solid.css.contains("background-image: none"),
            "base fill edit on dotted-grid must keep radial-gradient pattern: {}",
            after_solid.css
        );
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_solid,
            &before_phone,
            "dotted-grid to solid",
        );
    }

    {
        let id = Uuid::from_u128(0x3501_0002);
        let html = format!(r#"<main><div data-d="{id}" class="var-card">Card</div></main>"#);
        let css = ".var-card { --dot: #475569; --grid: 20px; background-color: var(--colour-00000000-0000-0000-0000-3500c0100001); background-image: radial-gradient(var(--dot) 1px, transparent 1px); background-size: var(--grid) var(--grid); }".into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        let before_desktop = layout_code(&session, page, desktop);
        let before_phone = layout_code(&session, page, phone);

        let ov1 = Uuid::from_u128(0x3501_0002_1);
        let ov2 = Uuid::from_u128(0x3501_0002_2);
        let mut code = before_desktop.clone();
        patch_fill_overlay_for_project(
            session.project(),
            &mut code,
            id,
            1440.0,
            ov1,
            Some(FillOverlay::new(ov1).with_colour("#6366f1").unwrap()),
            None,
        )
        .expect("overlay 1 on var dotted-grid");
        patch_fill_overlay_for_project(
            session.project(),
            &mut code,
            id,
            1440.0,
            ov2,
            Some(FillOverlay::new(ov2).with_colour("#10b981").unwrap()),
            None,
        )
        .expect("overlay 2 on var dotted-grid");
        assert!(code.css.contains("var(--dot)"), "must preserve live var(--dot)");
        assert!(code.css.contains("var(--grid)"), "must preserve live var(--grid)");

        let shared = SharedPageCode::new(code.clone());
        let listed = read_fill_overlays_for_project(session.project(), &shared, id, 1440.0, None)
            .expect("read overlays");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, ov2);

        assert!(
            reorder_fill_overlay(session.project(), &mut code, id, 1440.0, ov2, 1, None)
                .expect("reorder overlay")
        );
        let reordered = read_fill_overlays_for_project(
            session.project(),
            &SharedPageCode::new(code.clone()),
            id,
            1440.0,
            None,
        )
        .unwrap();
        assert_eq!(reordered[0].id, ov1);

        exec(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code: code.clone(),
            },
        )
        .unwrap();
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_desktop,
            &before_phone,
            "var fill overlay stack",
        );

        patch_fill_overlay_for_project(session.project(), &mut code, id, 1440.0, ov1, None, None)
            .unwrap();
        patch_fill_overlay_for_project(session.project(), &mut code, id, 1440.0, ov2, None, None)
            .unwrap();
        assert_eq!(code.css.trim(), before_desktop.css.trim());
    }

    {
        let pill = Uuid::from_u128(0x3501_0003);
        let hero = Uuid::from_u128(0x3501_0004);
        let grad = Uuid::from_u128(0x3501_0005);
        let html = format!(
            r#"<main><div data-d="{pill}" class="pill">Badge</div><h1 data-d="{hero}" class="hero-title">Headline</h1><div data-d="{grad}" class="grad-box">Box</div></main>"#
        );
        let css = "\
            .pill { border-radius: 99999px; background: #1e293b; color: #f8fafc; }\n\
            .hero-title { font-size: clamp(3rem, 8vw, 6rem); line-height: 1.1; color: #0f172a; }\n\
            .grad-box { background: linear-gradient(135deg, #0f172a 0, #334155 100%); }"
            .into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        for (id, name) in [
            (pill, "99999px pill"),
            (hero, "clamp headline"),
            (grad, "unitless-0 gradient"),
        ] {
            let before_desktop = layout_code(&session, page, desktop);
            let before_phone = layout_code(&session, page, phone);
            let mut style = find_layer_style(&session, page, desktop, id);
            style.opacity = 0.75;
            exec(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id,
                        style: Some(style),
                        ..Default::default()
                    }],
                },
            )
            .unwrap_or_else(|e| panic!("[{name}] opacity edit failed: {e}"));
            assert_undo_redo_and_phone_isolation(
                &mut session,
                page,
                desktop,
                phone,
                &before_desktop,
                &before_phone,
                name,
            );
        }
    }

    {
        let id = Uuid::from_u128(0x3501_0006);
        let html = format!(r#"<main><h1 data-d="{id}" class="gt">Gradient Title</h1></main>"#);
        let css = ".gt { background: linear-gradient(90deg, #6366f1 0%, #ec4899 100%); -webkit-background-clip: text; background-clip: text; -webkit-text-fill-color: transparent; }".into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        let before_desktop = layout_code(&session, page, desktop);
        let before_phone = layout_code(&session, page, phone);

        let style = find_layer_style(&session, page, desktop, id);
        assert!(
            style.text_style.color.contains("linear-gradient"),
            "gradient text must project into text_style.color, got {:?}",
            style.text_style.color
        );
        assert!(
            style.fill.is_none(),
            "gradient text must NOT project into box fill, got {:?}",
            style.fill
        );

        let mut next = style.clone();
        next.text_style.color = "#0f172a".into();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id,
                    style: Some(next),
                    ..Default::default()
                }],
            },
        )
        .expect("switch gradient text back to solid");
        let after = layout_code(&session, page, desktop);
        assert!(
            after.css.contains("-webkit-text-fill-color: currentcolor")
                || after.css.contains("-webkit-text-fill-color: currentColor")
        );
        assert!(after.css.contains("background-clip: border-box"));
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_desktop,
            &before_phone,
            "gradient text to solid",
        );
    }

    {
        let nav = Uuid::from_u128(0x3501_0007);
        let glass = Uuid::from_u128(0x3501_0008);
        let html = format!(
            r#"<main><header data-d="{nav}" class="navbar">Nav</header><div data-d="{glass}" class="glass">Card</div></main>"#
        );
        let css = "\
            .navbar { border-bottom: 1px solid #e4e4e7; background: #ffffff; }\n\
            .glass { background: rgba(15, 23, 42, 0.7); color: #ffffff; backdrop-filter: blur(16px) saturate(180%); -webkit-backdrop-filter: blur(16px) saturate(180%); box-shadow: 0 12px 32px color-mix(in srgb, rgb(0, 0, 0) 35%, transparent); }"
            .into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);

        let before_nav = layout_code(&session, page, desktop);
        let before_phone = layout_code(&session, page, phone);
        let mut nav_style = find_layer_style(&session, page, desktop, nav);
        nav_style.stroke.color = Some("#6366f1".into());
        nav_style.stroke.width = 2.0;
        nav_style.stroke.sides = StrokeSides::all();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: nav,
                    style: Some(nav_style),
                    ..Default::default()
                }],
            },
        )
        .expect("Navbar Sides: All must succeed");
        let after_nav = layout_code(&session, page, desktop);
        assert!(
            !after_nav.css.contains("border-bottom: none"),
            "Sides: All must not emit border-bottom: none: {}",
            after_nav.css
        );
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_nav,
            &before_phone,
            "navbar sides all",
        );

        let glass_style = find_layer_style(&session, page, desktop, glass);
        assert_eq!(
            glass_style.shadow.color.as_deref(),
            Some("#00000059"),
            "color-mix(in srgb, rgb(0,0,0) 35%, transparent) must not fall back to white text color"
        );
        let before_glass = layout_code(&session, page, desktop);
        let mut next_glass = glass_style.clone();
        next_glass.backdrop_blur = 24.0;
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: glass,
                    style: Some(next_glass),
                    ..Default::default()
                }],
            },
        )
        .expect("glass backdrop blur edit");
        let after_glass = layout_code(&session, page, desktop);
        assert!(
            after_glass.css.contains("blur(24px)") && after_glass.css.contains("saturate(180%)"),
            "backdrop-filter edit must preserve saturate(180%): {}",
            after_glass.css
        );
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_glass,
            &before_phone,
            "glass backdrop blur",
        );
    }

    {
        let btn_wrap = Uuid::from_u128(0x3501_0009);
        let svg_id = Uuid::from_u128(0x3501_000a);
        let sel_id = Uuid::from_u128(0x3501_000b);
        let vid_id = Uuid::from_u128(0x3501_000c);
        let img_id = Uuid::from_u128(0x3501_000d);
        let html = format!(
            r#"<main><div data-d="{btn_wrap}" class="cta-wrap"><button class="cta">Go</button></div><svg data-d="{svg_id}" viewBox="0 0 24 24" stroke="currentColor" fill="none"><path d="M4 12h16"/></svg><select data-d="{sel_id}"><option value="pro" selected>Pro</option><option value="free">Free</option></select><video data-d="{vid_id}"><source src="https://example.test/old.mp4" type="video/mp4"/></video><picture data-d="{img_id}"><source srcset="https://example.test/a.webp"/><img src="https://example.test/a.png" srcset="https://example.test/a.png 1x"/></picture></main>"#
        );
        let css = ".cta-wrap > button { background: linear-gradient(90deg, #4f46e5, #7c3aed); border-radius: 12px; color: #ffffff; }".into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);

        let page_ref = session.project().page(page).unwrap();
        let els = editor_layout_elements(session.project(), page_ref, desktop);
        let svg_el = els.iter().find(|e| e.id == svg_id).expect("svg layer");
        assert!(
            svg_el.meta.document_icon,
            "raw <svg data-d> must be classified as document_icon"
        );

        let before_btn = layout_code(&session, page, desktop);
        let before_phone = layout_code(&session, page, phone);
        let mut btn_style = find_layer_style(&session, page, desktop, btn_wrap);
        btn_style.fill = Some("#10b981".into());
        btn_style.radius = 20.0;
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: btn_wrap,
                    style: Some(btn_style),
                    ..Default::default()
                }],
            },
        )
        .expect("wrapped button edit");
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_btn,
            &before_phone,
            "wrapped button fill+radius",
        );

        let before_sel = layout_code(&session, page, desktop);
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: sel_id,
                    options: Some(vec!["Pro".into(), "Enterprise Plan".into()]),
                    text: Some("Enterprise Plan".into()),
                    ..Default::default()
                }],
            },
        )
        .expect("select with value attrs");
        let after_sel = layout_code(&session, page, desktop);
        assert!(after_sel.html.contains(r#"value="pro""#));
        assert!(after_sel.html.contains(r#"value="enterprise-plan""#));
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_sel,
            &before_phone,
            "select option values",
        );

        let before_vid = layout_code(&session, page, desktop);
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: vid_id,
                    url: Some(Some("https://example.test/new.webm".into())),
                    ..Default::default()
                }],
            },
        )
        .expect("video source update");
        assert!(layout_code(&session, page, desktop)
            .html
            .contains("https://example.test/new.webm"));
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_vid,
            &before_phone,
            "video source update",
        );
    }

    {
        let card = Uuid::from_u128(0x3501_000e);
        let btn = Uuid::from_u128(0x3501_000f);
        let mask_box = Uuid::from_u128(0x3501_0010);
        let stroke_box = Uuid::from_u128(0x3501_0011);
        let html = format!(
            r#"<main><div data-d="{card}" class="placed">Card</div><button data-d="{btn}" class="var-btn">Click</button><div data-d="{mask_box}" class="rounded-mask"></div><button data-d="{stroke_box}" class="stroked">Stroke</button></main>"#
        );
        let css = format!(
            "\
            [data-d=\"{card}\"] {{ /* desegnos-position */ translate: 24px 12px !important; }}\n\
            .var-btn {{ --bg: #2563eb; background-color: var(--bg); color: #ffffff; }}\n\
            .var-btn:hover {{ --bg: #1d4ed8; }}\n\
            .var-btn:is(:hover, :focus) {{ opacity: 0.85; }}\n\
            .rounded-mask {{ border-radius: calc(16 * var(--desegnos-unit, 1px)); }}\n\
            .stroked {{ border: 2px solid #334155; }}\n\
            .stroked:focus-visible {{ outline: 2px solid #6366f1; outline-offset: 2px; }}"
        );
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        let mut code_with_script = layout_code(&session, page, desktop);
        code_with_script.js = "console.log('unrelated script');".into();
        exec(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code: code_with_script,
            },
        )
        .unwrap();

        let shared = SharedPageCode::new(layout_code(&session, page, desktop));
        let path = document_mask_rectangle_for_project(
            session.project(),
            &shared,
            mask_box,
            1440.0,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 120.0,
            },
            false,
        )
        .expect("Use as mask must measure calc(16 * var(--desegnos-unit, 1px))");
        assert!(!path.nodes.is_empty());

        let before_scroll = layout_code(&session, page, desktop);
        let before_phone = layout_code(&session, page, phone);
        exec(
            &mut session,
            Command::SetAppearOnScroll {
                page_id: page,
                size_id: desktop,
                ids: vec![card],
                settings: Some(AppearOnScroll {
                    preset: EntrancePreset::FadeUp,
                    duration: 0.6,
                    delay: 0.0,
                    easing: EntranceEasing::EaseOut,
                    offset: 24.0,
                    replay: false,
                }),
            },
        )
        .expect("Appear on scroll must compose with managed placement translate");
        assert!(read_appear_on_scroll(
            &SharedPageCode::new(layout_code(&session, page, desktop)),
            card
        )
        .unwrap()
        .is_some());
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_scroll,
            &before_phone,
            "appear on scroll over placement translate",
        );

        let before_btn = layout_code(&session, page, desktop);
        let mut btn_style = find_layer_style(&session, page, desktop, btn);
        btn_style.fill = Some("#10b981".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: btn,
                    style: Some(btn_style),
                    ..Default::default()
                }],
            },
        )
        .expect("resting fill edit on :hover { --bg } element");
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_btn,
            &before_phone,
            "resting fill on hover var",
        );

        let mut split_code = layout_code(&session, page, desktop);
        CascadeWriter::remove_document_state_property(
            &mut split_code,
            btn,
            1440.0,
            CascadeState::Hover,
            "opacity",
            None,
        )
        .expect(":is(:hover, :focus) split");
        let split_shared = SharedPageCode::new(split_code);
        let lens = CascadeLens::for_project(session.project(), &split_shared, 1440.0);
        assert!(lens.get(btn, CascadeState::Hover, "opacity").is_none());
        assert_eq!(
            lens.get(btn, CascadeState::Focus, "opacity")
                .map(|d| d.resolved_value)
                .as_deref(),
            Some("0.85")
        );

        let stroked = layout_code(&session, page, desktop);
        let aligned = set_document_stroke(
            &stroked,
            stroke_box,
            1440.0,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 120.0,
                height: 44.0,
            },
            DocumentStrokeEdit::Align("outside"),
        )
        .expect("stroke align outside alongside :focus-visible outline");
        assert!(aligned.css.contains("outline"));

        let unused_swatch = Uuid::from_u128(0x3501_c010_9999);
        exec(
            &mut session,
            Command::AddColourStyle {
                style: ColourStyle {
                    id: unused_swatch,
                    name: "Unused".into(),
                    value: "#ef4444".into(),
                },
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::RemoveColourStyle { id: unused_swatch },
        )
        .expect("unused colour swatch must delete despite unrelated script");
    }

    {
        let sec = Uuid::from_u128(0x3501_0012);
        let item = Uuid::from_u128(0x3501_0013);
        let title = Uuid::from_u128(0x3501_0014);
        let ts_id = Uuid::from_u128(0x3501_7e01);
        let html = format!(
            r#"<main><section data-d="{sec}" style="display:flex;flex-direction:column;"></section><div data-d="{item}">Item</div><p data-d="{title}" class="styled-copy">Hello</p></main>"#
        );
        let css = format!(
            ".styled-copy {{ font-family: var(--text-{ts_id}-font-family); font-size: var(--text-{ts_id}-font-size); font-weight: var(--text-{ts_id}-font-weight); line-height: var(--text-{ts_id}-line-height); letter-spacing: var(--text-{ts_id}-letter-spacing); font-style: var(--text-{ts_id}-font-style); }}"
        );
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        exec(
            &mut session,
            Command::AddTextStyle {
                style: TextStyle {
                    id: ts_id,
                    name: "Body".into(),
                    font_family: "Inter".into(),
                    size: 18.0,
                    weight: 500,
                    line_height: 1.5,
                    letter_spacing: 0.2,
                    italic: false,
                },
            },
        )
        .unwrap();

        exec(&mut session, Command::RemoveTextStyle { id: ts_id }).expect("remove text style");
        let detached_css = layout_code(&session, page, desktop).css;
        assert!(!detached_css.contains(&format!("--text-{ts_id}-")));
        assert!(detached_css.contains("18px"));

        let stack_id = Uuid::from_u128(0x3501_0015);
        let before_wrap = layout_code(&session, page, desktop);
        let before_phone = layout_code(&session, page, phone);
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: stack_id,
                    rects: BTreeMap::from([(
                        item,
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 200.0,
                            height: 60.0,
                        },
                    )]),
                    stack: true,
                },
            },
        )
        .expect("single-layer Wrap in Stack");
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_wrap,
            &before_phone,
            "single-layer wrap in stack",
        );

        let before_link = layout_code(&session, page, desktop);
        exec(
            &mut session,
            Command::LinkDocumentLayer {
                page_id: page,
                size_id: desktop,
                id: title,
                rects: BTreeMap::from([(
                    title,
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 200.0,
                        height: 40.0,
                    },
                )]),
            },
        )
        .expect("link document layer");
        let idx = DocumentComponentIndex::for_layout(session.project(), page, desktop).unwrap();
        let inst_id = idx.binding(title).expect("binding").instance;
        let def_id = idx.instance(inst_id).expect("instance").definition;
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_link,
            &before_phone,
            "link document layer",
        );
        exec(
            &mut session,
            Command::RenameLinkedDefinition {
                id: def_id,
                name: "Promo Copy".into(),
            },
        )
        .expect("rename linked definition");
        assert_eq!(session.project().linked[&def_id].name, "Promo Copy");
    }

    {
        let card = Uuid::from_u128(0x3501_0016);
        let locked_parent = Uuid::from_u128(0x3501_0017);
        let locked_child = Uuid::from_u128(0x3501_0018);
        let html = format!(
            r#"<main><div class="shell"><div data-d="{card}" class="cq-card">CQ</div></div><section data-d="{locked_parent}" data-d-locked="true"><div data-d="{locked_child}">Locked</div></section></main>"#
        );
        let css = "\
            .shell { container-type: inline-size; }\n\
            .cq-card { opacity: 1; background: #ffffff; }\n\
            @container (min-width: 500px) { .cq-card { background: #1e293b; } }"
            .into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        let geometry = BrowserLayerContainers {
            outer: vec![BrowserContainer {
                names: Vec::new(),
                width: 640.0,
            }],
            child: None,
        };
        let shared = SharedPageCode::new(layout_code(&session, page, desktop));
        let before_cq = layout_code(&session, page, desktop);
        let before_phone = layout_code(&session, page, phone);
        let base_style = find_layer_style(&session, page, desktop, card);
        let mut measured = CascadeLens::for_project(session.project(), &shared, 1440.0)
            .with_container_geometry(&geometry)
            .element_style(card, &base_style);
        measured.shadow = ElementShadow {
            x: 0.0,
            y: 6.0,
            blur: 18.0,
            spread: 0.0,
            inset: false,
            color: Some("#00000033".into()),
            color_style: None,
        };
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: card,
                    style: Some(measured),
                    document_style_containers: Some(geometry),
                    ..Default::default()
                }],
            },
        )
        .expect("container card shadow edit");
        let after_cq = layout_code(&session, page, desktop);
        assert!(
            !after_cq.css.contains("background-color: #1e293b"),
            "container-queried background must not be baked onto [data-d]: {}",
            after_cq.css
        );
        assert_undo_redo_and_phone_isolation(
            &mut session,
            page,
            desktop,
            phone,
            &before_cq,
            &before_phone,
            "container query card shadow",
        );

        let rev_before = session.project().revision;
        let code_before = layout_code(&session, page, desktop);
        let mut locked_style = find_layer_style(&session, page, desktop, locked_child);
        locked_style.opacity = 0.2;
        let res = exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: locked_child,
                    style: Some(locked_style),
                    ..Default::default()
                }],
            },
        );
        assert!(res.is_err(), "locked_by_ancestry edit must refuse");
        assert_eq!(session.project().revision, rev_before);
        assert_eq!(layout_code(&session, page, desktop), code_before);
    }
}

#[test]
fn des350_v2_repros_logical_groups_fills_overlays_text_svg_hover_and_linked() {
    let make_rect_element = |id: Uuid, style: ElementStyle| Element {
        id,
        name: Some("Layer".into()),
        kind: ElementKind::Box,
        rect: Rect {
            x: 10.0,
            y: 10.0,
            width: 80.0,
            height: 40.0,
        },
        rotation: 0.0,
        style,
        text: String::new(),
        image: None,
        url: None,
        locked: false,
        visible: true,
        layout: ElementLayout::free(),
        children: vec![],
        link: None,
        meta: ElementMeta::default(),
    };
    let logical_groups_of = |session: &Session, page: Uuid, desktop: Uuid| {
        session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .code()
            .unwrap()
            .logical_groups()
            .clone()
    };

    {
        let a = Uuid::from_u128(0x3502_0001);
        let b = Uuid::from_u128(0x3502_0002);
        let c = Uuid::from_u128(0x3502_0003);
        let d = Uuid::from_u128(0x3502_0004);
        let inner_g = Uuid::from_u128(0x3502_0010);
        let outer_g = Uuid::from_u128(0x3502_0011);
        let new_in_g = Uuid::from_u128(0x3502_0012);
        let container = Uuid::from_u128(0x3502_0013);
        let html = format!(
            r#"<main><div data-d="{a}">A</div><div data-d="{b}">B</div><div data-d="{c}">C</div><div data-d="{d}">D</div><section data-d="{container}" style="position:relative;left:300px;top:150px;width:400px;height:300px;"></section></main>"#
        );
        let (mut session, page, desktop, _phone) = two_layout_session(html, String::new());
        let r = |x: f64| Rect { x, y: 10.0, width: 60.0, height: 40.0 };
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: inner_g,
                    rects: BTreeMap::from([(a, r(10.0)), (b, r(90.0))]),
                    stack: false,
                },
            },
        )
        .expect("create Inner logical group");
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: outer_g,
                    rects: BTreeMap::from([(inner_g, r(10.0)), (c, r(180.0))]),
                    stack: false,
                },
            },
        )
        .expect("create Outer logical group");

        let before_insert = layout_code(&session, page, desktop);
        let before_groups = logical_groups_of(&session, page, desktop);
        let inserted_el = make_rect_element(new_in_g, find_layer_style(&session, page, desktop, a));
        exec(
            &mut session,
            Command::EditBatch {
                commands: vec![
                    Command::InsertElements {
                        page_id: page,
                        size_id: Some(desktop),
                        elements: vec![inserted_el],
                        parent_id: None,
                        index: 0,
                        picture_data_uri: None,
                    },
                    Command::StructureDocumentLayers {
                        page_id: page,
                        size_id: desktop,
                        edit: DocumentStructure::AttachLogicalMembers {
                            group_id: inner_g,
                            members: vec![new_in_g],
                            index: None,
                        },
                    },
                ],
                nudge: false,
            },
        )
        .expect("insert layer into logical group");
        let groups_after_insert = logical_groups_of(&session, page, desktop);
        assert!(
            groups_after_insert
                .get(&inner_g)
                .is_some_and(|members| members.contains(&new_in_g)),
            "inserted layer must belong to Inner logical group: {groups_after_insert:?}"
        );
        session.undo().expect("1-step undo removes inserted layer and membership");
        assert_eq!(layout_code(&session, page, desktop), before_insert);
        assert_eq!(logical_groups_of(&session, page, desktop), before_groups);

        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::AttachLogicalMembers {
                    group_id: inner_g,
                    members: vec![d],
                    index: None,
                },
            },
        )
        .expect("attach external layer D into Inner");
        assert_eq!(
            logical_groups_of(&session, page, desktop).get(&inner_g),
            Some(&vec![a, b, d])
        );
        session.undo().expect("undo attach D");

        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::DetachLogicalMembers {
                    members: vec![a],
                },
            },
        )
        .expect("detach A collapses Inner and rewires Outer to [B, C] cleanly");
        let groups_after = logical_groups_of(&session, page, desktop);
        assert!(
            !groups_after.contains_key(&inner_g),
            "1-member Inner group must dissolve"
        );
        assert_eq!(
            groups_after.get(&outer_g),
            Some(&vec![b, c]),
            "Outer must replace Inner with surviving member B"
        );

        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Reparent {
                    parent: Some(container),
                    before: vec![],
                    next: None,
                    rects: BTreeMap::from([(
                        d,
                        Rect {
                            x: 100.0,
                            y: 50.0,
                            width: 120.0,
                            height: 60.0,
                        },
                    )]),
                },
            },
        )
        .expect("reparent into offset container");
        let reparent_css = layout_code(&session, page, desktop).css;
        assert!(
            reparent_css.contains("left: 100px") && reparent_css.contains("top: 50px"),
            "free reparent must use destination-relative coordinates: {reparent_css}"
        );
    }

    {
        let dots = Uuid::from_u128(0x3502_0020);
        let layered = Uuid::from_u128(0x3502_0021);
        let grad_box = Uuid::from_u128(0x3502_0022);
        let html = format!(
            r#"<main><div data-d="{dots}" class="dots"></div><div data-d="{layered}" class="layered"></div><div data-d="{grad_box}" class="grad"></div></main>"#
        );
        let css = "\
            .dots { background-color: #ffffff; background-image: radial-gradient(#0055aa 4px, transparent 4px); background-size: 20px 20px; }\n\
            .layered { background-color: #ffffff; background-image: radial-gradient(#0055aa 4px, transparent 4px), linear-gradient(90deg, #112233, #445566); }\n\
            .grad { background-image: linear-gradient(90deg, #112233, #445566); }"
            .into();
        let (mut session, page, desktop, _phone) = two_layout_session(html, css);

        let shared = SharedPageCode::new(layout_code(&session, page, desktop));
        let mut dots_style = CascadeLens::for_project(session.project(), &shared, 1440.0)
            .element_style(dots, &find_layer_style(&session, page, desktop, dots));
        dots_style.fill = Some("#f0f4ff".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: dots,
                    style: Some(dots_style),
                    ..Default::default()
                }],
            },
        )
        .expect("edit dotted grid base fill");
        let after_dots = layout_code(&session, page, desktop).css;
        assert!(
            !after_dots.contains("background-image: none"),
            "editing base Fill on dotted grid must preserve radial-gradient pattern: {after_dots}"
        );

        let shared2 = SharedPageCode::new(layout_code(&session, page, desktop));
        let mut lay_style = CascadeLens::for_project(session.project(), &shared2, 1440.0)
            .element_style(layered, &find_layer_style(&session, page, desktop, layered));
        lay_style.fill = Some("#eef2ff".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: layered,
                    style: Some(lay_style),
                    ..Default::default()
                }],
            },
        )
        .expect("edit layered base fill");
        assert!(
            !layout_code(&session, page, desktop)
                .css
                .contains("background-image: none"),
            "editing base Fill on layered dot+linear must not strip background-image"
        );

        let pat = replace_css_pattern_color(
            "radial-gradient(#0055aa 4px, transparent 4px), linear-gradient(90deg, #112233, #445566)",
            "#ff2200",
        )
        .expect("replace dot colour");
        assert!(pat.contains("4px") && pat.contains("transparent") && pat.contains("linear-gradient"), "{pat}");
        let var_pat = replace_css_pattern_color(
            "radial-gradient(var(--dot) 4px, transparent 4px)",
            "var(--brand)",
        )
        .expect("replace var dot colour");
        assert!(var_pat.contains("var(--brand) 4px") && var_pat.contains("transparent"), "{var_pat}");

        let shared3 = SharedPageCode::new(layout_code(&session, page, desktop));
        let mut grad_style = CascadeLens::for_project(session.project(), &shared3, 1440.0)
            .element_style(grad_box, &find_layer_style(&session, page, desktop, grad_box));
        grad_style.fill = Some("#cc0000".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: grad_box,
                    style: Some(grad_style),
                    ..Default::default()
                }],
            },
        )
        .expect("replace opaque gradient with solid red");
        let after_grad = layout_code(&session, page, desktop).css;
        assert!(
            after_grad.contains("background-image: none"),
            "replacing opaque linear-gradient with solid red must suppress gradient: {after_grad}"
        );
    }

    {
        let grid_el = Uuid::from_u128(0x3502_0030);
        let var_bg = Uuid::from_u128(0x3502_0031);
        let cyc_el = Uuid::from_u128(0x3502_0032);
        let html = format!(
            r#"<main><div data-d="{grid_el}" class="grid"></div><div data-d="{var_bg}" class="vbg"></div><div data-d="{cyc_el}" class="cyc"></div></main>"#
        );
        let css = format!(
            ":root {{ --bg: #224466; --sz: 24px 24px; }}\n\
            .grid {{ background-image: radial-gradient(#0055aa 4px, transparent 4px); }}\n\
            [data-d=\"{grid_el}\"] {{ background-size: 40px 40px; background-position: 5px 10px; }}\n\
            .vbg {{ background: var(--bg); }}\n\
            .cyc {{ background-image: linear-gradient(90deg,#111,#222), linear-gradient(90deg,#333,#444), linear-gradient(90deg,#555,#666); background-size: var(--sz), 12px 12px; }}"
        );
        let (session, page, desktop, _phone) = two_layout_session(html, css);

        let mut code = layout_code(&session, page, desktop);
        let ov1 = Uuid::from_u128(0x3502_003a);
        let ov2 = Uuid::from_u128(0x3502_003b);
        patch_fill_overlay_for_project(
            session.project(),
            &mut code,
            grid_el,
            1440.0,
            ov1,
            Some(FillOverlay::new(ov1).with_colour("#ff0000").unwrap()),
            None,
        )
        .expect("overlay 1 on grid_el");
        patch_fill_overlay_for_project(
            session.project(),
            &mut code,
            grid_el,
            1440.0,
            ov2,
            Some(FillOverlay::new(ov2).with_colour("#00aa55").unwrap()),
            None,
        )
        .expect("overlay 2 on grid_el");
        reorder_fill_overlay(session.project(), &mut code, grid_el, 1440.0, ov2, 1, None)
            .expect("reorder grid_el overlays");
        patch_fill_overlay_for_project(session.project(), &mut code, grid_el, 1440.0, ov1, None, None)
            .expect("remove overlay 1");
        patch_fill_overlay_for_project(session.project(), &mut code, grid_el, 1440.0, ov2, None, None)
            .expect("remove overlay 2");
        assert!(
            code.css.contains("40px 40px") && code.css.contains("5px 10px"),
            "removing last overlay must keep pre-existing ID-scoped size/position: {}",
            code.css
        );

        let ov_vbg = Uuid::from_u128(0x3502_003c);
        patch_fill_overlay_for_project(
            session.project(),
            &mut code,
            var_bg,
            1440.0,
            ov_vbg,
            Some(FillOverlay::new(ov_vbg).with_colour("#ff5500").unwrap()),
            None,
        )
        .expect("overlay on var(--bg)");
        assert!(
            code.css.contains("::before") && code.css.contains("background: var(--bg)"),
            "var(--bg) shorthand must use ::before overlay instead of freezing var(--bg): {}",
            code.css
        );

        let ov_cyc = Uuid::from_u128(0x3502_003d);
        patch_fill_overlay_for_project(
            session.project(),
            &mut code,
            cyc_el,
            1440.0,
            ov_cyc,
            Some(FillOverlay::new(ov_cyc).with_colour("#0055ff").unwrap()),
            None,
        )
        .expect("overlay on cyclic var(--sz)");
        assert!(
            code.css.contains(&format!("desegnos-fill-overlay:{cyc_el}"))
                && code.css.contains("background-size: var(--sz), 12px 12px"),
            "cyclic var(--sz) list must use ::before overlay instead of expanding/freezing: {}",
            code.css
        );
    }

    {
        let heading = Uuid::from_u128(0x3502_0040);
        let box_el = Uuid::from_u128(0x3502_0041);
        let html = format!(
            r#"<main><h1 data-d="{heading}" class="hero-t">Glow</h1><div data-d="{box_el}" class="sh">Box</div></main>"#
        );
        let css = "\
            :root { --shadow: 0 8px 24px rgba(0,0,0,0.35); }\n\
            .hero-t { background-image: linear-gradient(90deg, #ff0066, #00ccff), linear-gradient(180deg, #111111, #222222); background-clip: text, border-box; -webkit-background-clip: text, border-box; -webkit-text-fill-color: transparent; }\n\
            .sh { box-shadow: 0 2px 4px #ff0000, var(--shadow); }"
            .into();
        let (mut session, page, desktop, _phone) = two_layout_session(html, css);

        let shared = SharedPageCode::new(layout_code(&session, page, desktop));
        let mut h_style = CascadeLens::for_project(session.project(), &shared, 1440.0)
            .element_style(heading, &find_layer_style(&session, page, desktop, heading));
        assert!(
            h_style.text_style.color.contains("linear-gradient"),
            "multi-layer background-clip: text, border-box must project text gradient: {}",
            h_style.text_style.color
        );
        h_style.text_style.color = "#445566".into();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: heading,
                    style: Some(h_style),
                    ..Default::default()
                }],
            },
        )
        .expect("switch multi-layer gradient text to solid");
        let after_h = layout_code(&session, page, desktop).css;
        assert!(
            after_h.contains("-webkit-text-fill-color: currentcolor")
                && after_h.contains("linear-gradient(180deg, #111111, #222222)"),
            "solid text color must reset -webkit-text-fill-color and keep border-box gradient: {after_h}"
        );

        let shared_sh = SharedPageCode::new(layout_code(&session, page, desktop));
        let mut sh_style = CascadeLens::for_project(session.project(), &shared_sh, 1440.0)
            .element_style(box_el, &find_layer_style(&session, page, desktop, box_el));
        sh_style.shadow.blur = 18.0;
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: box_el,
                    style: Some(sh_style),
                    ..Default::default()
                }],
            },
        )
        .expect("edit shadow blur alongside var(--shadow)");
        let after_sh = layout_code(&session, page, desktop).css;
        assert!(
            (after_sh.contains("18px") || after_sh.contains("calc(18 *"))
                && after_sh.contains("var(--shadow)"),
            "editing concrete shadow must keep untouched var(--shadow) verbatim: {after_sh}"
        );
    }

    {
        let sel_id = Uuid::from_u128(0x3502_0050);
        let pic_wrap = Uuid::from_u128(0x3502_0051);
        let pic_img = Uuid::from_u128(0x3502_0052);
        let svg_id = Uuid::from_u128(0x3502_0053);
        let html = format!(
            r##"<main>
                <div data-d="{sel_id}" data-d-kind="select"><select><option value="a">Alpha</option><option value="b">Beta</option></select></div>
                <picture data-d="{pic_wrap}"><source srcset="old.webp" type="image/webp"><img src="old.png" srcset="old.png 1x"></picture>
                <picture><source srcset="old2.webp"><img data-d="{pic_img}" src="old2.png" srcset="old2.png 1x"></picture>
                <svg data-d="{svg_id}" viewBox="0 0 24 24"><circle cx="8" cy="12" r="5" fill="#ff0000"/><rect x="14" y="7" width="8" height="10" fill="#0000ff"/></svg>
            </main>"##
        );
        let (mut session, page, desktop, _phone) = two_layout_session(html, String::new());

        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: sel_id,
                    options: Some(vec!["Alpha".into(), "Beta".into(), "gamma-plan".into()]),
                    ..Default::default()
                }],
            },
        )
        .expect("edit wrapped select options");
        let after_sel = layout_code(&session, page, desktop).html;
        assert!(
            after_sel.contains(r#"value="a""#) && after_sel.contains("gamma-plan"),
            "wrapped select edit must keep value=a and add gamma-plan: {after_sel}"
        );

        let png_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2ZkAAAAASUVORK5CYII=";
        for target in [pic_wrap, pic_img] {
            exec(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id: target,
                        picture_data_uri: Some(png_uri.into()),
                        ..Default::default()
                    }],
                },
            )
            .expect("replace picture image");
        }
        let after_pic = layout_code(&session, page, desktop).html;
        assert!(
            !after_pic.contains("<source") && !after_pic.contains("srcset="),
            "replacing picture image must remove stale <source> and srcset: {after_pic}"
        );

        let rev_before = session.project().revision;
        let code_before = layout_code(&session, page, desktop);
        let mut svg_style = find_layer_style(&session, page, desktop, svg_id);
        svg_style.fill = Some("#00aa55".into());
        let res = exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: svg_id,
                    style: Some(svg_style),
                    ..Default::default()
                }],
            },
        );
        assert!(res.is_err(), "multi-tone raw <svg> must refuse single Fill paint");
        assert_eq!(session.project().revision, rev_before);
        assert_eq!(layout_code(&session, page, desktop), code_before);
    }

    {
        let btn = Uuid::from_u128(0x3502_0060);
        let html = format!(r#"<main><button data-d="{btn}">Go</button></main>"#);
        let css = format!(
            "[data-d=\"{btn}\"] {{ --bg: #1a2b3c; background: var(--bg); }}\n\
             [data-d=\"{btn}\"]:hover {{ --bg: #ff00aa; }}"
        );
        let (mut session, page, desktop, _phone) = two_layout_session(html, css);
        let shared = SharedPageCode::new(layout_code(&session, page, desktop));
        let mut st = CascadeLens::for_project(session.project(), &shared, 1440.0)
            .element_style(btn, &find_layer_style(&session, page, desktop, btn));
        st.fill = Some("#008877".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: btn,
                    style: Some(st),
                    ..Default::default()
                }],
            },
        )
        .expect("edit resting fill on hover custom-property element");
        let after = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens = CascadeLens::for_project(session.project(), &after, 1440.0);
        let rest_decls = lens.declarations(btn, CascadeState::Default);
        let hover_decls = lens.declarations(btn, CascadeState::Hover);
        let rest_bg = rest_decls
            .get("background-color")
            .or_else(|| rest_decls.get("background"))
            .expect("resting bg");
        let hover_bg = hover_decls
            .get("background-color")
            .or_else(|| hover_decls.get("background"))
            .expect("hover bg");
        assert!(
            rest_bg.resolved_value.eq_ignore_ascii_case("#008877"),
            "resting bg must be #008877, got {:?}",
            rest_bg
        );
        assert!(
            hover_bg.resolved_value.eq_ignore_ascii_case("#ff00aa"),
            "hover bg must preserve #ff00aa via :not(:hover), got {:?}",
            hover_bg
        );
    }

    {
        let inline_t = Uuid::from_u128(0x3502_0070);
        let linked_btn = Uuid::from_u128(0x3502_0071);
        let ts_id = Uuid::from_u128(0x3502_0072);
        let html = format!(
            r#"<main><p data-d="{inline_t}" style="font-family:var(--text-{ts_id}-font-family);font-size:var(--text-{ts_id}-font-size);font-weight:var(--text-{ts_id}-font-weight);line-height:var(--text-{ts_id}-line-height);letter-spacing:var(--text-{ts_id}-letter-spacing);font-style:var(--text-{ts_id}-font-style);">Copy</p><div data-d="{linked_btn}" class="pressable"><button>Checkout</button></div></main>"#
        );
        let css = ".pressable button { background: linear-gradient(90deg, #112233, #334455); color: #fff; } .pressable button:hover { background: #ff00aa; }".into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        exec(
            &mut session,
            Command::AddTextStyle {
                style: TextStyle {
                    id: ts_id,
                    name: "Serif".into(),
                    font_family: "Times New Roman".into(),
                    size: 20.0,
                    weight: 600,
                    line_height: 1.4,
                    letter_spacing: 0.1,
                    italic: false,
                },
            },
        )
        .unwrap();
        exec(&mut session, Command::RemoveTextStyle { id: ts_id }).expect("detach inline text style");
        let detached_html = layout_code(&session, page, desktop).html;
        assert!(
            !detached_html.contains(&format!("--text-{ts_id}-")),
            "all 6 inline --text-* vars must detach: {detached_html}"
        );
        assert!(
            detached_html.contains("'Times New Roman'") && !detached_html.contains(r#"style="font-family:""#),
            "inline style attribute must remain valid HTML without unescaped double quotes: {detached_html}"
        );

        exec(
            &mut session,
            Command::LinkDocumentLayer {
                page_id: page,
                size_id: desktop,
                id: linked_btn,
                rects: BTreeMap::from([(
                    linked_btn,
                    Rect { x: 20.0, y: 20.0, width: 160.0, height: 48.0 },
                )]),
            },
        )
        .expect("link interactive button");
        let idx = DocumentComponentIndex::for_layout(session.project(), page, desktop).unwrap();
        let def_id = idx.instance(idx.binding(linked_btn).unwrap().instance).unwrap().definition;
        exec(
            &mut session,
            Command::InsertLinkedDocumentInstance {
                page_id: page,
                size_id: phone,
                definition: def_id,
                x: 16.0,
                y: 24.0,
            },
        )
        .expect("place linked button onto Phone");
        let phone_code = layout_code(&session, page, phone);
        assert!(
            phone_code.html.contains("<button") && phone_code.html.contains("Checkout"),
            "Phone linked copy must preserve interactive <button> markup: {}",
            phone_code.html
        );
        assert!(
            phone_code.css.contains(":hover"),
            "Phone linked copy must preserve :hover CSS: {}",
            phone_code.css
        );
    }

    {
        let plan = desegnos_core::plan_css_dot_pattern_edit(
            "var(--pattern), linear-gradient(#eee, #ccc)",
            "radial-gradient(#0055aa 4px, transparent 4px), linear-gradient(#eee, #ccc)",
            "#e11d48",
        );
        assert_eq!(
            plan,
            Some((
                "--pattern".to_owned(),
                "radial-gradient(#e11d48 4px, transparent 4px)".to_owned()
            )),
            "var(--pattern) alongside linear-gradient must target --pattern"
        );
        assert_eq!(
            replace_css_pattern_color("linear-gradient(#eee, #ccc)", "#ff2200"),
            None,
            "plain linear-gradient must never be recoloured by dot pattern edit"
        );
        assert_eq!(
            desegnos_core::plan_css_dot_pattern_edit(
                "var(--pattern)",
                "linear-gradient(#eee, #ccc)",
                "#ff2200"
            ),
            None,
            "non-dot var(--pattern) must be refused cleanly"
        );

        let focus_el = Uuid::from_u128(0x3503_0010);
        let abs_host = Uuid::from_u128(0x3503_0011);
        let dyn_sz = Uuid::from_u128(0x3503_0012);
        let html = format!(
            r#"<main><div data-d="{focus_el}" class="card"></div><div data-d="{abs_host}" class="host"><div class="child"></div></div><div data-d="{dyn_sz}" class="dynsz"></div></main>"#
        );
        let css = "\
            :root { --sizes: 20px 20px, 100% 100%; }\n\
            .card { background: var(--bg, #ffffff); }\n\
            .card:focus-within::before { content: ''; }\n\
            .host { background: var(--bg, #ffffff); }\n\
            .host .child { position: absolute; left: 0; top: 0; width: 20px; height: 20px; }\n\
            .dynsz { background-image: radial-gradient(#0055aa 4px, transparent 4px), linear-gradient(#eee, #ccc); background-size: var(--sizes); }"
            .into();
        let (session, page, desktop, _phone) = two_layout_session(html, css);
        let mut code = layout_code(&session, page, desktop);
        let before_css = code.css.clone();
        let ov_focus = Uuid::from_u128(0x3503_001a);
        assert!(
            patch_fill_overlay_for_project(
                session.project(),
                &mut code,
                focus_el,
                1440.0,
                ov_focus,
                Some(FillOverlay::new(ov_focus).with_colour("#ff0000").unwrap()),
                None,
            )
            .is_err(),
            ".card:focus-within::before must refuse overlay atomically"
        );
        assert_eq!(code.css, before_css);

        let ov_abs = Uuid::from_u128(0x3503_001b);
        assert!(
            patch_fill_overlay_for_project(
                session.project(),
                &mut code,
                abs_host,
                1440.0,
                ov_abs,
                Some(FillOverlay::new(ov_abs).with_colour("#ff0000").unwrap()),
                None,
            )
            .is_err(),
            "static host with position: absolute descendant must refuse ::before overlay atomically"
        );
        assert_eq!(code.css, before_css);

        let ov_dyn = Uuid::from_u128(0x3503_001c);
        patch_fill_overlay_for_project(
            session.project(),
            &mut code,
            dyn_sz,
            1440.0,
            ov_dyn,
            Some(FillOverlay::new(ov_dyn).with_colour("#ff0000").unwrap()),
            None,
        )
        .expect("multi-layer var(--sizes) must route through ::before overlay");
        assert!(
            code.css.contains(&format!("desegnos-fill-overlay:{dyn_sz}"))
                && code.css.contains("background-size: var(--sizes)"),
            "multi-layer var(--sizes) must stay live via ::before overlay: {}",
            code.css
        );

        let gtext = Uuid::from_u128(0x3503_0020);
        let html = format!(r#"<main><h1 data-d="{gtext}" class="gt">Heading</h1></main>"#);
        let css = "\
            .gt { background-color: #f8fafc; background-image: linear-gradient(180deg, #111111, #222222), linear-gradient(90deg, #ff0066, #00ccff); background-clip: border-box, text; -webkit-background-clip: border-box, text; background-size: 100% 100%, auto; background-position: center, 0 0; background-repeat: no-repeat; -webkit-text-fill-color: transparent; }"
            .into();
        let (mut session, page, desktop, _phone) = two_layout_session(html, css);
        let shared = SharedPageCode::new(layout_code(&session, page, desktop));
        let mut st = CascadeLens::for_project(session.project(), &shared, 1440.0)
            .element_style(gtext, &find_layer_style(&session, page, desktop, gtext));
        st.text_style.color = "linear-gradient(90deg, #00aa55, #0055ff)".into();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: gtext,
                    style: Some(st.clone()),
                    ..Default::default()
                }],
            },
        )
        .expect("gradient->gradient text edit");
        let mid_css = layout_code(&session, page, desktop).css;
        assert!(
            mid_css.contains("linear-gradient(180deg, #111111, #222222)")
                && mid_css.contains("linear-gradient(90deg, #00aa55, #0055ff)")
                && mid_css.contains("background-color: #f8fafc")
                && mid_css.contains("background-repeat: no-repeat"),
            "gradient->gradient must keep border-box paint and background settings: {mid_css}"
        );
        st.text_style.color = "#334455".into();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: gtext,
                    style: Some(st),
                    ..Default::default()
                }],
            },
        )
        .expect("gradient->solid text edit");
        let solid_css = layout_code(&session, page, desktop).css;
        assert!(
            solid_css.contains("linear-gradient(180deg, #111111, #222222)")
                && !solid_css.contains("background-image: none")
                && solid_css.contains("background-size: 100% 100%")
                && solid_css.contains("background-position: center")
                && solid_css.contains("background-repeat: no-repeat")
                && solid_css.contains("background-color: #f8fafc"),
            "gradient->solid must preserve border-box paint and background longhands: {solid_css}"
        );

        let uni_svg = Uuid::from_u128(0x3503_0030);
        let html = format!(
            r##"<main><svg data-d="{uni_svg}" viewBox="0 0 24 24"><circle cx="8" cy="12" r="5" fill="#ff0000"/><rect x="14" y="7" width="8" height="10" fill="#ff0000"/></svg></main>"##
        );
        let (mut session, page, desktop, _phone) = two_layout_session(html, String::new());
        let mut svg_style = find_layer_style(&session, page, desktop, uni_svg);
        assert_eq!(
            svg_style.fill.as_deref(),
            Some("#ff0000"),
            "uniform child-painted <svg> must project its uniform fill"
        );
        svg_style.fill = Some("#00aa55".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: uni_svg,
                    style: Some(svg_style),
                    ..Default::default()
                }],
            },
        )
        .expect("uniform child-painted <svg> Fill edit must succeed");
        let after_svg = layout_code(&session, page, desktop);
        assert!(
            after_svg.html.matches(r##"fill="#00aa55""##).count() == 2
                && !after_svg.css.contains("background-color"),
            "uniform SVG Fill edit must patch both children without HTML background-color: html={} css={}",
            after_svg.html,
            after_svg.css
        );

        let child_id = Uuid::from_u128(0x3503_0040);
        let html = format!(r#"<main><div class="parent"><div data-d="{child_id}" class="child">Hi</div></div></main>"#);
        let css = "\
            .parent { --base: #1a2b3c; --hot: #ff00aa; --bg: var(--base); }\n\
            .parent:hover { --bg: var(--hot); }\n\
            .child { background: var(--bg); }"
            .into();
        let (mut session, page, desktop, _phone) = two_layout_session(html, css);
        let shared = SharedPageCode::new(layout_code(&session, page, desktop));
        let mut st = CascadeLens::for_project(session.project(), &shared, 1440.0)
            .element_style(child_id, &find_layer_style(&session, page, desktop, child_id));
        st.fill = Some("#008877".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: child_id,
                    style: Some(st),
                    ..Default::default()
                }],
            },
        )
        .expect("edit resting fill on ancestor-hover custom-property child");
        let after_anc = SharedPageCode::new(layout_code(&session, page, desktop));
        assert!(
            after_anc.css.contains(":not(.parent:hover *)"),
            "ancestor hover custom-property override must guard with :not(.parent:hover *): {}",
            after_anc.css
        );
        let lens = CascadeLens::for_project(session.project(), &after_anc, 1440.0);
        let rest_bg = lens
            .declarations(child_id, CascadeState::Default)
            .get("background-color")
            .cloned()
            .expect("resting bg");
        assert!(
            rest_bg.resolved_value.eq_ignore_ascii_case("#008877"),
            "resting bg must be #008877, got {rest_bg:?}"
        );
        assert!(
            lens.declarations(child_id, CascadeState::Hover)
                .get("background-color")
                .is_none_or(|d| !d.resolved_value.eq_ignore_ascii_case("#008877")),
            "hover state must not be overwritten by #008877"
        );

        let sq_t = Uuid::from_u128(0x3503_0050);
        let grad_card = Uuid::from_u128(0x3503_0051);
        let ts2 = Uuid::from_u128(0x3503_0052);
        let html = format!(
            r#"<main><p data-d="{sq_t}" style='font-family:var(--text-{ts2}-font-family);font-size:var(--text-{ts2}-font-size);'>Single</p><div data-d="{grad_card}" class="gcard">Card</div></main>"#
        );
        let css = ".gcard { background-image: linear-gradient(90deg, #112233, #334455); color: #ffffff; }".into();
        let (mut session, page, desktop, phone) = two_layout_session(html, css);
        exec(
            &mut session,
            Command::AddTextStyle {
                style: TextStyle {
                    id: ts2,
                    name: "SerifSingle".into(),
                    font_family: "Times New Roman".into(),
                    size: 18.0,
                    weight: 400,
                    line_height: 1.4,
                    letter_spacing: 0.0,
                    italic: false,
                },
            },
        )
        .unwrap();
        exec(&mut session, Command::RemoveTextStyle { id: ts2 }).expect("detach single-quoted style");
        let sq_html = layout_code(&session, page, desktop).html;
        assert!(
            sq_html.contains(r#"style='font-family:"Times New Roman""#)
                || sq_html.contains(r#"style='font-family: "Times New Roman""#),
            "single-quoted style attribute must use double-quoted font-family: {sq_html}"
        );

        exec(
            &mut session,
            Command::LinkDocumentLayer {
                page_id: page,
                size_id: desktop,
                id: grad_card,
                rects: BTreeMap::from([(
                    grad_card,
                    Rect { x: 10.0, y: 10.0, width: 160.0, height: 60.0 },
                )]),
            },
        )
        .expect("link gradient card");
        let idx = DocumentComponentIndex::for_layout(session.project(), page, desktop).unwrap();
        let inst_id = idx.binding(grad_card).unwrap().instance;
        let def_id = idx.instance(inst_id).unwrap().definition;
        exec(
            &mut session,
            Command::SetComponentOverrides {
                page_id: page,
                size_id: desktop,
                element_id: grad_card,
                overrides: desegnos_core::ComponentOverrides {
                    fill: Some("#cc0000".into()),
                    ..Default::default()
                },
                picture_data_uri: None,
                slot_id: None,
            },
        )
        .expect("override linked gradient to solid");
        exec(
            &mut session,
            Command::InsertLinkedDocumentInstance {
                page_id: page,
                size_id: phone,
                definition: def_id,
                x: 20.0,
                y: 20.0,
            },
        )
        .expect("insert second linked instance while first is overridden");
        let phone_code = SharedPageCode::new(layout_code(&session, page, phone));
        let phone_inst_id = phone_code
            .layer_index()
            .unwrap()
            .roots()
            .first()
            .copied()
            .expect("phone linked instance");
        let phone_lens = CascadeLens::for_project(session.project(), &phone_code, 390.0);
        let phone_fill = phone_lens
            .element_style(phone_inst_id, &find_layer_style(&session, page, phone, phone_inst_id))
            .fill
            .unwrap_or_default();
        assert!(
            phone_fill.contains("linear-gradient"),
            "second linked instance must resolve master gradient, not first instance's solid override: fill={phone_fill} css={}",
            phone_code.css
        );
        exec(
            &mut session,
            Command::ResetComponentOverrides {
                page_id: page,
                size_id: desktop,
                element_id: grad_card,
            },
        )
        .expect("reset linked gradient override");
        let reset_code = SharedPageCode::new(layout_code(&session, page, desktop));
        let reset_lens = CascadeLens::for_project(session.project(), &reset_code, 1440.0);
        let reset_fill = reset_lens
            .element_style(grad_card, &find_layer_style(&session, page, desktop, grad_card))
            .fill
            .unwrap_or_default();
        assert!(
            reset_fill.contains("linear-gradient"),
            "resetting linked solid override must restore master gradient: fill={reset_fill} css={}",
            reset_code.css
        );

        let a = Uuid::from_u128(0x3503_0060);
        let b = Uuid::from_u128(0x3503_0061);
        let d = Uuid::from_u128(0x3503_0062);
        let e = Uuid::from_u128(0x3503_0063);
        let sec_src = Uuid::from_u128(0x3503_0064);
        let sec_dst = Uuid::from_u128(0x3503_0065);
        let s1 = Uuid::from_u128(0x3503_0066);
        let s2 = Uuid::from_u128(0x3503_0067);
        let ext = Uuid::from_u128(0x3503_0068);
        let g_inner = Uuid::from_u128(0x3503_006a);
        let g_mid = Uuid::from_u128(0x3503_006b);
        let g_outer = Uuid::from_u128(0x3503_006c);
        let g_sec = Uuid::from_u128(0x3503_006d);
        let html = format!(
            r#"<main><div data-d="{a}">A</div><div data-d="{b}">B</div><div data-d="{d}">D</div><div data-d="{e}">E</div><section data-d="{sec_src}"><div data-d="{s1}">S1</div><div data-d="{s2}">S2</div></section><section data-d="{sec_dst}"><div data-d="{ext}">Ext</div></section></main>"#
        );
        let css = format!(
            "[data-d=\"{a}\"],[data-d=\"{b}\"],[data-d=\"{d}\"],[data-d=\"{e}\"],[data-d=\"{s1}\"],[data-d=\"{s2}\"],[data-d=\"{ext}\"] {{ position: absolute; left: 0; top: 0; width: 40px; height: 20px; }}\n\
             [data-d=\"{sec_src}\"],[data-d=\"{sec_dst}\"] {{ position: absolute; left: 0; top: 0; width: 300px; height: 200px; display: block; }}"
        );
        let (mut session, page, desktop, _phone) = two_layout_session(html, css);
        let rr = |x: f64| Rect { x, y: 0.0, width: 40.0, height: 20.0 };
        for (gid, rects) in [
            (g_inner, BTreeMap::from([(a, rr(0.0)), (b, rr(50.0))])),
            (g_mid, BTreeMap::from([(g_inner, rr(0.0)), (d, rr(100.0))])),
            (g_outer, BTreeMap::from([(g_mid, rr(0.0)), (e, rr(150.0))])),
            (g_sec, BTreeMap::from([(s1, rr(0.0)), (s2, rr(50.0))])),
        ] {
            exec(
                &mut session,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: desktop,
                    edit: DocumentStructure::Group {
                        group_id: gid,
                        rects,
                        stack: false,
                    },
                },
            )
            .expect("create logical group");
        }
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::DetachLogicalMembers { members: vec![a, d] },
            },
        )
        .expect("3-level multi-detach must collapse cleanly");
        let groups_3 = logical_groups_of(&session, page, desktop);
        assert!(!groups_3.contains_key(&g_inner) && !groups_3.contains_key(&g_mid));
        assert_eq!(groups_3.get(&g_outer), Some(&vec![b, e]));

        exec(
            &mut session,
            Command::EditBatch {
                commands: vec![
                    Command::StructureDocumentLayers {
                        page_id: page,
                        size_id: desktop,
                        edit: DocumentStructure::Reparent {
                            parent: Some(sec_src),
                            before: vec![s1, s2],
                            next: None,
                            rects: BTreeMap::from([(ext, rr(100.0))]),
                        },
                    },
                    Command::StructureDocumentLayers {
                        page_id: page,
                        size_id: desktop,
                        edit: DocumentStructure::AttachLogicalMembers {
                            group_id: g_sec,
                            members: vec![ext],
                            index: None,
                        },
                    },
                ],
                nudge: false,
            },
        )
        .expect("cross-container drag into logical group must succeed");
        assert_eq!(
            logical_groups_of(&session, page, desktop).get(&g_sec),
            Some(&vec![s1, s2, ext])
        );

        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Reparent {
                    parent: Some(sec_dst),
                    before: vec![],
                    next: None,
                    rects: BTreeMap::from([(
                        sec_src,
                        Rect { x: 10.0, y: 10.0, width: 200.0, height: 120.0 },
                    )]),
                },
            },
        )
        .expect("moving section with internal logical group must keep group intact");
        assert_eq!(
            logical_groups_of(&session, page, desktop).get(&g_sec),
            Some(&vec![s1, s2, ext]),
            "internal logical group must survive moving its parent section"
        );

        let bg_url = "http://127.0.0.1:9999/images/background.png";
        let capture = desegnos_core::WebCapture {
            url: "http://127.0.0.1:9999/index.html".into(),
            route: "/".into(),
            site: "BgSite".into(),
            title: "Home".into(),
            width: 1440.0,
            height: 900.0,
            nodes: vec![desegnos_core::WebNode {
                tag: "section".into(),
                rect: Rect { x: 0.0, y: 0.0, width: 1440.0, height: 600.0 },
                text: Some("Hero".into()),
                src: None,
                poster: None,
                href: None,
                input_type: None,
                placeholder: None,
                value: None,
                alt: None,
                options: vec![],
                attributes: Default::default(),
                styles: desegnos_core::WebStyles {
                    background_image: format!(r#"url("{bg_url}")"#),
                    ..Default::default()
                },
                children: vec![],
            }],
            scripts: vec![],
        };
        let extracted = desegnos_core::web_capture_image_sources(&[capture.clone()]);
        assert_eq!(extracted, vec![bg_url.to_owned()]);
        let png_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let (pic_id, _) = Project::prepare_picture(png_uri, 1440).unwrap();
        let base_proj = Project::new("ImportHost".into(), Viewport { width: 1440, height: 900 }, Appearance::Light).unwrap();
        let (imported, artwork) = desegnos_core::import_website_document(
            &[capture],
            &BTreeMap::from([(bg_url.to_owned(), pic_id)]),
            &base_proj,
        )
        .expect("import website with CSS background-image");
        let mut import_session = Session::new(base_proj).unwrap();
        exec(
            &mut import_session,
            Command::ImportWebsite {
                pages: imported.pages,
                native_artwork: artwork,
                reference: imported.reference,
                pointers: imported.pointers,
                pictures: BTreeMap::from([(pic_id, png_uri.into())]),
                document_source: true,
            },
        )
        .expect("commit ImportWebsite with CSS background-image");
        let imported_css = import_session
            .project()
            .pages
            .last()
            .unwrap()
            .base_size()
            .document_source()
            .unwrap()
            .css
            .clone();
        assert!(
            imported_css.contains(&format!("background-image:url(\"assets/{}.", pic_id.simple())),
            "imported layout CSS must emit assets/ background-image: {imported_css}"
        );
    }
}

#[test]
fn des350_v3_repros_patterns_fills_gradient_svg_states_linked_groups_and_import() {
    use desegnos_core::{
        DocumentPenPaintEdit, ElementPadding,
        extract_css_dot_pattern_color_for_background, extract_css_dot_pattern_color_indexed,
        plan_css_dot_pattern_edit_for_element, update_document_icon_paint,
    };

    {
        let id = Uuid::from_u128(0x3503_0001);
        let html = format!(r#"<main><div data-d="{id}" class="two-dots">Two</div></main>"#);
        let css = ".two-dots { background-image: radial-gradient(#112233 1px, transparent 1px), radial-gradient(#445566 2px, transparent 2px); background-size: 16px 16px; }".to_owned();
        let code = SharedPageCode::new(PageCode { html, css, js: String::new() });
        let lens = CascadeLens::from_shared(&code, 1440.0);
        let bg = lens.get(id, CascadeState::Default, "background-image").unwrap();
        let (picked_idx, picked_col) =
            extract_css_dot_pattern_color_indexed(Some(&bg.raw_value), &bg.resolved_value)
                .expect("indexed dot pattern color");
        assert_eq!(picked_idx, 0);
        assert_eq!(picked_col, "#112233");
        let (prop, next_bg) = plan_css_dot_pattern_edit_for_element(
            &code, id, &bg.raw_value, &bg.resolved_value, "#ff0000",
        )
        .expect("plan dot edit on two-dot stack");
        assert_eq!(prop, "background-image");
        let (after_idx, after_col) =
            extract_css_dot_pattern_color_indexed(Some(&next_bg), &next_bg).expect("after indexed");
        assert_eq!(after_idx, picked_idx);
        assert_eq!(after_col, "#ff0000");
        assert!(next_bg.contains("#445566"), "second dot layer must stay intact: {next_bg}");

        let t_bg = "radial-gradient(#0055aa00 1.5px, transparent 1.5px)";
        assert_eq!(
            extract_css_dot_pattern_color_for_background(t_bg, t_bg).as_deref(),
            Some("#0055aa00"),
            "transparent dot color must remain recognized"
        );
        let (t_prop, next_t_bg) = plan_css_dot_pattern_edit_for_element(
            &code, id, t_bg, t_bg, "#00aa55",
        )
        .expect("recolour transparent dot");
        assert_eq!(t_prop, "background-image");
        assert_eq!(
            extract_css_dot_pattern_color_for_background(&next_t_bg, &next_t_bg).as_deref(),
            Some("#00aa55")
        );

        let parent = Uuid::from_u128(0x3503_0002);
        let child = Uuid::from_u128(0x3503_0003);
        let html_p = format!(
            r#"<main><section data-d="{parent}" class="grid"><div data-d="{child}" data-d-locked="true" class="badge">Locked</div></section></main>"#
        );
        let css_p = r#"
:root { --pattern: #223344; }
.grid { background-image: radial-gradient(var(--pattern) 1px, transparent 1px); background-size: 20px 20px; }
.badge { color: var(--pattern); }
"#
        .to_owned();
        let code_p = SharedPageCode::new(PageCode { html: html_p, css: css_p, js: String::new() });
        let lens_p = CascadeLens::from_shared(&code_p, 1440.0);
        let bg_p = lens_p.get(parent, CascadeState::Default, "background-image").unwrap();
        let (prop_p, _) = plan_css_dot_pattern_edit_for_element(
            &code_p, parent, &bg_p.raw_value, &bg_p.resolved_value, "#cc1122",
        )
        .expect("localize dot edit when descendant uses --pattern");
        assert_eq!(
            prop_p, "background-image",
            "must localize onto parent background-image instead of mutating shared --pattern"
        );
    }

    {
        let (mut session, page, desktop, phone) = two_layout_session(
            format!(
                r#"<main>
<style>.instyle-abs {{ position: absolute; inset: 0; }}</style>
<div data-d="{a}" class="has-after">After</div>
<div data-d="{b}" class="neg-parent"><div data-d="{b_child}" class="neg-z">Neg</div></div>
<div data-d="{c}" class="style-parent"><div data-d="{c_child}" class="instyle-abs">Abs</div></div>
<div data-d="{d}" class="forced-static">Static</div>
<div data-d="{e}" class="var-bg">Inline</div>
<div data-d="{f}" class="wrap-btn"><button>Go</button></div>
<input data-d="{g}" class="replaced-in" value="Hi" />
</main>"#,
                a = Uuid::from_u128(0x3503_0101),
                b = Uuid::from_u128(0x3503_0102),
                b_child = Uuid::from_u128(0x3503_0103),
                c = Uuid::from_u128(0x3503_0104),
                c_child = Uuid::from_u128(0x3503_0105),
                d = Uuid::from_u128(0x3503_0106),
                e = Uuid::from_u128(0x3503_0107),
                f = Uuid::from_u128(0x3503_0108),
                g = Uuid::from_u128(0x3503_0109),
            ),
            r#"
:root { --card-bg: linear-gradient(135deg, #111111, #333333); }
.has-after { background: var(--card-bg); }
.has-after::after { content: ""; position: absolute; inset: 0; }
.neg-parent { background: var(--card-bg); }
.neg-z { position: relative; z-index: -1; }
.style-parent { background: var(--card-bg); }
.forced-static { background: var(--card-bg); position: static !important; }
.var-bg { background-color: #112233; width: 240px; height: 120px; }
.wrap-btn > button { background: var(--card-bg); padding: 12px 24px; }
.replaced-in { background: var(--card-bg); }
"#
            .to_owned(),
        );
        let a = Uuid::from_u128(0x3503_0101);
        let b = Uuid::from_u128(0x3503_0102);
        let c = Uuid::from_u128(0x3503_0104);
        let d = Uuid::from_u128(0x3503_0106);
        let e = Uuid::from_u128(0x3503_0107);
        let f = Uuid::from_u128(0x3503_0108);
        let g = Uuid::from_u128(0x3503_0109);
        let before_code = layout_code(&session, page, desktop);
        let ov_id = Uuid::from_u128(0x3503_01aa);
        let overlay = FillOverlay {
            id: ov_id,
            paint: "linear-gradient(#00ff88, #00ff88)".into(),
            alpha: 0.4,
        };

        for (label, target) in [
            ("::after absolute", a),
            ("negative z-index child", b),
            ("<style> absolute descendant", c),
            ("position: static !important", d),
            ("replaced <input>", g),
        ] {
            let mut attempt = before_code.clone();
            let res = patch_fill_overlay_for_project(
                session.project(),
                &mut attempt,
                target,
                1440.0,
                ov_id,
                Some(overlay.clone()),
                None,
            );
            assert!(res.is_err(), "pseudo fill overlay must refuse on {label}");
            assert_eq!(attempt, before_code, "refusal on {label} must leave PageCode untouched");
        }

        let mut wrapped_code = before_code.clone();
        patch_fill_overlay_for_project(
            session.project(),
            &mut wrapped_code,
            f,
            1440.0,
            ov_id,
            Some(overlay.clone()),
            None,
        )
        .expect("wrapped button pseudo fill overlay");
        assert!(
            wrapped_code.css.contains(&format!(r#"[data-d="{f}"] > :is(button, a):only-child"#)),
            "wrapped button pseudo overlay must target inner button: {}",
            wrapped_code.css
        );

        let mut with_inline = before_code.clone();
        let inline_ov = FillOverlay {
            id: ov_id,
            paint: "linear-gradient(#ffaa00, #ffaa00)".into(),
            alpha: 0.5,
        };
        patch_fill_overlay_for_project(
            session.project(),
            &mut with_inline,
            e,
            1440.0,
            ov_id,
            Some(inline_ov),
            None,
        )
        .expect("inline fill stack overlay");
        assert!(with_inline.css.contains(&format!("desegnos-fill-stack:{e}")));
        let mut stripped = with_inline.clone();
        patch_fill_overlay_for_project(
            session.project(),
            &mut stripped,
            e,
            1440.0,
            ov_id,
            None,
            None,
        )
        .expect("remove last inline fill overlay");
        assert!(
            !stripped.css.contains(&format!("desegnos-fill-stack:{e}"))
                && !stripped.css.contains("--desegnos-fill-base-"),
            "removing last inline overlay must leave zero stale stack rules: {}",
            stripped.css
        );

        exec(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code: with_inline,
            },
        )
        .unwrap();
        let bundle = session
            .project()
            .capture_authored_copy(&[(page, desktop, e)])
            .unwrap()
            .unwrap();
        let (cmds, pasted) = session
            .project()
            .plan_authored_paste(&bundle, page, desktop, None, 20.0)
            .unwrap();
        for cmd in cmds {
            exec(&mut session, cmd).unwrap();
        }
        let dup_id = pasted[0];
        let dup_css = layout_code(&session, page, desktop).css;
        assert!(
            dup_css.contains(&format!("desegnos-fill-stack:{dup_id}")),
            "duplicated element must remap inline fill stack marker: {dup_css}"
        );
        let _ = phone;
    }

    {
        let h_brown = Uuid::from_u128(0x3503_0201);
        let h_cyc = Uuid::from_u128(0x3503_0202);
        let h_var = Uuid::from_u128(0x3503_0203);
        let sh_id = Uuid::from_u128(0x3503_0204);
        let fx_id = Uuid::from_u128(0x3503_0205);
        let pad_id = Uuid::from_u128(0x3503_0206);
        let (mut session, page, desktop, phone) = two_layout_session(
            format!(
                r#"<main>
<h1 data-d="{h_brown}" class="brown">Brown</h1>
<h2 data-d="{h_cyc}" class="cyc">Cyclic</h2>
<h3 data-d="{h_var}" class="vargrad">VarGrad</h3>
<div data-d="{sh_id}" class="sh">Shadow</div>
<div data-d="{fx_id}" class="fx">Glass</div>
<div data-d="{pad_id}" class="lpad">Logical</div>
</main>"#
            ),
            r#"
:root {
  --layers: linear-gradient(90deg, #ff0000, #0000ff), linear-gradient(#111111, #222222);
  --shadow: 0 4px 12px rgba(0, 0, 0, 0.25);
  --fx: blur(10px) saturate(140%);
}
.brown { color: #ffffff; background-color: #6b3e26; }
.cyc {
  color: #ffffff;
  background-image: linear-gradient(#111, #222), linear-gradient(#333, #444), linear-gradient(#555, #666);
  background-size: 10px 10px, 20px 20px;
}
.vargrad {
  background-image: var(--layers);
  background-clip: text, border-box;
  -webkit-background-clip: text, border-box;
  color: transparent;
  -webkit-text-fill-color: transparent;
}
.sh { box-shadow: var(--shadow), 0 1px 2px #000000; }
.fx { backdrop-filter: var(--fx); }
.lpad { padding-inline: 24px; padding-block: 10px; }
"#
            .to_owned(),
        );
        let before_phone = layout_code(&session, page, phone);

        let mut st = find_layer_style(&session, page, desktop, h_brown);
        assert_eq!(st.fill.as_deref(), Some("#6b3e26"));
        st.text_style.color = "linear-gradient(90deg, #ff0000, #00ff00)".into();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: h_brown,
                    size_id: Some(desktop),
                    style: Some(st),
                    ..Default::default()
                }],
            },
        )
        .expect("solid->gradient text on brown box");
        let after_brown = find_layer_style(&session, page, desktop, h_brown);
        assert_eq!(
            after_brown.fill.as_deref(),
            Some("#6b3e26"),
            "brown box background-color must remain visible when applying gradient text"
        );
        assert!(
            after_brown.text_style.color.contains("linear-gradient"),
            "text gradient must read back: {}",
            after_brown.text_style.color
        );
        let mut st2 = after_brown.clone();
        st2.fill = Some("#114488".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: h_brown,
                    size_id: Some(desktop),
                    style: Some(st2),
                    ..Default::default()
                }],
            },
        )
        .expect("independent box fill edit on gradient text");
        let after_box_edit = find_layer_style(&session, page, desktop, h_brown);
        assert_eq!(after_box_edit.fill.as_deref(), Some("#114488"));
        assert!(
            after_box_edit.text_style.color.contains("linear-gradient"),
            "gradient text must survive box fill edit"
        );

        let mut cyc_st = find_layer_style(&session, page, desktop, h_cyc);
        cyc_st.text_style.color = "linear-gradient(90deg, #ffaa00, #aa00ff)".into();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: h_cyc,
                    size_id: Some(desktop),
                    style: Some(cyc_st),
                    ..Default::default()
                }],
            },
        )
        .expect("cyclic background-size gradient text");
        let cyc_code = SharedPageCode::new(layout_code(&session, page, desktop));
        let cyc_size = CascadeLens::from_shared(&cyc_code, 1440.0)
            .get(h_cyc, CascadeState::Default, "background-size")
            .unwrap()
            .resolved_value;
        assert_eq!(
            cyc_size.split(',').count(),
            4,
            "cyclic 2-entry background-size must expand to 1 + 3 = 4 entries: {cyc_size}"
        );

        let before_vg_rev = session.project().revision;
        let before_vg_css = layout_code(&session, page, desktop).css;
        let mut vg_st = find_layer_style(&session, page, desktop, h_var);
        vg_st.text_style.color = "#223344".into();
        let vg_res = exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: h_var,
                    size_id: Some(desktop),
                    style: Some(vg_st),
                    ..Default::default()
                }],
            },
        );
        assert!(vg_res.is_err(), "whole-list var(--layers) split must refuse atomically");
        assert_eq!(session.project().revision, before_vg_rev);
        assert_eq!(layout_code(&session, page, desktop).css, before_vg_css);

        let mut sh_st = find_layer_style(&session, page, desktop, sh_id);
        sh_st.shadows.push(ElementShadow {
            x: 0.0,
            y: 8.0,
            blur: 16.0,
            spread: 0.0,
            inset: false,
            color: Some("#ff0000".into()),
            color_style: None,
        });
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: sh_id,
                    size_id: Some(desktop),
                    style: Some(sh_st),
                    ..Default::default()
                }],
            },
        )
        .expect("add shadow preserving var(--shadow)");
        let sh_code = SharedPageCode::new(layout_code(&session, page, desktop));
        let sh_decl = CascadeLens::from_shared(&sh_code, 1440.0)
            .get(sh_id, CascadeState::Default, "box-shadow")
            .unwrap();
        assert!(
            sh_decl.raw_value.contains("var(--shadow)"),
            "var(--shadow) must be preserved when adding a shadow: {}",
            sh_decl.raw_value
        );

        let before_fx_rev = session.project().revision;
        let before_fx_css = layout_code(&session, page, desktop).css;
        let mut fx_st = find_layer_style(&session, page, desktop, fx_id);
        fx_st.backdrop_blur = 0.0;
        let fx_res = exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: fx_id,
                    size_id: Some(desktop),
                    style: Some(fx_st),
                    ..Default::default()
                }],
            },
        );
        assert!(fx_res.is_err(), "whole-list backdrop-filter var(--fx) must refuse atomically");
        assert_eq!(session.project().revision, before_fx_rev);
        assert_eq!(layout_code(&session, page, desktop).css, before_fx_css);

        let mut pad_st = find_layer_style(&session, page, desktop, pad_id);
        assert_eq!(
            pad_st.padding,
            Some(ElementPadding { top: 10.0, right: 24.0, bottom: 10.0, left: 24.0 }),
            "logical padding-inline/block must read back cleanly"
        );
        pad_st.padding = Some(ElementPadding { top: 32.0, right: 24.0, bottom: 10.0, left: 24.0 });
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: pad_id,
                    size_id: Some(desktop),
                    style: Some(pad_st),
                    ..Default::default()
                }],
            },
        )
        .expect("single-side Top padding edit");
        let pad_after = find_layer_style(&session, page, desktop, pad_id);
        assert_eq!(
            pad_after.padding,
            Some(ElementPadding { top: 32.0, right: 24.0, bottom: 10.0, left: 24.0 })
        );
        assert_eq!(layout_code(&session, page, phone), before_phone);
    }

    {
        let svg_mix = Uuid::from_u128(0x3503_0301);
        let svg_css = Uuid::from_u128(0x3503_0302);
        let svg_none = Uuid::from_u128(0x3503_0303);
        let svg_cc = Uuid::from_u128(0x3503_0304);
        let cls_el = Uuid::from_u128(0x3503_0305);
        let pic_el = Uuid::from_u128(0x3503_0306);
        let code = PageCode {
            html: format!(
                r##"<main>
<svg data-d="{svg_mix}" style="color:#112233"><circle fill="currentColor" r="5"/><rect fill="#ff0000" width="4" height="4"/></svg>
<svg data-d="{svg_css}" class="ic"><circle r="5"/><rect width="4" height="4"/></svg>
<svg data-d="{svg_none}"><circle fill="#ff0000" r="5"/><rect fill="#ff0000" width="4" height="4"/></svg>
<svg data-d="{svg_cc}" style="color:#0077cc"><circle fill="currentColor" r="5"/></svg>
<ul data-d="{cls_el}" class="styled-list"><li>One</li></ul>
<picture data-d="{pic_el}"><source srcset="hero.avif" type="image/avif"/><img src="hero.png" alt="Hero"/></picture>
</main>"##
            ),
            css: r#"
.ic circle, .ic rect { fill: #ff0000; }
.styled-list { position: absolute; text-transform: uppercase; text-shadow: 0 2px 4px #000; list-style: square inside; clip-path: inset(10px); }
"#
            .to_owned(),
            js: String::new(),
        };
        let shared = SharedPageCode::new(code.clone());
        assert!(
            update_document_icon_paint(&shared, svg_mix, DocumentPenPaintEdit::Fill(Some("#00ff00"))).is_err(),
            "mixed explicit + currentColor SVG must refuse"
        );
        let css_after = update_document_icon_paint(&shared, svg_css, DocumentPenPaintEdit::Fill(Some("#00ff00")))
            .expect("CSS-uniform SVG fill edit");
        assert!(css_after.css.contains("#00ff00"));
        let none_after = update_document_icon_paint(&shared, svg_none, DocumentPenPaintEdit::Fill(None))
            .expect("uniform child SVG -> None");
        let green_after = update_document_icon_paint(
            &SharedPageCode::new(none_after),
            svg_none,
            DocumentPenPaintEdit::Fill(Some("#00aa00")),
        )
        .expect("uniform child SVG None -> green");
        assert!(
            green_after.html.contains("#00aa00") || green_after.css.contains("#00aa00"),
            "red -> None -> green must restore green paint"
        );
        let cc_after = update_document_icon_paint(&shared, svg_cc, DocumentPenPaintEdit::Fill(Some("#aa00aa")))
            .expect("uniform currentColor SVG edit");
        assert!(cc_after.html.contains("#aa00aa") || cc_after.css.contains("#aa00aa"));

        let mut neutral_code = code.clone();
        CascadeWriter::apply_inspector_declarations(
            &mut neutral_code,
            cls_el,
            1440.0,
            BTreeMap::from([
                ("position".into(), None),
                ("text-transform".into(), None),
                ("text-shadow".into(), None),
                ("list-style-type".into(), None),
                ("clip-path".into(), None),
            ]),
        )
        .expect("apply class-backed neutral resets");
        let neutral_lens = CascadeLens::new(&neutral_code.html, &neutral_code.css, 1440.0);
        assert_eq!(neutral_lens.get(cls_el, CascadeState::Default, "position").unwrap().resolved_value, "static");
        assert_eq!(neutral_lens.get(cls_el, CascadeState::Default, "text-transform").unwrap().resolved_value, "none");
        assert_eq!(neutral_lens.get(cls_el, CascadeState::Default, "text-shadow").unwrap().resolved_value, "none");
        assert_eq!(neutral_lens.get(cls_el, CascadeState::Default, "list-style-type").unwrap().resolved_value, "none");
        assert_eq!(neutral_lens.get(cls_el, CascadeState::Default, "clip-path").unwrap().resolved_value, "none");

        let (session, page, desktop, _) = two_layout_session(code.html.clone(), code.css.clone());
        let els = editor_layout_elements(session.project(), session.project().page(page).unwrap(), desktop);
        let pic_layer = els.iter().find(|el| el.id == pic_el).expect("<picture> layer");
        assert_eq!(pic_layer.kind, ElementKind::Image);
        let mut pic_code = code.clone();
        CascadeWriter::apply_inspector_declarations(
            &mut pic_code,
            pic_el,
            1440.0,
            BTreeMap::from([("object-fit".into(), Some("contain".into()))]),
        )
        .expect("apply object-fit on <picture>");
        assert!(
            pic_code.css.contains(&format!(r#"[data-d="{pic_el}"] > img"#)),
            "object-fit on <picture> must route to inner <img>: {}",
            pic_code.css
        );
    }

    {
        let fw_child = Uuid::from_u128(0x3503_0401);
        let sh_child = Uuid::from_u128(0x3503_0402);
        let desc_child = Uuid::from_u128(0x3503_0403);
        let wrap_btn = Uuid::from_u128(0x3503_0404);
        let adj_el = Uuid::from_u128(0x3503_0405);
        let rm_var = Uuid::from_u128(0x3503_0406);
        let html = format!(
            r#"<main>
<div class="pfw"><div data-d="{fw_child}" class="fwc">FW</div></div>
<div class="psh"><div data-d="{sh_child}" class="shc" style="--bg:#aabbcc">SH</div></div>
<div class="pdesc"><div data-d="{desc_child}" class="dc">DC</div></div>
<div data-d="{wrap_btn}" class="wbtn"><button>WB</button></div>
<input type="checkbox" class="trig"/><div data-d="{adj_el}" class="adj">ADJ</div>
<div data-d="{rm_var}" class="rmvar">RM</div>
</main>"#
        );
        let css = r#"
.pfw { --bg: #111111; }
.pfw:focus-within { --bg: #222222; }
.fwc { background-color: var(--bg); }
.psh { --bg: #111111; }
.psh:hover { --bg: #333333; }
.shc { background-color: var(--bg); }
.pdesc .dc { background-color: #111111; }
.pdesc:hover .dc { background-color: #444444; }
.wbtn button { background-color: #111111; }
.wbtn:hover button { background-color: #555555; }
.adj { background-color: #111111; }
.trig:checked + .adj { background-color: #666666; }
.rmvar { --bg: #111111; --hover-bg: #777777; background-color: var(--bg); }
.rmvar:hover { --bg: var(--hover-bg); }
"#
        .to_owned();

        for (label, target, expect_not) in [
            ("ancestor :focus-within", fw_child, ":not(.pfw:focus-within *)"),
            ("combinator .pdesc:hover .dc", desc_child, ":not(.pdesc:hover .dc)"),
            ("wrapped .wbtn:hover button", wrap_btn, ":not(.wbtn:hover button)"),
            ("sibling .trig:checked + .adj", adj_el, ":not(.trig:checked + .adj)"),
        ] {
            let mut c = PageCode { html: html.clone(), css: css.clone(), js: String::new() };
            CascadeWriter::apply_inspector_declarations(
                &mut c,
                target,
                1440.0,
                BTreeMap::from([("background-color".into(), Some("#0099ff".into()))]),
            )
            .unwrap_or_else(|e| panic!("{label} edit must verify: {e}"));
            assert!(
                c.css.contains(expect_not),
                "{label} must preserve interactive state via {expect_not}: {}",
                c.css
            );
        }
        let mut c_sh = PageCode { html: html.clone(), css: css.clone(), js: String::new() };
        CascadeWriter::apply_inspector_declarations(
            &mut c_sh,
            sh_child,
            1440.0,
            BTreeMap::from([("background-color".into(), Some("#0099ff".into()))]),
        )
        .expect("shadowed local --bg edit");
        assert!(
            !c_sh.css.contains(":not(.psh:hover"),
            "shadowed local --bg must not falsely negate ancestor .psh:hover: {}",
            c_sh.css
        );
        let mut c_rm = PageCode { html: html.clone(), css: css.clone(), js: String::new() };
        CascadeWriter::remove_document_state_property(
            &mut c_rm,
            rm_var,
            1440.0,
            CascadeState::Hover,
            "background-color",
            None,
        )
        .expect("remove hover on var-driven state");
        let rm_lens = CascadeLens::new(&c_rm.html, &c_rm.css, 1440.0);
        assert!(
            rm_lens
                .get(rm_var, CascadeState::Hover, "background-color")
                .is_none_or(|d| d.resolved_value == "#111111"),
            "hover must clear or resolve back to resting value after Remove Hover"
        );
        assert_eq!(
            rm_lens.get(rm_var, CascadeState::Default, "background-color").unwrap().resolved_value,
            "#111111",
            "resting background-color must remain intact after Remove Hover"
        );
    }

    {
        let alt_id = Uuid::from_u128(0x3503_0501);
        let prim_id = Uuid::from_u128(0x3503_0502);
        let grp_a = Uuid::from_u128(0x3503_0503);
        let grp_b = Uuid::from_u128(0x3503_0504);
        let grp_id = Uuid::from_u128(0x3503_0505);
        let (mut session, page, desktop, phone) = two_layout_session(
            format!(
                r#"<main>
<div data-d="{alt_id}" class="alt-wrap"><button>Alternate</button></div>
<div data-d="{prim_id}" class="cta-wrap"><button>Checkout</button></div>
<div data-d="{grp_a}" class="ga">A</div>
<div data-d="{grp_b}" class="gb">B</div>
</main>"#
            ),
            r#"
:root { --accent: #0055ff; }
.alt-wrap button { background-color: #00aa44; color: #ffffff; }
.cta-wrap button { background-color: var(--accent); color: #ffffff; }
.cta-wrap:hover button { background-color: #0033aa; }
.ga { position: absolute; left: 10px; top: 10px; width: 60px; height: 40px; }
.gb { position: absolute; left: 90px; top: 10px; width: 60px; height: 40px; }
"#
            .to_owned(),
        );
        exec(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: phone,
                code: PageCode {
                    html: "<main></main>".into(),
                    css: ":root { --accent: #ff0000; }\n".into(),
                    js: String::new(),
                },
            },
        )
        .unwrap();

        let rect_map = BTreeMap::from([
            (alt_id, Rect { x: 0.0, y: 0.0, width: 120.0, height: 44.0 }),
            (prim_id, Rect { x: 160.0, y: 0.0, width: 120.0, height: 44.0 }),
        ]);
        exec(
            &mut session,
            Command::LinkDocumentLayers {
                page_id: page,
                size_id: desktop,
                source_id: prim_id,
                ids: vec![alt_id, prim_id],
                rects: rect_map,
            },
        )
        .expect("multi-link with prim_id as source");
        let def_id = DocumentComponentIndex::for_layout(session.project(), page, desktop)
            .unwrap()
            .instance(prim_id)
            .unwrap()
            .definition;

        exec(
            &mut session,
            Command::InsertLinkedDocumentInstance {
                page_id: page,
                size_id: phone,
                definition: def_id,
                x: 20.0,
                y: 20.0,
            },
        )
        .expect("place copy on Phone");
        let phone_code = layout_code(&session, page, phone);
        assert!(phone_code.html.contains("Checkout"), "must clone Primary, not Alternate: {}", phone_code.html);
        assert!(
            phone_code.css.contains(":scope:is(.cta-wrap) button")
                && phone_code.css.contains(":scope:is(.cta-wrap:hover) button"),
            "combinator selectors must anchor :scope onto leading compound: {}",
            phone_code.css
        );
        assert!(
            phone_code.css.contains("--accent: #0055ff")
                && phone_code.css.contains(":root { --accent: #ff0000; }"),
            "Phone must inherit Desktop --accent on pasted root while preserving Phone :root: {}",
            phone_code.css
        );

        let phone_inst = DocumentComponentIndex::for_layout(session.project(), page, phone)
            .unwrap()
            .instances()
            .next()
            .unwrap()
            .id;
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: phone_inst,
                    size_id: Some(phone),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let before_rev = session.project().revision;
        assert!(
            exec(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id: prim_id,
                        size_id: Some(desktop),
                        text: Some("Buy Now".into()),
                        ..Default::default()
                    }],
                },
            )
            .is_err(),
            "locked Phone instance must block shared edit on Desktop"
        );
        assert_eq!(session.project().revision, before_rev);
        assert!(
            exec(
                &mut session,
                Command::SetComponentOverrides {
                    page_id: page,
                    size_id: phone,
                    element_id: phone_inst,
                    overrides: Default::default(),
                    picture_data_uri: None,
                    slot_id: None,
                },
            )
            .is_err(),
            "locked Phone instance must refuse direct overrides"
        );
        assert!(
            exec(
                &mut session,
                Command::UnlinkLayoutLayers {
                    page_id: page,
                    size_id: phone,
                    ids: vec![phone_inst],
                },
            )
            .is_err(),
            "locked Phone instance must refuse unlink"
        );

        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: phone_inst,
                    size_id: Some(phone),
                    locked: Some(false),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        exec(&mut session, Command::RemoveElements { page_id: page, ids: vec![phone_inst] }).unwrap();
        exec(&mut session, Command::RemoveElements { page_id: page, ids: vec![alt_id, prim_id] }).unwrap();
        exec(
            &mut session,
            Command::InsertLinkedDocumentInstance {
                page_id: page,
                size_id: phone,
                definition: def_id,
                x: 20.0,
                y: 20.0,
            },
        )
        .expect("place copy with 0 live instances from canonical component_source");
        let zero_html = layout_code(&session, page, phone).html;
        assert!(zero_html.contains("<button>Checkout</button>"), "0-instance copy must restore <button>: {zero_html}");

        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: grp_id,
                    rects: BTreeMap::from([
                        (grp_a, Rect { x: 10.0, y: 10.0, width: 60.0, height: 40.0 }),
                        (grp_b, Rect { x: 90.0, y: 10.0, width: 60.0, height: 40.0 }),
                    ]),
                    stack: false,
                },
            },
        )
        .expect("create logical group");
        let pre_link_code = layout_code(&session, page, desktop);
        exec(
            &mut session,
            Command::LinkDocumentLayers {
                page_id: page,
                size_id: desktop,
                source_id: grp_id,
                ids: vec![grp_id],
                rects: BTreeMap::from([
                    (grp_id, Rect { x: 10.0, y: 10.0, width: 140.0, height: 40.0 }),
                    (grp_a, Rect { x: 10.0, y: 10.0, width: 60.0, height: 40.0 }),
                    (grp_b, Rect { x: 90.0, y: 10.0, width: 60.0, height: 40.0 }),
                ]),
            },
        )
        .expect("link logical group");
        assert!(
            DocumentComponentIndex::for_layout(session.project(), page, desktop)
                .unwrap()
                .instance(grp_id)
                .is_some(),
            "linked logical group must become a real component instance"
        );
        session.undo().unwrap();
        assert_eq!(layout_code(&session, page, desktop), pre_link_code);
    }

    {
        let flex_id = Uuid::from_u128(0x3503_0601);
        let in_a = Uuid::from_u128(0x3503_0602);
        let in_b = Uuid::from_u128(0x3503_0603);
        let out_a = Uuid::from_u128(0x3503_0604);
        let out_b = Uuid::from_u128(0x3503_0605);
        let lg_id = Uuid::from_u128(0x3503_0606);
        let stack_id = Uuid::from_u128(0x3503_0607);
        let (mut session, page, desktop, _) = two_layout_session(
            format!(
                r#"<main>
<div data-d="{flex_id}" class="col"><div data-d="{in_a}" class="item">1</div><div data-d="{in_b}" class="item">2</div></div>
<div data-d="{out_a}" class="abs1">A</div>
<div data-d="{out_b}" class="abs2">B</div>
</main>"#
            ),
            r#"
.col { display: flex; flex-direction: column; gap: 12px; width: 300px; }
.item { width: 120px; height: 40px; }
.abs1 { position: absolute; left: 400px; top: 10px; width: 60px; height: 30px; }
.abs2 { position: absolute; left: 480px; top: 10px; width: 60px; height: 30px; }
"#
            .to_owned(),
        );
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: lg_id,
                    rects: BTreeMap::from([
                        (out_a, Rect { x: 400.0, y: 10.0, width: 60.0, height: 30.0 }),
                        (out_b, Rect { x: 480.0, y: 10.0, width: 60.0, height: 30.0 }),
                    ]),
                    stack: false,
                },
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Reparent {
                    parent: Some(flex_id),
                    before: vec![in_a, in_b],
                    next: None,
                    rects: BTreeMap::from([
                        (out_a, Rect { x: 0.0, y: 0.0, width: 60.0, height: 30.0 }),
                        (out_b, Rect { x: 0.0, y: 0.0, width: 60.0, height: 30.0 }),
                    ]),
                },
            },
        )
        .expect("reparent whole logical group into flex container");
        let after_reparent = session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .code()
            .unwrap()
            .clone();
        assert_eq!(
            after_reparent.logical_groups().get(&lg_id).map(Vec::as_slice),
            Some([out_a, out_b].as_slice()),
            "whole moved logical group must remain intact inside flex container"
        );
        let idx = after_reparent.layer_index().unwrap();
        assert_eq!(idx.get(lg_id).unwrap().parent, Some(flex_id));

        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: stack_id,
                    rects: BTreeMap::from([(in_a, Rect { x: 0.0, y: 0.0, width: 120.0, height: 40.0 })]),
                    stack: true,
                },
            },
        )
        .expect("wrap in-flow child in Stack");
        let after_wrap = SharedPageCode::new(layout_code(&session, page, desktop));
        let wrap_lens = CascadeLens::from_shared(&after_wrap, 1440.0);
        let pos = wrap_lens.get(stack_id, CascadeState::Default, "position");
        assert!(
            pos.as_ref().is_none_or(|d| d.resolved_value != "absolute"),
            "in-flow Wrap in Stack wrapper must not become position:absolute: {pos:?}"
        );
        let flex_val = wrap_lens.get(stack_id, CascadeState::Default, "flex").unwrap().resolved_value;
        assert!(
            matches!(flex_val.as_str(), "0 1 auto" | "0 auto" | "initial"),
            "in-flow Stack wrapper must preserve default flex shrink (0 1 auto / 0 auto), got {flex_val}"
        );
    }

    {
        let u1 = "http://127.0.0.1:4321/assets/one.png";
        let u2 = "http://127.0.0.1:4321/assets/two.png";
        let u_btn = "http://127.0.0.1:4321/assets/btn.png";
        let u_svg = "http://127.0.0.1:4321/assets/mark.svg";
        let png_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let svg_uri = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxMCIgaGVpZ2h0PSIxMCI+PHJlY3Qgd2lkdGg9IjEwIiBoZWlnaHQ9IjEwIiBmaWxsPSJyZWQiLz48L3N2Zz4=";
        let (p1, _) = Project::prepare_picture(png_uri, 1440).unwrap();
        let (p2, _) = Project::prepare_picture(png_uri, 1440).unwrap();
        let (p_btn, _) = Project::prepare_picture(png_uri, 1440).unwrap();
        let (p_svg, _) = Project::prepare_picture(svg_uri, 1440).unwrap();
        let capture = desegnos_core::WebCapture {
            url: "http://127.0.0.1:4321/tok/index.html".into(),
            site: "fidelity".into(),
            route: "/".into(),
            title: "Fidelity".into(),
            width: 1440.0,
            height: 900.0,
            nodes: vec![desegnos_core::WebNode {
                tag: "html".into(),
                rect: Rect { x: 0.0, y: 0.0, width: 1440.0, height: 900.0 },
                text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                options: vec![], attributes: Default::default(), styles: Default::default(),
                children: vec![desegnos_core::WebNode {
                    tag: "body".into(),
                    rect: Rect { x: 0.0, y: 0.0, width: 1440.0, height: 900.0 },
                    text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                    options: vec![], attributes: Default::default(),
                    styles: desegnos_core::WebStyles {
                        background: "rgb(0, 255, 255)".into(),
                        ..Default::default()
                    },
                    children: vec![
                        desegnos_core::WebNode {
                            tag: "section".into(),
                            rect: Rect { x: 0.0, y: 0.0, width: 600.0, height: 300.0 },
                            text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                            options: vec![], attributes: Default::default(),
                            styles: desegnos_core::WebStyles {
                                background_image: format!(r#"linear-gradient(180deg, rgba(0, 0, 0, 0.2), rgba(0, 0, 0, 0.6)), url("{u1}"), url("{u2}")"#),
                                background_size: "auto, contain, 32px 32px".into(),
                                background_repeat: "no-repeat, repeat-x, no-repeat".into(),
                                background_position: "0% 0%, left top, right bottom".into(),
                                ..Default::default()
                            },
                            children: vec![],
                        },
                        desegnos_core::WebNode {
                            tag: "button".into(),
                            rect: Rect { x: 0.0, y: 320.0, width: 160.0, height: 48.0 },
                            text: Some("Go".into()), src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                            options: vec![], attributes: Default::default(),
                            styles: desegnos_core::WebStyles {
                                background_image: format!(r#"url("{u_btn}")"#),
                                background_size: "contain".into(),
                                background_repeat: "no-repeat".into(),
                                ..Default::default()
                            },
                            children: vec![],
                        },
                        desegnos_core::WebNode {
                            tag: "img".into(),
                            rect: Rect { x: 200.0, y: 320.0, width: 120.0, height: 200.0 },
                            text: None, src: Some(u1.into()), poster: None, href: None, input_type: None, placeholder: None, value: None, alt: Some("Portrait".into()),
                            options: vec![], attributes: Default::default(),
                            styles: desegnos_core::WebStyles {
                                object_fit: "contain".into(),
                                object_position: "50% 0%".into(),
                                ..Default::default()
                            },
                            children: vec![],
                        },
                        desegnos_core::WebNode {
                            tag: "img".into(),
                            rect: Rect { x: 340.0, y: 320.0, width: 120.0, height: 120.0 },
                            text: None, src: Some(u_svg.into()), poster: None, href: None, input_type: None, placeholder: None, value: None, alt: Some("Mark".into()),
                            options: vec![], attributes: Default::default(),
                            styles: desegnos_core::WebStyles {
                                object_fit: "cover".into(),
                                ..Default::default()
                            },
                            children: vec![],
                        },
                    ],
                }],
            }],
            scripts: vec![],
        };
        let sources = desegnos_core::web_capture_image_sources(&[capture.clone()]);
        for expected in [u1, u2, u_btn, u_svg] {
            assert!(sources.iter().any(|s| s == expected), "missing source {expected} in {sources:?}");
        }
        let base_proj = Project::new("Host".into(), Viewport { width: 1440, height: 900 }, Appearance::Light).unwrap();
        let (imported, artwork) = desegnos_core::import_website_document(
            &[capture],
            &BTreeMap::from([
                (u1.to_owned(), p1),
                (u2.to_owned(), p2),
                (u_btn.to_owned(), p_btn),
                (u_svg.to_owned(), p_svg),
            ]),
            &base_proj,
        )
        .expect("import fidelity website");
        assert_eq!(imported.pages[0].background, "#00ffff", "<body> cyan must propagate to page.background");
        let mut import_session = Session::new(base_proj).unwrap();
        let mut pics = BTreeMap::new();
        pics.insert(p1, png_uri.to_owned());
        pics.insert(p2, png_uri.to_owned());
        pics.insert(p_btn, png_uri.to_owned());
        pics.insert(p_svg, svg_uri.to_owned());
        exec(
            &mut import_session,
            Command::ImportWebsite {
                pages: imported.pages,
                native_artwork: artwork,
                reference: imported.reference,
                pointers: imported.pointers,
                pictures: pics,
                document_source: true,
            },
        )
        .expect("commit ImportWebsite fidelity");
        let css = import_session
            .project()
            .pages
            .last()
            .unwrap()
            .base_size()
            .document_source()
            .unwrap()
            .css
            .clone();
        assert!(css.contains("linear-gradient(180deg") && css.contains(&format!("assets/{}.png", p1.simple())), "multi-layer gradient+URL must survive: {css}");
        assert!(css.contains("background-size:auto, contain, 32px 32px"), "background-size must survive: {css}");
        assert!(css.contains("background-repeat:no-repeat, repeat-x, no-repeat"), "background-repeat must survive: {css}");
        assert!(css.contains("background-position:0% 0%, left top, right bottom"), "background-position must survive: {css}");
        assert!(css.contains(&format!("assets/{}.png", p_btn.simple())), "button background image must survive: {css}");
        assert!(css.contains("object-fit:contain") && css.contains("object-position:50% 0%"), "portrait object-fit/position must survive: {css}");
        assert!(css.contains("[data-desegnos-id]{object-fit:cover;}"), "external SVG object-fit:cover must override default contain: {css}");
    }

    {
        let seam_el = Uuid::from_u128(0x3503_0901);
        let dyn_el = Uuid::from_u128(0x3503_0902);
        let (mut session, page, desktop, _) = two_layout_session(
            format!(
                r#"<main>
<div data-d="{seam_el}" class="rich">Rich</div>
<div class="acc" aria-expanded="true"><div data-d="{dyn_el}" class="panel">Panel</div></div>
</main>"#
            ),
            r#"
.rich {
  background-color: #223344;
  background-size: 24px 24px;
  opacity: 0.5;
  letter-spacing: 3px;
  border-radius: 16px;
  overflow: hidden;
  mix-blend-mode: multiply;
  transform: rotate(4deg);
}
.panel { background-color: #111111; }
.acc[aria-expanded="true"] .panel { background-color: #22aa44; }
"#
            .to_owned(),
        );
        let mut st = find_layer_style(&session, page, desktop, seam_el);
        st.fill = Some("linear-gradient(90deg, #ff0000, #0000ff)".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: seam_el,
                    size_id: Some(desktop),
                    style: Some(st),
                    ..Default::default()
                }],
            },
        )
        .expect("gradient fill via longhand");
        let after_grad = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens = CascadeLens::from_shared(&after_grad, 1440.0);
        assert_eq!(
            lens.get(seam_el, CascadeState::Default, "background-size")
                .map(|d| d.resolved_value),
            Some("24px 24px".into()),
            "gradient fill edit must never wipe background-size via background shorthand"
        );

        let mut ncode = layout_code(&session, page, desktop);
        CascadeWriter::apply_inspector_declarations(
            &mut ncode,
            seam_el,
            1440.0,
            BTreeMap::from([
                ("opacity".into(), None),
                ("letter-spacing".into(), None),
                ("border-radius".into(), None),
                ("overflow".into(), None),
                ("mix-blend-mode".into(), None),
                ("transform".into(), None),
            ]),
        )
        .expect("unified neutral reset");
        let nlens = CascadeLens::new(&ncode.html, &ncode.css, 1440.0);
        assert_eq!(nlens.get(seam_el, CascadeState::Default, "opacity").unwrap().resolved_value, "1");
        assert_eq!(nlens.get(seam_el, CascadeState::Default, "letter-spacing").unwrap().resolved_value, "normal");
        assert!(
            matches!(
                nlens.get(seam_el, CascadeState::Default, "border-radius").unwrap().resolved_value.as_str(),
                "0" | "0px"
            )
        );
        assert_eq!(nlens.get(seam_el, CascadeState::Default, "overflow").unwrap().resolved_value, "visible");
        assert_eq!(nlens.get(seam_el, CascadeState::Default, "mix-blend-mode").unwrap().resolved_value, "normal");
        assert_eq!(nlens.get(seam_el, CascadeState::Default, "transform").unwrap().resolved_value, "none");

        let mut dcode = layout_code(&session, page, desktop);
        CascadeWriter::apply_inspector_declarations(
            &mut dcode,
            dyn_el,
            1440.0,
            BTreeMap::from([("background-color".into(), Some("#0055ff".into()))]),
        )
        .expect("resting edit under [aria-expanded=true] combinator");
        assert!(
            dcode.css.contains(r#":not(.acc[aria-expanded="true"] .panel)"#)
                || dcode.css.contains(":not(.acc[aria-expanded=true] .panel)"),
            "dynamic attribute combinator must be preserved automatically: {}",
            dcode.css
        );

        let cap = desegnos_core::WebCapture {
            url: "http://127.0.0.1:4321/tok/rich.html".into(),
            site: "richsite".into(),
            route: "/".into(),
            title: "Rich".into(),
            width: 1440.0,
            height: 900.0,
            nodes: vec![desegnos_core::WebNode {
                tag: "div".into(),
                rect: Rect { x: 0.0, y: 0.0, width: 320.0, height: 140.0 },
                text: Some("Card".into()),
                src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                options: vec![], attributes: Default::default(),
                styles: desegnos_core::WebStyles {
                    background: "rgb(255, 255, 255)".into(),
                    box_shadow: "inset 0 1px 0 rgba(255, 255, 255, 0.4), 0 12px 24px -4px rgba(0, 0, 0, 0.25)".into(),
                    border_radius_css: "12px 24px 8px 4px".into(),
                    text_transform: "uppercase".into(),
                    filter: "contrast(110%) saturate(120%)".into(),
                    padding_top: 12.0,
                    padding_right: 24.0,
                    padding_bottom: 16.0,
                    padding_left: 20.0,
                    ..Default::default()
                },
                children: vec![],
            }],
            scripts: vec![],
        };
        let host = Project::new("RichHost".into(), Viewport { width: 1440, height: 900 }, Appearance::Light).unwrap();
        let (imp, art) = desegnos_core::import_website_document(&[cap], &BTreeMap::new(), &host).unwrap();
        let mut s = Session::new(host).unwrap();
        exec(
            &mut s,
            Command::ImportWebsite {
                pages: imp.pages,
                native_artwork: art,
                reference: imp.reference,
                pointers: imp.pointers,
                pictures: BTreeMap::new(),
                document_source: true,
            },
        )
        .unwrap();
        let imp_css = s.project().pages.last().unwrap().base_size().document_source().unwrap().css.clone();
        assert!(imp_css.contains("inset 0 1px 0 rgba(255, 255, 255, 0.4), 0 12px 24px -4px rgba(0, 0, 0, 0.25)"), "multi-shadow must survive: {imp_css}");
        assert!(imp_css.contains("border-radius:12px 24px 8px 4px"), "per-corner radius must survive: {imp_css}");
        assert!(imp_css.contains("padding:12px 24px 16px 20px"), "asymmetric padding must survive: {imp_css}");
        assert!(imp_css.contains("text-transform:uppercase"), "text-transform must survive: {imp_css}");
        assert!(imp_css.contains("filter:contrast(110%) saturate(120%)"), "filter chain must survive: {imp_css}");
    }
}

#[test]
fn des350_v5_repros_fills_filters_svg_states_links_wrap_and_import() {
    {
        let dot_id = Uuid::new_v4();
        let var_dot_id = Uuid::new_v4();
        let html = format!(
            r#"<main><div data-d="{dot_id}" class="simple-dot"></div><div data-d="{var_dot_id}" class="var-dot"></div></main>"#
        );
        let css = r#"
            .simple-dot { background-color: #ffffff; background-image: radial-gradient(#0055aa 4px, transparent 4px); background-size: 20px 20px; width: 200px; height: 120px; }
            .var-dot { --dot: #0055aa; --sz: 20px; background-color: #ffffff; background-image: radial-gradient(var(--dot) 4px, transparent 4px); background-size: var(--sz) var(--sz); width: 200px; height: 120px; }
        "#;
    let (mut session, page, desktop, _) = two_layout_session(html, css.into());

        let mut code = layout_code(&session, page, desktop);
        for next_col in ["#0055aa00", "#11aa00"] {
            let shared = SharedPageCode::new(code.clone());
            let d = CascadeLens::from_shared(&shared, 1440.0)
                .get(dot_id, CascadeState::Default, "background-image")
                .unwrap();
            let (prop, val) = desegnos_core::plan_css_dot_pattern_edit_for_element(
                &shared, dot_id, &d.raw_value, &d.resolved_value, next_col,
            )
            .unwrap();
            let res = desegnos_core::StyleBinding::raw(&prop, CascadeState::Default)
                .write(&code.html, &code.css, dot_id, 1440.0, &val);
            assert!(res.verified);
            code.css = res.css;
        }
        let ov = Uuid::new_v4();
        desegnos_core::patch_fill_overlay(
            &mut code, dot_id, 1440.0, ov, Some(FillOverlay::new(ov)), None,
        )
        .unwrap();
        let shared = SharedPageCode::new(code.clone());
        let d = CascadeLens::from_shared(&shared, 1440.0)
            .get(dot_id, CascadeState::Default, "background-image")
            .unwrap();
        let (prop, val) = desegnos_core::plan_css_dot_pattern_edit_for_element(
            &shared, dot_id, &d.raw_value, &d.resolved_value, "#ff0000",
        )
        .unwrap();
        let res = desegnos_core::StyleBinding::raw(&prop, CascadeState::Default)
            .write(&code.html, &code.css, dot_id, 1440.0, &val);
        assert!(res.verified);
        code.css = res.css;
        desegnos_core::patch_fill_overlay(&mut code, dot_id, 1440.0, ov, None, None).unwrap();
        exec(&mut session, Command::SetLayoutCode { page_id: page, size_id: desktop, code }).unwrap();

        let pre_base = find_layer_style(&session, page, desktop, dot_id);
        assert_eq!(
            pre_base.fill.as_deref(),
            Some("#ffffff"),
            "base Fill after overlay removal must project #ffffff, never raw dot gradient: {:?}",
            pre_base.fill
        );
        let mut next_base = pre_base;
        next_base.fill = Some("#eeffaa".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: dot_id,
                    size_id: Some(desktop),
                    style: Some(next_base),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let after_code = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens = CascadeLens::from_shared(&after_code, 1440.0);
        let bg_col = lens.get(dot_id, CascadeState::Default, "background-color").unwrap();
        let bg_img = lens.get(dot_id, CascadeState::Default, "background-image").unwrap();
        assert_eq!(bg_col.resolved_value, "#eeffaa");
        assert_eq!(
            desegnos_core::extract_css_dot_pattern_color_for_background(&bg_img.raw_value, &bg_img.resolved_value).as_deref(),
            Some("#ff0000"),
            "red dots must survive base Fill edit after overlay removal: raw={}, resolved={}",
            bg_img.raw_value,
            bg_img.resolved_value
        );

        let mut vcode = layout_code(&session, page, desktop);
        let ov2 = Uuid::new_v4();
        let mut red50 = FillOverlay::new(ov2).with_colour("#ff0000").unwrap();
        red50.alpha = 0.5;
        desegnos_core::patch_fill_overlay(&mut vcode, var_dot_id, 1440.0, ov2, Some(red50), None).unwrap();
        let vshared = SharedPageCode::new(vcode.clone());
        let vd = CascadeLens::from_shared(&vshared, 1440.0)
            .get(var_dot_id, CascadeState::Default, "background-image")
            .unwrap();
        let (vprop, vval) = desegnos_core::plan_css_dot_pattern_edit_for_element(
            &vshared, var_dot_id, &vd.raw_value, &vd.resolved_value, "#11aa00",
        )
        .unwrap();
        let vres = desegnos_core::StyleBinding::raw(&vprop, CascadeState::Default)
            .write(&vcode.html, &vcode.css, var_dot_id, 1440.0, &vval);
        assert!(vres.verified);
        vcode.css = vres.css;
        desegnos_core::patch_fill_overlay(&mut vcode, var_dot_id, 1440.0, ov2, None, None)
            .expect("DES-341: removing overlay after variable-dot pattern edit must succeed");
        let final_v = SharedPageCode::new(vcode);
        let vlens = CascadeLens::from_shared(&final_v, 1440.0);
        assert!(desegnos_core::read_fill_overlays(&final_v, var_dot_id, 1440.0, None).unwrap().is_empty());
        let vbg = vlens.get(var_dot_id, CascadeState::Default, "background-image").unwrap();
        assert_eq!(
            desegnos_core::extract_css_dot_pattern_color_for_background(&vbg.raw_value, &vbg.resolved_value).as_deref(),
            Some("#11aa00")
        );
        let vsz = vlens.get(var_dot_id, CascadeState::Default, "background-size").unwrap();
        assert!(vsz.raw_value.contains("var(--sz)"), "background-size variable must survive: {}", vsz.raw_value);
    }

    {
        let var_bf = Uuid::new_v4();
        let lit_bf = Uuid::new_v4();
        let html = format!(
            r#"<main><div data-d="{var_bf}" class="vbf"></div><div data-d="{lit_bf}" class="lbf"></div></main>"#
        );
        let css = r#"
            :root { --lum: 0.8; --sat: 180%; }
            .vbf { backdrop-filter: brightness(var(--lum)) blur(10px) saturate(var(--sat)); width: 120px; height: 80px; }
            .lbf { backdrop-filter: blur(10px) drop-shadow(0 4px 8px #000) saturate(140%); width: 120px; height: 80px; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        for target in [var_bf, lit_bf] {
            let mut st = find_layer_style(&session, page, desktop, target);
            st.backdrop_blur = 24.0;
            exec(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id: target,
                        size_id: Some(desktop),
                        style: Some(st),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        }
        let code = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens = CascadeLens::from_shared(&code, 1440.0);
        let vdecl = lens.get(var_bf, CascadeState::Default, "backdrop-filter").unwrap();
        assert_eq!(
            vdecl.raw_value,
            "brightness(var(--lum)) blur(24px) saturate(var(--sat))",
            "per-item var() links & exact filter order must be preserved"
        );
        let ldecl = lens.get(lit_bf, CascadeState::Default, "backdrop-filter").unwrap();
        assert_eq!(
            ldecl.raw_value,
            "blur(24px) drop-shadow(0 4px 8px #000000) saturate(140%)",
            "blur must stay at index 0, never reordered to tail"
        );
    }

    {
        let svg_a = Uuid::new_v4();
        let svg_b = Uuid::new_v4();
        let pic_id = Uuid::new_v4();
        let list_id = Uuid::new_v4();
        let html = format!(
            r#"<main><svg data-d="{svg_a}" class="cssSolid" viewBox="0 0 24 24"><circle cx="8" cy="12" r="4"/><rect x="14" y="8" width="6" height="8"/></svg><svg data-d="{svg_b}" class="cssSolid" viewBox="0 0 24 24"><circle cx="8" cy="12" r="4"/><rect x="14" y="8" width="6" height="8"/></svg><picture data-d="{pic_id}"><img class="photo" src="a.png"></picture><div data-d="{list_id}" class="sq-list">Item</div></main>"#
        );
        let css = r#"
            .cssSolid circle, .cssSolid rect { fill: #ff0000; }
            .photo { clip-path: circle(50%); object-fit: cover; }
            .sq-list { display: list-item; list-style: square inside; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());

        let mut svg_st = find_layer_style(&session, page, desktop, svg_a);
        svg_st.fill = Some("#00aa44".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: svg_a,
                    size_id: Some(desktop),
                    style: Some(svg_st),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let svg_code = layout_code(&session, page, desktop);
        assert!(
            svg_code.css.contains(&format!(r#"[data-d="{svg_a}"] :is(path,circle,ellipse,rect,polygon,polyline,line,text)"#)),
            "must emit valid descendant selector, never malformed attribute value: {}",
            svg_code.css
        );
        assert!(
            !svg_code.css.contains(&format!(r#"[data-d="{svg_a} :is("#)),
            "must never embed :is() inside [data-d=\"...\"] attribute value: {}",
            svg_code.css
        );
        assert_eq!(find_layer_style(&session, page, desktop, svg_a).fill.as_deref(), Some("#00aa44"));
        assert_eq!(find_layer_style(&session, page, desktop, svg_b).fill.as_deref(), Some("#ff0000"));

        let shared = SharedPageCode::new(svg_code.clone());
        let lens = CascadeLens::from_shared(&shared, 1440.0);
        assert_eq!(
            lens.get(pic_id, CascadeState::Default, "clip-path").unwrap().resolved_value,
            "circle(50%)"
        );
        assert_eq!(
            lens.get(list_id, CascadeState::Default, "list-style-type").unwrap().resolved_value,
            "square"
        );
        let mut pic_code = svg_code;
        CascadeWriter::apply_inspector_declarations(
            &mut pic_code,
            pic_id,
            1440.0,
            BTreeMap::from([("clip-path".into(), Some("inset(0 round 16px)".into()))]),
        )
        .unwrap();
        assert!(
            pic_code.css.contains(&format!(r#"[data-d="{pic_id}"] > img"#)),
            "picture Mask must target inner > img: {}",
            pic_code.css
        );
        let pic_shared = SharedPageCode::new(pic_code);
        assert_eq!(
            CascadeLens::from_shared(&pic_shared, 1440.0)
                .get(pic_id, CascadeState::Default, "clip-path")
                .unwrap()
                .resolved_value,
            "inset(0 round 16px)"
        );
    }

    {
        let aria_id = Uuid::new_v4();
        let data_id = Uuid::new_v4();
        let inv_id = Uuid::new_v4();
        let ph_id = Uuid::new_v4();
        let chk_id = Uuid::new_v4();
        let anc_id = Uuid::new_v4();
        let html = format!(
            r#"<main><button data-d="{aria_id}" class="aria-btn">A</button><div data-d="{data_id}" class="data-box">D</div><input data-d="{inv_id}" class="inv-inp" type="email"><input data-d="{ph_id}" class="ph-inp" placeholder="x"><input data-d="{chk_id}" class="chk-inp" type="checkbox" checked><div class="importantParent"><div data-d="{anc_id}" class="ancestorImportant">X</div></div></main>"#
        );
        let css = r#"
            .aria-btn { --bg: #1a2b3c; background-color: var(--bg); }
            .aria-btn[aria-expanded="true"] { --bg: #ff00aa; }
            .data-box { background-color: #1a2b3c; }
            .data-box[data-state="open"] { background-color: #ff00aa; }
            .inv-inp { background-color: #1a2b3c; }
            .inv-inp:invalid { background-color: #ff00aa; }
            .ph-inp { background-color: #1a2b3c; }
            .ph-inp:placeholder-shown { background-color: #ff00aa; }
            .chk-inp { background-color: #1a2b3c; }
            .chk-inp:not(:checked) { background-color: #ff00aa; }
            .importantParent { --bg: #1a2b3c; }
            .importantParent:hover { --bg: #ff00aa !important; }
            .ancestorImportant { background-color: var(--bg); --bg: inherit; }
        "#;
        let mut code = PageCode { html, css: css.into(), js: String::new() };
        for (target, expected_guard) in [
            (aria_id, r#"[aria-expanded="true"]"#),
            (data_id, r#"[data-state="open"]"#),
            (inv_id, ":invalid"),
            (ph_id, ":placeholder-shown"),
            (chk_id, ":not(:checked)"),
            (anc_id, ".importantParent:hover *"),
        ] {
            CascadeWriter::apply_inspector_declarations(
                &mut code,
                target,
                1440.0,
                BTreeMap::from([("background-color".into(), Some("#00aa44".into()))]),
            )
            .unwrap_or_else(|e| panic!("resting Fill edit failed for {expected_guard}: {e}"));
            assert!(
                code.css.contains(":not(") && code.css.contains(expected_guard),
                "resting override must guard {expected_guard}, got:\n{}",
                code.css
            );
        }
    }

    {
        let cta_id = Uuid::new_v4();
        let sec_id = Uuid::new_v4();
        let box_a = Uuid::new_v4();
        let box_b = Uuid::new_v4();
        let grp_id = Uuid::new_v4();
        let card_id = Uuid::new_v4();
        let slot_txt = Uuid::new_v4();
        let html = format!(
            r#"<main><div data-d="{cta_id}" class="cta-wrap"><button class="checkout">Buy</button></div><section data-d="{sec_id}" style="position:relative;left:30px;top:40px;width:400px;height:200px"><div data-d="{box_a}" style="position:absolute;left:10px;top:10px;width:60px;height:40px">A</div><div data-d="{box_b}" style="position:absolute;left:90px;top:10px;width:60px;height:40px">B</div></section><div data-d="{card_id}" style="position:absolute;left:20px;top:300px;width:240px;height:80px"><p data-d="{slot_txt}">A</p></div></main>"#
        );
        let css = r#"
            .checkout { background-image: linear-gradient(90deg, #ff5500, #aa00ff); color: #ffffff; }
            .checkout:hover { background-color: #ff8800; }
        "#;
        let (mut session, page, desktop, phone) = two_layout_session(html, css.into());
        let tablet = Uuid::new_v4();
        exec(
            &mut session,
            Command::AddPageSize {
                page_id: page,
                size: PageSize::new_document(
                    tablet,
                    "Tablet".into(),
                    768,
                    900,
                    BoundaryKind::Page,
                    2000.0,
                    0.0,
                ),
                moves: vec![],
                reference: vec![],
            },
        )
        .unwrap();

        exec(
            &mut session,
            Command::LinkDocumentLayer {
                page_id: page,
                size_id: desktop,
                id: cta_id,
                rects: BTreeMap::from([(cta_id, Rect { x: 0.0, y: 0.0, width: 140.0, height: 44.0 })]),
            },
        )
        .unwrap();
        let def_id = *session.project().linked.keys().next().unwrap();
        exec(
            &mut session,
            Command::InsertLinkedDocumentInstance { page_id: page, size_id: phone, definition: def_id, x: 20.0, y: 20.0 },
        )
        .unwrap();
        let phone_code = SharedPageCode::new(layout_code(&session, page, phone));
        let phone_inst = desegnos_core::DocumentComponentIndex::from_code(session.project(), &phone_code)
            .unwrap()
            .instances()
            .next()
            .unwrap()
            .id;
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: phone_inst,
                    size_id: Some(phone),
                    text: Some("Purchase now".into()),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::InsertLinkedDocumentInstance { page_id: page, size_id: tablet, definition: def_id, x: 20.0, y: 20.0 },
        )
        .unwrap();
        let tab_code = SharedPageCode::new(layout_code(&session, page, tablet));
        let tab_inst = desegnos_core::DocumentComponentIndex::from_code(session.project(), &tab_code)
            .unwrap()
            .instances()
            .next()
            .unwrap()
            .id;
        let tab_lens = CascadeLens::for_project(session.project(), &tab_code, 768.0);
        let tab_grad = tab_lens
            .get(tab_inst, CascadeState::Default, "background-image")
            .expect("Tablet linked copy must preserve gradient");
        assert!(tab_grad.resolved_value.contains("linear-gradient"), "{}", tab_grad.resolved_value);
        let tab_hover = tab_lens
            .get(tab_inst, CascadeState::Hover, "background-color")
            .expect("Tablet linked copy must preserve orange hover");
        assert_eq!(tab_hover.resolved_value, "#ff8800");
        assert!(tab_code.html.contains("Purchase now"));

        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: grp_id,
                    rects: BTreeMap::from([
                        (box_a, Rect { x: 40.0, y: 50.0, width: 60.0, height: 40.0 }),
                        (box_b, Rect { x: 120.0, y: 50.0, width: 60.0, height: 40.0 }),
                    ]),
                    stack: false,
                },
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::LinkDocumentLayer {
                page_id: page,
                size_id: desktop,
                id: grp_id,
                rects: BTreeMap::from([
                    (grp_id, Rect { x: 40.0, y: 50.0, width: 140.0, height: 40.0 }),
                    (box_a, Rect { x: 40.0, y: 50.0, width: 60.0, height: 40.0 }),
                    (box_b, Rect { x: 120.0, y: 50.0, width: 60.0, height: 40.0 }),
                ]),
            },
        )
        .unwrap();
        let grp_code = SharedPageCode::new(layout_code(&session, page, desktop));
        let grp_lens = CascadeLens::from_shared(&grp_code, 1440.0);
        assert_eq!(
            grp_lens.get(grp_id, CascadeState::Default, "left").unwrap().resolved_value,
            "10px",
            "linked virtual group inside positioned parent (30,40) must use parent-local left:10px, not 40px!"
        );
        assert_eq!(
            grp_lens.get(grp_id, CascadeState::Default, "top").unwrap().resolved_value,
            "10px",
            "linked virtual group inside positioned parent (30,40) must use parent-local top:10px, not 50px!"
        );

        exec(
            &mut session,
            Command::LinkDocumentLayer {
                page_id: page,
                size_id: desktop,
                id: card_id,
                rects: BTreeMap::from([
                    (card_id, Rect { x: 20.0, y: 300.0, width: 240.0, height: 80.0 }),
                    (slot_txt, Rect { x: 20.0, y: 300.0, width: 240.0, height: 24.0 }),
                ]),
            },
        )
        .unwrap();
        let mut ov_map = desegnos_core::ComponentOverrides::default();
        ov_map.children.insert(slot_txt, desegnos_core::SlotOverride { text: Some("Initial override".into()), ..Default::default() });
        exec(
            &mut session,
            Command::SetComponentOverrides {
                page_id: page,
                size_id: desktop,
                element_id: card_id,
                overrides: ov_map,
                picture_data_uri: None,
                slot_id: None,
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: slot_txt,
                    size_id: Some(desktop),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let locked_rev = session.project().revision;
        let mut bad_ov = desegnos_core::ComponentOverrides::default();
        bad_ov.children.insert(slot_txt, desegnos_core::SlotOverride { text: Some("Locked text overwritten".into()), ..Default::default() });
        assert!(
            exec(
                &mut session,
                Command::SetComponentOverrides {
                    page_id: page,
                    size_id: desktop,
                    element_id: card_id,
                    overrides: bad_ov,
                    picture_data_uri: None,
                    slot_id: None,
                },
            )
            .is_err(),
            "SetComponentOverrides must refuse mutating a locked child slot"
        );
        assert_eq!(session.project().revision, locked_rev);
        assert!(
            exec(
                &mut session,
                Command::ResetComponentOverrides { page_id: page, size_id: desktop, element_id: card_id },
            )
            .is_err(),
            "ResetComponentOverrides on unlocked root must refuse resetting a locked child slot"
        );
        assert_eq!(session.project().revision, locked_rev);
    }

    {
        let blk_parent = Uuid::new_v4();
        let blk_a = Uuid::new_v4();
        let blk_b = Uuid::new_v4();
        let flx_parent = Uuid::new_v4();
        let flx_a = Uuid::new_v4();
        let flx_b = Uuid::new_v4();
        let grd_parent = Uuid::new_v4();
        let grd_a = Uuid::new_v4();
        let html = format!(
            r#"<main><div data-d="{blk_parent}" class="blk"><div data-d="{blk_a}" class="ba">A</div><div data-d="{blk_b}" class="bb">B</div></div><div data-d="{flx_parent}" class="flx"><div data-d="{flx_a}" class="fa">A</div><div data-d="{flx_b}" class="fb">B</div></div><div data-d="{grd_parent}" class="grd"><div data-d="{grd_a}" class="ga">A</div></div></main>"#
        );
        let css = r#"
            .blk { display: block; }
            .ba { width: 80px; height: 40px; margin-bottom: 20px; }
            .bb { width: 80px; height: 40px; }
            .flx { display: flex; }
            .fa { width: 80px; height: 40px; margin-left: 20px; margin-right: 10px; order: 3; }
            .fb { width: 80px; height: 40px; order: 1; }
            .grd { display: grid; grid-template-columns: repeat(3, 100px); }
            .ga { width: 80px; height: 40px; grid-column: 3; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());

        let w_blk = Uuid::new_v4();
        let w_flx = Uuid::new_v4();
        let w_grd = Uuid::new_v4();
        for (w, target, r) in [
            (w_blk, blk_a, Rect { x: 200.0, y: 100.0, width: 80.0, height: 40.0 }),
            (w_flx, flx_a, Rect { x: 280.0, y: 100.0, width: 80.0, height: 40.0 }),
            (w_grd, grd_a, Rect { x: 400.0, y: 100.0, width: 80.0, height: 40.0 }),
        ] {
            exec(
                &mut session,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: desktop,
                    edit: DocumentStructure::Group {
                        group_id: w,
                        rects: BTreeMap::from([(target, r)]),
                        stack: true,
                    },
                },
            )
            .unwrap();
        }
        let wcode = SharedPageCode::new(layout_code(&session, page, desktop));
        let wlens = CascadeLens::from_shared(&wcode, 1440.0);
        assert_ne!(
            wlens.get(w_blk, CascadeState::Default, "position").map(|d| d.resolved_value).as_deref(),
            Some("absolute"),
            "ordinary block Wrap in Stack must stay in-flow"
        );
        assert_eq!(wlens.get(w_blk, CascadeState::Default, "margin-bottom").unwrap().resolved_value, "20px");
        assert_eq!(wlens.get(w_flx, CascadeState::Default, "margin-left").unwrap().resolved_value, "20px");
        assert_eq!(wlens.get(w_flx, CascadeState::Default, "margin-right").unwrap().resolved_value, "10px");
        assert_eq!(wlens.get(w_flx, CascadeState::Default, "order").unwrap().resolved_value, "3");
        assert_eq!(wlens.get(w_grd, CascadeState::Default, "grid-column-start").unwrap().resolved_value, "3");
    }

    {
        let cyan_url = "http://127.0.0.1:4321/tok/cyan.png";
        let green_url = "http://127.0.0.1:4321/tok/green two.png";
        let data_url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let (pic_id, _) = Project::prepare_picture(data_url, 1440).unwrap();
        let pic_ids = BTreeMap::from([
            (cyan_url.to_owned(), pic_id),
            (green_url.to_owned(), pic_id),
            (data_url.to_owned(), pic_id),
        ]);
        let cap = desegnos_core::WebCapture {
            url: "http://127.0.0.1:4321/tok/paint.html".into(),
            site: "paintsite".into(),
            route: "/".into(),
            title: "Paint".into(),
            width: 1440.0,
            height: 975.0,
            nodes: vec![desegnos_core::WebNode {
                tag: "html".into(),
                rect: Rect { x: 0.0, y: 0.0, width: 1440.0, height: 850.0 },
                text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                options: vec![], attributes: Default::default(),
                styles: desegnos_core::WebStyles::default(),
                children: vec![desegnos_core::WebNode {
                    tag: "body".into(),
                    rect: Rect { x: 0.0, y: 0.0, width: 1440.0, height: 850.0 },
                    text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                    options: vec![], attributes: Default::default(),
                    styles: desegnos_core::WebStyles {
                        background_image: format!(r#"url("{cyan_url}")"#),
                        background_repeat: "repeat".into(),
                        ..Default::default()
                    },
                    children: vec![
                        desegnos_core::WebNode {
                            tag: "div".into(),
                            rect: Rect { x: 20.0, y: 20.0, width: 160.0, height: 120.0 },
                            text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                            options: vec![], attributes: Default::default(),
                            styles: desegnos_core::WebStyles {
                                background: "rgb(255, 255, 255)".into(),
                                background_image: format!(r#"none, url("{green_url}")"#),
                                background_size: "100% 100%, 40px 40px".into(),
                                background_position: "left top, right bottom".into(),
                                background_repeat: "no-repeat, no-repeat".into(),
                                ..Default::default()
                            },
                            children: vec![],
                        },
                        desegnos_core::WebNode {
                            tag: "div".into(),
                            rect: Rect { x: 220.0, y: 20.0, width: 160.0, height: 120.0 },
                            text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                            options: vec![], attributes: Default::default(),
                            styles: desegnos_core::WebStyles {
                                background_image: format!(r#"linear-gradient(red, red), url("{data_url}")"#),
                                background_repeat: "no-repeat, repeat-x".into(),
                                ..Default::default()
                            },
                            children: vec![],
                        },
                        desegnos_core::WebNode {
                            tag: "div".into(),
                            rect: Rect { x: 420.0, y: 20.0, width: 160.0, height: 120.0 },
                            text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                            options: vec![], attributes: Default::default(),
                            styles: desegnos_core::WebStyles {
                                background: "rgb(255, 0, 0)".into(),
                                background_image: format!(r#"url("{green_url}")"#),
                                background_blend_mode: "multiply".into(),
                                ..Default::default()
                            },
                            children: vec![],
                        },
                    ],
                }],
            }],
            scripts: vec![],
        };
        let host = Project::new("PaintHost".into(), Viewport { width: 1440, height: 900 }, Appearance::Light).unwrap();
        let (imp, art) = desegnos_core::import_website_document(&[cap], &pic_ids, &host).unwrap();
        let mut s = Session::new(host).unwrap();
        exec(
            &mut s,
            Command::ImportWebsite {
                pages: imp.pages,
                native_artwork: art,
                reference: imp.reference,
                pointers: imp.pointers,
                pictures: BTreeMap::from([(pic_id, data_url.to_owned())]),
                document_source: true,
            },
        )
        .unwrap();
        let imp_css = s.project().pages.last().unwrap().base_size().document_source().unwrap().css.clone();
        assert!(
            imp_css.contains(".canvas-background")
                && imp_css.contains("height:calc(975 * var(--desegnos-unit))"),
            "body canvas backdrop must span full 975px artboard: {imp_css}"
        );
        assert!(imp_css.contains("background-image:none, url("), "none slot must stay in index 0: {imp_css}");
        assert!(imp_css.contains("linear-gradient(red, red), url("), "data URI layer must rewrite before sanitizing: {imp_css}");
        assert!(imp_css.contains("background-blend-mode:multiply"), "background-blend-mode must survive import: {imp_css}");
    }
}

#[test]
fn des350_v6_repros_fills_text_clip_important_inherit_flex_wrap_data_uri_and_locked_css() {
    {
        let card = Uuid::new_v4();
        let html = format!(r#"<main><div data-d="{card}" class="dots"></div></main>"#);
        let css = r#"
            :root { --tile: 24px; }
            .dots {
                width: 240px; height: 180px;
                background-color: #eeffaa;
                background-image: radial-gradient(circle, #11aa00 4px, transparent 4px);
                background-size: var(--tile) var(--tile);
            }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        let mut code = layout_code(&session, page, desktop);
        let ov = desegnos_core::FillOverlay {
            id: Uuid::new_v4(),
            paint: "#ff0000".into(),
            alpha: 0.5,
        };
        desegnos_core::patch_fill_overlay(&mut code, card, 1440.0, ov.id, Some(ov.clone()), None).unwrap();
        exec(&mut session, Command::SetLayoutCode { page_id: page, size_id: desktop, code }).unwrap();

        let style_with_fill = |fill: &str| {
            let mut s = desegnos_core::empty_element(ElementKind::Box, Rect { x: 0.0, y: 0.0, width: 240.0, height: 180.0 }).style;
            s.fill = Some(fill.into());
            s
        };
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: card,
                    size_id: Some(desktop),
                    style: Some(style_with_fill("linear-gradient(180deg, #000000, #ffffff)")),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: card,
                    size_id: Some(desktop),
                    style: Some(style_with_fill("#ffaaff")),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let after_active = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens = CascadeLens::from_shared(&after_active, 1440.0);
        let bg_img = lens.get(card, CascadeState::Default, "background-image").unwrap();
        assert!(
            bg_img.resolved_value.contains("radial-gradient(")
                && bg_img.raw_value.contains("--desegnos-fill-overlay-")
                && (bg_img.resolved_value.contains("red") || bg_img.resolved_value.contains("255, 0, 0")),
            "gradient -> solid with active overlay must preserve BOTH dot pattern and red overlay: {:?}",
            bg_img
        );
        assert_eq!(
            lens.get(card, CascadeState::Default, "background-color").unwrap().resolved_value,
            "#ffaaff"
        );
        assert!(
            !after_active.css.contains("background-image:none!important")
                && !after_active.css.contains("background-image: none !important"),
            "must never emit blanket background-image: none!important over fill stack: {}",
            after_active.css
        );

        let mut code2 = layout_code(&session, page, desktop);
        desegnos_core::patch_fill_overlay(&mut code2, card, 1440.0, ov.id, None, None).unwrap();
        exec(&mut session, Command::SetLayoutCode { page_id: page, size_id: desktop, code: code2 }).unwrap();
        for next_fill in ["linear-gradient(180deg, #111111, #eeeeee)", "#88ddff"] {
            exec(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id: card,
                        size_id: Some(desktop),
                        style: Some(style_with_fill(next_fill)),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        }
        let after_removed = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens2 = CascadeLens::from_shared(&after_removed, 1440.0);
        assert!(
            lens2.get(card, CascadeState::Default, "background-image").unwrap().resolved_value.contains("radial-gradient("),
            "post-remove gradient -> solid must preserve dot pattern"
        );
        assert_eq!(
            lens2.get(card, CascadeState::Default, "background-color").unwrap().resolved_value,
            "#88ddff"
        );
    }

    {
        let h_id = Uuid::new_v4();
        let html = format!(r#"<main><h1 data-d="{h_id}" class="gt">Heading</h1></main>"#);
        let css = r#"
            .gt {
                background-image: linear-gradient(#aaaaaa, #bbbbbb), linear-gradient(red, blue);
                background-clip: border-box, text;
                -webkit-background-clip: border-box, text;
                color: transparent;
            }
        "#;
        let code = SharedPageCode::new(PageCode { html, css: css.into(), js: String::new() });
        let default_style = desegnos_core::empty_element(ElementKind::Text, Rect { x: 0.0, y: 0.0, width: 200.0, height: 60.0 }).style;
        let base = desegnos_core::resolve_element_style_from_shared_code_for_width(
            &code,
            h_id,
            &default_style,
            1440.0,
        );
        assert!(
            base.text_style.color.contains("gradient(")
                && base.text_style.color.to_ascii_lowercase().contains("#ff0000")
                && base.text_style.color.to_ascii_lowercase().contains("#0000ff"),
            "authored projection must extract text-clip gradient at index 1: {:?}",
            base.text_style.color
        );
        for with_clip in [true, false] {
            let mut computed = BTreeMap::from([
                ("background-color".into(), "transparent".into()),
                ("background-image".into(), "linear-gradient(rgb(170, 170, 170), rgb(187, 187, 187)), linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))".into()),
                ("color".into(), "rgba(0, 0, 0, 0)".into()),
            ]);
            if with_clip {
                computed.insert("background-clip".into(), "border-box, text".into());
            }
            let overlaid = desegnos_core::apply_computed_css_style(&computed, &base);
            assert!(
                overlaid.text_style.color.contains("gradient("),
                "computed overlay (with_clip={with_clip}) must keep text gradient instead of Solid transparent: {:?}",
                overlaid.text_style.color
            );
        }
    }

    {
        let anc_id = Uuid::new_v4();
        let html = format!(
            r#"<main><div class="importantParent"><div data-d="{anc_id}" class="ancestorImportant">X</div></div></main>"#
        );
        let css = r#"
            .importantParent { --bg: #1a2b3c; }
            .importantParent:hover { --bg: #ff00aa !important; }
            .ancestorImportant { background: var(--bg); --bg: inherit; }
        "#;
        let mut code = PageCode { html, css: css.into(), js: String::new() };
        CascadeWriter::apply_inspector_declarations(
            &mut code,
            anc_id,
            1440.0,
            BTreeMap::from([("background-color".into(), Some("#008877".into()))]),
        )
        .unwrap();
        assert!(
            code.css.contains(":not(.importantParent:hover *)"),
            "shorthand background:var(--bg) + --bg:inherit must guard ancestor important hover: {}",
            code.css
        );
        assert!(
            !code.css.contains("@layer desegnos-rest-default"),
            "must not emit unconditional rest-default override: {}",
            code.css
        );
    }

    {
        let flex_p = Uuid::new_v4();
        let flex_a = Uuid::new_v4();
        let flex_b = Uuid::new_v4();
        let ib_p = Uuid::new_v4();
        let ib_a = Uuid::new_v4();
        let ib_b = Uuid::new_v4();
        let html = format!(
            r#"<main><div data-d="{flex_p}" class="frow"><div data-d="{flex_a}" class="fitem">A</div><div data-d="{flex_b}" class="fitem">B</div></div><div data-d="{ib_p}" class="ibrow"><div data-d="{ib_a}" class="ib">A</div><div data-d="{ib_b}" class="ib">B</div></div></main>"#
        );
        let css = r#"
            .frow { display: flex; width: 350px; gap: 20px; }
            .fitem { flex: 1 1 auto; height: 40px; }
            .ib { display: inline-block; width: 60px; height: 40px; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        let w_flex = Uuid::new_v4();
        let w_ib = Uuid::new_v4();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: w_flex,
                    rects: BTreeMap::from([(flex_a, Rect { x: 0.0, y: 0.0, width: 165.0, height: 40.0 })]),
                    stack: true,
                },
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: w_ib,
                    rects: BTreeMap::from([(ib_a, Rect { x: 0.0, y: 0.0, width: 60.0, height: 40.0 })]),
                    stack: true,
                },
            },
        )
        .unwrap();
        let wrapped = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens = CascadeLens::from_shared(&wrapped, 1440.0);
        assert!(
            lens.get(flex_a, CascadeState::Default, "width").is_none(),
            "wrapped flex:1 1 auto child must NOT receive forced pixel width: {}",
            wrapped.css
        );
        assert!(
            wrapped.html.contains(&format!(r#"</div><div data-d="{ib_b}""#)),
            "wrapping adjacent inline-block element must not insert HTML whitespace before sibling: {}",
            wrapped.html
        );
    }

    {
        let data_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let bg = format!(r#"linear-gradient(to right, transparent 50%, blue 50%), url("{data_png}"), url("data:text/html,bad")"#);
        let cap = desegnos_core::WebCapture {
            url: "http://127.0.0.1:4321/index.html".into(),
            site: "site".into(),
            route: "/".into(),
            title: "DataUri".into(),
            width: 1440.0,
            height: 900.0,
            nodes: vec![desegnos_core::WebNode {
                tag: "div".into(),
                rect: Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 },
                text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                options: vec![], attributes: Default::default(),
                styles: desegnos_core::WebStyles { background_image: bg.clone(), ..Default::default() },
                children: vec![],
            }],
            scripts: vec![],
        };
        let urls = desegnos_core::web_capture_image_sources(&[cap]);
        assert_eq!(urls, vec![data_png.to_owned()], "must extract data:image/ and reject data:text/html");
        assert!(desegnos_core::css_urls(&bg).is_empty(), "network css_urls must remain data:-free");
    }

    {
        let locked_id = Uuid::new_v4();
        let free_id = Uuid::new_v4();
        let html = format!(
            r#"<main><div class="parent"><div data-d="{locked_id}" class="locked">L</div></div><div data-d="{free_id}" class="free">F</div></main>"#
        );
        let css = r#"
            :root { --bg: #112233; --free-bg: #445566; }
            .parent { --pbg: #223344; }
            .locked { background-color: var(--bg); border-color: var(--pbg); color: var(--token-brand); }
            .free { background-color: var(--free-bg); }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        let brand = desegnos_core::ColourStyle { id: Uuid::new_v4(), name: "Brand".into(), value: "#112233".into() };
        let accent = desegnos_core::ColourStyle { id: Uuid::new_v4(), name: "Accent".into(), value: "#998877".into() };
        exec(&mut session, Command::AddColourStyle { style: brand.clone() }).unwrap();
        exec(&mut session, Command::AddColourStyle { style: accent.clone() }).unwrap();
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: locked_id,
                    size_id: Some(desktop),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let base_rev = session.project().revision;
        let base_code = layout_code(&session, page, desktop);

        for bad_css in [
            base_code.css.replace("background-color: var(--bg)", "background-color: #a21100"),
            base_code.css.replace("--bg: #112233", "--bg: #a21100"),
            base_code.css.replace("--pbg: #223344", "--pbg: #a21100"),
        ] {
            let draft = desegnos_core::LayoutCodeDraft {
                page_id: page,
                size_id: desktop,
                html: None,
                css: Some(desegnos_core::CodeDraft { expected: base_code.css.clone(), text: bad_css.clone() }),
                js: None,
            };
            assert!(
                exec(&mut session, Command::ApplyCodeDrafts { layouts: vec![draft] }).is_err(),
                "ApplyCodeDrafts must refuse class/token mutation affecting locked layer"
            );
            assert!(
                exec(
                    &mut session,
                    Command::SetLayoutCode {
                        page_id: page,
                        size_id: desktop,
                        code: PageCode { css: bad_css, ..base_code.clone() },
                    },
                )
                .is_err(),
                "SetLayoutCode must refuse class/token mutation affecting locked layer"
            );
            assert_eq!(session.project().revision, base_rev);
        }

        let mut bad_brand = brand.clone();
        bad_brand.value = "#ff0000".into();
        assert!(
            exec(&mut session, Command::UpdateColourStyle { style: bad_brand }).is_err(),
            "UpdateColourStyle must refuse changing project token used by locked artwork"
        );
        assert_eq!(session.project().revision, base_rev);

        let good_css = base_code.css.replace("--free-bg: #445566", "--free-bg: #a21100");
        exec(
            &mut session,
            Command::ApplyCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id: page,
                    size_id: desktop,
                    html: None,
                    css: Some(desegnos_core::CodeDraft { expected: base_code.css.clone(), text: good_css }),
                    js: None,
                }],
            },
        )
        .unwrap();
        let mut good_accent = accent.clone();
        good_accent.value = "#00ff88".into();
        exec(&mut session, Command::UpdateColourStyle { style: good_accent }).unwrap();
    }
}

#[test]
fn des350_v7_repros_shorthand_tokens_pseudo_uri_priority_wrap_ungroup_data_uri_disjoint_ai_and_html_locks() {
    {
        let card_a = Uuid::new_v4();
        let card_b = Uuid::new_v4();
        let html = format!(
            r#"<main><div data-d="{card_a}" class="card"></div><div data-d="{card_b}" class="card"></div></main>"#
        );
        let css = r#"
            :root { --bg: radial-gradient(circle, #11aa00 4px, transparent 4px) 0 0 / 20px 20px repeat #eeffaa; }
            .card { background: var(--bg); width: 160px; height: 120px; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        let rev0 = session.project().revision;
        let code0 = layout_code(&session, page, desktop);
        let mut grad_style = desegnos_core::empty_element(ElementKind::Box, Rect { x: 0.0, y: 0.0, width: 160.0, height: 120.0 }).style;
        grad_style.fill = Some("linear-gradient(180deg, #000000, #ffffff)".into());
        assert!(
            exec(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id: card_a,
                        size_id: Some(desktop),
                        style: Some(grad_style.clone()),
                        ..Default::default()
                    }],
                },
            )
            .is_err(),
            "whole-shorthand `background: var(--bg)` must refuse base-gradient promotion atomically"
        );
        assert_eq!(session.project().revision, rev0);
        assert_eq!(layout_code(&session, page, desktop), code0);

        let solid_card = Uuid::new_v4();
        let (mut solid_session, spage, sdesk, _) = two_layout_session(
            format!(r#"<main><div data-d="{solid_card}" class="plain"></div></main>"#),
            ":root { --surface: #112233; } .plain { background: var(--surface); width: 100px; height: 80px; }".into(),
        );
        exec(
            &mut solid_session,
            Command::UpdateElements {
                page_id: spage,
                patches: vec![ElementPatch {
                    id: solid_card,
                    size_id: Some(sdesk),
                    style: Some(grad_style),
                    ..Default::default()
                }],
            },
        )
        .unwrap();

        let mut solid_style = desegnos_core::empty_element(ElementKind::Box, Rect { x: 0.0, y: 0.0, width: 160.0, height: 120.0 }).style;
        solid_style.fill = Some("#ffaaff".into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: card_a,
                    size_id: Some(desktop),
                    style: Some(solid_style),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let after_solid = layout_code(&session, page, desktop);
        assert!(
            !after_solid.css.contains("desegnos-fill-stack:"),
            "solid fill edit on background:var(--bg) must not bake an inline stack: {}",
            after_solid.css
        );

        let ov1 = Uuid::new_v4();
        let ov2 = Uuid::new_v4();
        let mut code = after_solid;
        let mut o1 = FillOverlay::new(ov1).with_colour("#ff0000").unwrap();
        o1.alpha = 0.4;
        desegnos_core::patch_fill_overlay(&mut code, card_a, 1440.0, ov1, Some(o1), None).unwrap();
        let mut o2 = FillOverlay::new(ov2).with_colour("#0000ff").unwrap();
        o2.alpha = 0.5;
        desegnos_core::patch_fill_overlay(&mut code, card_a, 1440.0, ov2, Some(o2), None).unwrap();
        let png_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let mut o2_img = FillOverlay::new(ov2).with_image(png_uri).unwrap();
        o2_img.alpha = 1.0;
        desegnos_core::patch_fill_overlay(&mut code, card_a, 1440.0, ov2, Some(o2_img), None).unwrap();
        let read_two = desegnos_core::read_fill_overlays(&SharedPageCode::new(code.clone()), card_a, 1440.0, None).unwrap();
        assert_eq!(read_two.len(), 2, "data:image/png;base64,... semicolon must not truncate pseudo overlay readback: {read_two:?}");
        assert!(read_two.iter().any(|o| o.id == ov1) && read_two.iter().any(|o| o.id == ov2));
        desegnos_core::patch_fill_overlay(&mut code, card_a, 1440.0, ov2, None, None).unwrap();
        let read_one = desegnos_core::read_fill_overlays(&SharedPageCode::new(code), card_a, 1440.0, None).unwrap();
        assert_eq!(read_one.len(), 1, "removing PNG pseudo overlay #2 must leave only overlay #1");
        assert_eq!(read_one[0].id, ov1);

        if let Ok(req_path) = std::env::var("DESEGNOS_ORACLE_OVERLAY_REQ")
            && let Ok(out_path) = std::env::var("DESEGNOS_ORACLE_OVERLAY_OUT")
        {
            let req: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&req_path).unwrap()).unwrap();
            let mut ocode = PageCode {
                html: req["html"].as_str().unwrap().to_owned(),
                css: req["css"].as_str().unwrap().to_owned(),
                js: String::new(),
            };
            let target = Uuid::parse_str(req["element_id"].as_str().unwrap()).unwrap();
            let width = req["width"].as_f64().unwrap();
            let id1 = Uuid::parse_str(req["ov1"].as_str().unwrap()).unwrap();
            let id2 = Uuid::parse_str(req["ov2"].as_str().unwrap()).unwrap();
            let png = req["png_uri"].as_str().unwrap();
            let mut r1 = FillOverlay::new(id1).with_colour("#ff0000").unwrap();
            r1.alpha = 0.35;
            desegnos_core::patch_fill_overlay(&mut ocode, target, width, id1, Some(r1), None).unwrap();
            let mut r2 = FillOverlay::new(id2).with_colour("#00ff00").unwrap();
            r2.alpha = 0.4;
            desegnos_core::patch_fill_overlay(&mut ocode, target, width, id2, Some(r2), None).unwrap();
            let mut r2_img = FillOverlay::new(id2).with_image(png).unwrap();
            r2_img.alpha = 1.0;
            desegnos_core::patch_fill_overlay(&mut ocode, target, width, id2, Some(r2_img), None).unwrap();
            let read_before_rm = desegnos_core::read_fill_overlays(&SharedPageCode::new(ocode.clone()), target, width, None).unwrap();
            let css_with_png = ocode.css.clone();
            desegnos_core::patch_fill_overlay(&mut ocode, target, width, id2, None, None).unwrap();
            let read_after_rm = desegnos_core::read_fill_overlays(&SharedPageCode::new(ocode.clone()), target, width, None).unwrap();
            let out = serde_json::json!({
                "read_before_count": read_before_rm.len(),
                "read_after_count": read_after_rm.len(),
                "css_with_png": css_with_png,
                "css_after_remove": ocode.css,
            });
            std::fs::write(out_path, out.to_string()).unwrap();
        }
    }

    {
        let vars = BTreeSet::from(["--bg".to_owned()]);
        assert!(!desegnos_core::css_value_references_any_var("var(--bg-hover)", &vars));
        assert!(desegnos_core::css_value_references_any_var("var(--bg, #fff)", &vars));
    }

    {
        let cases: [(&str, f64, fn(Uuid) -> String, &str); 4] = [
            (
                "inline_overridden_by_class_inherit_important",
                800.0,
                |id: Uuid| format!(r#"<main><div class="parent"><div data-d="{id}" class="child" style="--bg: #ffffff">A</div></div></main>"#),
                ".parent { --bg: #112233; } .parent:hover { --bg: #ff00aa; } .child { --bg: inherit !important; background-color: var(--bg); }",
            ),
            (
                "layered_important_inherit_beats_unlayered_important",
                800.0,
                |id: Uuid| format!(r#"<main><div class="parent"><div data-d="{id}" class="child">A</div></div></main>"#),
                "@layer a { .child { --bg: inherit !important; } } .parent { --bg: #112233; } .parent:hover { --bg: #ff00aa; } .child { --bg: #ffffff !important; background-color: var(--bg); }",
            ),
            (
                "inactive_media_shadow_at_800px",
                800.0,
                |id: Uuid| format!(r#"<main><div class="parent"><div data-d="{id}" class="child">A</div></div></main>"#),
                ".parent { --bg: #112233; } .parent:hover { --bg: #ff00aa; } .child { background-color: var(--bg); } @media (min-width: 1200px) { .child { --bg: #ffffff; } }",
            ),
            (
                "direct_hover_important_beats_normal_inline_var",
                800.0,
                |id: Uuid| format!(r#"<main><div data-d="{id}" class="child" style="--bg: #1a2b3c">A</div></main>"#),
                ".child { background-color: var(--bg); } .child:hover { --bg: #ff00aa !important; }",
            ),
        ];
        for (name, width, mk_html, css) in cases {
            let id = Uuid::new_v4();
            let html = mk_html(id);
            let res = CascadeWriter::write_scoped_property(
                &html,
                css,
                id,
                width,
                CascadeState::Default,
                "background-color",
                "#008877",
            );
            assert!(res.verified, "{name}: write_scoped_property must succeed: {}", res.css);
            let lens = CascadeLens::new(&html, &res.css, width);
            let rest = lens.get(id, CascadeState::Default, "background-color").unwrap();
            assert_eq!(rest.resolved_value.to_ascii_lowercase(), "#008877", "{name} rest");
            if css.contains(".parent:hover") {
                assert!(
                    res.css.contains(":not(.parent:hover *)"),
                    "{name}: resting override must exclude ancestor .parent:hover so inherited --bg stays live: {}",
                    res.css
                );
            } else {
                let hov = lens.get(id, CascadeState::Hover, "background-color").unwrap();
                assert_eq!(hov.resolved_value.to_ascii_lowercase(), "#ff00aa", "{name} hover preserved: {}", res.css);
            }
        }
    }

    {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let sp = Uuid::new_v4();
        let html = format!(
            r#"<main><div class="flx"><div data-d="{a}" class="fa">A</div><div data-d="{b}" class="fb">B</div></div><p><span data-d="{sp}">inline</span></p></main>"#
        );
        let css = r#"
            .flx { display: flex; width: 250px; gap: 10px; height: 90px; }
            .fa { width: 180px; height: 40px; margin: 0 0 0 auto; }
            .fb { width: 180px; height: 40px; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        let rev_before_span = session.project().revision;
        assert!(
            exec(
                &mut session,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: desktop,
                    edit: DocumentStructure::Group {
                        group_id: Uuid::new_v4(),
                        rects: BTreeMap::from([(sp, Rect { x: 0.0, y: 0.0, width: 40.0, height: 18.0 })]),
                        stack: true,
                    },
                },
            )
            .is_err(),
            "non-replaced inline <span> wrap must refuse atomically"
        );
        assert_eq!(session.project().revision, rev_before_span);

        let grp = Uuid::new_v4();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: grp,
                    rects: BTreeMap::from([(a, Rect { x: 0.0, y: 0.0, width: 120.0, height: 40.0 })]),
                    stack: true,
                },
            },
        )
        .unwrap();
        let wrapped = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens = CascadeLens::from_shared(&wrapped, 1440.0);
        let grp_flex = lens.get(grp, CascadeState::Default, "flex").map(|d| d.resolved_value);
        assert!(
            matches!(grp_flex.as_deref(), Some("0 1 auto" | "0 auto" | "initial")),
            "default flex wrapper must allow shrinking (0 1 auto / 0 auto), got {grp_flex:?}: {}",
            wrapped.css
        );
        assert_eq!(
            lens.get(grp, CascadeState::Default, "width").map(|d| d.resolved_value),
            Some("180px".into()),
            "wrapper must own child authored width: {}",
            wrapped.css
        );
        assert_eq!(
            lens.get(grp, CascadeState::Default, "height").map(|d| d.resolved_value),
            Some("40px".into()),
            "wrapper must own child authored height: {}",
            wrapped.css
        );
        assert!(
            wrapped.css.contains("desegnos-stack-child-reset:"),
            "child resets must live in reversible marker block: {}",
            wrapped.css
        );

        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Ungroup {
                    group_id: grp,
                    rects: BTreeMap::from([(a, Rect { x: 0.0, y: 0.0, width: 120.0, height: 40.0 })]),
                },
            },
        )
        .unwrap();
        let ungrouped = SharedPageCode::new(layout_code(&session, page, desktop));
        let u_lens = CascadeLens::from_shared(&ungrouped, 1440.0);
        assert!(
            !ungrouped.css.contains("desegnos-stack-child-reset:"),
            "ungroup must strip stack child reset block: {}",
            ungrouped.css
        );
        assert!(
            u_lens.get(a, CascadeState::Default, "position").is_none_or(|d| d.resolved_value != "absolute"),
            "in-flow Stack ungroup must NOT stamp position: absolute: {}",
            ungrouped.css
        );
    }

    {
        let upper_png = "DATA:IMAGE/PNG;BASE64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let (mime, bytes) = desegnos_core::limits::decode_imported_image_data_uri(upper_png).unwrap();
        assert_eq!(mime, "image/png");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        let pct_svg = "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2210%22%20height%3D%2210%22%3E%3Crect%20width%3D%2210%22%20height%3D%2210%22%20fill%3D%22%23ff6600%22%2F%3E%3C%2Fsvg%3E";
        let (svg_mime, svg_bytes) = desegnos_core::limits::decode_imported_image_data_uri(pct_svg).unwrap();
        assert_eq!(svg_mime, "image/svg+xml");
        assert!(std::str::from_utf8(&svg_bytes).unwrap().contains("#ff6600"));

        let utf8_svg = "data:image/svg+xml;charset=UTF-8,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20viewBox%3D%220%200%208%208%22%3E%3Ccircle%20cx%3D%224%22%20cy%3D%224%22%20r%3D%224%22%2F%3E%3C%2Fsvg%3E";
        assert_eq!(desegnos_core::limits::decode_imported_image_data_uri(utf8_svg).unwrap().0, "image/svg+xml");

        let bad_svg = "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%3E%3Cscript%3Ealert(1)%3C%2Fscript%3E%3C%2Fsvg%3E";
        assert!(desegnos_core::limits::decode_imported_image_data_uri(bad_svg).is_err());
        assert!(desegnos_core::limits::decode_imported_image_data_uri("data:image/png;base64,!!!").is_err());
    }

    {
        let locked_id = Uuid::new_v4();
        let free_id = Uuid::new_v4();
        let html = format!(
            r#"<style>.locked {{ color: #112233; }}</style><main><div class="theme default" style="--paint: #112233"><div data-d="{locked_id}" class="locked">L</div></div><div data-d="{free_id}" class="free">F</div></main>"#
        );
        let css = r#"
            .locked { background-color: var(--paint); }
            .locked::before { content: ""; background: var(--before-accent); }
            :root { --before-accent: #112233; }
            .theme.accent .locked { opacity: 0.2; }
            .free { background-color: #445566; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: locked_id,
                    size_id: Some(desktop),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let base_rev = session.project().revision;
        let base = layout_code(&session, page, desktop);

        for bad_html in [
            base.html.replace("color: #112233", "background: #22aabb !important"),
            base.html.replace("--paint: #112233", "--paint: #ee3344"),
            base.html.replace("theme default", "theme accent"),
        ] {
            assert!(
                exec(
                    &mut session,
                    Command::SetLayoutCode {
                        page_id: page,
                        size_id: desktop,
                        code: PageCode { html: bad_html, ..base.clone() },
                    },
                )
                .is_err(),
                "HTML-side edit affecting locked artwork must refuse atomically"
            );
            assert_eq!(session.project().revision, base_rev);
        }

        assert!(
            exec(
                &mut session,
                Command::SetLayoutCode {
                    page_id: page,
                    size_id: desktop,
                    code: PageCode {
                        css: base.css.replace("--before-accent: #112233", "--before-accent: #ff0000"),
                        ..base.clone()
                    },
                },
            )
            .is_err(),
            "token consumed by .locked::before must refuse"
        );
        assert_eq!(session.project().revision, base_rev);

        let ok_css = format!("{}\n.free::before {{ content: \"ok\"; background: #22aa55; }}\n", base.css);
        exec(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code: PageCode { css: ok_css, ..base },
            },
        )
        .unwrap();
    }
}

#[test]
fn des350_v8_repros_shorthand_fill_read_negated_rest_wrap_insets_vars_multiblock_unpadded_base64_and_keyframe_locks() {
    {
        let c1 = Uuid::new_v4();
        let c2 = Uuid::new_v4();
        let c3 = Uuid::new_v4();
        let c4 = Uuid::new_v4();
        let c5 = Uuid::new_v4();
        let html = format!(
            r#"<main><div data-d="{c1}" class="lit"></div><div data-d="{c2}" class="rgbs"></div><div data-d="{c3}" class="varbg"></div><div data-d="{c4}" class="nest"></div><div data-d="{c5}" class="over"></div></main>"#
        );
        let css = r#"
            :root { --bg: radial-gradient(circle, #11aa00 4px, transparent 4px) 0 0 / 20px 20px repeat #eeffaa; }
            .lit { background: radial-gradient(circle, #11aa00 4px, transparent 4px) 0 0 / 20px 20px repeat #eeffaa; width: 100px; height: 80px; }
            .rgbs { background: radial-gradient(circle, #11aa00 4px, transparent 4px) 0 0 / 20px 20px repeat rgb(238, 255, 170); width: 100px; height: 80px; }
            .varbg { background: var(--bg); width: 100px; height: 80px; }
            .nest { background: var(--missing, var(--bg)); width: 100px; height: 80px; }
            .over { background-color: #112233; background: radial-gradient(circle, #11aa00 4px, transparent 4px) 0 0 / 20px 20px repeat #ffdddd; width: 100px; height: 80px; }
        "#;
        let (session, page, desktop, _) = two_layout_session(html, css.into());
        let p = session.project().page(page).unwrap();
        let elems = editor_layout_elements(session.project(), p, desktop);
        let find_fill = |id: Uuid| -> Option<String> {
            fn walk(list: &[Element], id: Uuid) -> Option<Option<String>> {
                for el in list {
                    if el.id == id {
                        return Some(el.style.fill.clone());
                    }
                    if let Some(found) = walk(&el.children, id) {
                        return Some(found);
                    }
                }
                None
            }
            walk(&elems, id).flatten()
        };
        assert_eq!(find_fill(c1).as_deref(), Some("#eeffaa"));
        assert_eq!(find_fill(c2).as_deref(), Some("#eeffaa"));
        assert_eq!(find_fill(c3).as_deref(), Some("#eeffaa"));
        assert_eq!(find_fill(c4).as_deref(), Some("#eeffaa"));
        assert_eq!(find_fill(c5).as_deref(), Some("#ffdddd"));
    }

    {
        for (neg, pos, st) in [
            (":not(:hover)", ":hover", CascadeState::Hover),
            (":not(:focus)", ":focus", CascadeState::Focus),
        ] {
            let id = Uuid::new_v4();
            let html = format!(r#"<main><button data-d="{id}" class="child">Btn</button></main>"#);
            let css = format!(
                ".child{neg} {{ --bg: #112233; }} .child{pos} {{ --bg: #ff00aa; }} .child {{ background: var(--bg); }}"
            );
            let res = CascadeWriter::write_scoped_property(
                &html,
                &css,
                id,
                800.0,
                CascadeState::Default,
                "background-color",
                "#008877",
            );
            assert!(res.verified, "negated rest selector must verify: {}", res.css);
            assert!(
                !res.css.contains(&format!(":not(.child{neg})")),
                "must never emit impossible double negation :not(.child{neg}): {}",
                res.css
            );
            let lens = CascadeLens::new(&html, &res.css, 800.0);
            assert_eq!(
                lens.get(id, CascadeState::Default, "background-color")
                    .map(|d| d.resolved_value.to_ascii_lowercase()),
                Some("#008877".into())
            );
            assert_eq!(
                lens.get(id, st, "background-color")
                    .map(|d| d.resolved_value.to_ascii_lowercase()),
                Some("#ff00aa".into())
            );
        }
    }

    {
        let rel_id = Uuid::new_v4();
        let var_id = Uuid::new_v4();
        let imp_id = Uuid::new_v4();
        let b1 = Uuid::new_v4();
        let b2 = Uuid::new_v4();
        let b3 = Uuid::new_v4();
        let html = format!(
            r#"<main><div class="blk"><div data-d="{rel_id}" class="rel">R</div><div data-d="{var_id}" class="lvar">V</div><div data-d="{b1}" class="b">1</div><div data-d="{b2}" class="b">2</div><div data-d="{b3}" class="b">3</div></div><div class="flx"><div data-d="{imp_id}" class="fi imp" style="width: 150px !important">I</div></div></main>"#
        );
        let css = r#"
            .blk { width: 400px; }
            .rel { position: relative; inset-inline-start: 25px; inset-block-start: 14px; width: 130px; height: 65px; }
            .lvar { --local-width: 120px; width: var(--local-width); height: 40px; }
            .b { width: 100px; height: 50px; }
            .flx { display: flex; width: 220px; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());

        let g_rel = Uuid::new_v4();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: g_rel,
                    rects: BTreeMap::from([(rel_id, Rect { x: 25.0, y: 14.0, width: 130.0, height: 65.0 })]),
                    stack: true,
                },
            },
        )
        .unwrap();
        let code_rel = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens_rel = CascadeLens::from_shared(&code_rel, 1440.0);
        assert_eq!(lens_rel.get(g_rel, CascadeState::Default, "inset-inline-start").map(|d| d.resolved_value), Some("25px".into()));
        assert_eq!(lens_rel.get(g_rel, CascadeState::Default, "inset-block-start").map(|d| d.resolved_value), Some("14px".into()));

        let g_var = Uuid::new_v4();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: g_var,
                    rects: BTreeMap::from([(var_id, Rect { x: 0.0, y: 0.0, width: 120.0, height: 40.0 })]),
                    stack: true,
                },
            },
        )
        .unwrap();
        let code_var = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens_var = CascadeLens::from_shared(&code_var, 1440.0);
        assert_eq!(lens_var.get(g_var, CascadeState::Default, "width").map(|d| d.resolved_value), Some("120px".into()));

        let rev_before_imp = session.project().revision;
        assert!(
            exec(
                &mut session,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: desktop,
                    edit: DocumentStructure::Group {
                        group_id: Uuid::new_v4(),
                        rects: BTreeMap::from([(imp_id, Rect { x: 0.0, y: 0.0, width: 116.0, height: 40.0 })]),
                        stack: true,
                    },
                },
            )
            .is_err(),
            "inline !important width must refuse atomically"
        );
        assert_eq!(session.project().revision, rev_before_imp);

        let g_multi = Uuid::new_v4();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: g_multi,
                    rects: BTreeMap::from([
                        (b1, Rect { x: 0.0, y: 0.0, width: 100.0, height: 50.0 }),
                        (b2, Rect { x: 0.0, y: 50.0, width: 100.0, height: 50.0 }),
                    ]),
                    stack: true,
                },
            },
        )
        .unwrap();
        let code_multi = SharedPageCode::new(layout_code(&session, page, desktop));
        let lens_multi = CascadeLens::from_shared(&code_multi, 1440.0);
        assert!(
            lens_multi.get(g_multi, CascadeState::Default, "position").is_none_or(|d| d.resolved_value != "absolute"),
            "contiguous multi-block Stack wrap must stay in-flow: {}",
            code_multi.css
        );
    }

    {
        let unpadded_png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg";
        let (mime, bytes) = desegnos_core::limits::decode_imported_image_data_uri(unpadded_png).unwrap();
        assert_eq!(mime, "image/png");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        let avif_uri = "data:image/avif;base64,AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAADrbWV0YQAAAAAAAAAhaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAAAAAAAOcGl0bQAAAAAAAQAAAB5pbG9jAAAAAEQAAAEAAQAAAAEAAAETAAAAIgAAAChpaW5mAAAAAAABAAAAGmluZmUCAAAAAAEAAGF2MDFDb2xvcgAAAABqaXBycAAAAEtpcGNvAAAAFGlzcGUAAAAAAAAAEAAAABAAAAAQcGl4aQAAAAADCAgIAAAADGF2MUOBAAwAAAAAE2NvbHJuY2x4AAEADQAGgAAAABdpcG1hAAAAAAAAAAEAAQQBAoMEAAAAKm1kYXQSAAoJGAz/2CAhoNCAMhMQAAAAFLm5TqlNETA+IIq/J+SA";
        let (amime, abytes) = desegnos_core::limits::decode_imported_image_data_uri(avif_uri).unwrap();
        assert_eq!(amime, "image/avif");
        assert!(desegnos_core::limits::is_valid_avif_bytes(&abytes));
        assert!(desegnos_core::limits::decode_imported_image_data_uri("data:image/avif;base64,bm90LWF2aWY").is_err());
    }

    {
        let locked_id = Uuid::new_v4();
        let free_id = Uuid::new_v4();
        let html = format!(
            r#"<main><div class="wrap" style="opacity: 0.9"><div data-d="{locked_id}" class="card">L</div></div><div data-d="{free_id}" class="free">F</div></main>"#
        );
        let css = r#"
            @keyframes tint { from, to { background: #112233; } }
            @keyframes freeAnim { from, to { background: #445566; } }
            .wrap { --fade: 0.8; opacity: var(--fade); filter: brightness(1); }
            .card { animation: tint 1s -0.5s infinite paused; width: 100px; height: 80px; }
            .free { animation: freeAnim 1s -0.5s infinite paused; width: 100px; height: 80px; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: locked_id,
                    size_id: Some(desktop),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let rev0 = session.project().revision;
        let base = layout_code(&session, page, desktop);
        for bad_css in [
            base.css.replace("background: #112233;", "background: #ee3344;"),
            base.css.replace("--fade: 0.8;", "--fade: 0.3;"),
            base.css.replace("brightness(1)", "brightness(0.5)"),
            base.css.replace("opacity: var(--fade);", "opacity: 0.3;"),
        ] {
            assert!(
                exec(
                    &mut session,
                    Command::SetLayoutCode {
                        page_id: page,
                        size_id: desktop,
                        code: PageCode { css: bad_css, ..base.clone() },
                    },
                )
                .is_err(),
                "locked keyframes or ancestor compositing/token mutation must refuse atomically"
            );
            assert_eq!(session.project().revision, rev0);
        }
        assert!(
            exec(
                &mut session,
                Command::SetLayoutCode {
                    page_id: page,
                    size_id: desktop,
                    code: PageCode {
                        html: base.html.replace("opacity: 0.9", "opacity: 0.2"),
                        ..base.clone()
                    },
                },
            )
            .is_err(),
            "ancestor inline opacity edit must refuse atomically"
        );
        assert_eq!(session.project().revision, rev0);
        exec(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code: PageCode {
                    css: base.css.replace("background: #445566;", "background: #22aa55;"),
                    ..base
                },
            },
        )
        .unwrap();
    }
}

#[test]
fn des350_v9_repros_negated_ancestor_rest_token_priority_flex_grid_wrap_and_var_anim_layout_locks() {
    {
        let child_id = Uuid::new_v4();
        let html = format!(
            r#"<div class="parent"><div data-d="{child_id}" class="child">Card</div></div>"#
        );
        let css = ".parent:not(:hover){--bg:#112233}.parent:hover{--bg:#ff00aa}.child{background:var(--bg)}";
        let res = CascadeWriter::write_scoped_property(
            &html,
            css,
            child_id,
            1440.0,
            CascadeState::Default,
            "background-color",
            "#008877",
        );
        assert!(res.verified, "rest fill on child under .parent:not(:hover) must verify");
        assert!(
            !res.css.contains(":not(.parent:not(:hover) *)"),
            "must not emit mutually exhaustive :not(.parent:not(:hover) *): {}",
            res.css
        );
        assert!(
            res.css.contains(":not(.parent:hover *)"),
            "must preserve positive ancestor hover guard: {}",
            res.css
        );
    }

    {
        let a_id = Uuid::new_v4();
        let b_id = Uuid::new_v4();
        let html = format!(
            r#"<main style="width:400px"><div data-d="{a_id}" class="a special">A</div><div data-d="{b_id}" class="b">B</div></main>"#
        );
        let css = ".a.special{--w:123px}.a{--w:276px;width:var(--w);height:50px}.b{width:100px;height:40px}";
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        let grp = Uuid::new_v4();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: desegnos_core::DocumentStructure::Group {
                    group_id: grp,
                    rects: BTreeMap::from([(a_id, Rect { x: 0.0, y: 0.0, width: 123.0, height: 50.0 })]),
                    stack: true,
                },
            },
        )
        .unwrap();
        let after = layout_code(&session, page, desktop);
        assert!(
            after.css.contains("--w: 123px") && !after.css.contains("--w: 276px;"),
            "wrapper must copy winning specificity --w:123px, not losing 276px: {}",
            after.css
        );
    }

    {
        let a_id = Uuid::new_v4();
        let html = format!(r#"<main><div data-d="{a_id}" class="a">A</div></main>"#);
        let css = ".a{--actual:127px;width:var(--actual);height:50px}.a:hover{--actual:170px}";
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        let grp = Uuid::new_v4();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: desegnos_core::DocumentStructure::Group {
                    group_id: grp,
                    rects: BTreeMap::from([(a_id, Rect { x: 0.0, y: 0.0, width: 127.0, height: 50.0 })]),
                    stack: true,
                },
            },
        )
        .unwrap();
        let after = layout_code(&session, page, desktop);
        assert!(
            !after.css.contains("--actual: 170px"),
            "wrapper must never copy :hover --actual:170px as rest width: {}",
            after.css
        );
    }

    {
        let f1 = Uuid::new_v4();
        let f2 = Uuid::new_v4();
        let f3 = Uuid::new_v4();
        let html = format!(
            r#"<main class="frow"><div data-d="{f1}" class="fi">1</div><div data-d="{f2}" class="fi">2</div><div data-d="{f3}" class="fi">3</div></main>"#
        );
        let css = ".frow{display:flex;flex-direction:row;gap:20px}.fi{width:80px;height:40px}";
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        let rev0 = session.project().revision;
        assert!(
            exec(
                &mut session,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: desktop,
                    edit: desegnos_core::DocumentStructure::Group {
                        group_id: Uuid::new_v4(),
                        rects: BTreeMap::from([
                            (f1, Rect { x: 0.0, y: 0.0, width: 80.0, height: 40.0 }),
                            (f3, Rect { x: 200.0, y: 0.0, width: 80.0, height: 40.0 }),
                        ]),
                        stack: true,
                    },
                },
            )
            .is_err(),
            "non-contiguous flex multi-wrap must refuse atomically"
        );
        assert_eq!(session.project().revision, rev0);

        let g_flex = Uuid::new_v4();
        exec(
            &mut session,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: desegnos_core::DocumentStructure::Group {
                    group_id: g_flex,
                    rects: BTreeMap::from([
                        (f1, Rect { x: 0.0, y: 0.0, width: 80.0, height: 40.0 }),
                        (f2, Rect { x: 100.0, y: 0.0, width: 80.0, height: 40.0 }),
                    ]),
                    stack: true,
                },
            },
        )
        .unwrap();
        let flex_after = layout_code(&session, page, desktop);
        assert!(
            flex_after.css.contains("flex-direction: row") && flex_after.css.contains("gap: 20px"),
            "contiguous flex row wrap must preserve parent axis and gap: {}",
            flex_after.css
        );

        let g1 = Uuid::new_v4();
        let g2 = Uuid::new_v4();
        let g3 = Uuid::new_v4();
        let ghtml = format!(
            r#"<main class="grd"><div data-d="{g1}" class="gi">1</div><div data-d="{g2}" class="gi">2</div><div data-d="{g3}" class="gi">3</div></main>"#
        );
        let gcss = ".grd{display:grid;grid-template-columns:repeat(3,100px);gap:15px}.gi{height:40px}";
        let (mut gsess, gp, gd, _) = two_layout_session(ghtml, gcss.into());
        let grev0 = gsess.project().revision;
        assert!(
            exec(
                &mut gsess,
                Command::StructureDocumentLayers {
                    page_id: gp,
                    size_id: gd,
                    edit: desegnos_core::DocumentStructure::Group {
                        group_id: Uuid::new_v4(),
                        rects: BTreeMap::from([
                            (g1, Rect { x: 0.0, y: 0.0, width: 100.0, height: 40.0 }),
                            (g2, Rect { x: 115.0, y: 0.0, width: 100.0, height: 40.0 }),
                        ]),
                        stack: true,
                    },
                },
            )
            .is_err(),
            "multi-item grid wrap must refuse atomically to prevent sibling track shift"
        );
        assert_eq!(gsess.project().revision, grev0);
    }

    {
        assert!(!desegnos_core::css_media_conditions_overlap(
            &["(prefers-color-scheme: light)".into()],
            &["(prefers-color-scheme: dark)".into()],
        ));
        assert!(desegnos_core::css_media_conditions_overlap(
            &["(prefers-color-scheme: light)".into()],
            &["(prefers-color-scheme: light)".into()],
        ));
    }

    {
        let locked_id = Uuid::new_v4();
        let free_id = Uuid::new_v4();
        let html = format!(
            r#"<main><div class="wrap"><div data-d="{locked_id}" class="card">L</div></div><div data-d="{free_id}" class="free">F</div></main>"#
        );
        let css = r#"
            @keyframes tint { from, to { background: #112233; } }
            @keyframes ancFade { from, to { opacity: 0.8; } }
            @keyframes otherAnim { from, to { background: #445566; } }
            :root { --anim-name: tint; --anim-full: tint 1s -0.5s infinite paused; }
            .wrap { padding: 20px; position: relative; left: 20px; animation: ancFade 1s -0.5s infinite paused; }
            .card { animation: var(--anim-name) 1s -0.5s infinite paused; width: 100px; height: 80px; }
            .free { animation: otherAnim 1s -0.5s infinite paused; width: 100px; height: 80px; }
        "#;
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        exec(
            &mut session,
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id: locked_id,
                    size_id: Some(desktop),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
        let rev0 = session.project().revision;
        let base = layout_code(&session, page, desktop);
        for bad_css in [
            base.css.replace("background: #112233;", "background: #ee3344;"),
            base.css.replace("opacity: 0.8;", "opacity: 0.3;"),
            base.css.replace("animation: ancFade", "animation: otherAnim"),
            base.css.replace("padding: 20px;", "padding: 60px;"),
            base.css.replace("left: 20px;", "left: 100px;"),
        ] {
            assert!(
                exec(
                    &mut session,
                    Command::SetLayoutCode {
                        page_id: page,
                        size_id: desktop,
                        code: PageCode { css: bad_css, ..base.clone() },
                    },
                )
                .is_err(),
                "var-backed keyframes, ancestor animation, and ancestor layout edits must refuse atomically"
            );
            assert_eq!(session.project().revision, rev0);
        }
        exec(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code: PageCode {
                    css: base.css.replace("background: #445566;", "background: #22aa55;"),
                    ..base
                },
            },
        )
        .unwrap();
    }
}

#[test]
fn des350_v10_repros_focus_within_rotate_multiwrap_translate_reparent_media_shadow_and_flow_sibling_locks() {
    {
        let child_id = Uuid::new_v4();
        let html = format!(
            r#"<div class="parent"><button data-d="{child_id}" class="child">Go</button></div>"#
        );
        let css = ".parent:not(:focus-within){--bg:#112233}.parent:focus-within{--bg:#ff00aa}.child{background:var(--bg)}";
        let res = CascadeWriter::write_scoped_property(
            &html,
            css,
            child_id,
            1440.0,
            CascadeState::Default,
            "background-color",
            "#008877",
        );
        assert!(res.verified);
        assert!(!res.css.contains(":not(.parent:not(:focus-within) *)"), "{}", res.css);
        assert!(res.css.contains(":not(.parent:focus-within *)"), "{}", res.css);

        let d_css = ".child:not(:focus-within){--bg:#112233}.child:focus-within{--bg:#ff00aa}.child{background:var(--bg)}";
        let dres = CascadeWriter::write_scoped_property(
            &html,
            d_css,
            child_id,
            1440.0,
            CascadeState::Default,
            "background-color",
            "#008877",
        );
        assert!(dres.verified);
        assert!(!dres.css.contains(":not(.child:not(:focus-within))"), "{}", dres.css);
        assert!(dres.css.contains(":not(.child:focus-within)"), "{}", dres.css);
    }

    {
        let card = Uuid::new_v4();
        let html = format!(r#"<main><div data-d="{card}" class="card">R</div></main>"#);
        let css = ":root{--angle:10deg}.card{width:100px;height:50px;transform:rotate(var(--angle))}.card:hover{transform:scale(1.1)}";
        let (mut session, page, desktop, _) = two_layout_session(html, css.into());
        for target_deg in [45.0_f64, 0.0, -30.0] {
            exec(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id: card,
                        size_id: Some(desktop),
                        rotation: Some(target_deg),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
            let proj = desegnos_core::document_layer_projection(session.project(), page, desktop, card).unwrap();
            assert!(
                (proj.rotation - target_deg).abs() < 1e-4,
                "expected effective rotation {target_deg}, got {}",
                proj.rotation
            );
            let code = layout_code(&session, page, desktop);
            let lens = desegnos_core::CascadeLens::for_project(
                session.project(),
                session.project().page(page).unwrap().size(desktop).unwrap().code().unwrap(),
                1440.0,
            );
            let hover_tf = lens.get(card, CascadeState::Hover, "transform").map(|d| d.resolved_value);
            assert!(
                hover_tf.as_deref().is_some_and(|v| v.contains("scale(1.1)")),
                "hover scale(1.1) must survive resting rotation edit: {hover_tf:?}\n{}",
                code.css
            );
        }
    }

    {
        let f1 = Uuid::new_v4();
        let f2 = Uuid::new_v4();
        let f3 = Uuid::new_v4();
        let shrink_html = format!(
            r#"<main class="fr"><div data-d="{f1}" class="a">1</div><div data-d="{f2}" class="b">2</div><div data-d="{f3}" class="c">3</div></main>"#
        );
        let shrink_css = ".fr{display:flex;width:250px;gap:10px}.a{width:140px;height:40px}.b{width:125px;height:40px}.c{width:100px;height:40px}";
        let (mut sess, p, d, _) = two_layout_session(shrink_html, shrink_css.into());
        let r0 = sess.project().revision;
        assert!(
            exec(
                &mut sess,
                Command::StructureDocumentLayers {
                    page_id: p,
                    size_id: d,
                    edit: desegnos_core::DocumentStructure::Group {
                        group_id: Uuid::new_v4(),
                        rects: BTreeMap::from([
                            (f1, Rect { x: 0.0, y: 0.0, width: 88.219, height: 40.0 }),
                            (f2, Rect { x: 98.219, y: 0.0, width: 78.766, height: 40.0 }),
                        ]),
                        stack: true,
                    },
                },
            )
            .is_err(),
            "shrinking flex multi-wrap must refuse atomically"
        );
        assert_eq!(sess.project().revision, r0);

        let pct_html = format!(
            r#"<main class="fc"><div data-d="{f1}" class="p1">1</div><div data-d="{f2}" class="p2">2</div><div data-d="{f3}" class="p3">3</div></main>"#
        );
        let pct_css = ".fc{display:flex;flex-direction:column;height:300px;gap:10px}.p1{height:30%}.p2{height:25%}.p3{height:20%}";
        let (mut psess, pp, pd, _) = two_layout_session(pct_html, pct_css.into());
        let pr0 = psess.project().revision;
        assert!(
            exec(
                &mut psess,
                Command::StructureDocumentLayers {
                    page_id: pp,
                    size_id: pd,
                    edit: desegnos_core::DocumentStructure::Group {
                        group_id: Uuid::new_v4(),
                        rects: BTreeMap::from([
                            (f1, Rect { x: 0.0, y: 0.0, width: 100.0, height: 90.0 }),
                            (f2, Rect { x: 0.0, y: 100.0, width: 100.0, height: 75.0 }),
                        ]),
                        stack: true,
                    },
                },
            )
            .is_err(),
            "percentage-height flex multi-wrap must refuse atomically"
        );
        assert_eq!(psess.project().revision, pr0);

        let mc_html = format!(
            r#"<main><div data-d="{f1}" class="m">1</div><div data-d="{f2}" class="m">2</div><div data-d="{f3}" class="m">3</div></main>"#
        );
        let mc_css = ".m{height:50px;margin:45px 0}";
        let (mut msess, mp, md, _) = two_layout_session(mc_html, mc_css.into());
        let mr0 = msess.project().revision;
        assert!(
            exec(
                &mut msess,
                Command::StructureDocumentLayers {
                    page_id: mp,
                    size_id: md,
                    edit: desegnos_core::DocumentStructure::Group {
                        group_id: Uuid::new_v4(),
                        rects: BTreeMap::from([
                            (f1, Rect { x: 0.0, y: 45.0, width: 100.0, height: 50.0 }),
                            (f2, Rect { x: 0.0, y: 140.0, width: 100.0, height: 50.0 }),
                        ]),
                        stack: true,
                    },
                },
            )
            .is_err(),
            "block margin-collapse multi-wrap must refuse atomically"
        );
        assert_eq!(msess.project().revision, mr0);

        let dst = Uuid::new_v4();
        let child = Uuid::new_v4();
        let rp_html = format!(
            r#"<main><div data-d="{dst}" class="dst"></div><div data-d="{child}" class="mv">M</div></main>"#
        );
        let rp_css = ".dst{position:absolute;left:250px;top:100px;width:200px;height:200px;border:6px solid #000;padding:15px}.mv{position:absolute;left:30px;top:45px;width:60px;height:40px;transform:translate(20px,18px)}";
        let (mut rsess, rp, rd, _) = two_layout_session(rp_html, rp_css.into());
        exec(
            &mut rsess,
            Command::StructureDocumentLayers {
                page_id: rp,
                size_id: rd,
                edit: desegnos_core::DocumentStructure::Reparent {
                    parent: Some(dst),
                    before: Vec::new(),
                    next: None,
                    rects: BTreeMap::from([(child, Rect { x: 50.0, y: 63.0, width: 60.0, height: 40.0 })]),
                },
            },
        )
        .unwrap();
        let rp_after = layout_code(&rsess, rp, rd);
        let lens = desegnos_core::CascadeLens::from_shared(
            rsess.project().page(rp).unwrap().size(rd).unwrap().code().unwrap(),
            1440.0,
        );
        assert_eq!(lens.get(child, CascadeState::Default, "left").map(|d| d.resolved_value).as_deref(), Some("30px"), "{}", rp_after.css);
        assert_eq!(lens.get(child, CascadeState::Default, "top").map(|d| d.resolved_value).as_deref(), Some("45px"), "{}", rp_after.css);
    }

    {
        assert!(!desegnos_core::css_media_conditions_overlap(
            &["(prefers-color-scheme: light), (max-width: 299px)".into()],
            &["(prefers-color-scheme: dark) and (min-width: 300px)".into()],
        ));
        assert!(!desegnos_core::css_media_conditions_cover(
            &["(prefers-color-scheme: dark)".into()],
            &[],
        ));
    }

    {
        let free_id = Uuid::new_v4();
        let locked_id = Uuid::new_v4();
        let brand_id = Uuid::new_v4();
        let text_id = Uuid::new_v4();
        let sp_id = Uuid::new_v4();
        let html_unlocked = format!(
            r#"<main class="row"><div data-d="{free_id}" class="free">Hi</div><div data-d="{locked_id}" class="locked">L</div></main>"#
        );
        let html_locked = format!(
            r#"<main class="row"><div data-d="{free_id}" class="free">Hi</div><div data-d="{locked_id}" data-d-locked="true" class="locked">L</div></main>"#
        );
        let css = format!(
            ".row{{display:flex;gap:10px}}.free{{width:var(--token-sib-w);background-color:var(--colour-{brand_id})}}.locked{{--colour-{brand_id}:#aabbcc;background-color:var(--colour-{brand_id});font-style:var(--text-{text_id}-font-style);width:100px;height:60px}}"
        );
        let (mut session, page, desktop, _) = two_layout_session(html_unlocked, css.clone());
        exec(
            &mut session,
            Command::AddColourStyle {
                style: desegnos_core::ColourStyle {
                    id: brand_id,
                    name: "Brand".into(),
                    value: "#112233".into(),
                },
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::AddTextStyle {
                style: desegnos_core::TextStyle {
                    id: text_id,
                    name: "Body".into(),
                    font_family: "Inter".into(),
                    size: 16.0,
                    weight: 400,
                    line_height: 1.4,
                    letter_spacing: 0.0,
                    italic: false,
                },
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::UpdateDesignTokens {
                tokens: desegnos_core::DesignTokens {
                    spacing: vec![desegnos_core::TokenEntry {
                        id: sp_id,
                        name: "Sib W".into(),
                        value: "90px".into(),
                    }],
                    ..Default::default()
                },
            },
        )
        .unwrap();
        exec(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code: PageCode {
                    html: html_locked,
                    css,
                    ..Default::default()
                },
            },
        )
        .unwrap();
        let rev0 = session.project().revision;
        let base = layout_code(&session, page, desktop);

        assert!(
            exec(
                &mut session,
                Command::SetLayoutCode {
                    page_id: page,
                    size_id: desktop,
                    code: PageCode {
                        css: base.css.replace("width:var(--token-sib-w)", "width:180px"),
                        ..base.clone()
                    },
                },
            )
            .is_err(),
            "resizing preceding flex sibling must refuse atomically"
        );
        assert_eq!(session.project().revision, rev0);

        assert!(
            exec(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id: free_id,
                        size_id: Some(desktop),
                        visible: Some(false),
                        ..Default::default()
                    }],
                },
            )
            .is_err(),
            "hiding preceding flex sibling must refuse atomically"
        );
        assert_eq!(session.project().revision, rev0);

        assert!(
            exec(
                &mut session,
                Command::RemoveDocumentLayers {
                    page_id: page,
                    size_id: desktop,
                    ids: vec![free_id],
                },
            )
            .is_err(),
            "deleting preceding flex sibling must refuse atomically"
        );
        assert_eq!(session.project().revision, rev0);

        assert!(
            exec(
                &mut session,
                Command::ProjectFindReplace {
                    query: "Hi".into(),
                    replacement: "Much longer sibling text".into(),
                    scope: "text".into(),
                    case_sensitive: true,
                },
            )
            .is_err(),
            "Find&Replace expanding auto-sized preceding flex sibling must refuse atomically"
        );
        assert_eq!(session.project().revision, rev0);

        assert!(
            exec(
                &mut session,
                Command::UpdateDesignTokens {
                    tokens: desegnos_core::DesignTokens {
                        spacing: vec![desegnos_core::TokenEntry {
                            id: sp_id,
                            name: "Sib W".into(),
                            value: "180px".into(),
                        }],
                        ..Default::default()
                    },
                },
            )
            .is_err(),
            "spacing token consumed by preceding flex sibling must refuse atomically"
        );
        assert_eq!(session.project().revision, rev0);

        assert!(
            exec(
                &mut session,
                Command::UpdateTextStyle {
                    style: desegnos_core::TextStyle {
                        id: text_id,
                        name: "Body".into(),
                        font_family: "Inter".into(),
                        size: 16.0,
                        weight: 400,
                        line_height: 1.4,
                        letter_spacing: 0.0,
                        italic: true,
                    },
                },
            )
            .is_err(),
            "linked TextStyle italic toggle affecting locked layer must refuse atomically"
        );
        assert_eq!(session.project().revision, rev0);

        exec(
            &mut session,
            Command::UpdateColourStyle {
                style: desegnos_core::ColourStyle {
                    id: brand_id,
                    name: "Brand".into(),
                    value: "#ee3344".into(),
                },
            },
        )
        .unwrap();
        assert_eq!(session.project().revision, rev0 + 1);
        let after_lens = desegnos_core::CascadeLens::for_project(
            session.project(),
            session.project().page(page).unwrap().size(desktop).unwrap().code().unwrap(),
            1440.0,
        );
        assert_eq!(
            after_lens.get(locked_id, CascadeState::Default, "background-color").map(|d| d.resolved_value).as_deref(),
            Some("#aabbcc")
        );
        assert_eq!(
            after_lens.get(free_id, CascadeState::Default, "background-color").map(|d| d.resolved_value).as_deref(),
            Some("#ee3344")
        );
    }
}
