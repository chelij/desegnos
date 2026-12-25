use desegnos_core::{
    Appearance, Command, EditorCanvasCompiler, ElementKind, ElementPatch, Project, Rect, Session,
    SizingMode, Viewport, canvas_snapshot, empty_element,
};
use image::{DynamicImage, ImageFormat, RgbaImage};
use std::io::Cursor;
use uuid::Uuid;

fn fixtures() -> Vec<(&'static str, Vec<u8>)> {
    let mut raster = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(RgbaImage::from_pixel(
        384,
        128,
        image::Rgba([30, 210, 140, 255]),
    ))
    .write_to(&mut raster, ImageFormat::Png)
    .unwrap();
    vec![
        ("image/png", raster.into_inner()),
        ("image/svg+xml", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 384 128"><rect width="384" height="128" fill="#1ed28c"/></svg>"##.to_vec()),
    ]
}

fn project_with_picture(mime: &str, image: &[u8]) -> (Project, Uuid, Uuid, Uuid) {
    let project = Project::new(
        "Logo sizing".into(),
        Viewport {
            width: 960,
            height: 600,
        },
        Appearance::Light,
    )
    .unwrap();
    let page = project.pages[0].id;
    let layout = project.pages[0].base_size_id();
    let image_layer = empty_element(
        ElementKind::Image,
        Rect {
            x: 50.,
            y: 100.,
            width: 680.,
            height: 64.,
        },
    );
    let id = image_layer.id;
    let project = project
        .apply(
            project.revision,
            Command::InsertElements {
                page_id: page,
                size_id: Some(layout),
                parent_id: None,
                index: 0,
                elements: vec![image_layer],
                picture_data_uri: Some(desegnos_core::limits::image_data_uri(mime, image)),
            },
        )
        .unwrap();
    (project, page, layout, id)
}

#[test]
fn hugging_an_imported_png_or_svg_uses_its_ratio_without_losing_the_logo() {
    for (mime, bytes) in fixtures() {
        let (project, page, layout, logo) = project_with_picture(mime, &bytes);
        let mut session = Session::new(project).unwrap();
        for (width_mode, height_mode, expected) in [
            (SizingMode::Fit, SizingMode::Fixed, (192., 64.)),
            (SizingMode::Fixed, SizingMode::Fit, (192., 64.)),
            (SizingMode::Fit, SizingMode::Fit, (384., 128.)),
        ] {
            let image = session.project().element(logo).unwrap().1;
            let mut style = image.style.clone();
            style.sizing.width = width_mode;
            style.sizing.height = height_mode;
            session
                .execute(
                    session.project().revision,
                    Command::UpdateElements {
                        page_id: page,
                        patches: vec![ElementPatch {
                            id: logo,
                            size_id: Some(layout),
                            style: Some(style),
                            ..Default::default()
                        }],
                    },
                )
                .unwrap();
            let current = session.project();
            let rect = current.element(logo).unwrap().1.rect;
            assert_eq!((rect.width, rect.height), expected, "{mime}");
            assert_eq!(
                (rect.x, rect.y),
                (50., 100.),
                "Hug must not move the placed logo"
            );
            assert_eq!(
                canvas_snapshot(current, page, layout)
                    .unwrap()
                    .bounds
                    .get(&logo),
                Some(&rect)
            );
            let doc = EditorCanvasCompiler::default()
                .compile_layout(current.clone(), page, layout)
                .unwrap();
            assert!(
                doc.css.contains(&format!(
                    "width:calc({} * var(--desegnos-unit));height:calc({} * var(--desegnos-unit));",
                    expected.0, expected.1
                )),
                "{mime}: {}",
                doc.css
            );
        }
        for _ in 0..3 {
            session.undo().unwrap();
        }
        assert_eq!(session.project().element(logo).unwrap().1.rect.width, 680.);
    }
}

#[test]
fn opening_a_collapsed_hugged_logo_renders_nonzero_without_rewriting_the_project() {
    let (mime, bytes) = fixtures().pop().unwrap();
    let (mut project, page, layout, logo) = project_with_picture(mime, &bytes);
    let layer = &mut project.pages[0].sizes[0].legacy_elements_mut()[0];
    layer.style.sizing.width = SizingMode::Fit;
    layer.rect.width = 0.;
    let snapshot = canvas_snapshot(&project, page, layout).unwrap();
    assert_eq!(snapshot.bounds[&logo].width, 192.);
    let doc = EditorCanvasCompiler::default()
        .compile_layout(project.clone(), page, layout)
        .unwrap();
    assert!(doc.css.contains(
        "width:calc(192 * var(--desegnos-unit));height:calc(64 * var(--desegnos-unit));"
    ));
    assert_eq!(project.element(logo).unwrap().1.rect.width, 0.);
}
