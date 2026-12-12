// Matched cold/warm editor canvas compilation on a deterministic offline fixture.
// Run in the normal editor dev profile: cargo run --locked -p desegnos-core --example canvas_compile_benchmark -- 20
use base64::{Engine as _, engine::general_purpose::STANDARD};
use desegnos_core::{
    Appearance, BoundaryKind, CanvasDocument, EditorCanvasCompiler, ElementKind, OutputType, Page,
    PageCode, PageSize, Project, Rect, ReferenceItem, ReferenceKind, Viewport, empty_element,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

const PAGES: usize = 16;
const WIDTHS: [(u32, u32); 3] = [(1440, 1440), (768, 1220), (390, 1060)];
const BOXES: usize = 128;
const PARAGRAPHS: usize = 16;
const NODES_PER_LAYOUT: usize = BOXES + PARAGRAPHS + 4;

fn id(group: u64, number: usize) -> Uuid {
    Uuid::from_u128(((group as u128) << 64) | (number as u128 + 1))
}

fn route(i: usize) -> String {
    match i {
        0 => "/".to_owned(),
        15 => "/reference-book".to_owned(),
        _ => format!("/chapter-{i:02}"),
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn fixture() -> Project {
    let mut project = Project::new(
        "Canvas compiler reference book".into(),
        Viewport {
            width: 1440,
            height: 1440,
        },
        Appearance::Light,
    )
    .unwrap();
    project.id = id(1, 0);
    project.home_page_id = id(2, 0);
    project.pages.clear();
    for (index, color) in ["#283450", "#4e2542"].into_iter().enumerate() {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="64"><rect width="80" height="64" rx="8" fill="{color}"/><circle cx="45" cy="22" r="9" fill="white"/></svg>"#
        );
        project.pictures.insert(
            id(5, index),
            Arc::from(format!(
                "data:image/svg+xml;base64,{}",
                STANDARD.encode(svg)
            )),
        );
    }
    for i in 0..PAGES {
        let picture = id(5, i % 2);
        let color = format!("#{:06x}", 0x212946 + (0x3053 * i));
        let mut sizes = Vec::new();
        for (variant, (width, height)) in WIDTHS.into_iter().enumerate() {
            let px = width as f64;
            let columns: usize = [16, 12, 8][variant];
            let stride = (px - 48.0) / columns as f64;
            let artboard_n = i * WIDTHS.len() + variant;
            let mut elements = Vec::new();
            for n in 0..BOXES {
                let mut shape = empty_element(
                    if n % 7 == 0 {
                        ElementKind::Ellipse
                    } else {
                        ElementKind::Box
                    },
                    rect(
                        24.0 + (n % columns) as f64 * stride,
                        24.0 + (n / columns) as f64 * 36.0,
                        stride - 4.0,
                        28.0,
                    ),
                );
                shape.id = id(4, artboard_n * NODES_PER_LAYOUT + elements.len());
                shape.style.fill = Some(if n % 2 == 0 {
                    color.clone()
                } else {
                    "#e5e7eb".into()
                });
                elements.push(shape);
            }
            for n in 0..PARAGRAPHS {
                let mut text = empty_element(
                    ElementKind::Text,
                    rect(24.0, 612. + n as f64 * 20., (px - 48.).min(460.), 21.),
                );
                text.id = id(4, artboard_n * NODES_PER_LAYOUT + elements.len());
                text.text = format!(
                    "{} {} • layout {} paragraph {n}",
                    if i == 15 { "Reference book" } else { "Chapter" },
                    i,
                    width
                );
                text.style.text_style.font_family = "Archivo".into();
                elements.push(text);
            }
            let local_route = route((i + 1) % PAGES);
            for (j, kind) in [
                ElementKind::Image,
                ElementKind::Image,
                ElementKind::Embed,
                ElementKind::Link,
            ]
            .into_iter()
            .enumerate()
            {
                let mut element = empty_element(
                    kind,
                    rect(
                        24. + (j % 2) as f64 * 92.,
                        if j < 2 { 930. } else { 1000. },
                        80.,
                        56.,
                    ),
                );
                element.id = id(4, artboard_n * NODES_PER_LAYOUT + elements.len());
                if j < 2 {
                    element.image = Some(picture);
                }
                if j == 2 {
                    element.url = Some(local_route.clone());
                }
                if j == 3 {
                    element.text = "Open reference book".into();
                    element.url = Some(if i == 15 {
                        local_route.clone()
                    } else {
                        "/reference-book".into()
                    });
                }
                elements.push(element);
            }
            assert_eq!(elements.len(), NODES_PER_LAYOUT);
            sizes.push(PageSize {
                id: id(3, artboard_n),
                label: ["Desktop", "Tablet", "Phone"][variant].into(),
                width,
                height,
                kind: BoundaryKind::Page,
                x: [0., 1560., 2448.][variant],
                y: 1660. * i as f64,
                elements: elements.into(),
                code: None,
            });
        }
        project.pages.push(Page {
            id: id(2, i),
            name: if i == 15 {
                "Reference book".into()
            } else {
                format!("Chapter {i:02}")
            },
            path: route(i),
            included: true,
            output: OutputType::Webpage,
            sizes,
            background: "#ffffff".into(),
            appearance: None,
        });
    }
    let mut cover = empty_element(ElementKind::Text, rect(0., 0., 280., 64.));
    cover.id = id(7, 0);
    cover.text = "Source notes for the reference book".into();
    project.reference.push(ReferenceItem {
        id: id(6, 0),
        rect: rect(3080., 24., 280., 64.),
        kind: ReferenceKind::Element {
            element: Box::new(cover),
        },
    });
    project.reference.push(ReferenceItem {
        id: id(6, 1),
        rect: rect(3080., 124., 300., 74.),
        kind: ReferenceKind::Note { text: "Synthetic artwork. The reference book route and linked pages are included in every cold export.".into() },
    });
    project.validate().unwrap();
    project
}

fn code(serial: usize) -> PageCode {
    PageCode {
        html: format!(
            "<!doctype html><html><head><title>Reference book</title></head><body><article data-edit=\"{serial}\">Reference chapter {serial}<a href=\"chapter-01.html\">Next</a></article></body></html>"
        ),
        css: format!(
            "article{{background:#eee;--bench-edit:{serial};margin-left:{}px}}",
            12 + serial
        ),
        js: format!("document.body.dataset.benchmark='{serial}';"),
    }
}

fn timed(
    compiler: &mut EditorCanvasCompiler,
    snapshot: Project,
    page: Uuid,
    layout: Uuid,
) -> (CanvasDocument, f64) {
    let time = Instant::now();
    let document = compiler
        .compile_layout(black_box(snapshot), page, layout)
        .unwrap();
    let ms = time.elapsed().as_secs_f64() * 1000.;
    (document, ms)
}

fn digest(doc: &CanvasDocument) -> String {
    let mut digest = Sha256::new();
    for (name, bytes) in [
        ("html", doc.html.as_bytes()),
        ("css", doc.css.as_bytes()),
        ("js", doc.js.as_bytes()),
    ]
    .into_iter()
    .chain(
        doc.assets
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_slice())),
    ) {
        digest.update(name.len().to_le_bytes());
        digest.update(name.as_bytes());
        digest.update(bytes.len().to_le_bytes());
        digest.update(bytes);
    }
    format!("{:x}", digest.finalize())
}

