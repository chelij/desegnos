use super::*;
use desegnos_core::{
    ElementLayout, ElementPadding, Page, SizingMode, StackAlign, StackDirection, StackJustify,
    TextAlign,
};

#[derive(Clone, Copy)]
pub(super) struct StarterBlockMeta {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) summary: &'static str,
}

pub(super) const STARTER_BLOCKS: &[StarterBlockMeta] = &[
    StarterBlockMeta {
        id: "navbar",
        label: "Navbar",
        summary: "Brand, links, action",
    },
    StarterBlockMeta {
        id: "hero",
        label: "Hero",
        summary: "Headline, summary, buttons",
    },
    StarterBlockMeta {
        id: "features",
        label: "Features",
        summary: "3-column feature grid",
    },
    StarterBlockMeta {
        id: "pricing",
        label: "Pricing",
        summary: "3-tier pricing table",
    },
    StarterBlockMeta {
        id: "faq",
        label: "FAQ",
        summary: "Questions and answers",
    },
    StarterBlockMeta {
        id: "testimonials",
        label: "Testimonials",
        summary: "3-column customer quotes",
    },
    StarterBlockMeta {
        id: "footer",
        label: "Footer",
        summary: "Brand, columns, legal",
    },
];

#[derive(Clone)]
struct BlockPalette {
    surface: String,
    surface_id: Option<Uuid>,
    surface_alt: String,
    accent: String,
    accent_id: Option<Uuid>,
    accent_ink: String,
    text: String,
    text_id: Option<Uuid>,
    muted: String,
    border: String,
    heading_font: String,
    body_font: String,
}

impl BlockPalette {
    fn from_project(project: &Project, page: Option<&Page>) -> Self {
        let dark = page.and_then(|p| p.appearance) == Some(Appearance::Dark);
        let find_colour = |keywords: &[&str]| -> Option<(Uuid, String)> {
            project
                .styles
                .colours
                .iter()
                .find(|c| {
                    let lower = c.name.to_ascii_lowercase();
                    keywords.iter().any(|k| lower.contains(k))
                })
                .map(|c| (c.id, c.value.clone()))
        };
        let find_font = |keywords: &[&str]| -> Option<String> {
            project
                .styles
                .text
                .iter()
                .find(|t| {
                    let lower = t.name.to_ascii_lowercase();
                    keywords.iter().any(|k| lower.contains(k))
                })
                .map(|t| t.font_family.clone())
        };

        let (accent_id, accent) = find_colour(&["primary", "accent", "brand"])
            .map(|(id, v)| (Some(id), v))
            .unwrap_or_else(|| {
                (
                    None,
                    if dark { "#f4f4f5" } else { "#111827" }.to_owned(),
                )
            });
        let (surface_id, surface) = find_colour(&["surface", "background", "bg", "card"])
            .map(|(id, v)| (Some(id), v))
            .unwrap_or_else(|| {
                (
                    None,
                    if dark { "#141417" } else { "#ffffff" }.to_owned(),
                )
            });
        let surface_alt = find_colour(&["subtle", "secondary", "elevated"])
            .map(|(_, v)| v)
            .unwrap_or_else(|| if dark { "#1c1c21" } else { "#f5f5f7" }.to_owned());
        let (text_id, text) = find_colour(&["text", "foreground", "ink", "heading"])
            .map(|(id, v)| (Some(id), v))
            .unwrap_or_else(|| {
                (
                    None,
                    if dark { "#f4f4f5" } else { "#111827" }.to_owned(),
                )
            });
        let muted = find_colour(&["muted", "caption", "subtext"])
            .map(|(_, v)| v)
            .unwrap_or_else(|| if dark { "#a1a1aa" } else { "#52525b" }.to_owned());
        let border = find_colour(&["border", "divider", "line", "stroke"])
            .map(|(_, v)| v)
            .unwrap_or_else(|| if dark { "#27272a" } else { "#e4e4e7" }.to_owned());

        let fallback_font = project
            .styles
            .text
            .first()
            .map(|t| t.font_family.clone())
            .unwrap_or_else(|| "system-ui".to_owned());
        let heading_font = find_font(&["heading", "display", "title", "h1", "h2"])
            .unwrap_or_else(|| fallback_font.clone());
        let body_font =
            find_font(&["body", "paragraph", "base", "text"]).unwrap_or(fallback_font);

        let accent_ink = contrast_ink(&accent);
        Self {
            surface,
            surface_id,
            surface_alt,
            accent,
            accent_id,
            accent_ink,
            text,
            text_id,
            muted,
            border,
            heading_font,
            body_font,
        }
    }
}

