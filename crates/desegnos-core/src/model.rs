use crate::limits::{
    MAX_EXPORT_DESTINATION, MAX_NAMED_VIEW_NAME_CHARS, MAX_NAMED_VIEWS, MAX_PAGE_SIZES, MAX_PAGES,
    MAX_POINTERS, MAX_PROMPT_CHARS, MAX_REFERENCE_ITEMS, MAX_REQUEST_TARGETS, MAX_REQUESTS,
    MAX_VIEWPORT_SIDE, is_hex_colour,
};
use crate::validation::validate_text;
use crate::{
    Error, Result, attachments::RequestAttachment, dossier::GenerationDossier, elements::Element,
    elements::LinkedDefinition, limits::MAX_APPLIED_JOBS, validation::ensure,
    validation::ensure_lazy,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const SCHEMA_VERSION: u32 = 15;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Appearance {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GenerationMode {
    Global,
    #[serde(alias = "fuzzy")]
    Page,
    #[serde(alias = "strict")]
    Element,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GridUnit {
    Pixels,
    Percent,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum GridKind {
    #[default]
    Dots,
    Lines,
    Crosses,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GridSettings {
    pub spacing: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing_y: Option<f64>,
    pub unit: GridUnit,
    pub snap: bool,
    #[serde(default)]
    pub kind: GridKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default = "default_true")]
    pub snap_grid: bool,
    #[serde(default = "default_true")]
    pub snap_elements: bool,
    #[serde(default = "default_true")]
    pub snap_guides: bool,
    #[serde(default = "default_true")]
    pub snap_page: bool,
}

impl Default for GridSettings {
    fn default() -> Self {
        Self {
            spacing: 64.0,
            spacing_y: None,
            unit: GridUnit::Pixels,
            snap: true,
            kind: GridKind::Dots,
            color: None,
            snap_grid: true,
            snap_elements: true,
            snap_guides: true,
            snap_page: true,
        }
    }
}

impl GridSettings {
    pub fn effective_spacing_y(&self) -> f64 {
        self.spacing_y.unwrap_or(self.spacing)
    }

    pub fn validate(&self) -> Result<()> {
        let valid = |value: f64| {
            value.is_finite()
                && match self.unit {
                    GridUnit::Pixels => {
                        (crate::limits::GRID_PIXEL_MIN..=crate::limits::GRID_PIXEL_MAX)
                            .contains(&value)
                    }
                    GridUnit::Percent => {
                        (crate::limits::GRID_PERCENT_MIN..=crate::limits::GRID_PERCENT_MAX)
                            .contains(&value)
                    }
                }
        };
        let y_valid = self.spacing_y.is_none_or(valid);
        ensure_lazy(
            valid(self.spacing) && y_valid,
            || format!(
                "Grid spacing must be between {} and {} pixels, or {} and {} percent.",
                crate::limits::GRID_PIXEL_MIN,
                crate::limits::GRID_PIXEL_MAX,
                crate::limits::GRID_PERCENT_MIN,
                crate::limits::GRID_PERCENT_MAX
            ),
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    pub fn validate(&self) -> Result<()> {
        ensure_lazy(
            (1..=MAX_VIEWPORT_SIDE).contains(&self.width)
                && (1..=MAX_VIEWPORT_SIDE).contains(&self.height),
            || format!(
                "Viewport dimensions must be between 1 and {MAX_VIEWPORT_SIDE} pixels wide and high."
            ),
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn validate(&self) -> Result<()> {
        ensure(
            [self.x, self.y, self.width, self.height]
                .iter()
                .all(|n| n.is_finite()),
            "Area coordinates must be finite.",
        )?;
        ensure(
            self.width >= 1.0 && self.height >= 1.0,
            "An area must be at least 1 pixel wide and high.",
        )?;
        ensure(
            (self.x + self.width).is_finite()
                && (self.y + self.height).is_finite()
                && self.x + self.width > self.x
                && self.y + self.height > self.y
                && self.x + 1.0 > self.x
                && self.y + 1.0 > self.y
                && self.x + self.width + 1.0 > self.x + self.width
                && self.y + self.height + 1.0 > self.y + self.height,
            "Area endpoints must be finite and precise enough to distinguish individual pixels.",
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestPoint {
    pub x: f64,
    pub y: f64,
}

impl RequestPoint {
    fn validate(&self) -> Result<()> {
        ensure(
            self.x.is_finite() && self.y.is_finite(),
            "Request area points must be finite.",
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RequestTarget {
    Element {
        page: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<Uuid>,
        id: Uuid,
    },
    Boundary {
        page: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<Uuid>,
    },
    Reference {
        id: Uuid,
    },
    Pointer {
        id: Uuid,
    },
}

impl RequestTarget {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Element { page, id, .. } => ensure(
                !page.is_nil() && !id.is_nil(),
                "A request target needs a boundary and a layer.",
            ),
            Self::Boundary { page, .. } => {
                ensure(!page.is_nil(), "A request target needs a boundary.")
            }
            Self::Reference { id } | Self::Pointer { id } => {
                ensure(!id.is_nil(), "A request target needs an identifier.")
            }
        }
    }

    pub fn page(&self) -> Option<Uuid> {
        match self {
            Self::Element { page, .. } | Self::Boundary { page, .. } => Some(*page),
            Self::Reference { .. } | Self::Pointer { .. } => None,
        }
    }

    pub(crate) fn exists_in(
        &self,
        pages: &BTreeMap<Uuid, &Page>,
        references: &BTreeSet<Uuid>,
        pointers: &BTreeSet<Uuid>,
    ) -> bool {
        match self {
            Self::Element { page, size, id } => pages.get(page).is_some_and(|page| {
                page.has_size(*size) && page.has_layer(*size, *id)
            }),
            Self::Boundary { page, size } => pages
                .get(page)
                .is_some_and(|page| size.is_none_or(|size| page.size(size).is_some())),
            Self::Reference { id } => references.contains(id),
            Self::Pointer { id } => pointers.contains(id),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RequestShape {
    Rect { rect: Rect },
    Ellipse { rect: Rect },
    Polygon { points: Vec<RequestPoint> },
    Freehand { points: Vec<RequestPoint> },
}

impl RequestShape {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Rect { rect } | Self::Ellipse { rect } => rect.validate(),
            Self::Polygon { points } | Self::Freehand { points } => {
                ensure_lazy(
                    (3..=crate::limits::MAX_REQUEST_SHAPE_POINTS).contains(&points.len()),
                    || format!(
                        "A request area needs between 3 and {} points.",
                        crate::limits::MAX_REQUEST_SHAPE_POINTS
                    ),
                )?;
                for point in points {
                    point.validate()?;
                }
                Ok(())
            }
        }
    }

    pub fn bounds(&self) -> Rect {
        match self {
            Self::Rect { rect } | Self::Ellipse { rect } => *rect,
            Self::Polygon { points } | Self::Freehand { points } => {
                let left = points
                    .iter()
                    .map(|point| point.x)
                    .fold(f64::INFINITY, f64::min);
                let top = points
                    .iter()
                    .map(|point| point.y)
                    .fold(f64::INFINITY, f64::min);
                let right = points
                    .iter()
                    .map(|point| point.x)
                    .fold(f64::NEG_INFINITY, f64::max);
                let bottom = points
                    .iter()
                    .map(|point| point.y)
                    .fold(f64::NEG_INFINITY, f64::max);
                Rect {
                    x: left,
                    y: top,
                    width: (right - left).max(1.0),
                    height: (bottom - top).max(1.0),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestArea {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Uuid>,
    pub shape: RequestShape,
}

impl RequestArea {
    pub fn validate(&self) -> Result<()> {
        ensure(
            self.page.is_some() || self.size.is_none(),
            "A request area names a size only inside a boundary.",
        )?;
        self.shape.validate()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingRequest {
    pub id: Uuid,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<RequestAttachment>,
    #[serde(default)]
    pub targets: Vec<RequestTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<RequestArea>,
    pub requested_at: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_retry_order: Vec<Uuid>,
}

impl PendingRequest {
    pub fn is_described(&self) -> bool {
        !self.text.trim().is_empty()
    }

    pub(crate) fn sole_layer(&self) -> Option<Uuid> {
        match self.targets.as_slice() {
            [RequestTarget::Element { id, .. }] if self.area.is_none() => Some(*id),
            _ => None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure(!self.id.is_nil(), "A request needs a nonempty identifier.")?;
        validate_text(&self.text, "Request", MAX_PROMPT_CHARS, false)?;
        ensure(
            !self.requested_at.is_empty()
                && self.requested_at.chars().count() <= 64
                && !self.requested_at.chars().any(char::is_control),
            "A request needs a short creation time.",
        )?;
        ensure(
            self.attachments.len() <= crate::limits::MAX_REQUEST_ATTACHMENTS,
            "A request supports at most 32 attachments.",
        )?;
        for attachment in &self.attachments {
            attachment.validate()?;
        }
        ensure_lazy(
            self.targets.len() <= MAX_REQUEST_TARGETS,
            || format!(
                "A request targets at most {} things.",
                crate::limits::MAX_REQUEST_TARGETS
            ),
        )?;
        for target in &self.targets {
            target.validate()?;
        }
        ensure_lazy(
            self.boundary_retry_order.len() <= MAX_REQUEST_TARGETS
                && self.boundary_retry_order.iter().all(|id| !id.is_nil()),
            || format!(
                "A boundary follow-up needs at most {} valid original boundaries.",
                crate::limits::MAX_REQUEST_TARGETS
            ),
        )?;
        if let Some(area) = &self.area {
            area.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum BoundaryKind {
    Page,
    Screen,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OutputType {
    #[default]
    Webpage,
    Slide,
    Image,
}

impl OutputType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Webpage => "Page",
            Self::Slide => "Slide",
            Self::Image => "Image",
        }
    }

    pub fn needs_ai(self) -> bool {
        matches!(self, Self::Webpage)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageSize {
    pub id: Uuid,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub kind: BoundaryKind,
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "RootElements::is_empty")]
    pub elements: RootElements,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<crate::SharedPageCode>,
}

impl PageSize {
    pub fn rect(&self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: self.width as f64,
            height: self.height as f64,
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure(!self.id.is_nil(), "A size needs a nonempty identifier.")?;
        validate_text(&self.label, "Size name", 60, true)?;
        Viewport {
            width: self.width,
            height: self.height,
        }
        .validate()?;
        ensure(
            self.x.is_finite() && self.y.is_finite(),
            "Canvas positions must be finite.",
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SizePreset {
    Phone,
    Tablet,
    Desktop,
    Custom,
}

impl SizePreset {
    pub fn dimensions(self, width: u32, height: u32) -> (String, u32, u32) {
        match self {
            Self::Phone => ("Phone".into(), 390, 844),
            Self::Tablet => ("Tablet".into(), 820, 1180),
            Self::Desktop => ("Desktop".into(), crate::limits::DEFAULT_PICTURE_WIDTH, 900),
            Self::Custom => ("Size".into(), width, height),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CanvasTemplate {
    #[default]
    Blank,
    Website,
    AppScreen,
    SlideDeck,
    SocialImage,
}

pub const TEMPLATE_GAP: u32 = 160;

impl CanvasTemplate {
    pub const ALL: [Self; 5] = [
        Self::Blank,
        Self::Website,
        Self::AppScreen,
        Self::SlideDeck,
        Self::SocialImage,
    ];

    fn size(width: u32, height: u32, kind: BoundaryKind, x: u32) -> PageSize {
        PageSize {
            id: Uuid::new_v4(),
            label: size_label(width).into(),
            width,
            height,
            kind,
            x: f64::from(x),
            y: 0.0,
            elements: RootElements::default(),
            code: None,
        }
    }

    fn page(&self, name: &str, path: &str, output: OutputType, sizes: Vec<PageSize>) -> Page {
        Page {
            id: Uuid::new_v4(),
            name: name.into(),
            path: path.into(),
            included: true,
            output,
            sizes: sizes.into(),
            background: crate::limits::DEFAULT_PAGE_BACKGROUND.into(),
            appearance: None,
        }
    }

    pub fn pages(self) -> Vec<Page> {
        match self {
            Self::Blank => vec![],
            Self::Website => {
                let desktop = Self::size(
                    crate::limits::DEFAULT_PICTURE_WIDTH,
                    900,
                    BoundaryKind::Page,
                    0,
                );
                let tablet =
                    Self::size(820, 1180, BoundaryKind::Page, desktop.width + TEMPLATE_GAP);
                let phone = Self::size(
                    390,
                    844,
                    BoundaryKind::Page,
                    tablet.x as u32 + tablet.width + TEMPLATE_GAP,
                );
                vec![self.page(
                    "Page 1",
                    "/",
                    OutputType::Webpage,
                    vec![desktop, tablet, phone],
                )]
            }
            Self::AppScreen => vec![self.page(
                "Page 1",
                "/",
                OutputType::Webpage,
                vec![Self::size(390, 844, BoundaryKind::Screen, 0)],
            )],
            Self::SlideDeck => (0..3)
                .map(|index| {
                    let x = index * (1920 + TEMPLATE_GAP);
                    self.page(
                        &format!("Slide {}", index + 1),
                        &format!("/slide-{}", index + 1),
                        OutputType::Slide,
                        vec![Self::size(1920, 1080, BoundaryKind::Screen, x)],
                    )
                })
                .collect(),
            Self::SocialImage => vec![self.page(
                "Image 1",
                "/",
                OutputType::Image,
                vec![Self::size(1080, 1080, BoundaryKind::Screen, 0)],
            )],
        }
    }
}

pub const SIZE_LABELS: &[(u32, &str)] = &[(0, "Phone"), (700, "Tablet"), (1024, "Desktop")];
pub fn size_label(width: u32) -> &'static str {
    SIZE_LABELS
        .iter()
        .rev()
        .find(|(minimum, _)| width >= *minimum)
        .unwrap()
        .1
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CanvasPlacement {
    pub page_id: Uuid,
    pub size_id: Uuid,
    pub x: f64,
    pub y: f64,
    pub kind: BoundaryKind,
}

impl CanvasPlacement {
    pub(crate) fn place(self, pages: &mut [Page]) -> Result<()> {
        let page = pages
            .iter_mut()
            .find(|page| page.id == self.page_id)
            .ok_or_else(|| Error("A page on the canvas no longer exists.".into()))?;
        let size = page
            .size_mut(self.size_id)
            .ok_or_else(|| Error("This size on the canvas no longer exists.".into()))?;
        size.x = self.x;
        size.y = self.y;
        size.kind = self.kind;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NamedView {
    pub id: Uuid,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl NamedView {
    pub fn validate(&self) -> Result<()> {
        ensure(!self.id.is_nil(), "View identifiers must be nonempty.")?;
        validate_text(&self.name, "View name", MAX_NAMED_VIEW_NAME_CHARS, true)?;
        ensure(
            self.x.is_finite() && self.y.is_finite() && self.zoom.is_finite(),
            "A view's camera must be finite.",
        )?;
        ensure(
            self.zoom > 0.0 && self.zoom <= 1000.0,
            "A view's zoom must be greater than 0 and at most 1000.",
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReferencePlacement {
    pub item_id: Uuid,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReferenceKind {
    Element {
        element: Box<crate::elements::Element>,
    },
    Note {
        text: String,
    },
    Link {
        url: String,
        title: String,
    },
    Image {
        picture: Uuid,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
    },
    Swatch {
        color: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReferenceItem {
    pub id: Uuid,
    pub rect: Rect,
    pub kind: ReferenceKind,
}

impl ReferenceItem {
    pub fn validate(&self, project: &Project) -> Result<()> {
        self.rect.validate()?;
        match &self.kind {
            ReferenceKind::Element { .. } => {}
            ReferenceKind::Note { text } => {
                ensure_lazy(
                    text.chars().count() <= MAX_PROMPT_CHARS && !text.contains('\0'),
                    || format!(
                        "Reference notes are limited to {} characters.",
                        crate::limits::MAX_PROMPT_CHARS
                    ),
                )?;
            }
            ReferenceKind::Link { url, title } => {
                ensure(
                    crate::limits::valid_http_url(url),
                    "A reference link must start with http:// or https://.",
                )?;
                validate_text(title, "Link title", 240, false)?;
            }
            ReferenceKind::Image { picture, name } => {
                ensure(
                    project.has_picture(*picture),
                    "A reference picture is not in this project.",
                )?;
                validate_text(name, "Picture name", crate::limits::MAX_NAME_CHARS, false)?;
            }
            ReferenceKind::Swatch { color } => ensure(
                is_hex_colour(color),
                "A swatch colour must be #rgb, #rrggbb or #rrggbbaa.",
            )?,
        }
        Ok(())
    }
}

macro_rules! pointer_endpoint {
    ($name:ident $(, $derive:ident)*; $($extra:tt)*) => {
        #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq $(, $derive)*)]
        #[serde(
            tag = "kind",
            rename_all = "camelCase",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        pub enum $name {
            Element {
                page_id: Uuid,
                element_id: Uuid,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                size_id: Option<Uuid>,
            },
            Boundary {
                page_id: Uuid,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                size_id: Option<Uuid>,
            },
            $($extra)*
        }
    };
}

pointer_endpoint!(PointerSource, Hash;);

pointer_endpoint! {
    PointerTarget;
    Reference {
        item_id: Uuid,
    },
    Url {
        url: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PlayAction {
    GoTo { boundary: Uuid },
    Show { element: Uuid },
    Hide { element: Uuid },
    Toggle { element: Uuid },
    Swap { element: Uuid, with_element: Uuid },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PointerWiring {
    pub fingerprint: String,
    pub generated_comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportedPage {
    pub page_id: Uuid,
    pub path: String,
    pub output: OutputType,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportedPointer {
    pub fingerprint: String,
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportRecord {
    pub id: Uuid,
    pub project_id: Uuid,
    pub version: i64,
    pub destination: String,
    pub exported_at: String,
    pub pages: Vec<ExportedPage>,
    #[serde(default)]
    pub pointers: BTreeMap<Uuid, ExportedPointer>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub behaviours: BTreeMap<Uuid, crate::export::ExportBehaviour>,
}

impl ExportRecord {
    pub fn validate(&self) -> Result<()> {
        ensure(!self.id.is_nil(), "An export needs a nonempty identifier.")?;
        ensure(
            !self.project_id.is_nil(),
            "An export needs the project it was written from.",
        )?;
        ensure(self.version >= 0, "An export version cannot be negative.")?;
        ensure(
            self.destination.len() <= MAX_EXPORT_DESTINATION
                && (!self.destination.contains('\0'))
                && (std::path::Path::new(&self.destination).is_absolute()
                    || (self.destination.is_empty() && self.pages.is_empty() && self.version == 0)),
            "An export destination must be absolute, or empty for a behaviour-only cache.",
        )?;
        validate_text(&self.exported_at, "Export time", 64, true)?;
        ensure_lazy(
            self.pages.len() <= MAX_PAGES,
            || format!(
                "An export records at most {} boundaries.",
                crate::limits::MAX_PAGES
            ),
        )?;
        for page in &self.pages {
            ensure(
                !page.page_id.is_nil(),
                "An exported boundary needs a nonempty identifier.",
            )?;
            validate_path(&page.path)?;
        }
        ensure_lazy(
            self.pointers.len() <= MAX_POINTERS,
            || format!(
                "An export records at most {} pointers.",
                crate::limits::MAX_POINTERS
            ),
        )?;
        for exported in self.pointers.values() {
            ensure(
                crate::limits::is_sha256_hex(&exported.fingerprint),
                "An export fingerprint must be a SHA-256 digest.",
            )?;
            validate_text(
                &exported.comment,
                "Pointer comment",
                MAX_PROMPT_CHARS,
                false,
            )?;
        }
        crate::export::validate_behaviours(&self.behaviours)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PointerKind {
    #[default]
    Reference,
    Change,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pointer {
    pub id: Uuid,
    pub from: PointerSource,
    pub to: PointerTarget,
    pub comment: String,
    #[serde(default)]
    pub kind: PointerKind,
    #[serde(default)]
    pub wiring: Option<PointerWiring>,
    #[serde(
        default,
        deserialize_with = "crate::validation::required_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub play: Option<PlayAction>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub play_comment: String,
}

impl Pointer {
    pub fn is_behaviour(&self) -> bool {
        match (&self.from, &self.to) {
            (
                PointerSource::Element {
                    page_id: a,
                    element_id: x,
                    size_id: source_size,
                },
                PointerTarget::Element {
                    page_id: b,
                    element_id: y,
                    size_id: target_size,
                },
            ) => a == b && x == y && source_size == target_size,
            (
                PointerSource::Boundary {
                    page_id: a,
                    size_id: source_size,
                },
                PointerTarget::Boundary {
                    page_id: b,
                    size_id: target_size,
                },
            ) => a == b && source_size == target_size,
            _ => false,
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure(!self.id.is_nil(), "A pointer needs a nonempty identifier.")?;
        ensure(
            !self.is_behaviour() || self.kind == PointerKind::Change,
            "A behaviour pointer must be kind Change.",
        )?;
        validate_text(&self.comment, "Pointer comment", MAX_PROMPT_CHARS, false)?;
        if let PointerTarget::Url { url } = &self.to {
            ensure(
                crate::limits::valid_http_url(url),
                "A pointer URL must start with http:// or https://.",
            )?;
        }
        if let Some(wiring) = &self.wiring {
            ensure(
                wiring.fingerprint.len() <= 256 && !wiring.fingerprint.contains('\0'),
                "A pointer fingerprint is limited to 256 characters.",
            )?;
            validate_text(
                &wiring.generated_comment,
                "Wiring comment",
                MAX_PROMPT_CHARS,
                false,
            )?;
        }
        validate_text(&self.play_comment, "Play comment", MAX_PROMPT_CHARS, false)?;
        if let Some(PlayAction::Swap {
            element,
            with_element,
        }) = &self.play
        {
            ensure(
                element != with_element,
                "A swap pointer needs two different layers.",
            )?;
        }
        if let Some(PlayAction::GoTo { boundary }) = &self.play {
            ensure(!boundary.is_nil(), "A go-to pointer needs a boundary.")?;
        }
        Ok(())
    }
}

pub(crate) fn normalized_swatch(color: &str) -> String {
    let hex = color.trim().trim_start_matches('#').to_ascii_lowercase();
    let hex = if hex.len() == 3 {
        hex.chars().flat_map(|c| [c, c]).collect()
    } else {
        hex
    };
    format!("#{hex}")
}

pub(crate) fn attachment_id() -> String {
    Uuid::new_v4().simple().to_string()[..16].into()
}

pub(crate) fn reference_picture_name(picture: Uuid, name: &str) -> String {
    if name.trim().is_empty() {
        format!("Picture {}", &picture.simple().to_string()[..8])
    } else {
        name.chars().take(crate::limits::MAX_NAME_CHARS).collect()
    }
}

macro_rules! shared_vec {
    ($name:ident, $item:ty) => {
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(std::sync::Arc<Vec<$item>>);

        impl $name {
            pub fn new() -> Self {
                Self::default()
            }

            pub fn is_empty(&self) -> bool {
                self.0.is_empty()
            }

            pub fn ptr_eq(&self, other: &Self) -> bool {
                std::sync::Arc::ptr_eq(&self.0, &other.0)
            }

            pub fn witness(&self) -> std::sync::Weak<Vec<$item>> {
                std::sync::Arc::downgrade(&self.0)
            }

            pub fn matches_witness(&self, witness: &std::sync::Weak<Vec<$item>>) -> bool {
                witness
                    .upgrade()
                    .is_some_and(|live| std::sync::Arc::ptr_eq(&live, &self.0))
            }

            pub fn into_vec(self) -> Vec<$item> {
                match std::sync::Arc::try_unwrap(self.0) {
                    Ok(items) => items,
                    Err(shared) => (*shared).clone(),
                }
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                std::sync::Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self(std::sync::Arc::new(Vec::new()))
            }
        }

        impl std::ops::Deref for $name {
            type Target = Vec<$item>;

            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl std::ops::DerefMut for $name {
            fn deref_mut(&mut self) -> &mut Self::Target {
                std::sync::Arc::make_mut(&mut self.0)
            }
        }

        impl AsRef<[$item]> for $name {
            fn as_ref(&self) -> &[$item] {
                self.0.as_slice()
            }
        }

        impl AsMut<[$item]> for $name {
            fn as_mut(&mut self) -> &mut [$item] {
                std::ops::DerefMut::deref_mut(self).as_mut_slice()
            }
        }

        impl From<Vec<$item>> for $name {
            fn from(items: Vec<$item>) -> Self {
                Self(std::sync::Arc::new(items))
            }
        }

        impl From<&[$item]> for $name {
            fn from(items: &[$item]) -> Self {
                items.to_vec().into()
            }
        }

        impl FromIterator<$item> for $name {
            fn from_iter<I: IntoIterator<Item = $item>>(iter: I) -> Self {
                iter.into_iter().collect::<Vec<_>>().into()
            }
        }

        impl IntoIterator for $name {
            type Item = $item;
            type IntoIter = std::vec::IntoIter<$item>;

            fn into_iter(self) -> Self::IntoIter {
                self.into_vec().into_iter()
            }
        }

        impl<'a> IntoIterator for &'a $name {
            type Item = &'a $item;
            type IntoIter = std::slice::Iter<'a, $item>;

            fn into_iter(self) -> Self::IntoIter {
                self.0.iter()
            }
        }

        impl<'a> IntoIterator for &'a mut $name {
            type Item = &'a mut $item;
            type IntoIter = std::slice::IterMut<'a, $item>;

            fn into_iter(self) -> Self::IntoIter {
                std::ops::DerefMut::deref_mut(self).iter_mut()
            }
        }

        impl PartialEq<Vec<$item>> for $name {
            fn eq(&self, other: &Vec<$item>) -> bool {
                self.0.as_slice() == other.as_slice()
            }
        }

        impl PartialEq<$name> for Vec<$item> {
            fn eq(&self, other: &$name) -> bool {
                self.as_slice() == other.0.as_slice()
            }
        }
    };
}

shared_vec!(RootElements, Element);
shared_vec!(SharedSizes, PageSize);
shared_vec!(SharedPages, Page);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Page {
    pub id: Uuid,
    pub name: String,
    pub path: String,
    pub included: bool,
    #[serde(default)]
    pub output: OutputType,
    pub sizes: SharedSizes,
    pub background: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<Appearance>,
}

impl Page {
    pub fn color_scheme(&self) -> &'static str {
        match self.appearance {
            Some(Appearance::Light) => return "light",
            Some(Appearance::Dark) => return "dark",
            None => {}
        }
        if !crate::limits::is_hex_colour(&self.background) {
            return "light";
        }
        let hex = normalized_swatch(&self.background);
        let channel = |index| {
            let value =
                u8::from_str_radix(&hex[index..index + 2], 16).unwrap_or(255) as f64 / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        if channel(1) * 0.2126 + channel(3) * 0.7152 + channel(5) * 0.0722 < 0.179 {
            "dark"
        } else {
            "light"
        }
    }

    pub fn base_size(&self) -> &PageSize {
        self.sizes.first().expect("a validated page has a size")
    }

    fn has_size(&self, size: Option<Uuid>) -> bool {
        self.sizes.iter().any(|item| size.is_none_or(|size| size == item.id))
    }

    fn has_layer(&self, size: Option<Uuid>, id: Uuid) -> bool {
        self.sizes.iter().any(|item| {
            size.is_none_or(|size| size == item.id)
                && crate::elements::find_element(&item.elements, id).is_some()
        })
    }

    pub fn base_size_id(&self) -> Uuid {
        self.base_size().id
    }

    pub fn size(&self, id: Uuid) -> Option<&PageSize> {
        self.sizes.iter().find(|size| size.id == id)
    }

    pub fn size_mut(&mut self, id: Uuid) -> Option<&mut PageSize> {
        self.sizes.iter_mut().find(|size| size.id == id)
    }

    pub fn viewport(&self) -> Viewport {
        let base = self.base_size();
        Viewport {
            width: base.width,
            height: base.height,
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Brief {
    pub purpose: String,
    pub audience: String,
    pub brand_name: String,
    pub tone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum Scope {
    Project,
    Page(Uuid),
    Element(Uuid),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Decision {
    pub id: Uuid,
    pub topic: String,
    pub value: String,
    pub scope: Scope,
    pub protected: bool,
    pub accepted_at_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesignException {
    pub id: Uuid,
    pub rule: String,
    pub reason: String,
    pub scope: Scope,
    pub accepted_at_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ColourStyle {
    pub id: Uuid,
    pub name: String,
    pub value: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TextStyle {
    pub id: Uuid,
    pub name: String,
    pub font_family: String,
    pub size: f64,
    pub weight: u16,
    pub line_height: f64,
    pub letter_spacing: f64,
    pub italic: bool,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlideDeckSettings {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub show_slide_numbers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_page_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub presenter_notes: std::collections::BTreeMap<Uuid, String>,
}
impl SlideDeckSettings {
    pub fn is_empty(&self) -> bool {
        !self.show_slide_numbers
            && self.master_page_id.is_none()
            && self.presenter_notes.values().all(|note| note.trim().is_empty())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TokenEntry {
    pub id: Uuid,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesignTokens {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spacing: Vec<TokenEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub radii: Vec<TokenEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shadows: Vec<TokenEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dark_colours: Vec<ColourStyle>,
}

impl DesignTokens {
    pub fn is_empty(&self) -> bool {
        self.spacing.is_empty()
            && self.radii.is_empty()
            && self.shadows.is_empty()
            && self.dark_colours.is_empty()
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let total = self.spacing.len()
            + self.radii.len()
            + self.shadows.len()
            + self.dark_colours.len();
        ensure_lazy(total <= crate::limits::MAX_PROJECT_STYLES, || {
            format!(
                "A project supports at most {} design tokens.",
                crate::limits::MAX_PROJECT_STYLES
            )
        })?;
        let mut ids = BTreeSet::new();
        for entry in self
            .spacing
            .iter()
            .chain(self.radii.iter())
            .chain(self.shadows.iter())
        {
            ensure(
                !entry.id.is_nil() && ids.insert(entry.id),
                "Design token identifiers must be nonempty and unique.",
            )?;
            validate_text(&entry.name, "Token name", crate::limits::MAX_NAME_CHARS, true)?;
            validate_text(&entry.value, "Token value", 256, true)?;
            ensure(
                !entry.value.contains([';', '{', '}']),
                "Token value cannot contain CSS delimiters.",
            )?;
        }
        let mut dark_ids = BTreeSet::new();
        for colour in &self.dark_colours {
            ensure(
                !colour.id.is_nil() && dark_ids.insert(colour.id),
                "Dark colour token identifiers must be nonempty and unique.",
            )?;
            validate_text(
                &colour.name,
                "Dark colour name",
                crate::limits::MAX_NAME_CHARS,
                true,
            )?;
            crate::elements::validate_colour(&colour.value, "Dark colour")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SiteSeo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_head: Option<String>,
}

impl SiteSeo {
    pub fn is_empty(&self) -> bool {
        self.favicon.as_deref().is_none_or(|v| v.trim().is_empty())
            && self.lang.as_deref().is_none_or(|v| v.trim().is_empty())
            && self
                .custom_head
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(favicon) = &self.favicon {
            validate_text(favicon, "Favicon", crate::limits::MAX_HTTP_URL_BYTES, false)?;
        }
        if let Some(lang) = &self.lang {
            validate_text(lang, "HTML language", 32, false)?;
        }
        if let Some(head) = &self.custom_head {
            validate_text(head, "Custom head", MAX_PROMPT_CHARS, false)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageSeo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub og_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub og_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub og_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_head: Option<String>,
}

impl PageSeo {
    pub fn is_empty(&self) -> bool {
        self.title.as_deref().is_none_or(|v| v.trim().is_empty())
            && self
                .description
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
            && self.og_title.as_deref().is_none_or(|v| v.trim().is_empty())
            && self
                .og_description
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
            && self.og_image.as_deref().is_none_or(|v| v.trim().is_empty())
            && self
                .custom_head
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if let Some(v) = &self.title {
            validate_text(v, "SEO title", 300, false)?;
        }
        if let Some(v) = &self.description {
            validate_text(v, "SEO description", 1000, false)?;
        }
        if let Some(v) = &self.og_title {
            validate_text(v, "OpenGraph title", 300, false)?;
        }
        if let Some(v) = &self.og_description {
            validate_text(v, "OpenGraph description", 1000, false)?;
        }
        if let Some(v) = &self.og_image {
            validate_text(
                v,
                "OpenGraph image",
                crate::limits::MAX_HTTP_URL_BYTES,
                false,
            )?;
        }
        if let Some(v) = &self.custom_head {
            validate_text(v, "Page custom head", MAX_PROMPT_CHARS, false)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectStyles {
    pub colours: Vec<ColourStyle>,
    pub text: Vec<TextStyle>,
    #[serde(default, skip_serializing_if = "SlideDeckSettings::is_empty")]
    pub slide_deck: SlideDeckSettings,
    #[serde(default, skip_serializing_if = "DesignTokens::is_empty")]
    pub tokens: DesignTokens,
    #[serde(default, skip_serializing_if = "SiteSeo::is_empty")]
    pub site_seo: SiteSeo,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub page_seo: BTreeMap<Uuid, PageSeo>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub page_backgrounds: BTreeMap<Uuid, Uuid>,
}
impl ProjectStyles {
    pub fn resolve(&self, style: &mut crate::elements::ElementStyle) {
        let colour = |id: Option<Uuid>| {
            let id = id?;
            self.colours
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.value.clone())
        };
        if let Some(value) = colour(style.references.fill) {
            style.fill = Some(value);
        }
        if let Some(value) = colour(style.references.stroke) {
            style.stroke.color = Some(value);
        }
        if let Some(value) = colour(style.references.text_colour) {
            style.text_style.color = value;
        }
        if let Some(value) = colour(style.references.tint)
            && let Some(filter) = style.color_filter.as_mut()
            && matches!(filter.kind, crate::elements::ColorFilterKind::Tint(_))
            && let Some(kind) = crate::elements::ColorFilterKind::tint_from_hex(&value)
        {
            filter.kind = kind;
        }
        if let Some(value) = colour(style.shadow.color_style) {
            style.shadow.color = Some(value);
        }
        for shadow in &mut style.shadows {
            if let Some(value) = colour(shadow.color_style) {
                shadow.color = Some(value);
            }
        }
        if let Some(id) = style.references.text
            && let Some(text) = self.text.iter().find(|t| t.id == id)
        {
            style.text_style.font_family = text.font_family.clone();
            style.text_style.size = text.size;
            style.text_style.weight = text.weight;
            style.text_style.line_height = text.line_height;
            style.text_style.letter_spacing = text.letter_spacing;
            style.text_style.italic = text.italic;
        }
    }
    pub fn validate_references(&self, refs: &crate::elements::StyleReferences) -> Result<()> {
        for id in [refs.fill, refs.stroke, refs.text_colour, refs.tint]
            .into_iter()
            .flatten()
        {
            ensure(
                self.colours.iter().any(|c| c.id == id),
                "A colour style no longer exists.",
            )?;
        }
        ensure(
            refs.text
                .is_none_or(|id| self.text.iter().any(|t| t.id == id)),
            "A text style no longer exists.",
        )
    }
    pub fn validate_style_references(&self, style: &crate::elements::ElementStyle) -> Result<()> {
        self.validate_references(&style.references)?;
        for id in std::iter::once(style.shadow.color_style)
            .chain(style.shadows.iter().map(|s| s.color_style))
            .flatten()
        {
            ensure(
                self.colours.iter().any(|c| c.id == id),
                "A colour style no longer exists.",
            )?;
        }
        Ok(())
    }
    fn validate(&self) -> Result<()> {
        ensure_lazy(
            self.colours.len() + self.text.len() <= crate::limits::MAX_PROJECT_STYLES,
            || format!(
                "A project supports at most {} styles.",
                crate::limits::MAX_PROJECT_STYLES
            ),
        )?;
        let mut ids = std::collections::BTreeSet::new();
        for (id, name) in self
            .colours
            .iter()
            .map(|s| (s.id, &s.name))
            .chain(self.text.iter().map(|s| (s.id, &s.name)))
        {
            ensure(
                !id.is_nil() && ids.insert(id),
                "Style identifiers must be nonempty and unique.",
            )?;
            validate_text(name, "Style name", crate::limits::MAX_NAME_CHARS, false)?;
        }
        for colour in &self.colours {
            crate::elements::validate_colour(&colour.value, "Style colour")?;
        }
        for text in &self.text {
            let mut style = crate::element_edit::empty_element(
                crate::elements::ElementKind::Text,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                },
            )
            .style;
            style.references.text = Some(text.id);
            self.resolve(&mut style);
            style.validate()?;
        }
        self.tokens.validate()?;
        self.site_seo.validate()?;
        for seo in self.page_seo.values() {
            seo.validate()?;
        }
        for id in self.page_backgrounds.values() {
            ensure(
                self.colours.iter().any(|c| c.id == *id),
                "A colour style no longer exists.",
            )?;
        }
        Ok(())
    }
}

/// An editor-only guide in project canvas coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RulerGuide {
    pub id: Uuid,
    pub horizontal: bool,
    pub position: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    #[serde(default)]
    pub styles: ProjectStyles,
    pub schema_version: u32,
    #[serde(default)]
    pub template: CanvasTemplate,
    pub id: Uuid,
    pub name: String,
    pub revision: u64,
    pub appearance: Appearance,
    pub show_grid: bool,
    pub grid_settings: GridSettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ruler_guides: Vec<RulerGuide>,
    pub generation_mode: GenerationMode,
    pub home_page_id: Uuid,
    pub pages: SharedPages,
    pub brief: Brief,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_identity: Option<crate::identity::ImportedIdentity>,
    #[serde(default)]
    pub pictures: BTreeMap<Uuid, crate::project_assets::PictureData>,
    #[serde(default)]
    pub reference: Vec<ReferenceItem>,
    #[serde(default)]
    pub pointers: Vec<Pointer>,
    #[serde(default)]
    pub linked: BTreeMap<Uuid, LinkedDefinition>,
    #[serde(default)]
    pub requests: Vec<PendingRequest>,
    #[serde(default)]
    pub views: Vec<NamedView>,
    pub decisions: Vec<Decision>,
    pub exceptions: Vec<DesignException>,
    pub applied_job_ids: Vec<Uuid>,
    #[serde(deserialize_with = "crate::validation::required_nullable")]
    pub latest_generation: Option<GenerationDossier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_export: Option<ExportRecord>,
}

impl Project {
    pub fn page(&self, id: Uuid) -> Result<&Page> {
        self.pages
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| Error("This page no longer exists.".into()))
    }

    pub(crate) fn page_mut(&mut self, id: Uuid) -> Result<&mut Page> {
        self.pages
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| Error("This page no longer exists.".into()))
    }

    pub(crate) fn rehome(&mut self) {
        if self.pages.iter().any(|page| page.id == self.home_page_id) {
            return;
        }
        if let Some(page) = self.pages.iter().find(|page| page.included) {
            self.home_page_id = page.id;
        } else if let Some(page) = self.pages.first_mut() {
            page.included = true;
            self.home_page_id = page.id;
        }
    }

    pub(crate) fn prune_requests(&mut self) {
        let pages: BTreeMap<Uuid, &Page> = self.pages.iter().map(|page| (page.id, page)).collect();
        let references: BTreeSet<Uuid> = self.reference.iter().map(|item| item.id).collect();
        let pointers: BTreeSet<Uuid> = self.pointers.iter().map(|pointer| pointer.id).collect();
        self.requests.retain_mut(|request| {
            request
                .targets
                .retain(|target| target.exists_in(&pages, &references, &pointers));
            if let Some(area) = &request.area
                && area.page.is_some_and(|page| {
                    pages.get(&page).is_none_or(|page| !page.has_size(area.size))
                })
            {
                request.area = None;
            }
            !request.targets.is_empty() || request.area.is_some()
        });
    }

    pub(crate) fn validate_name(name: &str) -> Result<()> {
        validate_text(name, "Project name", crate::limits::MAX_NAME_CHARS, true)
    }

    /// Incremental validation for compact root-rectangle edits on one already-validated layout.
    /// Avoids re-validating every page, layout, request, pointer, and picture across the project.
    pub fn validate_layout_rects(
        &self,
        page_id: Uuid,
        size_id: Uuid,
        edited_indices: &[usize],
    ) -> Result<()> {
        ensure(
            self.schema_version == SCHEMA_VERSION,
            "This project uses an unsupported schema version. The original has not been changed.",
        )?;
        let page = self.page(page_id)?;
        let size = page
            .size(size_id)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        size.validate()?;
        for &index in edited_indices {
            let element = size
                .elements
                .get(index)
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
            crate::elements::validate_element_rect(&element.rect)?;
            ensure(
                element
                    .style
                    .artwork_transform
                    .is_none_or(|matrix| matrix.fits(element.rect.width, element.rect.height)),
                "A layer perspective must keep every corner in front of the camera.",
            )?;
        }
        Ok(())
    }

    /// Incremental validation for a single layout on an already-validated project.
    pub fn validate_layout(&self, page_id: Uuid, size_id: Uuid) -> Result<()> {
        ensure(
            self.schema_version == SCHEMA_VERSION,
            "This project uses an unsupported schema version. The original has not been changed.",
        )?;
        let page = self.page(page_id)?;
        let size = page
            .size(size_id)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        size.validate()?;
        let mut ids = BTreeSet::new();
        let mut element_count = 0_usize;
        let element_limit = crate::limits::MAX_ELEMENTS * MAX_PAGE_SIZES;
        crate::elements::validate_elements_with_limit(
            &size.elements,
            self,
            &mut ids,
            &mut element_count,
            element_limit,
        )?;
        if !self.linked.is_empty() {
            let mut layout_links = BTreeMap::new();
            crate::elements::validate_layout_links(
                self,
                size.id,
                &size.elements,
                &mut layout_links,
                &mut ids,
            )?;
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure(
            self.schema_version == SCHEMA_VERSION,
            "This project uses an unsupported schema version. The original has not been changed.",
        )?;
        Self::validate_name(&self.name)?;
        self.grid_settings.validate()?;
        ensure(
            self.ruler_guides.len() <= crate::limits::MAX_RULER_GUIDES,
            "The project has too many ruler guides.",
        )?;
        let mut guide_ids = BTreeSet::new();
        for guide in &self.ruler_guides {
            ensure(
                !guide.id.is_nil() && guide_ids.insert(guide.id) && guide.position.is_finite(),
                "Ruler guides need unique identifiers and finite positions.",
            )?;
        }
        self.styles.validate()?;
        ensure_lazy(
            self.requests.len() <= MAX_REQUESTS,
            || format!(
                "A project holds at most {} pending requests.",
                crate::limits::MAX_REQUESTS
            ),
        )?;
        let mut request_ids = BTreeSet::new();
        for request in &self.requests {
            ensure(
                request_ids.insert(request.id),
                "Request identifiers must be unique.",
            )?;
            request.validate()?;
            for target in &request.targets {
                match target {
                    RequestTarget::Element { page, size, id } => {
                        let page = self.page(*page)?;
                        ensure(page.has_size(*size), "A request target names a size this boundary does not have.")?;
                        ensure(
                            page.has_layer(*size, *id),
                            "A request targets a layer that no longer exists.",
                        )?;
                    }
                    RequestTarget::Boundary { page, size } => {
                        let page = self.page(*page)?;
                        ensure(page.has_size(*size), "A request target names a size this boundary does not have.")?;
                    }
                    RequestTarget::Reference { id } => ensure(
                        self.reference.iter().any(|item| item.id == *id),
                        "A request targets a reference item that no longer exists.",
                    )?,
                    RequestTarget::Pointer { id } => ensure(
                        self.pointers.iter().any(|pointer| pointer.id == *id),
                        "A request targets a pointer that no longer exists.",
                    )?,
                }
            }
            if let Some(area) = &request.area
                && let Some(page_id) = area.page
            {
                let page = self.page(page_id)?;
                ensure(page.has_size(area.size), "A request area names a size this boundary does not have.")?;
            }
        }
        ensure_lazy(
            self.views.len() <= MAX_NAMED_VIEWS,
            || format!(
                "A project holds at most {} named views.",
                crate::limits::MAX_NAMED_VIEWS
            ),
        )?;
        let mut view_ids = BTreeSet::new();
        for view in &self.views {
            ensure(view_ids.insert(view.id), "View identifiers must be unique.")?;
            view.validate()?;
        }
        ensure_lazy(
            self.pages.len() <= MAX_PAGES,
            || format!(
                "A project contains at most {} pages.",
                crate::limits::MAX_PAGES
            ),
        )?;
        let mut ids = BTreeSet::from([self.id]);
        if let Some(identity) = &self.imported_identity {
            identity.validate()?;
            for asset in &identity.assets {
                ensure(
                    ids.insert(asset.id),
                    "Identity asset identifiers must be unique.",
                )?;
            }
            for photo in &identity.photos {
                ensure(
                    ids.insert(photo.id),
                    "Project photo identifiers must be unique.",
                )?;
            }
        }
        for id in self.pictures.keys() {
            ensure(
                ids.insert(*id),
                "Project picture identifiers must be unique.",
            )?;
        }
        ensure_lazy(
            self.reference.len() <= MAX_REFERENCE_ITEMS,
            || format!(
                "A reference holds at most {} items.",
                crate::limits::MAX_REFERENCE_ITEMS
            ),
        )?;
        for item in &self.reference {
            ensure(ids.insert(item.id), "Project identifiers must be unique.")?;
            item.validate(self)?;
        }
        ensure_lazy(
            self.pointers.len() <= MAX_POINTERS,
            || format!(
                "A project holds at most {} pointers.",
                crate::limits::MAX_POINTERS
            ),
        )?;
        let mut behaviour_sources = Vec::new();
        for pointer in &self.pointers {
            if pointer.is_behaviour() {
                ensure(
                    !behaviour_sources.contains(&pointer.from),
                    "A source can have at most one behaviour pointer.",
                )?;
                behaviour_sources.push(pointer.from.clone());
            }
            ensure(
                ids.insert(pointer.id),
                "Project identifiers must be unique.",
            )?;
            pointer.validate()?;
        }
        ensure_lazy(
            self.linked.len() <= crate::limits::MAX_LINKED_DEFINITIONS,
            || format!(
                "A project holds at most {} linked elements.",
                crate::limits::MAX_LINKED_DEFINITIONS
            ),
        )?;
        let mut linked_names = BTreeSet::new();
        for (id, definition) in &self.linked {
            ensure(
                !id.is_nil() && definition.id == *id && ids.insert(*id),
                "Linked element identifiers must be nonempty and unique.",
            )?;
            validate_text(
                &definition.name,
                "Linked element name",
                crate::limits::MAX_ELEMENT_NAME_CHARS,
                true,
            )?;
            ensure(
                linked_names.insert(definition.name.trim().to_lowercase()),
                "Two linked elements cannot share a name.",
            )?;
            definition.validate(self)?;
        }
        self.validate_picture_store()?;
        let mut paths = BTreeSet::new();
        let mut element_count = 0_usize;
        let mut layout_links = BTreeMap::new();
        // v14 stored one tree for as many as eight layouts. Keep the largest ordinary
        // pre-migration project valid after materializing those layouts.
        let element_limit = crate::limits::MAX_ELEMENTS * MAX_PAGE_SIZES;
        for page in &self.pages {
            ensure(ids.insert(page.id), "Project identifiers must be unique.")?;
            validate_text(&page.name, "Page name", crate::limits::MAX_NAME_CHARS, true)?;
            ensure(
                crate::limits::is_page_background(&page.background),
                "Boundary background must be a hex colour or transparent.",
            )?;
            validate_path(&page.path)?;
            ensure(
                paths.insert(page.path.to_lowercase()),
                "Two pages cannot use the same public path.",
            )?;
            ensure_lazy(
                !page.sizes.is_empty() && page.sizes.len() <= MAX_PAGE_SIZES,
                || format!(
                    "A boundary needs between 1 and {} sizes.",
                    crate::limits::MAX_PAGE_SIZES
                ),
            )?;
            let mut size_ids = BTreeSet::new();
            for size in &page.sizes {
                ensure(
                    ids.insert(size.id) && size_ids.insert(size.id),
                    "Size identifiers must be nonempty and unique.",
                )?;
                size.validate()?;
            }
            for size in &page.sizes {
                crate::elements::validate_elements_with_limit(
                    &size.elements, self, &mut ids, &mut element_count, element_limit,
                )?;
                if !self.linked.is_empty() {
                    crate::elements::validate_layout_links(
                        self, size.id, &size.elements, &mut layout_links, &mut ids,
                    )?;
                }
            }
        }
        for item in &self.reference {
            if let ReferenceKind::Element { element } = &item.kind {
                crate::elements::validate_elements_with_limit(
                    std::slice::from_ref(element.as_ref()),
                    self, &mut ids, &mut element_count, element_limit,
                )?;
            }
        }
        if !self.pages.is_empty() {
            self.page(self.home_page_id)?;
            ensure(
                self.pages.iter().any(|page| page.included),
                "At least one boundary must be included.",
            )?;
        }
        for text in [
            &self.brief.purpose,
            &self.brief.audience,
            &self.brief.brand_name,
            &self.brief.tone,
        ] {
            validate_text(text, "Brief field", MAX_PROMPT_CHARS, false)?;
        }
        let mut topics = BTreeSet::new();
        for decision in &self.decisions {
            ensure(
                ids.insert(decision.id),
                "Decision identifiers must be unique.",
            )?;
            self.validate_scope(&decision.scope)?;
            validate_text(
                &decision.topic,
                "Decision topic",
                crate::limits::MAX_NAME_CHARS,
                true,
            )?;
            validate_text(&decision.value, "Decision value", MAX_PROMPT_CHARS, true)?;
            ensure(
                decision.accepted_at_revision <= self.revision,
                "A decision cannot come from a future revision.",
            )?;
            let mut topic =
                serde_json::to_string(&decision.scope).map_err(|e| Error(e.to_string()))?;
            topic.push(':');
            topic.push_str(&decision.topic.to_lowercase());
            ensure(
                topics.insert(topic),
                "A scope cannot have duplicate decision topics.",
            )?;
        }
        for exception in &self.exceptions {
            ensure(
                ids.insert(exception.id),
                "Exception identifiers must be unique.",
            )?;
            self.validate_scope(&exception.scope)?;
            validate_text(
                &exception.rule,
                "Exception rule",
                crate::limits::MAX_NAME_CHARS,
                true,
            )?;
            validate_text(
                &exception.reason,
                "Exception reason",
                MAX_PROMPT_CHARS,
                true,
            )?;
            ensure(
                exception.accepted_at_revision <= self.revision,
                "An exception cannot come from a future revision.",
            )?;
        }
        ensure(
            self.applied_job_ids.len() <= MAX_APPLIED_JOBS,
            "The project has reached its applied generation job limit.",
        )?;
        let mut jobs = BTreeSet::new();
        for job_id in &self.applied_job_ids {
            ensure(
                !job_id.is_nil() && jobs.insert(*job_id),
                "Applied generation job identifiers must be nonempty and unique.",
            )?;
        }
        if let Some(dossier) = &self.latest_generation {
            dossier.validate(self)?;
        }
        if let Some(record) = &self.last_export {
            record.validate()?;
        }
        Ok(())
    }

    pub fn validate_scope(&self, scope: &Scope) -> Result<()> {
        match scope {
            Scope::Project => Ok(()),
            Scope::Page(id) => self.page(*id).map(|_| ()),
            Scope::Element(id) => ensure(
                self.pages.iter().any(|page| {
                    page.has_layer(None, *id)
                }),
                "This decision's layer no longer exists.",
            ),
        }
    }
}

pub(crate) fn validate_path(path: &str) -> Result<()> {
    ensure(
        path.starts_with('/') && (path == "/" || !path.ends_with('/')),
        "Page paths start with / and have no trailing slash.",
    )?;
    if path == "/" {
        return Ok(());
    }
    ensure(
        path.len() <= 1024 && !path.contains(['\\', '?', '#', '%', ':']),
        "The page path contains an unsupported character.",
    )?;
    for segment in path[1..].split('/') {
        ensure(
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.ends_with(['.', ' '])
                && !segment
                    .chars()
                    .any(|c| c.is_control() || "<>\"|*".contains(c)),
            "The page path contains an invalid segment.",
        )?;
        let stem = segment.split('.').next().unwrap_or("").to_ascii_lowercase();
        ensure(
            !crate::limits::RESERVED_ROUTE_NAMES.contains(&stem.as_str()),
            "The page path uses a reserved name.",
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod shared_code_tests {
    use super::{BoundaryKind, PageSize, RootElements, SharedSizes};
    use crate::PageCode;
    use uuid::Uuid;

    #[test]
    fn shared_sizes_cow_keeps_untouched_sibling_code_shared() {
        let html = "a".repeat(1024 * 1024);
        let css = "b".repeat(1024 * 1024);
        let js = "c".repeat(1024 * 1024);
        let mut sizes = SharedSizes::from(vec![
            PageSize {
                id: Uuid::new_v4(),
                label: "Desktop".into(),
                width: 1440,
                height: 900,
                kind: BoundaryKind::Page,
                x: 0.0,
                y: 0.0,
                elements: RootElements::default(),
                code: None,
            },
            PageSize {
                id: Uuid::new_v4(),
                label: "Phone".into(),
                width: 390,
                height: 844,
                kind: BoundaryKind::Page,
                x: 1500.0,
                y: 0.0,
                elements: RootElements::default(),
                code: Some(PageCode { html, css, js }.into()),
            },
        ]);
        let snapshot = sizes.clone();
        let before = snapshot[1].code.as_ref().unwrap();
        let (h_ptr, c_ptr, j_ptr) = (
            before.html.as_ptr(),
            before.css.as_ptr(),
            before.js.as_ptr(),
        );
        sizes[0].width = 1280;
        let after = sizes[1].code.as_ref().unwrap();
        assert_eq!(after.html.as_ptr(), h_ptr);
        assert_eq!(after.css.as_ptr(), c_ptr);
        assert_eq!(after.js.as_ptr(), j_ptr);
        assert_eq!(
            serde_json::to_value(after).unwrap(),
            serde_json::to_value(after.as_ref()).unwrap(),
        );
    }
}
