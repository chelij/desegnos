//! The editor's visual vocabulary, copied from the React app's CSS variables.
//!
//! Everything visual in the GPUI frontend should come from here instead of a literal,
//! so the light and dark themes stay in step with `src/brand.css`.

use gpui::{
    App, BoxShadow, FontWeight, IntoElement, Rgba, SharedString, div, point, prelude::*, px, rgb,
    rgba,
};
use std::sync::LazyLock;

pub const FONT_UI: &str = "Archivo";
pub const FONT_MONO: &str = "DejaVu Sans Mono";
pub const SPACE_1: f32 = 2.;
pub const SPACE_2: f32 = 4.;
pub const SPACE_3: f32 = 6.;
pub const SPACE_4: f32 = 8.;
pub const SPACE_5: f32 = 12.;
pub const SPACE_6: f32 = 16.;
pub const SPACE_7: f32 = 24.;
pub const SPACE_8: f32 = 32.;
pub const SPACE_9: f32 = 48.;

pub const RADIUS_XS: f32 = 2.;
pub const RADIUS_SM: f32 = 4.;
pub const RADIUS_MD: f32 = 4.;
pub const RADIUS_LG: f32 = 8.;
pub const RADIUS_XL: f32 = 10.;
pub const RADIUS_PILL: f32 = 999.;

pub const TEXT_XS: f32 = 11.;
pub const TEXT_SM: f32 = 12.;
pub const TEXT_MD: f32 = 13.;
pub const TEXT_LG: f32 = 15.;

/// `--tracking-label`, the 0.04em letter spacing of the small uppercase labels.
pub const TRACKING_LABEL: f32 = 0.04;

pub const WEIGHT_REGULAR: FontWeight = FontWeight::NORMAL;
pub const WEIGHT_MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const WEIGHT_SEMIBOLD: FontWeight = FontWeight::SEMIBOLD;
pub const WEIGHT_BOLD: FontWeight = FontWeight::BOLD;

pub const CONTROL_SM: f32 = 24.;
pub const CONTROL_MD: f32 = 28.;
pub const CONTROL_LG: f32 = 32.;
pub const ICON_MD: f32 = 16.;

/// `.props`: the row gap and control height every Properties section uses.
pub const PROPS_ROW: f32 = SPACE_4;
pub const PROPS_FIELD: f32 = 26.;

/// The single-row chrome height shared by the app bar and the canvas origin.
pub const APP_BAR_HEIGHT: f32 = 44.;
pub const STATUS_BAR_HEIGHT: f32 = 24.;
pub const START_RAIL_WIDTH: f32 = 196.;

/// Register the Archivo faces the React app loads from `archivo-variable.woff2`.
pub fn load_fonts(cx: &mut App) {
    let faces = [
        include_bytes!("../assets/fonts/Archivo-Regular.ttf").as_slice(),
        include_bytes!("../assets/fonts/Archivo-Medium.ttf").as_slice(),
        include_bytes!("../assets/fonts/Archivo-SemiBold.ttf").as_slice(),
        include_bytes!("../assets/fonts/Archivo-Bold.ttf").as_slice(),
    ];
    cx.text_system()
        .add_fonts(faces.into_iter().map(std::borrow::Cow::Borrowed).collect())
        .expect("Archivo must load into the text system");
    apply_fonts(cx);
}

/// Theme changes reapply the component library's own defaults; keep Archivo and the CSS size.
pub fn apply_fonts(cx: &mut App) {
    let theme = gpui_component::Theme::global_mut(cx);
    theme.font_family = FONT_UI.into();
    theme.mono_font_family = FONT_MONO.into();
    theme.font_size = px(TEXT_SM);
}

/// CSS `letter-spacing`: GPUI text has no tracking, so short, simple ASCII labels get one box
/// per character with the gap as a trailing right margin. As in CSS, the gap follows the last
/// character too, and a negative spacing pulls the characters together. Font size, weight and
/// colour are inherited from the parent; `font_size_px` and the `em` fraction only size the gap.
///
/// Splitting text into boxes is only shaping-safe for short static labels made of plain ASCII,
/// plus a few standalone punctuation marks used by the fixed labels. Other non-ASCII text (marks,
/// emoji and other grapheme clusters) and long dynamic names keep normal GPUI shaping and bidi by
/// falling back to a single text run, trading the tracking for correctness.
pub fn tracked(
    text: impl Into<SharedString>,
    font_size_px: f32,
    tracking_em: f32,
) -> impl IntoElement {
    let text = text.into();
    let spacing = px(font_size_px * tracking_em);
    // Keep the per-character path for the small fixed labels this helper is meant for. Anything
    // longer or complex non-ASCII stays one text run so shaping, spacing and intrinsic widths
    // are intact. The extra marks are complete single graphemes in the app's fixed labels.
    let simple = text.chars().count() <= 32
        && text.chars().all(|ch| {
            ch.is_ascii_graphic()
                || ch == ' '
                || matches!(ch, '→' | '×' | '·' | '…' | '–' | '—' | '“' | '”' | '‘' | '’')
        });
    let mut row = div();
    if simple {
        row = row
            .flex()
            .children(text.chars().map(move |ch| div().mr(spacing).child(ch.to_string())));
    } else {
        row = row.child(text);
    }
    row
}