fn contrast_ink(hex: &str) -> String {
    let raw = hex.trim().strip_prefix('#').unwrap_or("");
    let rgb = match raw.len() {
        6 | 8 => u32::from_str_radix(&raw[..6], 16).ok(),
        3 => {
            let expanded: String = raw.chars().flat_map(|c| [c, c]).collect();
            u32::from_str_radix(&expanded, 16).ok()
        }
        _ => None,
    };
    if let Some(v) = rgb {
        let r = ((v >> 16) & 0xff) as f64;
        let g = ((v >> 8) & 0xff) as f64;
        let b = (v & 0xff) as f64;
        let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if luminance > 150.0 {
            return "#111827".to_owned();
        }
    }
    "#ffffff".to_owned()
}

fn make_stack(
    name: &str,
    rect: Rect,
    direction: StackDirection,
    gap: f64,
    padding: ElementPadding,
    align: StackAlign,
    justify: StackJustify,
) -> Element {
    let mut el = empty_element(ElementKind::Box, rect);
    el.name = Some(name.to_owned());
    el.style.fill = None;
    el.style.stroke.color = None;
    el.style.stroke.width = 0.0;
    el.style.padding = Some(padding);
    el.layout = ElementLayout::Stack {
        direction,
        gap,
        padding: padding.top,
        align,
        justify,
        wrap: false,
    };
    el
}

fn make_text(
    name: &str,
    content: &str,
    width: f64,
    height: f64,
    size: f64,
    weight: u16,
    font: &str,
    color: &str,
    color_ref: Option<Uuid>,
    align: TextAlign,
) -> Element {
    let mut el = empty_element(
        ElementKind::Text,
        Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        },
    );
    el.name = Some(name.to_owned());
    el.text = content.to_owned();
    el.style.fill = None;
    el.style.stroke.color = None;
    el.style.stroke.width = 0.0;
    el.style.text_style.font_family = font.to_owned();
    el.style.text_style.size = size;
    el.style.text_style.weight = weight;
    el.style.text_style.color = color.to_owned();
    el.style.text_style.align = align;
    el.style.text_style.line_height = if size >= 28.0 { 1.15 } else { 1.5 };
    el.style.references.text_colour = color_ref;
    el.style.sizing.height = SizingMode::Fit;
    el
}

fn make_button(
    name: &str,
    label: &str,
    width: f64,
    primary: bool,
    palette: &BlockPalette,
) -> Element {
    let mut el = empty_element(
        ElementKind::Button,
        Rect {
            x: 0.0,
            y: 0.0,
            width,
            height: 40.0,
        },
    );
    el.name = Some(name.to_owned());
    el.text = label.to_owned();
    el.style.radius = 8.0;
    el.style.text_style.font_family = palette.body_font.clone();
    el.style.text_style.size = 14.0;
    el.style.text_style.weight = 600;
    el.style.text_style.align = TextAlign::Center;
    if primary {
        el.style.fill = Some(palette.accent.clone());
        el.style.references.fill = palette.accent_id;
        el.style.stroke.color = None;
        el.style.stroke.width = 0.0;
        el.style.text_style.color = palette.accent_ink.clone();
    } else {
        el.style.fill = Some(palette.surface.clone());
        el.style.references.fill = palette.surface_id;
        el.style.stroke.color = Some(palette.border.clone());
        el.style.stroke.width = 1.0;
        el.style.text_style.color = palette.text.clone();
        el.style.references.text_colour = palette.text_id;
    }
    el
}

fn style_section_surface(el: &mut Element, palette: &BlockPalette) {
    el.style.fill = Some(palette.surface.clone());
    el.style.references.fill = palette.surface_id;
    el.style.sizing.height = SizingMode::Fit;
}