fn report<I: IntoIterator<Item = f64>>(sample: I) -> String {
    let mut values: Vec<_> = sample.into_iter().collect();
    values.sort_by(f64::total_cmp);
    let n = values.len();
    let median = if n % 2 == 0 {
        (values[n / 2 - 1] + values[n / 2]) * 0.5
    } else {
        values[n / 2]
    };
    let p95 = values[(95 * n).div_ceil(100) - 1];
    format!("n={n} p50={median:.3} ms p95={p95:.3} ms")
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let samples: usize = args.get(1).map(|a| a.parse().unwrap()).unwrap_or(20);
    assert!(samples > 0);
    let model = fixture();
    if let Some(path) = args.get(2) {
        std::fs::write(path, serde_json::to_vec_pretty(&model).unwrap()).unwrap();
    }
    eprintln!(
        "pages={PAGES} layouts_per_page={} nodes_per_layout={NODES_PER_LAYOUT} unique_pictures={} references={} planned_linked_routes={}",
        WIDTHS.len(),
        model.pictures.len(),
        model.reference.len(),
        model.pages.len() - 1
    );
    let page = model.home_page_id;
    let samples_log = &mut BTreeMap::<_, Vec<(f64, f64)>>::new();
    println!("kind,viewport,edit,order,cold_ms,warm_ms,digest,asset_count");
    for (variant, (width, _)) in WIDTHS.into_iter().enumerate() {
        for kind in ["geometry", "code"] {
            let mut project = model.clone();
            let layout = project.pages[0].sizes[variant].id;
            if kind == "code" {
                project.pages[0].sizes[variant].code = Some(code(0));
            }
            let mut warm_compiler = EditorCanvasCompiler::default();
            let first = warm_compiler
                .compile_layout(project.clone(), page, layout)
                .unwrap();
            assert_eq!(
                first,
                CanvasDocument::for_editor_layout(&project, page, layout).unwrap()
            );
            let link_path = "reference-book.html";
            assert!(
                first.assets.contains_key(link_path),
                "the linked reference page is compiled"
            );
            let mut previous_digest = digest(&first);
            for n in 1..=samples + 2 {
                project.revision += 1;
                let size = &mut project.pages[0].sizes[variant];
                if kind == "geometry" {
                    size.elements[n % BOXES].rect.x += 1.0 + n as f64 * 0.15;
                } else {
                    size.code = Some(code(n));
                }
                let warm_snapshot = project.clone();
                let cold_snapshot = project.clone();
                let mut fresh = EditorCanvasCompiler::default();
                let (warm, cold, order) = if n % 2 == 1 {
                    let a = timed(&mut warm_compiler, warm_snapshot, page, layout);
                    let b = timed(&mut fresh, cold_snapshot, page, layout);
                    (a, b, "warm-first")
                } else {
                    let b = timed(&mut fresh, cold_snapshot, page, layout);
                    let a = timed(&mut warm_compiler, warm_snapshot, page, layout);
                    (a, b, "cold-first")
                };
                assert_eq!(
                    warm.0, cold.0,
                    "canvas mismatch for {kind} edit {n} at {width}px"
                );
                let digest = digest(&warm.0);
                assert_ne!(
                    digest, previous_digest,
                    "fixture edit failed to change the output"
                );
                previous_digest = digest.clone();
                if n > 2 {
                    println!(
                        "{kind},{width},{},{order},{:.3},{:.3},{digest},{}",
                        n - 2,
                        cold.1,
                        warm.1,
                        warm.0.assets.len()
                    );
                    samples_log
                        .entry((kind, width))
                        .or_default()
                        .push((cold.1, warm.1));
                }
            }
        }
    }
    for ((kind, width), pairs) in samples_log.iter() {
        eprintln!(
            "{kind} {width}px cold {}; warm {}",
            report(pairs.iter().map(|pair| pair.0)),
            report(pairs.iter().map(|pair| pair.1))
        );
    }
    for kind in ["geometry", "code"] {
        let pairs = samples_log
            .iter()
            .filter(|((field, _), _)| *field == kind)
            .flat_map(|(_, pairs)| pairs.iter());
        eprintln!(
            "{kind} pooled cold {}; warm {}",
            report(pairs.clone().map(|pair| pair.0)),
            report(pairs.map(|pair| pair.1))
        );
    }
    eprintln!(
        "All {} measured and 12 unmeasured paired outputs matched byte-for-byte.",
        samples * 6
    );
}