pub struct Tokens {
    pub background: Rgba,
    pub surface: Rgba,
    pub surface_raised: Rgba,
    pub surface_muted: Rgba,
    pub surface_sunken: Rgba,
    pub surface_header: Rgba,
    /// `--control-track`: the segmented-control bed.
    pub control_track: Rgba,
    pub canvas_bed: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub faint: Rgba,
    pub border: Rgba,
    pub border_soft: Rgba,
    pub accent: Rgba,
    pub accent_ink: Rgba,
    pub accent_strong: Rgba,
    pub accent_strong_hover: Rgba,
    pub accent_strong_press: Rgba,
    pub accent_on: Rgba,
    pub accent_tint: Rgba,
    pub selected: Rgba,
    pub focus: Rgba,
    pub annotation: Rgba,
    pub success: Rgba,
    pub success_tint: Rgba,
    pub warning: Rgba,
    pub warning_tint: Rgba,
    pub danger: Rgba,
    pub danger_tint: Rgba,
    pub notice_error_border: Rgba,
    pub notice_warning_border: Rgba,
    pub notice_success_border: Rgba,
    pub start_rail: Rgba,
    pub start_dot: Rgba,
    /// `--canvas-dot`, the canvas bed's dot grid.
    pub canvas_dot: Rgba,
    /// `color-mix(in srgb, var(--accent) 32%, transparent)`, as the start rail current row.
    pub accent_mix_32: Rgba,
    /// `color-mix(in srgb, var(--accent) 45%, transparent)`, the dock resizer's hover fill.
    pub accent_mix_45: Rgba,
    /// `color-mix(in srgb, var(--accent) 40%, transparent)`, as the info notice border.
    pub accent_mix_40: Rgba,
    /// `color-mix(in srgb, var(--accent) 14%, transparent)`, the minimap viewport box's fill.
    pub accent_mix_14: Rgba,
    /// `color-mix(in srgb, var(--text) 18%, transparent)`, a minimap page block.
    pub minimap_page: Rgba,
    /// `color-mix(in srgb, var(--muted) 30%, transparent)`, a minimap reference mark.
    pub minimap_reference: Rgba,
}

impl Tokens {
    pub fn is_dark(&self) -> bool {
        std::ptr::eq(self, &*DARK)
    }

    pub fn shadow_1(&self) -> Vec<BoxShadow> {
        if self.is_dark() {
            vec![shadow(rgba(0x00000073), 1., 2., 0.)]
        } else {
            vec![shadow(rgba(0x0000001a), 1., 2., 0.)]
        }
    }

    pub fn shadow_2(&self) -> Vec<BoxShadow> {
        if self.is_dark() {
            vec![
                shadow(rgba(0x00000080), 4., 14., 0.),
                shadow(rgba(0x00000059), 1., 2., 0.),
            ]
        } else {
            vec![
                shadow(rgba(0x00000024), 4., 12., 0.),
                shadow(rgba(0x00000014), 1., 2., 0.),
            ]
        }
    }

    pub fn shadow_3(&self) -> Vec<BoxShadow> {
        if self.is_dark() {
            vec![
                shadow(rgba(0x00000099), 14., 36., 0.),
                shadow(rgba(0x00000066), 2., 8., 0.),
            ]
        } else {
            vec![
                shadow(rgba(0x00000038), 12., 32., 0.),
                shadow(rgba(0x0000001a), 2., 6., 0.),
            ]
        }
    }
}

fn shadow(color: Rgba, y: f32, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
    }
}

fn mix(fg: Rgba, bg: Rgba, amount: f32) -> Rgba {
    Rgba {
        r: fg.r * amount + bg.r * (1. - amount),
        g: fg.g * amount + bg.g * (1. - amount),
        b: fg.b * amount + bg.b * (1. - amount),
        a: fg.a * amount + bg.a * (1. - amount),
    }
}

fn alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