fn style_card(el: &mut Element, palette: &BlockPalette, highlighted: bool) {
    el.style.fill = Some(if highlighted {
        palette.surface.clone()
    } else {
        palette.surface_alt.clone()
    });
    if highlighted {
        el.style.references.fill = palette.surface_id;
    }
    el.style.stroke.color = Some(if highlighted {
        palette.accent.clone()
    } else {
        palette.border.clone()
    });
    el.style.stroke.width = if highlighted { 1.5 } else { 1.0 };
    el.style.radius = 12.0;
    el.style.sizing.height = SizingMode::Fit;
}

pub(super) fn build_starter_block(
    block_id: &str,
    project: &Project,
    page: Option<&Page>,
    layout_width: f64,
    y: f64,
) -> Option<Element> {
    let palette = BlockPalette::from_project(project, page);
    let width = layout_width.clamp(320.0, 1440.0);
    let pad_x = if width < 640.0 {
        20.0
    } else {
        (width * 0.05).clamp(24.0, 64.0)
    };
    let inner_w = (width - pad_x * 2.0).max(240.0);
    let stacked = width < 720.0;

    match block_id {
        "navbar" => Some(build_navbar(&palette, width, pad_x, y)),
        "hero" => Some(build_hero(&palette, width, inner_w, pad_x, y)),
        "features" => Some(build_features(&palette, width, inner_w, pad_x, y, stacked)),
        "pricing" => Some(build_pricing(&palette, width, inner_w, pad_x, y, stacked)),
        "faq" => Some(build_faq(&palette, width, inner_w, pad_x, y)),
        "testimonials" => Some(build_testimonials(
            &palette, width, inner_w, pad_x, y, stacked,
        )),
        "footer" => Some(build_footer(&palette, width, inner_w, pad_x, y, stacked)),
        _ => None,
    }
}

fn build_navbar(palette: &BlockPalette, width: f64, pad_x: f64, y: f64) -> Element {
    let mut root = make_stack(
        "Navbar",
        Rect {
            x: 0.0,
            y,
            width,
            height: 72.0,
        },
        StackDirection::Row,
        24.0,
        ElementPadding {
            top: 16.0,
            right: pad_x,
            bottom: 16.0,
            left: pad_x,
        },
        StackAlign::Center,
        StackJustify::SpaceBetween,
    );
    root.style.fill = Some(palette.surface.clone());
    root.style.references.fill = palette.surface_id;
    root.style.stroke.color = Some(palette.border.clone());
    root.style.stroke.width = 1.0;
    root.style.stroke.sides = desegnos_core::StrokeSides {
        top: false,
        right: false,
        bottom: true,
        left: false,
    };

    let brand = make_text(
        "Brand",
        "Lorem",
        96.0,
        28.0,
        18.0,
        700,
        &palette.heading_font,
        &palette.text,
        palette.text_id,
        TextAlign::Left,
    );

    let mut links = make_stack(
        "Nav Links",
        Rect {
            x: 0.0,
            y: 0.0,
            width: 240.0,
            height: 28.0,
        },
        StackDirection::Row,
        24.0,
        ElementPadding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        StackAlign::Center,
        StackJustify::Center,
    );
    links.style.sizing.width = SizingMode::Fit;
    links.style.sizing.height = SizingMode::Fit;
    for label in ["Lorem", "Ipsum", "Dolor"] {
        links.children.push(make_text(
            label,
            label,
            64.0,
            24.0,
            14.0,
            500,
            &palette.body_font,
            &palette.muted,
            None,
            TextAlign::Center,
        ));
    }

    let action = make_button("Navbar CTA", "Sit amet", 96.0, true, palette);
    root.children.push(brand);
    if width >= 540.0 {
        root.children.push(links);
    }
    root.children.push(action);
    root
}

