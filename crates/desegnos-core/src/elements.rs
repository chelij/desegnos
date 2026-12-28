use crate::limits::{
    LINE_HEIGHT_MAX, MAX_ELEMENT_CODE_CHARS, MAX_ELEMENT_CONTEXT, MAX_ELEMENT_DEPTH,
    MAX_ELEMENT_NAME_CHARS, MAX_ELEMENT_OPTIONS, MAX_ELEMENT_REQUESTS, MAX_ELEMENTS,
    MAX_FONT_FAMILY_CHARS, MAX_FONT_WEIGHT, MAX_GRID_COLUMNS, MAX_LAYOUT_SPACING,
    MAX_LETTER_SPACING, MAX_RADIUS, MAX_SHADOW_BLUR, MAX_SHADOW_OFFSET, MAX_STROKE_WIDTH,
    TEXT_SIZE_RANGE,
};
use crate::{
    Error, Result, attachments::RequestAttachment, limits::MAX_PROMPT_CHARS, model::Page,
    model::Project, model::Rect, validation::ensure, validation::ensure_lazy,
    validation::validate_text,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum InputType {
    Text,
    Email,
    Password,
    Number,
    Search,
    Tel,
    Url,
    Date,
    Time,
    Color,
    Range,
    File,
}

impl InputType {
    pub fn from_html_keyword(value: &str) -> Self {
        match value {
            "email" => Self::Email,
            "password" => Self::Password,
            "number" => Self::Number,
            "search" => Self::Search,
            "tel" => Self::Tel,
            "url" => Self::Url,
            "date" => Self::Date,
            "time" => Self::Time,
            "color" => Self::Color,
            "range" => Self::Range,
            "file" => Self::File,
            _ => Self::Text,
        }
    }

    pub const fn html_keyword(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Email => "email",
            Self::Password => "password",
            Self::Number => "number",
            Self::Search => "search",
            Self::Tel => "tel",
            Self::Url => "url",
            Self::Date => "date",
            Self::Time => "time",
            Self::Color => "color",
            Self::Range => "range",
            Self::File => "file",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StackDirection {
    Row,
    Column,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StackAlign {
    Start,
    Center,
    End,
    Stretch,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StackJustify {
    Start,
    Center,
    End,
    SpaceBetween,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum VerticalAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

impl VerticalAlign {
    fn is_top(&self) -> bool {
        matches!(self, Self::Top)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TextDecoration {
    None,
    Underline,
    LineThrough,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathNode {
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_handle: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_handle: Option<[f64; 2]>,
}

impl PathNode {
    pub fn corner(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            in_handle: None,
            out_handle: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VectorPath {
    pub nodes: Vec<PathNode>,
    #[serde(default)]
    pub closed: bool,
}

impl VectorPath {
    pub fn validate(&self) -> Result<()> {
        ensure(
            (2..=512).contains(&self.nodes.len()),
            "A vector path needs between 2 and 512 points.",
        )?;
        for node in &self.nodes {
            ensure(
                node.x.is_finite()
                    && node.y.is_finite()
                    && node.x.abs() <= 100.0
                    && node.y.abs() <= 100.0,
                "Path points must use finite normalized coordinates.",
            )?;
            for handle in [node.in_handle, node.out_handle].into_iter().flatten() {
                ensure(
                    handle[0].is_finite()
                        && handle[1].is_finite()
                        && handle[0].abs() <= 100.0
                        && handle[1].abs() <= 100.0,
                    "Path handles must use finite normalized coordinates.",
                )?;
            }
        }
        Ok(())
    }

    /// Returns `true` when this path is a closed, simple contour with no duplicate
    /// vertices, backtracking bridges, or self-intersecting chords (used to guard
    /// Website SVG anti-aliasing seam strokes so hole bridges are never stroked).
    pub fn is_simple_closed_contour(&self) -> bool {
        let n = self.nodes.len();
        if !self.closed || n < 3 {
            return false;
        }
        for i in 0..n {
            for j in (i + 1)..n {
                let dx = self.nodes[i].x - self.nodes[j].x;
                let dy = self.nodes[i].y - self.nodes[j].y;
                if dx * dx + dy * dy < 1e-8 {
                    return false;
                }
            }
        }
        for i in 0..n {
            let a = self.nodes[i];
            let b = self.nodes[(i + 1) % n];
            let c = self.nodes[(i + 2) % n];
            if a.out_handle.is_none()
                && b.in_handle.is_none()
                && b.out_handle.is_none()
                && c.in_handle.is_none()
            {
                let v1x = b.x - a.x;
                let v1y = b.y - a.y;
                let v2x = c.x - b.x;
                let v2y = c.y - b.y;
                let len = v1x.hypot(v1y) * v2x.hypot(v2y);
                if len > 1e-12 && (v1x * v2x + v1y * v2y) / len < -0.999 {
                    return false;
                }
            }
        }
        if n > 256 {
            return false;
        }
        fn orient(ax: f64, ay: f64, bx: f64, by: f64, cx: f64, cy: f64) -> f64 {
            (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)
        }
        fn on_seg(ax: f64, ay: f64, bx: f64, by: f64, px: f64, py: f64) -> bool {
            px >= ax.min(bx) - 1e-6
                && px <= ax.max(bx) + 1e-6
                && py >= ay.min(by) - 1e-6
                && py <= ay.max(by) + 1e-6
        }
        for i in 0..n {
            let a1 = self.nodes[i];
            let a2 = self.nodes[(i + 1) % n];
            for j in (i + 2)..n {
                if i == 0 && j == n - 1 {
                    continue;
                }
                let b1 = self.nodes[j];
                let b2 = self.nodes[(j + 1) % n];
                let o1 = orient(a1.x, a1.y, a2.x, a2.y, b1.x, b1.y);
                let o2 = orient(a1.x, a1.y, a2.x, a2.y, b2.x, b2.y);
                let o3 = orient(b1.x, b1.y, b2.x, b2.y, a1.x, a1.y);
                let o4 = orient(b1.x, b1.y, b2.x, b2.y, a2.x, a2.y);
                if (o1 > 1e-9 && o2 < -1e-9 || o1 < -1e-9 && o2 > 1e-9)
                    && (o3 > 1e-9 && o4 < -1e-9 || o3 < -1e-9 && o4 > 1e-9)
                {
                    return false;
                }
                if o1.abs() <= 1e-9 && on_seg(a1.x, a1.y, a2.x, a2.y, b1.x, b1.y)
                    || o2.abs() <= 1e-9 && on_seg(a1.x, a1.y, a2.x, a2.y, b2.x, b2.y)
                    || o3.abs() <= 1e-9 && on_seg(b1.x, b1.y, b2.x, b2.y, a1.x, a1.y)
                    || o4.abs() <= 1e-9 && on_seg(b1.x, b1.y, b2.x, b2.y, a2.x, a2.y)
                {
                    return false;
                }
            }
        }
        true
    }

    /// Builds a tight `Rect` and normalized `VectorPath` (`0.0..=1.0`) from canvas-space nodes.
    pub fn from_world_nodes(world_nodes: &[PathNode], closed: bool) -> Option<(Rect, Self)> {
        if world_nodes.len() < 2 {
            return None;
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut include = |x: f64, y: f64| {
            if x.is_finite() && y.is_finite() {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        };
        for node in world_nodes {
            include(node.x, node.y);
        }
        let seg_count = if closed {
            world_nodes.len()
        } else {
            world_nodes.len() - 1
        };
        for i in 0..seg_count {
            let a = world_nodes[i];
            let b = world_nodes[(i + 1) % world_nodes.len()];
            if a.out_handle.is_some() || b.in_handle.is_some() {
                let c1 = a.out_handle.unwrap_or([a.x, a.y]);
                let c2 = b.in_handle.unwrap_or([b.x, b.y]);
                for step in 1..16 {
                    let t = f64::from(step) / 16.0;
                    let mt = 1.0 - t;
                    let x = mt * mt * mt * a.x
                        + 3.0 * mt * mt * t * c1[0]
                        + 3.0 * mt * t * t * c2[0]
                        + t * t * t * b.x;
                    let y = mt * mt * mt * a.y
                        + 3.0 * mt * mt * t * c1[1]
                        + 3.0 * mt * t * t * c2[1]
                        + t * t * t * b.y;
                    include(x, y);
                }
            }
        }
        if !min_x.is_finite() || !min_y.is_finite() {
            return None;
        }
        let raw_w = max_x - min_x;
        let raw_h = max_y - min_y;
        let width = raw_w.max(2.0);
        let height = raw_h.max(2.0);
        let ox = if raw_w < 2.0 {
            min_x - (2.0 - raw_w) * 0.5
        } else {
            min_x
        };
        let oy = if raw_h < 2.0 {
            min_y - (2.0 - raw_h) * 0.5
        } else {
            min_y
        };
        let norm = |x: f64, y: f64| -> [f64; 2] { [(x - ox) / width, (y - oy) / height] };
        let nodes = world_nodes
            .iter()
            .map(|n| {
                let [nx, ny] = norm(n.x, n.y);
                PathNode {
                    x: nx,
                    y: ny,
                    in_handle: n.in_handle.map(|h| norm(h[0], h[1])),
                    out_handle: n.out_handle.map(|h| norm(h[0], h[1])),
                }
            })
            .collect();
        Some((
            Rect {
                x: ox,
                y: oy,
                width,
                height,
            },
            Self { nodes, closed },
        ))
    }

    /// Converts canvas-space nodes into coordinates normalized to an existing `rect` (for clips).
    pub fn normalized_to_rect(world_nodes: &[PathNode], rect: Rect, closed: bool) -> Option<Self> {
        if world_nodes.len() < 2 || rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        let norm = |x: f64, y: f64| -> [f64; 2] {
            [(x - rect.x) / rect.width, (y - rect.y) / rect.height]
        };
        let nodes = world_nodes
            .iter()
            .map(|n| {
                let [nx, ny] = norm(n.x, n.y);
                PathNode {
                    x: nx,
                    y: ny,
                    in_handle: n.in_handle.map(|h| norm(h[0], h[1])),
                    out_handle: n.out_handle.map(|h| norm(h[0], h[1])),
                }
            })
            .collect();
        Some(Self { nodes, closed })
    }

    /// Returns a copy of this path with sharp corners rounded by `radii` in `width × height` space.
    ///
    /// Curved vertices (those with incoming or outgoing Bézier handles) and open-path endpoints
    /// are preserved unchanged. Fillet distances are clamped to half of each adjacent segment so
    /// adjacent corners never overlap.
    pub fn rounded(&self, width: f64, height: f64, radii: CornerRadii) -> Self {
        let n = self.nodes.len();
        if n < 3 || width <= 0.0 || height <= 0.0 || radii.max_radius() <= 0.01 {
            return self.clone();
        }
        let world: Vec<PathNode> = self
            .nodes
            .iter()
            .map(|node| PathNode {
                x: node.x * width,
                y: node.y * height,
                in_handle: node.in_handle.map(|h| [h[0] * width, h[1] * height]),
                out_handle: node.out_handle.map(|h| [h[0] * width, h[1] * height]),
            })
            .collect();
        let uniform = radii.is_uniform();
        let mut out: Vec<PathNode> = Vec::with_capacity(n * 2);
        let mut any_rounded = false;

        for i in 0..n {
            let curr = world[i];
            let is_endpoint = !self.closed && (i == 0 || i + 1 == n);
            let is_sharp = curr.in_handle.is_none() && curr.out_handle.is_none();
            if is_endpoint || !is_sharp {
                out.push(curr);
                continue;
            }
            let r = match uniform {
                Some(u) => u,
                None => match (curr.x <= width * 0.5, curr.y <= height * 0.5) {
                    (true, true) => radii.top_left,
                    (false, true) => radii.top_right,
                    (false, false) => radii.bottom_right,
                    (true, false) => radii.bottom_left,
                },
            };
            if r <= 0.01 {
                out.push(curr);
                continue;
            }
            let prev = world[(i + n - 1) % n];
            let next = world[(i + 1) % n];
            let prev_pt = prev.out_handle.unwrap_or([prev.x, prev.y]);
            let next_pt = next.in_handle.unwrap_or([next.x, next.y]);
            let vin = [prev_pt[0] - curr.x, prev_pt[1] - curr.y];
            let vout = [next_pt[0] - curr.x, next_pt[1] - curr.y];
            let len_in = vin[0].hypot(vin[1]);
            let len_out = vout[0].hypot(vout[1]);
            if len_in < 0.5 || len_out < 0.5 {
                out.push(curr);
                continue;
            }
            let uin = [vin[0] / len_in, vin[1] / len_in];
            let uout = [vout[0] / len_out, vout[1] / len_out];
            let dot = (uin[0] * uout[0] + uin[1] * uout[1]).clamp(-0.9999, 0.9999);
            let theta = dot.acos();
            if theta <= 0.01 || theta >= std::f64::consts::PI - 0.01 {
                out.push(curr);
                continue;
            }
            let half_tan = (theta * 0.5).tan();
            let max_in = if prev.out_handle.is_none() && prev.in_handle.is_none() {
                len_in * 0.5
            } else {
                len_in * 0.45
            };
            let max_out = if next.in_handle.is_none() && next.out_handle.is_none() {
                len_out * 0.5
            } else {
                len_out * 0.45
            };
            let t_dist = (r / half_tan).min(max_in).min(max_out);
            if t_dist <= 0.05 {
                out.push(curr);
                continue;
            }
            let eff_r = t_dist * half_tan;
            let sweep = std::f64::consts::PI - theta;
            let k = (4.0 / 3.0) * (sweep * 0.25).tan() * eff_r;
            let p_before = [curr.x + uin[0] * t_dist, curr.y + uin[1] * t_dist];
            let p_after = [curr.x + uout[0] * t_dist, curr.y + uout[1] * t_dist];
            let c1 = [p_before[0] - uin[0] * k, p_before[1] - uin[1] * k];
            let c2 = [p_after[0] - uout[0] * k, p_after[1] - uout[1] * k];
            out.push(PathNode {
                x: p_before[0],
                y: p_before[1],
                in_handle: None,
                out_handle: Some(c1),
            });
            out.push(PathNode {
                x: p_after[0],
                y: p_after[1],
                in_handle: Some(c2),
                out_handle: None,
            });
            any_rounded = true;
        }
        if !any_rounded {
            return self.clone();
        }
        let nodes = out
            .into_iter()
            .map(|node| PathNode {
                x: node.x / width,
                y: node.y / height,
                in_handle: node.in_handle.map(|h| [h[0] / width, h[1] / height]),
                out_handle: node.out_handle.map(|h| [h[0] / width, h[1] / height]),
            })
            .collect();
        Self {
            nodes,
            closed: self.closed,
        }
    }

    /// Maps normalized `0.0..=1.0` nodes back into canvas world coordinates for `rect`.
    pub fn to_world_nodes(&self, rect: Rect) -> Vec<PathNode> {
        let map = |x: f64, y: f64| -> [f64; 2] {
            [rect.x + x * rect.width, rect.y + y * rect.height]
        };
        self.nodes
            .iter()
            .map(|n| {
                let [wx, wy] = map(n.x, n.y);
                PathNode {
                    x: wx,
                    y: wy,
                    in_handle: n.in_handle.map(|h| map(h[0], h[1])),
                    out_handle: n.out_handle.map(|h| map(h[0], h[1])),
                }
            })
            .collect()
    }

    /// Formats SVG `<path d="...">` data scaled to `(width, height)` with optional `(offset_x, offset_y)`.
    /// Pass `(1.0, 1.0, 0.0, 0.0)` for `clipPathUnits="objectBoundingBox"`.
    pub fn to_svg_path_data(&self, width: f64, height: f64, offset_x: f64, offset_y: f64) -> String {
        use std::fmt::Write as _;
        if self.nodes.is_empty() {
            return String::new();
        }
        let fmt = |v: f64| -> String {
            let rounded = (v * 10000.0).round() / 10000.0;
            let clean = if rounded.abs() < 1e-9 { 0.0 } else { rounded };
            format!("{clean}")
        };
        let map_x = |x: f64| offset_x + x * width;
        let map_y = |y: f64| offset_y + y * height;
        let mut d = String::new();
        let first = self.nodes[0];
        let _ = write!(d, "M {} {}", fmt(map_x(first.x)), fmt(map_y(first.y)));
        let seg_count = if self.closed {
            self.nodes.len()
        } else {
            self.nodes.len().saturating_sub(1)
        };
        for i in 0..seg_count {
            let a = self.nodes[i];
            let b = self.nodes[(i + 1) % self.nodes.len()];
            if a.out_handle.is_some() || b.in_handle.is_some() {
                let c1 = a.out_handle.unwrap_or([a.x, a.y]);
                let c2 = b.in_handle.unwrap_or([b.x, b.y]);
                let _ = write!(
                    d,
                    " C {} {}, {} {}, {} {}",
                    fmt(map_x(c1[0])),
                    fmt(map_y(c1[1])),
                    fmt(map_x(c2[0])),
                    fmt(map_y(c2[1])),
                    fmt(map_x(b.x)),
                    fmt(map_y(b.y)),
                );
            } else {
                let _ = write!(d, " L {} {}", fmt(map_x(b.x)), fmt(map_y(b.y)));
            }
        }
        if self.closed {
            d.push_str(" Z");
        }
        d
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ElementKind {
    Box,
    Group,
    Text,
    Ellipse,
    Line,
    Path {
        path: VectorPath,
    },
    Image,
    Button,
    Link,
    Input {
        input_type: InputType,
    },
    Textarea,
    Select {
        options: Vec<String>,
    },
    Checkbox,
    Radio,
    Video,
    Audio,
    Embed,
    Code {
        language: String,
        source: String,
    },
}

pub fn default_layer_name_base(kind: &ElementKind) -> &'static str {
    match kind {
        ElementKind::Box => "Rectangle",
        kind => kind.label(),
    }
}

pub fn default_element_text(kind: &ElementKind) -> &'static str {
    match kind {
        ElementKind::Text => "Text",
        ElementKind::Button => "Button",
        ElementKind::Link => "Link",
        ElementKind::Input { .. } => "Input",
        ElementKind::Textarea => "Textarea",
        ElementKind::Select { .. } => "Option 1",
        ElementKind::Checkbox => "Checkbox",
        ElementKind::Radio => "Radio",
        _ => "",
    }
}

pub fn default_element_size(kind: &ElementKind) -> (u32, u32) {
    match kind {
        ElementKind::Ellipse => (160, 120),
        ElementKind::Line => (160, 0),
        ElementKind::Path { .. } => (160, 120),
        ElementKind::Button => (160, 44),
        ElementKind::Link => (120, 28),
        ElementKind::Input { .. } | ElementKind::Select { .. } => (240, 40),
        ElementKind::Textarea => (240, 100),
        ElementKind::Checkbox | ElementKind::Radio => (160, 24),
        ElementKind::Video | ElementKind::Embed => (320, 180),
        ElementKind::Audio => (320, 64),
        ElementKind::Code { .. } => (360, 160),
        ElementKind::Image => (320, 200),
        _ => (240, 160),
    }
}

pub fn is_default_layer_name(element: &Element) -> bool {
    let Some(name) = element.name.as_deref().map(str::trim) else {
        return false;
    };
    name.strip_prefix(default_layer_name_base(&element.kind))
        .and_then(|rest| rest.strip_prefix(' '))
        .is_some_and(|number| {
            !number.is_empty()
                && !number.starts_with('0')
                && number.chars().all(|character| character.is_ascii_digit())
        })
}

impl ElementKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Box => "Box",
            Self::Group => "Group",
            Self::Text => "Text",
            Self::Ellipse => "Ellipse",
            Self::Line => "Line",
            Self::Path { .. } => "Shape",
            Self::Image => "Image",
            Self::Button => "Button",
            Self::Link => "Link",
            Self::Input { .. } => "Input",
            Self::Textarea => "Textarea",
            Self::Select { .. } => "Select",
            Self::Checkbox => "Checkbox",
            Self::Radio => "Radio",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Embed => "Embed",
            Self::Code { .. } => "Code",
        }
    }

    pub fn holds_children(&self) -> bool {
        matches!(self, Self::Box | Self::Group)
    }
}

fn is_zero_f64(value: &f64) -> bool {
    *value == 0.0
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StrokeStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

impl StrokeStyle {
    pub fn is_solid(&self) -> bool {
        matches!(self, Self::Solid)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Dashed => "dashed",
            Self::Dotted => "dotted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "solid" => Some(Self::Solid),
            "dashed" => Some(Self::Dashed),
            "dotted" => Some(Self::Dotted),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StrokeSides {
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
    pub left: bool,
}

impl Default for StrokeSides {
    fn default() -> Self {
        Self::all()
    }
}

impl StrokeSides {
    pub const fn all() -> Self {
        Self {
            top: true,
            right: true,
            bottom: true,
            left: true,
        }
    }

    pub fn is_all(&self) -> bool {
        self.top && self.right && self.bottom && self.left
    }

    pub fn any(&self) -> bool {
        self.top || self.right || self.bottom || self.left
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElementStroke {
    pub color: Option<String>,
    pub width: f64,
    #[serde(default, skip_serializing_if = "StrokeStyle::is_solid")]
    pub style: StrokeStyle,
    #[serde(default, skip_serializing_if = "StrokeSides::is_all")]
    pub sides: StrokeSides,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CornerRadii {
    pub top_left: f64,
    pub top_right: f64,
    pub bottom_right: f64,
    pub bottom_left: f64,
}

impl CornerRadii {
    pub const fn uniform(radius: f64) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    pub fn is_uniform(&self) -> Option<f64> {
        (self.top_left == self.top_right
            && self.top_right == self.bottom_right
            && self.bottom_right == self.bottom_left)
            .then_some(self.top_left)
    }

    pub fn as_array(&self) -> [f64; 4] {
        [
            self.top_left.max(0.0),
            self.top_right.max(0.0),
            self.bottom_right.max(0.0),
            self.bottom_left.max(0.0),
        ]
    }

    pub fn max_radius(&self) -> f64 {
        self.as_array().into_iter().fold(0.0, f64::max)
    }

    pub fn validate(&self) -> Result<()> {
        ensure(
            [
                self.top_left,
                self.top_right,
                self.bottom_right,
                self.bottom_left,
            ]
            .iter()
            .all(|v| v.is_finite() && (0.0..=MAX_RADIUS).contains(v)),
            "Every corner radius must be between 0 and 4,096 pixels.",
        )
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    pub const ALL: &'static [(Self, &'static str, &'static str)] = &[
        (Self::Normal, "normal", "Normal"),
        (Self::Multiply, "multiply", "Multiply"),
        (Self::Screen, "screen", "Screen"),
        (Self::Overlay, "overlay", "Overlay"),
        (Self::Darken, "darken", "Darken"),
        (Self::Lighten, "lighten", "Lighten"),
        (Self::ColorDodge, "color-dodge", "Color dodge"),
        (Self::ColorBurn, "color-burn", "Color burn"),
        (Self::HardLight, "hard-light", "Hard light"),
        (Self::SoftLight, "soft-light", "Soft light"),
        (Self::Difference, "difference", "Difference"),
        (Self::Exclusion, "exclusion", "Exclusion"),
        (Self::Hue, "hue", "Hue"),
        (Self::Saturation, "saturation", "Saturation"),
        (Self::Color, "color", "Color"),
        (Self::Luminosity, "luminosity", "Luminosity"),
    ];

    pub fn is_normal(&self) -> bool {
        matches!(self, Self::Normal)
    }

    pub fn as_str(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(mode, _, _)| *mode == self)
            .map_or("normal", |(_, css, _)| *css)
    }

    pub fn parse(value: &str) -> Option<Self> {
        let lower = value.trim().to_ascii_lowercase();
        Self::ALL
            .iter()
            .find(|(_, css, _)| *css == lower)
            .map(|(mode, _, _)| *mode)
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Overflow {
    #[default]
    Visible,
    Hidden,
    Scroll,
}

impl Overflow {
    pub fn is_visible(&self) -> bool {
        matches!(self, Self::Visible)
    }

    pub fn clips(&self) -> bool {
        matches!(self, Self::Hidden | Self::Scroll)
    }

    pub fn as_css(self) -> &'static str {
        match self {
            Self::Visible => "visible",
            Self::Hidden => "hidden",
            Self::Scroll => "scroll",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "visible" => Some(Self::Visible),
            "hidden" | "clip" => Some(Self::Hidden),
            "scroll" | "auto" => Some(Self::Scroll),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GradientKind {
    Linear,
    Radial,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GradientStop {
    pub color: String,
    pub position: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GradientCorner {
    TopRight,
    BottomRight,
    BottomLeft,
    TopLeft,
}

impl GradientCorner {
    pub fn as_css(self) -> &'static str {
        match self {
            Self::TopRight => "to top right",
            Self::BottomRight => "to bottom right",
            Self::BottomLeft => "to bottom left",
            Self::TopLeft => "to top left",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CssGradient {
    pub kind: GradientKind,
    pub angle: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner: Option<GradientCorner>,
    /// CSS radial ending shape/extent and position, independent of stops.
    /// None retains the editor's default centred circle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radial_prelude: Option<String>,
    pub stops: Vec<GradientStop>,
}

impl CssGradient {
    pub fn resolved_angle(&self, width: f64, height: f64) -> f64 {
        if let Some(corner) = self.corner
            && width > 0.0
            && height > 0.0
            && width.is_finite()
            && height.is_finite()
        {
            return match corner {
                GradientCorner::TopRight => height.atan2(width).to_degrees(),
                GradientCorner::BottomRight => height.atan2(-width).to_degrees(),
                GradientCorner::BottomLeft => (-height).atan2(-width).to_degrees(),
                GradientCorner::TopLeft => (-height).atan2(width).to_degrees(),
            };
        }
        self.angle
    }

    pub fn default_linear(start_hex: &str) -> Self {
        let first = if crate::limits::is_hex_colour(start_hex) {
            start_hex.to_ascii_lowercase()
        } else {
            "#3b82f6".into()
        };
        Self {
            kind: GradientKind::Linear,
            angle: 135.0,
            corner: None,
            radial_prelude: None,
            stops: vec![
                GradientStop {
                    color: first,
                    position: 0.0,
                },
                GradientStop {
                    color: "#0ea5e9".into(),
                    position: 100.0,
                },
            ],
        }
    }

    pub fn default_radial(start_hex: &str) -> Self {
        let first = if crate::limits::is_hex_colour(start_hex) {
            start_hex.to_ascii_lowercase()
        } else {
            "#3b82f6".into()
        };
        Self {
            kind: GradientKind::Radial,
            angle: 135.0,
            corner: None,
            radial_prelude: None,
            stops: vec![
                GradientStop {
                    color: first,
                    position: 0.0,
                },
                GradientStop {
                    color: "#0ea5e9".into(),
                    position: 100.0,
                },
            ],
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        use lightningcss::values::position::{
            HorizontalPositionKeyword, VerticalPositionKeyword,
        };
        use lightningcss::traits::{Parse as _, ToCss as _};
        use lightningcss::stylesheet::PrinterOptions;
        use lightningcss::values::color::RGBA;
        use lightningcss::values::gradient::{Gradient, GradientItem, LineDirection};
        use lightningcss::values::percentage::DimensionPercentage;
        use lightningcss::vendor_prefix::VendorPrefix;

        let trimmed = crate::css_ast::strip_css_important(value).trim();
        if trimmed.is_empty() || crate::css_ast::split_top_level_commas(trimmed).len() > 1 {
            return None;
        }
        let Ok(parsed) = Gradient::parse_string(trimmed) else {
            return None;
        };
        let (kind, angle, corner, radial_prelude, items) = match parsed {
            Gradient::Linear(linear) if linear.vendor_prefix == VendorPrefix::None => {
                let (angle, corner) = match linear.direction {
                    LineDirection::Angle(a) => {
                        let deg = f64::from(a.to_degrees());
                        if !deg.is_finite() || deg.abs() > 3600.0 {
                            return None;
                        }
                        (deg, None)
                    }
                    LineDirection::Vertical(VerticalPositionKeyword::Top) => (0.0, None),
                    LineDirection::Vertical(VerticalPositionKeyword::Bottom) => (180.0, None),
                    LineDirection::Horizontal(HorizontalPositionKeyword::Right) => (90.0, None),
                    LineDirection::Horizontal(HorizontalPositionKeyword::Left) => (270.0, None),
                    LineDirection::Corner {
                        horizontal: HorizontalPositionKeyword::Right,
                        vertical: VerticalPositionKeyword::Top,
                    } => (45.0, Some(GradientCorner::TopRight)),
                    LineDirection::Corner {
                        horizontal: HorizontalPositionKeyword::Right,
                        vertical: VerticalPositionKeyword::Bottom,
                    } => (135.0, Some(GradientCorner::BottomRight)),
                    LineDirection::Corner {
                        horizontal: HorizontalPositionKeyword::Left,
                        vertical: VerticalPositionKeyword::Bottom,
                    } => (225.0, Some(GradientCorner::BottomLeft)),
                    LineDirection::Corner {
                        horizontal: HorizontalPositionKeyword::Left,
                        vertical: VerticalPositionKeyword::Top,
                    } => (315.0, Some(GradientCorner::TopLeft)),
                };
                (GradientKind::Linear, angle, corner, None, linear.items)
            }
            Gradient::Radial(radial) if radial.vendor_prefix == VendorPrefix::None => {
                // The typed ending shape and position are meaningful CSS,
                // not a display-only label. Keep both through stop edits.
                let mut prelude = radial.shape.to_css_string(PrinterOptions::default()).ok()?;
                if !radial.position.is_center() {
                    prelude.push_str(" at ");
                    prelude.push_str(&radial.position.to_css_string(PrinterOptions::default()).ok()?);
                }
                (GradientKind::Radial, 180.0, None, (prelude != "circle").then_some(prelude), radial.items)
            }
            _ => return None,
        };
        if !(2..=16).contains(&items.len()) {
            return None;
        }
        let count = items.len();
        let mut stops = Vec::with_capacity(count);
        let mut positions = Vec::with_capacity(count);
        for item in items {
            let GradientItem::ColorStop(stop) = item else {
                return None;
            };
            let rgba = RGBA::try_from(&stop.color).ok()?;
            let color = if rgba.red == 0 && rgba.green == 0 && rgba.blue == 0 && rgba.alpha == 0 {
                "transparent".to_owned()
            } else if rgba.alpha < 255 {
                format!(
                    "#{:02x}{:02x}{:02x}{:02x}",
                    rgba.red, rgba.green, rgba.blue, rgba.alpha
                )
            } else {
                format!("#{:02x}{:02x}{:02x}", rgba.red, rgba.green, rgba.blue)
            };
            let position = match stop.position {
                None => None,
                Some(DimensionPercentage::Percentage(p)) => {
                    let pct = f64::from(p.0) * 100.0;
                    if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
                        return None;
                    }
                    Some(pct)
                }
                Some(_) => return None,
            };
            positions.push(position);
            stops.push(GradientStop { color, position: 0.0 });
        }
        // CSS stop fixup: unspecified first/last are 0/100; explicit
        // positions may not go backwards; distribute omitted stops within
        // their nearest explicitly positioned neighbours.
        positions[0] = Some(positions[0].unwrap_or(0.0));
        positions[count - 1] = Some(positions[count - 1].unwrap_or(100.0));
        let mut prev = 0usize;
        for index in 1..count {
            if let Some(value) = positions[index] {
                let from = positions[prev]?;
                let to = value.max(from);
                for k in prev..=index {
                    stops[k].position = from + (to - from) * (k - prev) as f64 / (index - prev) as f64;
                }
                positions[index] = Some(to);
                prev = index;
            }
        }
        Some(Self { kind, angle, corner, radial_prelude, stops })
    }

    pub fn to_css(&self) -> String {
        fn fmt_num(v: f64) -> String {
            // Avoid rounding away meaningful CSS angle/stop precision on
            // every inspector edit; trim float parser noise.
            let rounded = (v * 100_000.0).round() / 100_000.0;
            if (rounded - rounded.round()).abs() < 1e-6 {
                format!("{}", rounded.round() as i64)
            } else {
                format!("{rounded:.5}").trim_end_matches('0').to_owned()
            }
        }
        let stops = self
            .stops
            .iter()
            .map(|stop| format!("{} {}%", stop.color, fmt_num(stop.position.clamp(0.0, 100.0))))
            .collect::<Vec<_>>()
            .join(", ");
        match self.kind {
            GradientKind::Linear => match self.corner {
                Some(corner) => format!("linear-gradient({}, {stops})", corner.as_css()),
                None => format!("linear-gradient({}deg, {stops})", fmt_num(self.angle)),
            },
            GradientKind::Radial => format!("radial-gradient({}, {stops})", self.radial_prelude.as_deref().unwrap_or("circle")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElementShadow {
    pub x: f64,
    pub y: f64,
    pub blur: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub spread: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inset: bool,
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_style: Option<Uuid>,
}

impl ElementShadow {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure(
            [self.x, self.y, self.blur, self.spread]
                .iter()
                .all(|value| value.is_finite())
                && self.blur >= 0.0
                && self.blur <= MAX_SHADOW_BLUR
                && self.spread.abs() <= MAX_SHADOW_BLUR
                && self.x.abs() <= MAX_SHADOW_OFFSET
                && self.y.abs() <= MAX_SHADOW_OFFSET,
            "A shadow must use finite offsets and a blur between 0 and 4,096 pixels.",
        )?;
        if let Some(colour) = &self.color {
            validate_colour(colour, "Shadow")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElementTextStyle {
    pub font_family: String,
    pub size: f64,
    pub weight: u16,
    pub italic: bool,
    pub line_height: f64,
    pub letter_spacing: f64,
    pub color: String,
    pub align: TextAlign,
    #[serde(default, skip_serializing_if = "VerticalAlign::is_top")]
    pub vertical_align: VerticalAlign,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoration: Option<TextDecoration>,
}

impl Default for ElementTextStyle {
    fn default() -> Self {
        Self {
            font_family: "system-ui".into(),
            size: 16.0,
            weight: 400,
            italic: false,
            line_height: 1.4,
            letter_spacing: 0.0,
            color: "#1a1a1a".into(),
            align: TextAlign::Left,
            vertical_align: VerticalAlign::Top,
            decoration: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SizingMode {
    #[default]
    Fixed,
    Fit,
    Fill,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElementSizing {
    #[serde(default)]
    pub width: SizingMode,
    #[serde(default)]
    pub height: SizingMode,
    // Older text boxes marked Fixed could still follow the browser's natural
    // dimensions. Record when a size edit explicitly fixes a text axis.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed_text_width: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed_text_height: bool,
    pub min_width: Option<f64>,
    pub max_width: Option<f64>,
    pub min_height: Option<f64>,
    pub max_height: Option<f64>,
}
impl ElementSizing {
    pub fn fix_text_dimensions(&mut self, width: bool, height: bool) {
        if width {
            self.width = SizingMode::Fixed;
            self.fixed_text_width = true;
        }
        if height {
            self.height = SizingMode::Fixed;
            self.fixed_text_height = true;
        }
    }

    pub fn constrain(&self, width: f64, height: f64) -> (f64, f64) {
        (
            width
                .max(self.min_width.unwrap_or(0.0))
                .min(self.max_width.unwrap_or(f64::MAX)),
            height
                .max(self.min_height.unwrap_or(0.0))
                .min(self.max_height.unwrap_or(f64::MAX)),
        )
    }
    pub(crate) fn validate(&self) -> Result<()> {
        for (min, max) in [
            (self.min_width, self.max_width),
            (self.min_height, self.max_height),
        ] {
            ensure(
                [min, max]
                    .into_iter()
                    .flatten()
                    .all(|v| v.is_finite() && (0.0..=40_000.0).contains(&v)),
                "Size limits must be between 0 and 40,000 pixels.",
            )?;
            ensure(
                min.zip(max).is_none_or(|(min, max)| min <= max),
                "Minimum size cannot exceed maximum size.",
            )?;
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StyleReferences {
    pub fill: Option<Uuid>,
    pub stroke: Option<Uuid>,
    pub text_colour: Option<Uuid>,
    pub text: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElementPadding {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

impl ElementPadding {
    pub fn validate(&self) -> Result<()> {
        ensure(
            [self.top, self.right, self.bottom, self.left]
                .iter()
                .all(|value| value.is_finite() && (0.0..=MAX_LAYOUT_SPACING).contains(value)),
            "Padding must be between 0 and 4,096 pixels on every side.",
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ColorFilterKind {
    Grayscale,
    Sepia,
    Warm,
    Cool,
    Invert,
    Tint([u8; 4]),
}

impl ColorFilterKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Grayscale => "grayscale",
            Self::Sepia => "sepia",
            Self::Warm => "warm",
            Self::Cool => "cool",
            Self::Invert => "invert",
            Self::Tint(_) => "tint",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "grayscale" | "bw" | "b&w" | "black-and-white" | "monochrome" => Some(Self::Grayscale),
            "sepia" => Some(Self::Sepia),
            "warm" => Some(Self::Warm),
            "cool" => Some(Self::Cool),
            "invert" => Some(Self::Invert),
            "tint" => Some(Self::Tint([0x43, 0x85, 0xff, 0xff])),
            _ => None,
        }
    }

    pub fn tint_from_hex(value: &str) -> Option<Self> {
        let hex = value.trim().strip_prefix('#')?;
        let expanded;
        let hex = match hex.len() {
            3 | 4 => {
                expanded = hex.chars().flat_map(|ch| [ch, ch]).collect::<String>();
                expanded.as_str()
            }
            6 | 8 => hex,
            _ => return None,
        };
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let mut rgba = [255; 4];
        for (index, channel) in rgba.iter_mut().take(hex.len() / 2).enumerate() {
            *channel = u8::from_str_radix(&hex[2 * index..2 * index + 2], 16).ok()?;
        }
        Some(Self::Tint(rgba))
    }

    pub fn tint_hex(self) -> Option<String> {
        let Self::Tint([r, g, b, a]) = self else { return None };
        Some(if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ColorFilter {
    pub kind: ColorFilterKind,
    pub strength: f64,
}

impl ColorFilter {
    pub fn validate(&self) -> Result<()> {
        ensure(
            self.strength.is_finite() && (0.0..=1.0).contains(&self.strength),
            "Filter strength must be between 0 and 1.",
        )
    }

    /// 4×5 RGBA color matrix interpolated linearly between identity (`0.0`) and full effect (`1.0`).
    pub fn matrix(&self) -> [f64; 20] {
        let mut s = self.strength.clamp(0.0, 1.0);
        let full: [f64; 20] = match self.kind {
            ColorFilterKind::Grayscale => [
                0.2126, 0.7152, 0.0722, 0.0, 0.0,
                0.2126, 0.7152, 0.0722, 0.0, 0.0,
                0.2126, 0.7152, 0.0722, 0.0, 0.0,
                0.0, 0.0, 0.0, 1.0, 0.0,
            ],
            ColorFilterKind::Sepia => [
                0.393, 0.769, 0.189, 0.0, 0.0,
                0.349, 0.686, 0.168, 0.0, 0.0,
                0.272, 0.534, 0.131, 0.0, 0.0,
                0.0, 0.0, 0.0, 1.0, 0.0,
            ],
            ColorFilterKind::Warm => [
                1.14, 0.04, 0.0, 0.0, 0.02,
                0.02, 1.03, 0.0, 0.0, 0.01,
                0.0, 0.0, 0.84, 0.0, -0.02,
                0.0, 0.0, 0.0, 1.0, 0.0,
            ],
            ColorFilterKind::Cool => [
                0.86, 0.0, 0.0, 0.0, -0.02,
                0.0, 1.01, 0.03, 0.0, 0.0,
                0.0, 0.04, 1.16, 0.0, 0.03,
                0.0, 0.0, 0.0, 1.0, 0.0,
            ],
            ColorFilterKind::Invert => [
                -1.0, 0.0, 0.0, 0.0, 1.0,
                0.0, -1.0, 0.0, 0.0, 1.0,
                0.0, 0.0, -1.0, 0.0, 1.0,
                0.0, 0.0, 0.0, 1.0, 0.0,
            ],
            ColorFilterKind::Tint([r, g, b, a]) => {
                // Tint blends RGB without filling transparent pixels or changing their alpha.
                s *= f64::from(a) / 255.0;
                [
                    0.0, 0.0, 0.0, 0.0, f64::from(r) / 255.0,
                    0.0, 0.0, 0.0, 0.0, f64::from(g) / 255.0,
                    0.0, 0.0, 0.0, 0.0, f64::from(b) / 255.0,
                    0.0, 0.0, 0.0, 1.0, 0.0,
                ]
            }
        };
        let identity: [f64; 20] = [
            1.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 1.0, 0.0,
        ];
        let mut out = [0.0; 20];
        for i in 0..20 {
            out[i] = identity[i] + (full[i] - identity[i]) * s;
        }
        out
    }

    pub(crate) fn svg_definition(&self, id: &str) -> String {
        let values = self.matrix().iter().map(|v| format!("{v:.4}")).collect::<Vec<_>>().join(" ");
        format!(
            r#"<filter id="{id}" x="0%" y="0%" width="100%" height="100%" color-interpolation-filters="sRGB"><feColorMatrix type="matrix" values="{values}"/></filter>"#
        )
    }

    pub(crate) fn tint_id(&self) -> Option<String> {
        let ColorFilterKind::Tint([r, g, b, a]) = self.kind else { return None };
        (self.strength > 0.001)
            .then(|| format!("desegnos-tint-{r:02x}{g:02x}{b:02x}{a:02x}-{:016x}", self.strength.to_bits()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElementStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artwork_transform: Option<crate::ArtworkTransform>,
    #[serde(default)]
    pub flip_x: bool,
    #[serde(default)]
    pub flip_y: bool,
    #[serde(default)]
    pub sizing: ElementSizing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<ElementPadding>,
    #[serde(default)]
    pub references: StyleReferences,
    pub fill: Option<String>,
    pub stroke: ElementStroke,
    pub radius: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radii: Option<CornerRadii>,
    pub opacity: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_filter: Option<ColorFilter>,
    pub shadow: ElementShadow,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shadows: Vec<ElementShadow>,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub layer_blur: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub backdrop_blur: f64,
    #[serde(default, skip_serializing_if = "BlendMode::is_normal")]
    pub blend_mode: BlendMode,
    #[serde(default, skip_serializing_if = "Overflow::is_visible")]
    pub overflow: Overflow,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_path: Option<VectorPath>,
    pub text_style: ElementTextStyle,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ElementLayout {
    Free,
    Stack {
        direction: StackDirection,
        gap: f64,
        padding: f64,
        align: StackAlign,
        justify: StackJustify,
        wrap: bool,
    },
    Grid {
        columns: u32,
        gap: f64,
        padding: f64,
    },
}

impl ElementLayout {
    pub fn is_free(&self) -> bool {
        matches!(self, Self::Free)
    }

    pub fn free() -> Self {
        Self::Free
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let (gap_kind, padding_label, columns, gap, padding) = match self {
            Self::Free => return Ok(()),
            Self::Stack { gap, padding, .. } => ("stack", "Stack", None, gap, padding),
            Self::Grid { columns, gap, padding } => ("grid", "Grid", Some(columns), gap, padding),
        };
        if let Some(columns) = columns {
            ensure(
                (1..=MAX_GRID_COLUMNS).contains(columns),
                "A grid needs between 1 and 64 columns.",
            )?;
        }
        ensure_lazy(
            gap.is_finite() && (0.0..=MAX_LAYOUT_SPACING).contains(gap),
            || format!("A {gap_kind} gap must be between 0 and 4,096 pixels."),
        )?;
        ensure_lazy(
            padding.is_finite() && (0.0..=MAX_LAYOUT_SPACING).contains(padding),
            || format!("{padding_label} padding must be between 0 and 4,096 pixels."),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestRecord {
    pub id: Uuid,
    pub prompt: String,
    pub attachments: Vec<RequestAttachment>,
    pub created_at: String,
    pub outcome: Option<String>,
    pub job_id: Option<String>,
}

impl RequestRecord {
    pub fn validate(&self) -> Result<()> {
        ensure(
            !self.id.is_nil(),
            "A request record needs a nonempty identifier.",
        )?;
        validate_text(&self.prompt, "Request", MAX_PROMPT_CHARS, true)?;
        ensure(
            !self.created_at.is_empty()
                && self.created_at.chars().count() <= 64
                && !self.created_at.chars().any(char::is_control),
            "A request record needs a short creation time.",
        )?;
        if let Some(outcome) = &self.outcome {
            ensure(
                outcome.chars().count() <= 4096 && !outcome.contains('\0'),
                "A request outcome is limited to 4,096 characters.",
            )?;
        }
        ensure(
            self.job_id
                .as_deref()
                .is_none_or(|id| !id.trim().is_empty() && id.len() <= 64),
            "A request job identifier must be short and nonempty.",
        )?;
        ensure(
            self.attachments.len() <= crate::limits::MAX_REQUEST_ATTACHMENTS,
            "A request supports at most 32 attachments.",
        )?;
        for attachment in &self.attachments {
            attachment.validate()?;
        }
        Ok(())
    }
}

pub const SEMANTIC_HTML_TAGS: &[&str] = &[
    "div", "header", "nav", "main", "section", "article", "aside", "footer", "h1", "h2", "h3",
    "h4", "h5", "h6", "p", "span", "figure",
];

pub fn valid_semantic_html_tag(tag: &str) -> Option<&'static str> {
    let trimmed = tag.trim();
    SEMANTIC_HTML_TAGS
        .iter()
        .copied()
        .find(|allowed| allowed.eq_ignore_ascii_case(trimmed))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlotOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
}

impl SlotOverride {
    pub fn is_empty(&self) -> bool {
        self.text.is_none()
            && self.image.is_none()
            && self.fill.is_none()
            && self.text_color.is_none()
            && self.stroke_color.is_none()
            && self.link.is_none()
            && self.visible.is_none()
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(text) = &self.text {
            ensure(
                text.chars().count() <= MAX_PROMPT_CHARS && !text.contains('\0'),
                "Element text is limited to 16,384 characters.",
            )?;
        }
        if let Some(fill) = &self.fill {
            validate_paint(fill, "Override fill")?;
        }
        if let Some(color) = &self.text_color {
            validate_colour(color, "Override text colour")?;
        }
        if let Some(color) = &self.stroke_color {
            validate_colour(color, "Override stroke colour")?;
        }
        if let Some(link) = &self.link
            && !link.trim().is_empty()
        {
            ensure(
                crate::validation::valid_link_url(link),
                "Override link must be a valid URL or path.",
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComponentOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub children: std::collections::BTreeMap<Uuid, SlotOverride>,
}

impl ComponentOverrides {
    pub fn is_empty(&self) -> bool {
        self.text.is_none()
            && self.image.is_none()
            && self.fill.is_none()
            && self.text_color.is_none()
            && self.stroke_color.is_none()
            && self.link.is_none()
            && self.visible.is_none()
            && self.children.values().all(SlotOverride::is_empty)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(text) = &self.text {
            ensure(
                text.chars().count() <= MAX_PROMPT_CHARS && !text.contains('\0'),
                "Element text is limited to 16,384 characters.",
            )?;
        }
        if let Some(fill) = &self.fill {
            validate_paint(fill, "Override fill")?;
        }
        if let Some(color) = &self.text_color {
            validate_colour(color, "Override text colour")?;
        }
        if let Some(color) = &self.stroke_color {
            validate_colour(color, "Override stroke colour")?;
        }
        if let Some(link) = &self.link
            && !link.trim().is_empty()
        {
            ensure(
                crate::validation::valid_link_url(link),
                "Override link must be a valid URL or path.",
            )?;
        }
        for slot in self.children.values() {
            slot.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxBorderLineStyle {
    Uniform(StrokeStyle),
    Mixed,
    Authored(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElementMeta {
    /// Derived only from a canonical document SVG hook; never serialized.
    #[serde(skip)]
    pub document_icon:bool,
    #[serde(skip)]
    pub document_compound:bool,
    #[serde(skip)]
    pub document_parametric:Option<crate::ParametricShape>,
    /// Canonical 4-side box border line-style readback projected from `PageCode`; never serialized.
    #[serde(skip)]
    pub border_line_style: Option<BoxBorderLineStyle>,
    pub requests: Vec<RequestRecord>,
    pub context: Vec<RequestAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_source: Option<String>,
    #[serde(default, skip_serializing_if = "ComponentOverrides::is_empty")]
    pub component_overrides: ComponentOverrides,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_text: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub link_new_tab: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aspect_ratio_locked: bool,
}

impl ElementMeta {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure_lazy(
            self.requests.len() <= MAX_ELEMENT_REQUESTS,
            || format!("A layer keeps at most {MAX_ELEMENT_REQUESTS} past requests."),
        )?;
        for record in &self.requests {
            record.validate()?;
        }
        ensure(
            self.context.len() <= MAX_ELEMENT_CONTEXT,
            "A layer supports at most 32 context attachments.",
        )?;
        for attachment in &self.context {
            attachment.validate()?;
        }
        self.component_overrides.validate()?;
        if let Some(tag) = &self.html_tag {
            ensure(
                valid_semantic_html_tag(tag).is_some(),
                "Unsupported semantic HTML tag.",
            )?;
        }
        if let Some(alt) = &self.alt_text {
            validate_text(alt, "Alt text", MAX_PROMPT_CHARS, false)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Element {
    pub id: Uuid,
    #[serde(flatten)]
    pub kind: ElementKind,
    #[serde(deserialize_with = "crate::validation::required_nullable")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Uuid>,
    pub rect: Rect,
    pub rotation: f64,
    pub visible: bool,
    pub locked: bool,
    pub style: ElementStyle,
    pub text: String,
    pub image: Option<Uuid>,
    pub url: Option<String>,
    pub layout: ElementLayout,
    pub children: Vec<Element>,
    pub meta: ElementMeta,
}

impl Element {
    pub fn artwork_base_transform(&self) -> crate::LayerAffine {
        use crate::LayerAffine as Affine;
        Affine::rotate(self.rotation).compose(Affine::scale(
            if self.style.flip_x { -1. } else { 1. },
            if self.style.flip_y { -1. } else { 1. },
        ))
    }

    pub fn artwork_transform(&self) -> crate::ArtworkTransform {
        use crate::ArtworkTransform as Matrix;
        Matrix::from(self.artwork_base_transform())
            .compose(self.style.artwork_transform.unwrap_or(Matrix::IDENTITY))
    }

    pub fn validate(&self, project: &Project) -> Result<()> {
        ensure(!self.id.is_nil(), "An element needs a nonempty identifier.")?;
        validate_element_rect(&self.rect)?;
        ensure(self.style.artwork_transform.is_none_or(|matrix| matrix.fits(self.rect.width, self.rect.height)),
            "A layer perspective must keep every corner in front of the camera.")?;
        ensure(
            self.rotation.is_finite() && self.rotation.abs() <= 360_000.0,
            "An element rotation must be finite.",
        )?;
        if let Some(name) = &self.name {
            validate_text(name, "Layer name", MAX_ELEMENT_NAME_CHARS, false)?;
        }
        if self.link.is_some() {
            ensure(
                self.link.is_some_and(|id| project.linked.contains_key(&id)),
                "This linked layer is missing its linked element.",
            )?;
            ensure(
                self.children.is_empty(),
                "A linked layer keeps its content in its linked element.",
            )?;
            self.meta.validate()?;
            if let Some(image) = self.meta.component_overrides.image {
                ensure(
                    project.has_picture(image),
                    "A component override uses a picture that is not in this project.",
                )?;
            }
            for slot in self.meta.component_overrides.children.values() {
                if let Some(image) = slot.image {
                    ensure(
                        project.has_picture(image),
                        "A component slot override uses a picture that is not in this project.",
                    )?;
                }
            }
            return Ok(());
        }
        ensure(
            self.text.chars().count() <= MAX_PROMPT_CHARS && !self.text.contains('\0'),
            "Element text is limited to 16,384 characters.",
        )?;
        self.style.validate()?;
        project.styles.validate_style_references(&self.style)?;
        self.layout.validate()?;
        self.meta.validate()?;
        ensure(
            self.kind.holds_children() || self.children.is_empty(),
            "Only a box or a group can hold children.",
        )?;
        match &self.kind {
            ElementKind::Image => {
                let image = self
                    .image
                    .ok_or_else(|| Error("Choose a picture for this image.".into()))?;
                ensure(
                    project.has_picture(image),
                    "An image uses a picture that is not in this project.",
                )?;
            }
            ElementKind::Link => {
                let url = self
                    .url
                    .as_deref()
                    .ok_or_else(|| Error("This link needs an address.".into()))?;
                validate_element_url(url)?;
            }
            ElementKind::Video | ElementKind::Audio => {
                let url = self
                    .url
                    .as_deref()
                    .ok_or_else(|| Error("This element needs a web address.".into()))?;
                crate::limits::validate_http_url(url)?;
            }
            ElementKind::Embed => {
                let url = self.url.as_deref().ok_or_else(|| {
                    Error("This element needs a web address or page path.".into())
                })?;
                validate_embed_url(url)?;
            }
            ElementKind::Input { .. }
            | ElementKind::Textarea
            | ElementKind::Select { .. }
            | ElementKind::Checkbox
            | ElementKind::Radio => {
                ensure(self.image.is_none(), "This element cannot show a picture.")?;
            }
            ElementKind::Code { language, source } => {
                validate_text(language, "Code language", 40, false)?;
                ensure(
                    source.chars().count() <= MAX_ELEMENT_CODE_CHARS && !source.contains('\0'),
                    "A code block is limited to 200,000 characters.",
                )?;
            }
            ElementKind::Path { path } => {
                path.validate()?;
            }
            _ => {}
        }
        if !matches!(self.kind, ElementKind::Image | ElementKind::Box) {
            ensure(
                self.image.is_none(),
                "Only an image element uses a picture.",
            )?;
        }
        if !self.kind.holds_children() {
            ensure(self.layout.is_free(), "Only a box lays out its children.")?;
        }
        if let Some(url) = &self.url {
            validate_element_url(url)?;
        }
        if let ElementKind::Select { options } = &self.kind {
            ensure_lazy(
                (1..=MAX_ELEMENT_OPTIONS).contains(&options.len()),
                || format!("A select needs between 1 and {MAX_ELEMENT_OPTIONS} options."),
            )?;
            let mut seen = BTreeSet::new();
            for option in options {
                ensure(
                    !option.trim().is_empty()
                        && option.chars().count() <= 120
                        && !option.contains('\0'),
                    "Select options are limited to 120 characters.",
                )?;
                ensure(
                    seen.insert(option.to_lowercase()),
                    "Select options must be unique.",
                )?;
            }
        }
        Ok(())
    }

    pub fn label(&self) -> String {
        let name = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        if let Some(name) = name
            && !is_default_layer_name(self)
        {
            return name.to_string();
        }
        let line = self.text.trim().split('\n').next().unwrap_or("");
        let line_label = || line.chars().take(crate::limits::MAX_LAYER_LABEL_CHARS).collect();
        if !line.is_empty() && line != default_element_text(&self.kind) {
            return line_label();
        }
        if let ElementKind::Code { language, .. } = &self.kind {
            return format!("{language} code");
        }
        match name {
            Some(name) => name.to_string(),
            None if !line.is_empty() => line_label(),
            None => self.kind.label().into(),
        }
    }
}

impl ElementStyle {
    pub fn effective_radii(&self) -> CornerRadii {
        self.corner_radii
            .unwrap_or_else(|| CornerRadii::uniform(self.radius))
    }

    pub fn all_shadows(&self) -> Vec<&ElementShadow> {
        let mut list = Vec::new();
        if self.shadow.color.as_deref().is_some_and(|c| !c.trim().is_empty()) {
            list.push(&self.shadow);
        }
        for shadow in &self.shadows {
            if shadow.color.as_deref().is_some_and(|c| !c.trim().is_empty()) {
                list.push(shadow);
            }
        }
        list
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure(
            self.artwork_transform.is_none_or(crate::ArtworkTransform::is_valid),
            "A layer transform must be finite, invertible, and within its size limits.",
        )?;
        self.sizing.validate()?;
        if let Some(padding) = &self.padding {
            padding.validate()?;
        }
        if let Some(fill) = &self.fill {
            validate_paint(fill, "Fill")?;
        }
        if let Some(colour) = &self.stroke.color {
            validate_colour(colour, "Stroke")?;
        }
        ensure(
            self.stroke.width.is_finite() && (0.0..=MAX_STROKE_WIDTH).contains(&self.stroke.width),
            "A stroke width must be between 0 and 256 pixels.",
        )?;
        ensure(
            self.radius.is_finite() && (0.0..=MAX_RADIUS).contains(&self.radius),
            "A corner radius must not be negative.",
        )?;
        if let Some(radii) = &self.corner_radii {
            radii.validate()?;
        }
        ensure(
            self.opacity.is_finite() && (0.0..=1.0).contains(&self.opacity),
            "Layer opacity must be between 0 and 1.",
        )?;
        if let Some(filter) = &self.color_filter {
            filter.validate()?;
        }
        if let Some(clip) = &self.clip_path {
            clip.validate()?;
        }
        self.shadow.validate()?;
        ensure(
            self.shadows.len() <= 16,
            "A layer supports at most 16 extra shadows.",
        )?;
        for shadow in &self.shadows {
            shadow.validate()?;
        }
        ensure(
            self.layer_blur.is_finite() && (0.0..=MAX_SHADOW_BLUR).contains(&self.layer_blur),
            "Layer blur must be between 0 and 4,096 pixels.",
        )?;
        ensure(
            self.backdrop_blur.is_finite() && (0.0..=MAX_SHADOW_BLUR).contains(&self.backdrop_blur),
            "Backdrop blur must be between 0 and 4,096 pixels.",
        )?;
        let text = &self.text_style;
        validate_text(
            &text.font_family,
            "Font family",
            MAX_FONT_FAMILY_CHARS,
            false,
        )?;
        ensure_lazy(
            text.size.is_finite() && (TEXT_SIZE_RANGE.0..=TEXT_SIZE_RANGE.1).contains(&text.size),
            || format!(
                "Text size must be between {} and {} pixels.",
                TEXT_SIZE_RANGE.0, TEXT_SIZE_RANGE.1
            ),
        )?;
        ensure_lazy(
            (1..=MAX_FONT_WEIGHT).contains(&text.weight),
            || format!("Text weight must be between 1 and {MAX_FONT_WEIGHT}."),
        )?;
        ensure_lazy(
            text.line_height.is_finite() && (0.0..=LINE_HEIGHT_MAX).contains(&text.line_height),
            || format!("Line height must be between 0 and {LINE_HEIGHT_MAX}."),
        )?;
        ensure_lazy(
            text.letter_spacing.is_finite() && text.letter_spacing.abs() <= MAX_LETTER_SPACING,
            || format!(
                "Letter spacing must be between -{MAX_LETTER_SPACING} and {MAX_LETTER_SPACING} pixels."
            ),
        )?;
        validate_paint(&text.color, "Text colour")?;
        Ok(())
    }
}

pub(crate) fn validate_element_rect(rect: &Rect) -> Result<()> {
    ensure(
        [rect.x, rect.y, rect.width, rect.height]
            .iter()
            .all(|value| value.is_finite()),
        "Element coordinates must be finite.",
    )?;
    ensure(
        rect.width >= 0.0 && rect.height >= 0.0,
        "An element cannot have a negative size.",
    )?;
    ensure(
        (rect.x + rect.width).is_finite() && (rect.y + rect.height).is_finite(),
        "Element endpoints must be finite.",
    )
}

pub(crate) fn validate_element_url(url: &str) -> Result<()> {
    crate::validation::validate_link_url(url)
}

pub(crate) fn validate_embed_url(url: &str) -> Result<()> {
    if url.starts_with('/') {
        crate::model::validate_path(url)
    } else {
        crate::limits::validate_http_url(url)
    }
}

pub(crate) fn validate_colour(value: &str, label: &str) -> Result<()> {
    ensure_lazy(
        crate::limits::is_hex_colour(value) || value.eq_ignore_ascii_case("transparent"),
        || format!("{label} must be a #rgb, #rrggbb or #rrggbbaa colour."),
    )
}

pub(crate) fn validate_paint(value: &str, label: &str) -> Result<()> {
    ensure_lazy(
        crate::limits::is_hex_colour(value)
            || value.eq_ignore_ascii_case("transparent")
            || CssGradient::parse(value).is_some(),
        || format!("{label} must be a #rgb, #rrggbb, #rrggbbaa colour, or a CSS linear/radial gradient."),
    )
}

pub(crate) fn validate_elements(
    elements: &[Element],
    project: &Project,
    ids: &mut BTreeSet<Uuid>,
    count: &mut usize,
) -> Result<()> {
    validate_elements_with_limit(elements, project, ids, count, MAX_ELEMENTS)
}

pub(crate) fn validate_elements_with_limit(
    elements: &[Element],
    project: &Project,
    ids: &mut BTreeSet<Uuid>,
    count: &mut usize,
    limit: usize,
) -> Result<()> {
    for element in elements {
        validate_element(element, project, ids, count, 1, limit)?;
    }
    Ok(())
}

fn validate_element(
    element: &Element,
    project: &Project,
    ids: &mut BTreeSet<Uuid>,
    count: &mut usize,
    depth: usize,
    limit: usize,
) -> Result<()> {
    ensure_lazy(
        depth <= MAX_ELEMENT_DEPTH,
        || format!(
            "Elements cannot be nested more than {} deep.",
            crate::limits::MAX_ELEMENT_DEPTH
        ),
    )?;
    *count += 1;
    ensure_lazy(
        *count <= limit,
        || format!("A project holds at most {limit} elements."),
    )?;
    ensure(
        ids.insert(element.id),
        "Element identifiers must be unique.",
    )?;
    element.validate(project)?;
    for child in &element.children {
        validate_element(child, project, ids, count, depth + 1, limit)?;
    }
    Ok(())
}

pub(crate) fn validate_layout_links(
    project: &Project,
    size: Uuid,
    elements: &[Element],
    owners: &mut BTreeMap<Uuid, Uuid>,
    ids: &mut BTreeSet<Uuid>,
) -> Result<()> {
    fn register_children(
        element: &Element,
        root: Uuid,
        path: &mut Vec<usize>,
        ids: &mut BTreeSet<Uuid>,
    ) -> Result<()> {
        for (index, child) in element.children.iter().enumerate() {
            path.push(index);
            ensure(
                ids.insert(nested_element_id(root, path)),
                "Element identifiers must be unique.",
            )?;
            register_children(child, root, path, ids)?;
            path.pop();
        }
        Ok(())
    }
    for element in elements {
        if let Some(link) = element.link {
            ensure(
                *owners.entry(link).or_insert(size) == size,
                "A linked component cannot share editable content across layouts.",
            )?;
            if let Some(definition) = project.linked.get(&link) {
                register_children(&definition.master, element.id, &mut Vec::new(), ids)?;
            }
        } else {
            validate_layout_links(project, size, &element.children, owners, ids)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkedDefinition {
    pub id: Uuid,
    pub name: String,
    pub master: Element,
}

impl LinkedDefinition {
    pub(crate) fn validate(&self, project: &Project) -> Result<()> {
        ensure(
            !self.id.is_nil(),
            "A linked element needs a nonempty identifier.",
        )?;
        ensure(
            self.master.link.is_none(),
            "A linked element cannot hold another linked element at its root.",
        )?;
        ensure(
            self.master.rect.x == 0.0 && self.master.rect.y == 0.0,
            "A linked element keeps its position on each copy, not in its definition.",
        )?;
        let mut ids = BTreeSet::new();
        let mut count = 0;
        validate_elements(
            std::slice::from_ref(&self.master),
            project,
            &mut ids,
            &mut count,
        )
    }
}

pub(crate) fn find_element(elements: &[Element], id: Uuid) -> Option<&Element> {
    for element in elements {
        if element.id == id {
            return Some(element);
        }
        if let Some(found) = find_element(&element.children, id) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn find_element_mut(elements: &mut [Element], id: Uuid) -> Option<&mut Element> {
    for element in elements.iter_mut() {
        if element.id == id {
            return Some(element);
        }
        if let Some(found) = find_element_mut(&mut element.children, id) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn remove_element(elements: &mut Vec<Element>, id: Uuid) -> Option<Element> {
    if let Some(index) = elements.iter().position(|element| element.id == id) {
        return Some(elements.remove(index));
    }
    for element in elements.iter_mut() {
        if let Some(removed) = remove_element(&mut element.children, id) {
            return Some(removed);
        }
    }
    None
}

pub(crate) fn collect_ids(elements: &[Element], ids: &mut BTreeSet<Uuid>) {
    for element in elements {
        ids.insert(element.id);
        collect_ids(&element.children, ids);
    }
}

pub fn resolve_element(project: &Project, element: &Element) -> Element {
    match element.link.and_then(|id| project.linked.get(&id)) {
        Some(definition) => resolved_instance(element, definition),
        None => {
            let mut resolved = element.clone();
            resolve_nested_instances(project, &mut resolved.children);
            resolved
        }
    }
}

pub(crate) fn resolve_nested_instances(project: &Project, elements: &mut [Element]) {
    for element in elements {
        if element.link.is_some() {
            *element = resolve_element(project, element);
        } else {
            resolve_nested_instances(project, &mut element.children);
        }
    }
}

pub fn resolve_elements(project: &Project, elements: &[Element]) -> Vec<Element> {
    elements
        .iter()
        .map(|element| resolve_element(project, element))
        .collect()
}

pub fn resolve_layout_elements(project: &Project, page: &Page, size_id: Uuid) -> Vec<Element> {
    let mut elements = page.size(size_id).map_or_else(Vec::new, |size| size.elements().to_vec());
    project_layout(project, &mut elements);
    elements
}

pub(crate) fn project_layout(project: &Project, elements: &mut [Element]) {
    for element in elements {
        if let Some(definition) = element.link.and_then(|id| project.linked.get(&id)) {
            *element = resolved_instance(element, definition);
        }
        project.styles.resolve(&mut element.style);
        let sizing = &element.style.sizing;
        // Older builds saved zero for a hugged image, which has no child
        // layers to measure. Recover its visible size without changing the file.
        if crate::text_layout::hugs_picture(element)
            && (sizing.width == SizingMode::Fit && element.rect.width == 0.0 && sizing.max_width != Some(0.0)
                || sizing.height == SizingMode::Fit && element.rect.height == 0.0 && sizing.max_height != Some(0.0))
            && let Some(picture) = element.image.and_then(|id| project.picture_data(id))
            && let Ok(size) = Project::picture_dimensions_from_bytes(picture.mime(), picture.bytes())
        {
            crate::text_layout::fit_picture(element, size);
        }
        project_layout(project, &mut element.children);
    }
}

pub fn resolve_shared_styles(project: &Project, elements: &mut [Element]) {
    for element in elements {
        project.styles.resolve(&mut element.style);
        resolve_shared_styles(project, &mut element.children);
    }
}

pub(crate) fn resolved_instance(instance: &Element, definition: &LinkedDefinition) -> Element {
    let mut concrete = definition.master.clone();
    concrete.id = instance.id;
    concrete.rect.x = instance.rect.x;
    concrete.rect.y = instance.rect.y;
    concrete.visible = instance.visible;
    concrete.locked = instance.locked;
    concrete.meta = instance.meta.clone();
    concrete.link = None;
    concrete.name = instance.name.clone();
    let ov = &instance.meta.component_overrides;
    if let Some(text) = &ov.text {
        concrete.text = text.clone();
    }
    if let Some(image) = ov.image {
        concrete.image = Some(image);
    }
    if let Some(fill) = &ov.fill {
        concrete.style.fill = Some(fill.clone());
        concrete.style.references.fill = None;
    }
    if let Some(text_color) = &ov.text_color {
        concrete.style.text_style.color = text_color.clone();
        concrete.style.references.text_colour = None;
    }
    if let Some(stroke_color) = &ov.stroke_color {
        concrete.style.stroke.color = Some(stroke_color.clone());
        concrete.style.references.stroke = None;
    }
    if let Some(link) = &ov.link {
        concrete.url = if link.trim().is_empty() {
            None
        } else {
            Some(link.clone())
        };
    }
    if let Some(visible) = ov.visible {
        concrete.visible = visible;
    }
    if !ov.children.is_empty() {
        apply_child_slot_overrides(&mut concrete.children, &ov.children);
    }
    let mut path = Vec::new();
    assign_nested_ids(instance.id, &mut concrete, &mut path);
    concrete
}

fn apply_child_slot_overrides(
    children: &mut [Element],
    overrides: &std::collections::BTreeMap<Uuid, SlotOverride>,
) {
    for child in children {
        if let Some(slot) = overrides.get(&child.id) {
            if let Some(text) = &slot.text {
                child.text = text.clone();
            }
            if let Some(image) = slot.image {
                child.image = Some(image);
            }
            if let Some(fill) = &slot.fill {
                child.style.fill = Some(fill.clone());
                child.style.references.fill = None;
            }
            if let Some(text_color) = &slot.text_color {
                child.style.text_style.color = text_color.clone();
                child.style.references.text_colour = None;
            }
            if let Some(stroke_color) = &slot.stroke_color {
                child.style.stroke.color = Some(stroke_color.clone());
                child.style.references.stroke = None;
            }
            if let Some(link) = &slot.link {
                child.url = if link.trim().is_empty() {
                    None
                } else {
                    Some(link.clone())
                };
            }
            if let Some(visible) = slot.visible {
                child.visible = visible;
            }
        }
        apply_child_slot_overrides(&mut child.children, overrides);
    }
}

pub(crate) fn assign_nested_ids(root: Uuid, element: &mut Element, path: &mut Vec<usize>) {
    for (index, child) in element.children.iter_mut().enumerate() {
        path.push(index);
        child.id = nested_element_id(root, path);
        child.link = None;
        assign_nested_ids(root, child, path);
        path.pop();
    }
}

pub fn nested_element_id(root: Uuid, path: &[usize]) -> Uuid {
    let mut bytes = root.into_bytes();
    bytes[12..].copy_from_slice(&nested_path_hash(path).to_be_bytes());
    Uuid::from_bytes(bytes)
}

pub(crate) fn nested_path_hash(path: &[usize]) -> u32 {
    let mut value: u32 = 0x811c_9dc5;
    for step in path {
        for byte in (*step as u64).to_le_bytes() {
            value ^= u32::from(byte);
            value = value.wrapping_mul(0x0100_0193);
        }
    }
    value ^ 0xa5a5_a5a5
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkLocation {
    pub definition: Uuid,
    pub instance: Uuid,
    pub page_id: Uuid,
    pub path: Vec<usize>,
}

/// Resolve the selected layer (including a component slot) in its owning
/// layout. A responsive sibling may intentionally reuse the same hook UUID.
pub fn link_location_in_layout(project:&Project,page_id:Uuid,size_id:Uuid,id:Uuid)->Option<LinkLocation>{
    let size=project.page(page_id).ok()?.size(size_id)?;
    if size.document_source().is_some(){
        let index=crate::DocumentComponentIndex::for_layout(project,page_id,size_id).ok()?;
        let binding=index.binding(id)?;
        return Some(LinkLocation{definition:index.instance(binding.instance)?.definition,
            instance:binding.instance,page_id,path:binding.path.clone()});
    }
    let roots=size.elements();
    if let Some(element)=find_element(roots,id){
        return Some(LinkLocation{definition:element.link?,instance:element.id,page_id,path:Vec::new()});
    }
    nested_link_location(project,roots,page_id,id)
}

pub fn link_location(project: &Project, id: Uuid) -> Option<LinkLocation> {
    if project.linked.is_empty() {
        return None;
    }
    for page in &project.pages {
        for elements in page.sizes.iter().map(|size| size.elements()) {
            if let Some(element) = find_element(elements, id) {
                let definition = element.link?;
                return Some(LinkLocation {
                    definition,
                    instance: element.id,
                    page_id: page.id,
                    path: Vec::new(),
                });
            }
            if let Some(location) = nested_link_location(project, elements, page.id, id) {
                return Some(location);
            }
        }
    }
    let mut locations = project.pages.iter().flat_map(|page| {
        page.sizes.iter().filter(|size| size.elements().is_empty())
            .filter_map(move |size| {
                let index = crate::DocumentComponentIndex::for_layout(project, page.id, size.id).ok()?;
                let binding = index.binding(id)?;
                Some(LinkLocation {
                    definition: index.instance(binding.instance)?.definition,
                    instance: binding.instance, page_id: page.id, path: binding.path.clone(),
                })
            })
    });
    let first = locations.next()?;
    locations.next().is_none().then_some(first)
}

pub(crate) fn link_location_index(
    project: &Project,
) -> std::collections::HashMap<Uuid, LinkLocation> {
    let mut index = std::collections::HashMap::new();
    if project.linked.is_empty() {
        return index;
    }
    fn index_nested(
        master: &Element,
        definition: Uuid,
        instance: Uuid,
        page_id: Uuid,
        path: &mut Vec<usize>,
        index: &mut std::collections::HashMap<Uuid, LinkLocation>,
    ) {
        for (i, child) in master.children.iter().enumerate() {
            path.push(i);
            let nested_id = nested_element_id(instance, path);
            index.entry(nested_id).or_insert_with(|| LinkLocation {
                definition,
                instance,
                page_id,
                path: path.clone(),
            });
            index_nested(child, definition, instance, page_id, path, index);
            path.pop();
        }
    }
    fn walk(
        project: &Project,
        elements: &[Element],
        page_id: Uuid,
        index: &mut std::collections::HashMap<Uuid, LinkLocation>,
    ) {
        for element in elements {
            if let Some(definition) = element.link {
                index.entry(element.id).or_insert_with(|| LinkLocation {
                    definition,
                    instance: element.id,
                    page_id,
                    path: Vec::new(),
                });
                if let Some(master) = project.linked.get(&definition).map(|item| &item.master) {
                    let mut path = Vec::new();
                    index_nested(master, definition, element.id, page_id, &mut path, index);
                }
            }
            walk(project, &element.children, page_id, index);
        }
    }
    for page in &project.pages {
        for size in &page.sizes {
            walk(project, &size.elements(), page.id, &mut index);
        }
    }
    index
}

pub(crate) fn nested_link_location(
    project: &Project,
    elements: &[Element],
    page_id: Uuid,
    id: Uuid,
) -> Option<LinkLocation> {
    for element in elements {
        if let Some(definition) = element.link
            && let Some(master) = project.linked.get(&definition).map(|item| &item.master)
            && let Some(path) = path_to_nested_id(master, element.id, id)
        {
            return Some(LinkLocation {
                definition,
                instance: element.id,
                page_id,
                path,
            });
        }
        if let Some(found) = nested_link_location(project, &element.children, page_id, id) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn path_to_nested_id(master: &Element, root: Uuid, target: Uuid) -> Option<Vec<usize>> {
    fn walk(element: &Element, root: Uuid, target: Uuid, path: &mut Vec<usize>) -> bool {
        for (index, child) in element.children.iter().enumerate() {
            path.push(index);
            if nested_element_id(root, path) == target || walk(child, root, target, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    let mut path = Vec::new();
    walk(master, root, target, &mut path).then_some(path)
}

pub(crate) fn same_element_structure(first: &Element, second: &Element) -> bool {
    first.kind.label() == second.kind.label()
        && first.children.len() == second.children.len()
        && first
            .children
            .iter()
            .zip(&second.children)
            .all(|(left, right)| same_element_structure(left, right))
}

pub(crate) fn definition_master(content: &Element) -> Element {
    let mut master = content.clone();
    master.id = Uuid::new_v4();
    master.name = None;
    master.link = None;
    master.rect.x = 0.0;
    master.rect.y = 0.0;
    master.meta = ElementMeta::default();
    master
}

pub(crate) fn collect_link_instances(elements: &[Element], link: Uuid, ids: &mut Vec<Uuid>) {
    for element in elements {
        if element.link == Some(link) {
            ids.push(element.id);
        }
        collect_link_instances(&element.children, link, ids);
    }
}

pub(crate) fn tree_has_link(elements: &[Element], link: Uuid) -> bool {
    elements
        .iter()
        .any(|element| element.link == Some(link) || tree_has_link(&element.children, link))
}

pub(crate) fn collect_resolved_ids(
    project: &Project,
    elements: &[Element],
    ids: &mut BTreeSet<Uuid>,
) {
    for element in elements {
        ids.insert(element.id);
        match element.link.and_then(|id| project.linked.get(&id)) {
            Some(definition) => {
                let mut path = Vec::new();
                collect_nested_ids(element.id, &definition.master, &mut path, ids);
            }
            None => collect_resolved_ids(project, &element.children, ids),
        }
    }
}

pub(crate) fn collect_nested_ids(
    root: Uuid,
    element: &Element,
    path: &mut Vec<usize>,
    ids: &mut BTreeSet<Uuid>,
) {
    for (index, child) in element.children.iter().enumerate() {
        path.push(index);
        ids.insert(nested_element_id(root, path));
        collect_nested_ids(root, child, path, ids);
        path.pop();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkedPasteInstance {
    pub id: Uuid,
    pub source_id: Uuid,
    pub page_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub index: usize,
    pub rect: Rect,
}

#[cfg(test)]
mod projection_tests {
    use super::Uuid;
    #[test]
    fn nested_ids_preserve_existing_uuid_bytes() {
        for root in [Uuid::nil(), Uuid::from_u128(0x12345678_aabb_4987_8abc_def012345678), Uuid::from_u128(u128::MAX)] {
            let hex = root.simple().to_string();
            for path in [&[][..], &[0][..], &[0, 3, 254][..], &[2, 0, 1, i32::MAX as usize][..]] {
                let expected = Uuid::parse_str(&format!(
                    "{}{:08x}",
                    &hex[..24],
                    super::nested_path_hash(path),
                ))
                .unwrap();
                assert_eq!(super::nested_element_id(root, path), expected);
            }
        }
    }

    #[test]
    fn component_overrides_apply_on_resolve_and_preserve_master_edits() {
        let mut project = crate::Project::new(
            "Components".into(),
            crate::Viewport {
                width: 800,
                height: 600,
            },
            crate::Appearance::Light,
        )
        .unwrap();
        let def_id = Uuid::new_v4();
        let mut master = crate::empty_element(
            super::ElementKind::Button,
            crate::Rect {
                x: 0.0,
                y: 0.0,
                width: 160.0,
                height: 44.0,
            },
        );
        master.text = "Primary".into();
        master.style.fill = Some("#111111".into());
        master.style.text_style.color = "#ffffff".into();
        master.style.stroke.color = Some("#222222".into());
        project.linked.insert(
            def_id,
            super::LinkedDefinition {
                id: def_id,
                name: "CTA".into(),
                master,
            },
        );

        let mut instance = crate::empty_element(
            super::ElementKind::Button,
            crate::Rect {
                x: 40.0,
                y: 80.0,
                width: 160.0,
                height: 44.0,
            },
        );
        instance.link = Some(def_id);
        let instance_id = instance.id;
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        project.pages[0].sizes[0].replace_legacy_elements(vec![instance].into());

        let overrides = super::ComponentOverrides {
            text: Some("Sign up".into()),
            image: None,
            fill: Some("#0d99ff".into()),
            text_color: Some("#f8fafc".into()),
            stroke_color: Some("#0369a1".into()),
            ..Default::default()
        };
        project = project
            .apply(
                project.revision,
                crate::Command::SetComponentOverrides {
                    page_id,
                    size_id,
                    element_id: instance_id,
                    overrides,
                    picture_data_uri: None,
                    slot_id: None,
                },
            )
            .unwrap();

        // Master width edit propagates while overrides remain intact.
        project.linked.get_mut(&def_id).unwrap().master.rect.width = 220.0;
        let resolved = super::resolve_layout_elements(&project, &project.pages[0], size_id);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].rect.width, 220.0);
        assert_eq!(resolved[0].text, "Sign up");
        assert_eq!(resolved[0].style.fill.as_deref(), Some("#0d99ff"));
        assert_eq!(resolved[0].style.text_style.color, "#f8fafc");
        assert_eq!(resolved[0].style.stroke.color.as_deref(), Some("#0369a1"));

        // Reset restores master values and omits componentOverrides from JSON.
        project = project
            .apply(
                project.revision,
                crate::Command::ResetComponentOverrides {
                    page_id,
                    size_id,
                    element_id: instance_id,
                },
            )
            .unwrap();
        let resolved = super::resolve_layout_elements(&project, &project.pages[0], size_id);
        assert_eq!(resolved[0].text, "Primary");
        assert_eq!(resolved[0].style.fill.as_deref(), Some("#111111"));
        let json = serde_json::to_string(&project.pages[0].sizes[0].elements()[0].meta).unwrap();
        assert!(!json.contains("componentOverrides"), "{json}");
    }

    #[test]
    fn nested_child_slot_overrides_survive_master_edits_and_reorders() {
        let mut project = crate::Project::new(
            "Nested Slots".into(),
            crate::Viewport {
                width: 1280,
                height: 800,
            },
            crate::Appearance::Light,
        )
        .unwrap();
        let def_id = Uuid::new_v4();
        let mut card = crate::empty_element(
            super::ElementKind::Box,
            crate::Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 220.0,
            },
        );
        let mut title = crate::empty_element(
            super::ElementKind::Text,
            crate::Rect {
                x: 16.0,
                y: 16.0,
                width: 288.0,
                height: 32.0,
            },
        );
        title.name = Some("Title".into());
        title.text = "Default Title".into();
        let title_id = title.id;
        let mut cta = crate::empty_element(
            super::ElementKind::Button,
            crate::Rect {
                x: 16.0,
                y: 160.0,
                width: 140.0,
                height: 40.0,
            },
        );
        cta.name = Some("CTA".into());
        cta.text = "Learn more".into();
        let cta_id = cta.id;
        card.children = vec![title, cta];
        project.linked.insert(
            def_id,
            super::LinkedDefinition {
                id: def_id,
                name: "Feature Card".into(),
                master: card,
            },
        );

        let mut instance = crate::empty_element(
            super::ElementKind::Box,
            crate::Rect {
                x: 40.0,
                y: 40.0,
                width: 320.0,
                height: 220.0,
            },
        );
        instance.link = Some(def_id);
        let instance_id = instance.id;
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        project.pages[0].sizes[0].replace_legacy_elements(vec![instance].into());

        let mut overrides = super::ComponentOverrides::default();
        overrides.children.insert(
            title_id,
            super::SlotOverride {
                text: Some("Pro Plan".into()),
                ..Default::default()
            },
        );
        overrides.children.insert(
            cta_id,
            super::SlotOverride {
                text: Some("Upgrade".into()),
                link: Some("/pricing".into()),
                visible: Some(false),
                ..Default::default()
            },
        );
        project = project
            .apply(
                project.revision,
                crate::Command::SetComponentOverrides {
                    page_id,
                    size_id,
                    element_id: instance_id,
                    overrides,
                    picture_data_uri: None,
                    slot_id: None,
                },
            )
            .unwrap();

        // Reorder children in master and update master radius; child slot overrides must survive.
        let master = &mut project.linked.get_mut(&def_id).unwrap().master;
        master.style.radius = 16.0;
        master.children.reverse();

        let resolved = super::resolve_layout_elements(&project, &project.pages[0], size_id);
        assert_eq!(resolved[0].style.radius, 16.0);
        assert_eq!(resolved[0].children.len(), 2);
        // Reversed order: CTA is now index 0, Title is index 1.
        assert_eq!(resolved[0].children[0].text, "Upgrade");
        assert_eq!(resolved[0].children[0].url.as_deref(), Some("/pricing"));
        assert!(!resolved[0].children[0].visible);
        assert_eq!(resolved[0].children[1].text, "Pro Plan");
        assert!(resolved[0].children[1].visible);
    }

    #[test]
    fn link_location_guards_empty_linked_and_index_matches_lookup() {
        let mut project = crate::Project::new(
            "Links".into(),
            crate::Viewport {
                width: 1280,
                height: 720,
            },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;

        let mut box_el = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 10.0,
                y: 10.0,
                width: 200.0,
                height: 100.0,
            },
        );
        let child = crate::empty_element(
            crate::ElementKind::Text,
            crate::Rect {
                x: 8.0,
                y: 8.0,
                width: 80.0,
                height: 24.0,
            },
        );
        box_el.children.push(child);
        let root_id = box_el.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(box_el);

        // Empty `linked` map short-circuits immediately.
        assert!(super::link_location(&project, root_id).is_none());
        assert!(super::link_location_index(&project).is_empty());

        // Link the box and verify index matches `link_location` for root and nested child.
        project = project
            .apply(
                project.revision,
                crate::Command::LinkElements {
                    ids: vec![root_id],
                    source_id: Some(root_id),
                },
            )
            .unwrap();
        let nested_id = super::nested_element_id(root_id, &[0]);
        let index = super::link_location_index(&project);
        assert_eq!(index.get(&root_id).cloned(), super::link_location(&project, root_id));
        assert_eq!(
            index.get(&nested_id).cloned(),
            super::link_location(&project, nested_id)
        );
        assert_eq!(index[&root_id].page_id, page_id);
        assert_eq!(project.pages[0].sizes[0].id, size_id);
        assert_eq!(index[&nested_id].path, vec![0]);
    }

    #[test]
    fn simple_closed_contour_rejects_retraced_hole_and_accepts_simple_polygon() {
        let pt = |x: f64, y: f64| super::PathNode {
            x,
            y,
            in_handle: None,
            out_handle: None,
        };
        let hole = super::VectorPath {
            nodes: vec![
                pt(0.0, 0.0),
                pt(1.0, 0.0),
                pt(1.0, 1.0),
                pt(0.0, 1.0),
                pt(0.0, 0.0),
                pt(0.1, 0.29),
                pt(0.5, 0.5),
                pt(0.7, 0.7),
                pt(0.7, 0.3),
                pt(0.3, 0.3),
                pt(0.3, 0.7),
                pt(0.7, 0.7),
                pt(0.5, 0.5),
                pt(0.1, 0.29),
            ],
            closed: true,
        };
        assert!(!hole.is_simple_closed_contour());

        let simple = super::VectorPath {
            nodes: vec![
                pt(0.1, 0.0),
                pt(1.0, 0.0),
                pt(1.0, 1.0),
                pt(0.0, 1.0),
                pt(0.0, 0.2),
            ],
            closed: true,
        };
        assert!(simple.is_simple_closed_contour());
    }
}