pub static LIGHT: LazyLock<Tokens> = LazyLock::new(|| {
    let accent = rgb(0x0d99ff);
    let surface = rgb(0xffffff);
    let accent_tint = mix(accent, surface, 0.14);
    let success = rgb(0x166534);
    let warning = rgb(0x8a5a00);
    let danger = rgb(0xb3261e);
    let accent_mix_32 = alpha(accent, 0.32);
    let accent_mix_45 = alpha(accent, 0.45);
    Tokens {
        background: rgb(0xf5f5f5),
        surface,
        surface_raised: rgb(0xffffff),
        surface_muted: rgb(0xf0f0f0),
        surface_sunken: rgb(0xe6e6e6),
        surface_header: surface,
        control_track: rgb(0xf0f0f0),
        canvas_bed: rgb(0xf5f5f5),
        text: rgb(0x1e1e1e),
        muted: rgb(0x666666),
        faint: rgb(0x8a8a8a),
        border: rgb(0xd4d4d4),
        border_soft: rgb(0xe6e6e6),
        accent,
        accent_ink: rgb(0x0a65b6),
        accent_strong: rgb(0x0a65b6),
        accent_strong_hover: rgb(0x095a9f),
        accent_strong_press: rgb(0x084d8a),
        accent_on: rgb(0xffffff),
        accent_tint,
        selected: accent_tint,
        focus: accent,
        annotation: rgb(0x7a2fd6),
        success,
        success_tint: mix(success, surface, 0.14),
        warning,
        warning_tint: mix(warning, surface, 0.16),
        danger,
        danger_tint: mix(danger, surface, 0.12),
        notice_error_border: alpha(danger, 0.4),
        notice_warning_border: alpha(warning, 0.4),
        notice_success_border: alpha(success, 0.4),
        start_rail: rgb(0xf0f0f0),
        start_dot: alpha(rgb(0xe6e6e6), 0.3),
        canvas_dot: alpha(rgb(0xe6e6e6), 0.3),
        accent_mix_32,
        accent_mix_45,
        accent_mix_40: alpha(accent, 0.4),
        accent_mix_14: alpha(accent, 0.14),
        minimap_page: alpha(rgb(0x1e1e1e), 0.18),
        minimap_reference: alpha(rgb(0x666666), 0.3),
    }
});

pub static DARK: LazyLock<Tokens> = LazyLock::new(|| {
    let accent = rgb(0x0d99ff);
    let surface_raised = rgb(0x383838);
    let accent_tint = mix(accent, surface_raised, 0.14);
    let success = rgb(0x8ed3a5);
    let warning = rgb(0xe5c26a);
    let danger = rgb(0xffb0b0);
    let accent_mix_32 = alpha(accent, 0.32);
    let accent_mix_45 = alpha(accent, 0.45);
    Tokens {
        background: rgb(0x1e1e1e),
        surface: rgb(0x2c2c2c),
        surface_raised,
        surface_muted: rgb(0x3f3f3f),
        surface_sunken: rgb(0x1e1e1e),
        surface_header: rgb(0x2c2c2c),
        control_track: rgb(0x1e1e1e),
        canvas_bed: rgb(0x1e1e1e),
        text: rgb(0xe6e6e6),
        muted: rgb(0xb3b3b3),
        faint: rgb(0x8a8a8a),
        border: rgb(0x4a4a4a),
        border_soft: rgb(0x383838),
        accent,
        accent_ink: rgb(0x6cb6ff),
        accent_strong: rgb(0x0d99ff),
        accent_strong_hover: rgb(0x38a9ff),
        accent_strong_press: rgb(0x0a86e0),
        accent_on: rgb(0x0a1017),
        accent_tint,
        selected: accent_tint,
        focus: accent,
        annotation: rgb(0xb58cff),
        success,
        success_tint: mix(success, surface_raised, 0.16),
        warning,
        warning_tint: mix(warning, surface_raised, 0.16),
        danger,
        danger_tint: mix(danger, surface_raised, 0.16),
        notice_error_border: alpha(danger, 0.4),
        notice_warning_border: alpha(warning, 0.4),
        notice_success_border: alpha(success, 0.4),
        start_rail: rgb(0x1e1e1e),
        start_dot: alpha(rgb(0x383838), 0.45),
        canvas_dot: alpha(rgb(0x383838), 0.45),
        accent_mix_32,
        accent_mix_45,
        accent_mix_40: alpha(accent, 0.4),
        accent_mix_14: alpha(accent, 0.14),
        minimap_page: alpha(rgb(0xe6e6e6), 0.18),
        minimap_reference: alpha(rgb(0xb3b3b3), 0.3),
    }
});

pub fn tokens(cx: &App) -> &'static Tokens {
    if gpui_component::Theme::global(cx).is_dark() {
        &DARK
    } else {
        &LIGHT
    }
}

/// The tab identity colours from `src/AppBar.tsx`.
pub const PROJECT_COLOURS: [u32; 6] = [0x2f6fde, 0xc2410c, 0x267a36, 0xae3ec9, 0x0e7490, 0xb35c00];

pub fn project_colour(index: usize) -> Rgba {
    rgb(PROJECT_COLOURS[index % PROJECT_COLOURS.len()])
}