fn build_hero(palette: &BlockPalette, width: f64, inner_w: f64, pad_x: f64, y: f64) -> Element {
    let mut root = make_stack(
        "Hero",
        Rect {
            x: 0.0,
            y,
            width,
            height: 420.0,
        },
        StackDirection::Column,
        20.0,
        ElementPadding {
            top: 72.0,
            right: pad_x,
            bottom: 72.0,
            left: pad_x,
        },
        StackAlign::Center,
        StackJustify::Center,
    );
    style_section_surface(&mut root, palette);

    let text_w = inner_w.min(680.0);
    let title_size = if width < 640.0 { 32.0 } else { 44.0 };
    let title = make_text(
        "Hero Headline",
        "Lorem ipsum dolor sit amet",
        text_w,
        56.0,
        title_size,
        700,
        &palette.heading_font,
        &palette.text,
        palette.text_id,
        TextAlign::Center,
    );
    let subtitle = make_text(
        "Hero Summary",
        "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore.",
        inner_w.min(540.0),
        52.0,
        17.0,
        400,
        &palette.body_font,
        &palette.muted,
        None,
        TextAlign::Center,
    );

    let mut actions = make_stack(
        "Hero Actions",
        Rect {
            x: 0.0,
            y: 0.0,
            width: 300.0,
            height: 44.0,
        },
        StackDirection::Row,
        12.0,
        ElementPadding {
            top: 8.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        StackAlign::Center,
        StackJustify::Center,
    );
    actions.style.sizing.width = SizingMode::Fit;
    actions.style.sizing.height = SizingMode::Fit;
    actions
        .children
        .push(make_button("Primary Action", "Lorem ipsum", 136.0, true, palette));
    actions
        .children
        .push(make_button("Secondary Action", "Dolor sit", 128.0, false, palette));

    root.children.push(title);
    root.children.push(subtitle);
    root.children.push(actions);
    root
}

fn build_features(
    palette: &BlockPalette,
    width: f64,
    inner_w: f64,
    pad_x: f64,
    y: f64,
    stacked: bool,
) -> Element {
    let mut root = make_stack(
        "Features",
        Rect {
            x: 0.0,
            y,
            width,
            height: 420.0,
        },
        StackDirection::Column,
        32.0,
        ElementPadding {
            top: 64.0,
            right: pad_x,
            bottom: 64.0,
            left: pad_x,
        },
        StackAlign::Start,
        StackJustify::Start,
    );
    style_section_surface(&mut root, palette);

    let heading = make_text(
        "Features Heading",
        "Lorem ipsum dolor",
        inner_w.min(560.0),
        38.0,
        28.0,
        700,
        &palette.heading_font,
        &palette.text,
        palette.text_id,
        TextAlign::Left,
    );
    let sub = make_text(
        "Features Summary",
        "Consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore.",
        inner_w.min(560.0),
        28.0,
        15.0,
        400,
        &palette.body_font,
        &palette.muted,
        None,
        TextAlign::Left,
    );

    let gap = 20.0;
    let col_w = if stacked {
        inner_w
    } else {
        ((inner_w - gap * 2.0) / 3.0).max(160.0)
    };
    let mut grid = make_stack(
        "Feature Grid",
        Rect {
            x: 0.0,
            y: 0.0,
            width: inner_w,
            height: 200.0,
        },
        if stacked {
            StackDirection::Column
        } else {
            StackDirection::Row
        },
        gap,
        ElementPadding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        StackAlign::Stretch,
        StackJustify::Start,
    );
    grid.style.sizing.height = SizingMode::Fit;

    for (title, body) in [
        (
            "Lorem ipsum",
            "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt.",
        ),
        (
            "Dolor sit amet",
            "Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip.",
        ),
        (
            "Consectetur elit",
            "Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat.",
        ),
    ] {
        let mut card = make_stack(
            title,
            Rect {
                x: 0.0,
                y: 0.0,
                width: col_w,
                height: 176.0,
            },
            StackDirection::Column,
            10.0,
            ElementPadding {
                top: 24.0,
                right: 24.0,
                bottom: 24.0,
                left: 24.0,
            },
            StackAlign::Start,
            StackJustify::Start,
        );
        style_card(&mut card, palette, false);
        let text_w = (col_w - 48.0).max(120.0);
        card.children.push(make_text(
            "Feature Title",
            title,
            text_w,
            24.0,
            17.0,
            600,
            &palette.heading_font,
            &palette.text,
            palette.text_id,
            TextAlign::Left,
        ));
        card.children.push(make_text(
            "Feature Description",
            body,
            text_w,
            64.0,
            14.0,
            400,
            &palette.body_font,
            &palette.muted,
            None,
            TextAlign::Left,
        ));
        grid.children.push(card);
    }

    root.children.push(heading);
    root.children.push(sub);
    root.children.push(grid);
    root
}

fn build_pricing(
    palette: &BlockPalette,
    width: f64,
    inner_w: f64,
    pad_x: f64,
    y: f64,
    stacked: bool,
) -> Element {
    let mut root = make_stack(
        "Pricing",
        Rect {
            x: 0.0,
            y,
            width,
            height: 520.0,
        },
        StackDirection::Column,
        32.0,
        ElementPadding {
            top: 64.0,
            right: pad_x,
            bottom: 64.0,
            left: pad_x,
        },
        StackAlign::Center,
        StackJustify::Start,
    );
    style_section_surface(&mut root, palette);

    root.children.push(make_text(
        "Pricing Heading",
        "Lorem ipsum",
        inner_w.min(560.0),
        38.0,
        28.0,
        700,
        &palette.heading_font,
        &palette.text,
        palette.text_id,
        TextAlign::Center,
    ));
    root.children.push(make_text(
        "Pricing Summary",
        "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor.",
        inner_w.min(520.0),
        28.0,
        15.0,
        400,
        &palette.body_font,
        &palette.muted,
        None,
        TextAlign::Center,
    ));

    let gap = 20.0;
    let col_w = if stacked {
        inner_w
    } else {
        ((inner_w - gap * 2.0) / 3.0).max(180.0)
    };
    let mut row = make_stack(
        "Pricing Tiers",
        Rect {
            x: 0.0,
            y: 0.0,
            width: inner_w,
            height: 320.0,
        },
        if stacked {
            StackDirection::Column
        } else {
            StackDirection::Row
        },
        gap,
        ElementPadding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        StackAlign::Stretch,
        StackJustify::Start,
    );
    row.style.sizing.height = SizingMode::Fit;

    for (tier, price, features, cta, highlighted) in [
        (
            "Lorem",
            "$0 / mo",
            "Lorem ipsum dolor\nConsectetur adipiscing\nSed do eiusmod",
            "Lorem ipsum",
            false,
        ),
        (
            "Ipsum",
            "$24 / mo",
            "Tempor incididunt ut\nLabore et dolore\nMagna aliqua",
            "Dolor sit",
            true,
        ),
        (
            "Dolor",
            "Custom",
            "Ut enim ad minim\nQuis nostrud exercitation\nUllamco laboris",
            "Sit amet",
            false,
        ),
    ] {
        let mut card = make_stack(
            tier,
            Rect {
                x: 0.0,
                y: 0.0,
                width: col_w,
                height: 296.0,
            },
            StackDirection::Column,
            14.0,
            ElementPadding {
                top: 24.0,
                right: 24.0,
                bottom: 24.0,
                left: 24.0,
            },
            StackAlign::Start,
            StackJustify::Start,
        );
        style_card(&mut card, palette, highlighted);
        let text_w = (col_w - 48.0).max(120.0);
        card.children.push(make_text(
            "Tier Name",
            tier,
            text_w,
            24.0,
            16.0,
            600,
            &palette.heading_font,
            &palette.text,
            palette.text_id,
            TextAlign::Left,
        ));
        card.children.push(make_text(
            "Tier Price",
            price,
            text_w,
            36.0,
            28.0,
            700,
            &palette.heading_font,
            &palette.text,
            palette.text_id,
            TextAlign::Left,
        ));
        card.children.push(make_text(
            "Tier Features",
            features,
            text_w,
            76.0,
            14.0,
            400,
            &palette.body_font,
            &palette.muted,
            None,
            TextAlign::Left,
        ));
        card.children
            .push(make_button("Tier CTA", cta, text_w, highlighted, palette));
        row.children.push(card);
    }

    root.children.push(row);
    root
}

fn build_faq(palette: &BlockPalette, width: f64, inner_w: f64, pad_x: f64, y: f64) -> Element {
    let mut root = make_stack(
        "FAQ",
        Rect {
            x: 0.0,
            y,
            width,
            height: 440.0,
        },
        StackDirection::Column,
        20.0,
        ElementPadding {
            top: 64.0,
            right: pad_x,
            bottom: 64.0,
            left: pad_x,
        },
        StackAlign::Center,
        StackJustify::Start,
    );
    style_section_surface(&mut root, palette);

    let list_w = inner_w.min(720.0);
    root.children.push(make_text(
        "FAQ Heading",
        "Lorem ipsum dolor",
        list_w,
        38.0,
        28.0,
        700,
        &palette.heading_font,
        &palette.text,
        palette.text_id,
        TextAlign::Left,
    ));

    for (q, a) in [
        (
            "Lorem ipsum dolor sit amet?",
            "Consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.",
        ),
        (
            "Ut enim ad minim veniam?",
            "Quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat.",
        ),
        (
            "Duis aute irure dolor in reprehenderit?",
            "In voluptate velit esse cillum dolore eu fugiat nulla pariatur excepteur sint occaecat.",
        ),
    ] {
        let mut item = make_stack(
            "FAQ Item",
            Rect {
                x: 0.0,
                y: 0.0,
                width: list_w,
                height: 96.0,
            },
            StackDirection::Column,
            8.0,
            ElementPadding {
                top: 18.0,
                right: 20.0,
                bottom: 18.0,
                left: 20.0,
            },
            StackAlign::Start,
            StackJustify::Start,
        );
        style_card(&mut item, palette, false);
        let text_w = (list_w - 40.0).max(160.0);
        item.children.push(make_text(
            "Question",
            q,
            text_w,
            24.0,
            16.0,
            600,
            &palette.heading_font,
            &palette.text,
            palette.text_id,
            TextAlign::Left,
        ));
        item.children.push(make_text(
            "Answer",
            a,
            text_w,
            44.0,
            14.0,
            400,
            &palette.body_font,
            &palette.muted,
            None,
            TextAlign::Left,
        ));
        root.children.push(item);
    }
    root
}

fn build_testimonials(
    palette: &BlockPalette,
    width: f64,
    inner_w: f64,
    pad_x: f64,
    y: f64,
    stacked: bool,
) -> Element {
    let mut root = make_stack(
        "Testimonials",
        Rect {
            x: 0.0,
            y,
            width,
            height: 380.0,
        },
        StackDirection::Column,
        28.0,
        ElementPadding {
            top: 64.0,
            right: pad_x,
            bottom: 64.0,
            left: pad_x,
        },
        StackAlign::Start,
        StackJustify::Start,
    );
    style_section_surface(&mut root, palette);

    root.children.push(make_text(
        "Testimonials Heading",
        "Lorem ipsum",
        inner_w.min(560.0),
        38.0,
        28.0,
        700,
        &palette.heading_font,
        &palette.text,
        palette.text_id,
        TextAlign::Left,
    ));

    let gap = 20.0;
    let col_w = if stacked {
        inner_w
    } else {
        ((inner_w - gap * 2.0) / 3.0).max(160.0)
    };
    let mut row = make_stack(
        "Testimonial Grid",
        Rect {
            x: 0.0,
            y: 0.0,
            width: inner_w,
            height: 200.0,
        },
        if stacked {
            StackDirection::Column
        } else {
            StackDirection::Row
        },
        gap,
        ElementPadding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        StackAlign::Stretch,
        StackJustify::Start,
    );
    row.style.sizing.height = SizingMode::Fit;

    for (quote, author) in [
        (
            "\"Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor.\"",
            "Lorem Ipsum, Dolor Sit",
        ),
        (
            "\"Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip.\"",
            "Amet Consectetur, Adipiscing Elit",
        ),
        (
            "\"Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore.\"",
            "Sed Eiusmod, Tempor Incididunt",
        ),
    ] {
        let mut card = make_stack(
            "Quote Card",
            Rect {
                x: 0.0,
                y: 0.0,
                width: col_w,
                height: 184.0,
            },
            StackDirection::Column,
            14.0,
            ElementPadding {
                top: 24.0,
                right: 24.0,
                bottom: 24.0,
                left: 24.0,
            },
            StackAlign::Start,
            StackJustify::SpaceBetween,
        );
        style_card(&mut card, palette, false);
        let text_w = (col_w - 48.0).max(120.0);
        card.children.push(make_text(
            "Quote",
            quote,
            text_w,
            72.0,
            15.0,
            400,
            &palette.body_font,
            &palette.text,
            palette.text_id,
            TextAlign::Left,
        ));
        card.children.push(make_text(
            "Author",
            author,
            text_w,
            24.0,
            13.0,
            600,
            &palette.body_font,
            &palette.muted,
            None,
            TextAlign::Left,
        ));
        row.children.push(card);
    }

    root.children.push(row);
    root
}

fn build_footer(
    palette: &BlockPalette,
    width: f64,
    inner_w: f64,
    pad_x: f64,
    y: f64,
    stacked: bool,
) -> Element {
    let mut root = make_stack(
        "Footer",
        Rect {
            x: 0.0,
            y,
            width,
            height: 240.0,
        },
        StackDirection::Column,
        28.0,
        ElementPadding {
            top: 48.0,
            right: pad_x,
            bottom: 40.0,
            left: pad_x,
        },
        StackAlign::Start,
        StackJustify::Start,
    );
    style_section_surface(&mut root, palette);
    root.style.stroke.color = Some(palette.border.clone());
    root.style.stroke.width = 1.0;
    root.style.stroke.sides = desegnos_core::StrokeSides {
        top: true,
        right: false,
        bottom: false,
        left: false,
    };

    let gap = 24.0;
    let col_w = if stacked {
        inner_w
    } else {
        ((inner_w - gap * 2.0) / 3.0).max(140.0)
    };
    let mut cols = make_stack(
        "Footer Columns",
        Rect {
            x: 0.0,
            y: 0.0,
            width: inner_w,
            height: 112.0,
        },
        if stacked {
            StackDirection::Column
        } else {
            StackDirection::Row
        },
        gap,
        ElementPadding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        StackAlign::Start,
        StackJustify::SpaceBetween,
    );
    cols.style.sizing.height = SizingMode::Fit;

    for (heading, body) in [
        ("Lorem", "Lorem ipsum dolor sit amet, consectetur adipiscing elit."),
        ("Ipsum", "Dolor\nSit amet\nConsectetur"),
        ("Adipiscing", "Elit\nEiusmod\nTempor"),
    ] {
        let mut col = make_stack(
            heading,
            Rect {
                x: 0.0,
                y: 0.0,
                width: col_w,
                height: 96.0,
            },
            StackDirection::Column,
            8.0,
            ElementPadding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            },
            StackAlign::Start,
            StackJustify::Start,
        );
        col.style.sizing.height = SizingMode::Fit;
        col.children.push(make_text(
            "Column Heading",
            heading,
            col_w,
            24.0,
            14.0,
            600,
            &palette.heading_font,
            &palette.text,
            palette.text_id,
            TextAlign::Left,
        ));
        col.children.push(make_text(
            "Column Links",
            body,
            col_w,
            64.0,
            13.0,
            400,
            &palette.body_font,
            &palette.muted,
            None,
            TextAlign::Left,
        ));
        cols.children.push(col);
    }

    root.children.push(cols);
    root.children.push(make_text(
        "Copyright",
        "© 2026 Lorem ipsum dolor sit amet.",
        inner_w,
        22.0,
        12.0,
        400,
        &palette.body_font,
        &palette.muted,
        None,
        TextAlign::Left,
    ));
    root
}

impl AppView {
    pub(super) fn insert_starter_block(
        &mut self,
        block_id: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((page_id, size_id)) = self.placement_target() else {
            self.error = Some("Draw a boundary first.".into());
            cx.notify();
            return;
        };
        let (layout_width, next_y) = {
            let project = self.session.project();
            let Ok(page) = project.page(page_id) else {
                return;
            };
            let Some(size) = page.size(size_id) else {
                return;
            };
            let hits_bottom = self
                .hits
                .iter()
                .filter(|hit| hit.page == page_id && hit.size == size_id)
                .map(|hit| (hit.rect.y - size.y) + hit.rect.height)
                .fold(0.0_f64, f64::max);
            let mut model_bottom = 0.0_f64;
            desegnos_core::with_editor_layout_elements(project, page, size_id, |layers| {
                for el in layers {
                    model_bottom = model_bottom.max(el.rect.y + el.rect.height);
                }
            });
            let bottom = hits_bottom.max(model_bottom);
            let y = if block_id == "navbar" {
                0.0
            } else {
                bottom.ceil()
            };
            (f64::from(size.width), y)
        };
        let block = {
            let project = self.session.project();
            let page = project.page(page_id).ok();
            build_starter_block(block_id, project, page, layout_width, next_y)
        };
        let Some(block) = block else {
            return;
        };
        let id = block.id;
        let index = self.insertion_index(page_id, size_id);
        self.execute(
            Command::InsertElements {
                page_id,
                parent_id: None,
                index,
                elements: vec![block],
                picture_data_uri: None,
                size_id: Some(size_id),
            },
            cx,
        );
        self.set_selected_element((page_id, id, size_id));
        self.boundary = Some((page_id, size_id));
        self.panel = None;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{STARTER_BLOCKS, build_starter_block};
    use desegnos_core::{
        Appearance, ColourStyle, Command, Element, Project, Session, TextStyle, Viewport,
    };
    use std::collections::BTreeSet;
    use uuid::Uuid;

    fn collect_ids(el: &Element, out: &mut Vec<Uuid>) {
        out.push(el.id);
        for child in &el.children {
            collect_ids(child, out);
        }
    }

    fn collect_fonts(el: &Element, out: &mut Vec<String>) {
        if !el.text.is_empty() {
            out.push(el.style.text_style.font_family.clone());
        }
        for child in &el.children {
            collect_fonts(child, out);
        }
    }

    fn contains_fill(el: &Element, hex: &str) -> bool {
        if el.style.fill.as_deref() == Some(hex) {
            return true;
        }
        el.children.iter().any(|child| contains_fill(child, hex))
    }

    #[test]
    fn every_starter_block_builds_valid_elements_with_unique_ids() {
        for meta in STARTER_BLOCKS {
            let project = Project::new(
                "StarterTest".into(),
                Viewport {
                    width: 1280,
                    height: 800,
                },
                Appearance::Light,
            )
            .unwrap();
            let page_id = project.pages[0].id;
            let size_id = project.pages[0].sizes[0].id;
            let block = build_starter_block(meta.id, &project, Some(&project.pages[0]), 1280.0, 0.0)
                .expect("block should build");

            let mut ids = Vec::new();
            collect_ids(&block, &mut ids);
            let unique: BTreeSet<Uuid> = ids.iter().copied().collect();
            assert_eq!(ids.len(), unique.len(), "duplicate IDs in {}", meta.id);
            assert!(ids.len() >= 4, "block {} should contain structured children", meta.id);

            let mut session = Session::new(project).expect("valid project");
            let revision = session.project().revision;
            session
                .execute(
                    revision,
                    Command::InsertElements {
                        page_id,
                        parent_id: None,
                        index: 0,
                        elements: vec![block],
                        picture_data_uri: None,
                        size_id: Some(size_id),
                    },
                )
                .expect("starter block must pass core validation");
        }
    }

    #[test]
    fn starter_blocks_adopt_project_colour_and_text_styles() {
        let mut project = Project::new(
            "StyledStarter".into(),
            Viewport {
                width: 1200,
                height: 800,
            },
            Appearance::Light,
        )
        .unwrap();
        let primary_id = Uuid::new_v4();
        let surface_id = Uuid::new_v4();
        project.styles.colours.push(ColourStyle {
            id: primary_id,
            name: "Primary".into(),
            value: "#0f766e".into(),
        });
        project.styles.colours.push(ColourStyle {
            id: surface_id,
            name: "Surface".into(),
            value: "#fafaf9".into(),
        });
        project.styles.text.push(TextStyle {
            id: Uuid::new_v4(),
            name: "Heading".into(),
            font_family: "IBM Plex Sans".into(),
            size: 32.0,
            weight: 700,
            line_height: 1.2,
            letter_spacing: 0.0,
            italic: false,
        });
        project.styles.text.push(TextStyle {
            id: Uuid::new_v4(),
            name: "Body".into(),
            font_family: "Source Sans 3".into(),
            size: 16.0,
            weight: 400,
            line_height: 1.5,
            letter_spacing: 0.0,
            italic: false,
        });

        let hero = build_starter_block("hero", &project, Some(&project.pages[0]), 1200.0, 0.0)
            .expect("hero block");
        assert_eq!(hero.style.fill.as_deref(), Some("#fafaf9"));
        assert_eq!(hero.style.references.fill, Some(surface_id));
        assert!(contains_fill(&hero, "#0f766e"));

        let mut fonts = Vec::new();
        collect_fonts(&hero, &mut fonts);
        assert!(fonts.iter().any(|f| f == "IBM Plex Sans"));
        assert!(fonts.iter().any(|f| f == "Source Sans 3"));
    }
}
