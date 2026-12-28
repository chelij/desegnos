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

#[cfg(feature = "legacy-layout-fixtures")]
mod legacy_layout_fixture;
#[cfg(feature = "legacy-layout-fixtures")]
pub use legacy_layout_fixture::LegacyFixturePageSize as PageSize;
#[cfg(feature = "legacy-layout-fixtures")]
use legacy_layout_fixture::FixtureLayoutArtwork;

#[cfg(not(feature = "legacy-layout-fixtures"))]
#[derive(Debug, Clone, PartialEq)]
pub struct PageSize {
    pub id: Uuid,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub kind: BoundaryKind,
    pub x: f64,
    pub y: f64,
    source: crate::SharedPageCode,
}

/// The v15 inline layout record. SQLite usually attaches the source files
/// separately. Keep compatibility input shape out of the live layout serde
/// implementation so retiring the legacy store does not change old files.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredPageSize {
    pub id: Uuid,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub kind: BoundaryKind,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub elements: RootElements,
    #[serde(default)]
    pub code: Option<crate::SharedPageCode>,
}

impl<'de> Deserialize<'de> for PageSize {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let input = StoredPageSize::deserialize(deserializer)?;
        #[cfg(feature = "legacy-layout-fixtures")]
        return Ok(input.into());
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        {
            let StoredPageSize { id, label, width, height, kind, x, y, elements, code } = input;
            let source = code.unwrap_or_default();
            if !elements.is_empty() || source.has_model_slots() {
                return Err(serde::de::Error::custom("This layout uses an older artwork format."));
            }
            Ok(Self { id, label, width, height, kind, x, y, source })
        }
    }
}

#[cfg(feature = "legacy-layout-fixtures")]
impl From<StoredPageSize> for PageSize {
    fn from(input: StoredPageSize) -> Self {
        let StoredPageSize { id, label, width, height, kind, x, y, elements, code } = input;
        Self { id, label, width, height, kind, x, y, artwork: FixtureLayoutArtwork::from_file(elements,code) }
    }
}

impl From<PageSize> for StoredPageSize {
    fn from(layout: PageSize) -> Self {
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        {
            let PageSize { id, label, width, height, kind, x, y, source } = layout;
            return Self { id, label, width, height, kind, x, y, elements: RootElements::default(), code: Some(source) };
        }
        #[cfg(feature = "legacy-layout-fixtures")]
        {
            let PageSize { id, label, width, height, kind, x, y, artwork } = layout;
            let (elements, code) = match artwork {
                FixtureLayoutArtwork::Document(code) => (RootElements::default(), Some(code)),
                FixtureLayoutArtwork::Legacy { elements, code } => (elements, code),
            };
            Self { id, label, width, height, kind, x, y, elements, code }
        }
    }
}

/// The historic boundary record shared by inline JSON and SQLite parts.
/// Source text sits in separate SQLite parts; standalone artwork never
/// writes a parallel element tree into this record.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutFileMetadata<'a> {
    id: Uuid,
    label: &'a str,
    width: u32,
    height: u32,
    kind: &'a BoundaryKind,
    x: f64,
    y: f64,
    #[cfg(feature = "legacy-layout-fixtures")]
    #[serde(skip_serializing_if = "Option::is_none")]
    elements: Option<&'a RootElements>,
}

impl Serialize for PageSize {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct InlineLayout<'a> {
            #[serde(flatten)]
            metadata: LayoutFileMetadata<'a>,
            #[serde(skip_serializing_if = "Option::is_none")]
            code: Option<&'a crate::SharedPageCode>,
        }
        InlineLayout { metadata: self.file_metadata(), code: self.code() }.serialize(serializer)
    }
}

/// Read view of the only artwork an editor consumer should use for a layout.
/// Historical wire fields are interpreted here; a document never exposes an
/// Element tree through this view.
pub enum LayoutArtwork<'a> {
    Document(&'a crate::SharedPageCode),
    Compatibility {
        roots: &'a RootElements,
        code: Option<&'a crate::SharedPageCode>,
    },
}

impl PageSize {
    /// New editor artboards start with document ownership immediately.
    pub fn new_document(
        id: Uuid, label: String, width: u32, height: u32,
        kind: BoundaryKind, x: f64, y: f64,
    ) -> Self {
        Self { id, label, width, height, kind, x, y,
            #[cfg(not(feature = "legacy-layout-fixtures"))]
            source: crate::SharedPageCode::default(),
            #[cfg(feature = "legacy-layout-fixtures")]
            artwork: FixtureLayoutArtwork::Document(crate::SharedPageCode::default()),
        }
    }

    /// Empty destination data before a command copies or initializes source.
    #[doc(hidden)]
    pub fn new_layout_draft(
        id: Uuid, label: String, width: u32, height: u32, kind: BoundaryKind, x: f64, y: f64,
    ) -> Self {
        let draft = Self::new_document(id, label, width, height, kind, x, y);
        #[cfg(feature = "legacy-layout-fixtures")]
        {
            let mut draft = draft;
            draft.replace_file_code(None);
            draft
        }
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        draft
    }

    pub fn file_metadata(&self) -> LayoutFileMetadata<'_> {
        LayoutFileMetadata {
            id: self.id,
            label: &self.label,
            width: self.width,
            height: self.height,
            kind: &self.kind,
            x: self.x,
            y: self.y,
            #[cfg(feature = "legacy-layout-fixtures")]
            elements: match self.artwork() {
                LayoutArtwork::Compatibility { roots, .. } if !roots.is_empty() => Some(roots),
                _ => None,
            },
        }
    }

    pub fn artwork(&self) -> LayoutArtwork<'_> {
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return LayoutArtwork::Document(&self.source);
        #[cfg(feature = "legacy-layout-fixtures")]
        match &self.artwork {
            FixtureLayoutArtwork::Document(code) => LayoutArtwork::Document(code),
            FixtureLayoutArtwork::Legacy { elements, code } =>
                LayoutArtwork::Compatibility { roots:elements, code:code.as_ref() },
        }
    }

    pub fn code(&self) -> Option<&crate::SharedPageCode> {
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return Some(&self.source);
        #[cfg(feature = "legacy-layout-fixtures")]
        match self.artwork() {
            LayoutArtwork::Document(code) => Some(code),
            LayoutArtwork::Compatibility {code,..} => code,
        }
    }

    /// Create a checked render snapshot without exposing a mutable reference
    /// to the active artwork. Live editor changes still use DocTransaction.
    pub fn with_preview_code(&self, code: crate::SharedPageCode) -> Result<Self> {
        let mut snapshot = self.clone();
        #[cfg(feature = "legacy-layout-fixtures")]
        if let FixtureLayoutArtwork::Legacy { code: previous, .. } = &mut snapshot.artwork {
            *previous = Some(code);
            return Ok(snapshot);
        }
        snapshot.install_document_source(code)?;
        Ok(snapshot)
    }

    /// Trusted, ephemeral Play rendering. The caller passes the original
    /// layout's generated runtime snapshot and its explicit visibility state.
    /// Author edits continue through install_document_source; a Play program
    /// is not published to canonical source or history.
    pub fn with_play_preview_code(&self, mut code: crate::SharedPageCode,
        visibility: &std::collections::BTreeMap<Uuid,bool>) -> Result<Self> {
        let Some(original)=self.document_source()else{return self.with_preview_code(code)};
        if !original.css.contains("/* desegnos-negative-stack-gap:"){return self.with_preview_code(code)}
        ensure(!code.has_model_slots(),"Play cannot use a legacy model placeholder.")?;
        code.css=crate::document_stack::play_visibility_gap_css(original,&code.css,f64::from(self.width),visibility)?;
        code.layer_index()?;
        let mut snapshot=self.clone();
        #[cfg(feature="legacy-layout-fixtures")]
        {snapshot.artwork=FixtureLayoutArtwork::Document(code);}
        #[cfg(not(feature="legacy-layout-fixtures"))]
        {snapshot.source=code;}
        Ok(snapshot)
    }

    #[cfg(feature = "legacy-layout-fixtures")]
    #[doc(hidden)]
    pub fn code_mut(&mut self) -> Option<&mut crate::SharedPageCode> {
        match &mut self.artwork {
            FixtureLayoutArtwork::Document(code) => Some(code),
            FixtureLayoutArtwork::Legacy { code, .. } => code.as_mut(),
        }
    }

    pub(crate) fn legacy_code_mut(&mut self) -> Option<&mut crate::SharedPageCode> {
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return None;
        #[cfg(feature = "legacy-layout-fixtures")]
        match &mut self.artwork {
            FixtureLayoutArtwork::Legacy {code,..} => code.as_mut(),
            FixtureLayoutArtwork::Document(..) => None,
        }
    }

    pub fn elements(&self) -> &RootElements {
        static EMPTY: std::sync::LazyLock<RootElements> = std::sync::LazyLock::new(RootElements::default);
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return &EMPTY;
        #[cfg(feature = "legacy-layout-fixtures")]
        match self.artwork() {
            LayoutArtwork::Document(..) => &EMPTY,
            LayoutArtwork::Compatibility {roots,..} => roots,
        }
    }

    /// Legacy mutation cannot turn a document layout back into a model.
    pub fn legacy_model_mut(&mut self) -> Option<&mut RootElements> {
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return None;
        #[cfg(feature = "legacy-layout-fixtures")]
        match &mut self.artwork {
            FixtureLayoutArtwork::Legacy {elements,..} => Some(elements),
            FixtureLayoutArtwork::Document(..) => None,
        }
    }

    /// Construct historical fixture/input state before opening a session.
    /// Do not use this for mutations of live project artwork.
    #[doc(hidden)]
    #[cfg(feature = "legacy-layout-fixtures")]
    pub fn legacy_elements_mut(&mut self) -> &mut RootElements {
        if let FixtureLayoutArtwork::Document(code) = &self.artwork {
            self.artwork=FixtureLayoutArtwork::Legacy {elements:RootElements::default(),code:Some(code.clone())};
        }
        match &mut self.artwork {
            FixtureLayoutArtwork::Legacy {elements,..} => elements,
            FixtureLayoutArtwork::Document(..) => unreachable!(),
        }
    }

    pub(crate) fn legacy_parts_mut(&mut self) -> Result<(&mut RootElements, &mut Option<crate::SharedPageCode>)> {
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return Err(Error("This layout uses document artwork.".into()));
        #[cfg(feature = "legacy-layout-fixtures")]
        match &mut self.artwork {
            FixtureLayoutArtwork::Legacy {elements,code} => Ok((elements,code)),
            FixtureLayoutArtwork::Document(..) => Err(Error("This layout uses document artwork, not a legacy model.".into())),
        }
    }

    /// Reattach an existing compatibility source, including SQLite parts.
    #[doc(hidden)]
    #[cfg(feature = "legacy-layout-fixtures")]
    pub fn replace_file_code(&mut self, code: Option<crate::SharedPageCode>) {
        self.artwork = FixtureLayoutArtwork::from_file(self.elements().clone(), code);
    }

    #[doc(hidden)]
    pub fn try_replace_file_code(&mut self, code: Option<crate::SharedPageCode>) -> Result<()> {
        #[cfg(feature = "legacy-layout-fixtures")]
        {
            if self.document_source().is_some()&&code.as_ref().is_some_and(|source|
                source.css.contains("/* desegnos-negative-stack-gap:")&&!source.has_model_slots()){
                return self.install_document_source(code.expect("checked document"));
            }
            self.replace_file_code(code);
            Ok(())
        }
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        self.install_document_source(code.ok_or_else(|| Error("A document layout needs PageCode.".into()))?)
    }

    pub(crate) fn stage_legacy_elements(&mut self, elements: RootElements) -> Result<()> {
        #[cfg(feature = "legacy-layout-fixtures")]
        {
            self.replace_legacy_elements(elements);
            Ok(())
        }
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        ensure(elements.is_empty(), "This layout uses an older artwork format.")
    }

    /// Stage model-backed input. Ordinary document edits do not use it.
    #[doc(hidden)]
    #[cfg(feature = "legacy-layout-fixtures")]
    pub fn replace_legacy_elements(&mut self, elements: RootElements) {
        self.artwork=FixtureLayoutArtwork::from_file(elements,self.code().cloned());
    }

    fn needs_document_normalization(&self) -> bool {
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return false;
        #[cfg(feature = "legacy-layout-fixtures")]
        matches!(&self.artwork, FixtureLayoutArtwork::Legacy {elements,code:Some(code)}
            if elements.is_empty() && !code.has_model_slots())
    }

    /// A layout may be blank but must not need the old artwork tree or slots.
    pub fn document_source(&self) -> Option<&crate::SharedPageCode> {
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return Some(&self.source);
        #[cfg(feature = "legacy-layout-fixtures")]
        match self.artwork() {
            LayoutArtwork::Document(code) => Some(code),
            LayoutArtwork::Compatibility { .. } => None,
        }
    }

    /// Install a checked standalone document, never a second model mirror.
    /// Conversion and explicit layout replacement validate their ownership
    /// and fidelity before calling this representation boundary.
    pub(crate) fn install_document_source(&mut self, mut source: crate::SharedPageCode) -> Result<()> {
        ensure(!source.has_model_slots(),
            "This layout has no legacy artwork to expand. Replace the model placeholder with actual HTML or SVG.")?;
        // Negative Stack gap is an owned, derived CSS modifier. Reconcile
        // its participants and authored terms in the same canonical source
        // transaction for every publishing route, including Code/AI, layer
        // insertion, visibility, Position and duplicate. Normal documents
        // never incur this additional cascade work.
        if (source.css.contains("/* desegnos-negative-stack-gap:")||source.css.contains("/* end desegnos-negative-stack-gap:")||source.css.contains(":not(#__desegnos_gap)"))
            && self.document_source().is_none_or(|before|!before.same_snapshot(&source)){
            let css=crate::document_stack::reconcile_negative_stack_gaps(&source,f64::from(self.width))?;
            if css!=source.css{source.css=css;}
        }
        if (source.html.contains("data-d-stroke-box-align")
            || source.html.contains("desegnos:stroke-align")
            || source.css.contains("/* desegnos-stroke-align:")
            || source.css.contains("/* end desegnos-stroke-align:"))
            && self.document_source().is_none_or(|before| !before.same_snapshot(&source))
        {
            let (html, css) =
                crate::document_vector::reconcile_box_stroke_alignments(&source, f64::from(self.width))?;
            if html != source.html {
                source.html = html;
            }
            if css != source.css {
                source.css = css;
            }
        }
        if self.document_source().is_none_or(|before| !before.same_layer_structure(&source)) {
            source.layer_index().map_err(|error| Error(format!("{}: {error}", self.label)))?;
        }
        #[cfg(feature = "legacy-layout-fixtures")]
        { self.artwork = FixtureLayoutArtwork::Document(source); }
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        { self.source = source; }
        Ok(())
    }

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
        )?;
        if let Some(source) = self.document_source() {
            ensure(!source.has_model_slots(), "A document layout cannot use a legacy model placeholder.")?;
        }
        if let Some(code) = self.code() && (!code.logical_groups().is_empty() || !code.private_layer_metadata().is_empty()) {
            ensure(self.elements().is_empty() && !code.has_model_slots(),
                "Editor-only layer metadata must belong to standalone document artwork.")?;
            let index = code.layer_index()?;
            ensure(code.private_layer_metadata().keys().all(|&id| index.get(id).is_some()),
                "Private metadata must belong to a live document layer.")?;
        }
        Ok(())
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

    fn size(width: u32, height: u32, kind: BoundaryKind, x: u32, _document: bool) -> PageSize {
        #[cfg(feature = "legacy-layout-fixtures")]
        if !_document {
            return PageSize {
                id: Uuid::new_v4(),
                label: size_label(width).into(),
                width, height, kind, x: f64::from(x), y: 0.,
                artwork: FixtureLayoutArtwork::Legacy { elements: RootElements::default(), code: None },
            };
        }
        PageSize::new_document(Uuid::new_v4(), size_label(width).into(), width, height, kind, f64::from(x), 0.)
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
        self.pages_with_artwork(false)
    }

    pub(crate) fn document_pages(self) -> Vec<Page> {
        self.pages_with_artwork(true)
    }

    fn pages_with_artwork(self, document: bool) -> Vec<Page> {
        let size = |width,height,kind,x| Self::size(width,height,kind,x,document);
        match self {
            Self::Blank => vec![],
            Self::Website => {
                let desktop = size(
                    crate::limits::DEFAULT_PICTURE_WIDTH,
                    900,
                    BoundaryKind::Page,
                    0,
                );
                let tablet =
                    size(820, 1180, BoundaryKind::Page, desktop.width + TEMPLATE_GAP);
                let phone = size(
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
                vec![size(390, 844, BoundaryKind::Screen, 0)],
            )],
            Self::SlideDeck => (0..3)
                .map(|index| {
                    let x = index * (1920 + TEMPLATE_GAP);
                    self.page(
                        &format!("Slide {}", index + 1),
                        &format!("/slide-{}", index + 1),
                        OutputType::Slide,
                        vec![size(1920, 1080, BoundaryKind::Screen, x)],
                    )
                })
                .collect(),
            Self::SocialImage => vec![self.page(
                "Image 1",
                "/",
                OutputType::Image,
                vec![size(1080, 1080, BoundaryKind::Screen, 0)],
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

/// The picture on the reference board is only a preview. The editable
/// artwork remains an owned document fragment, including its exact hooks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentReferenceArtwork {
    pub source: std::sync::Arc<serde_json::Value>,
    pub origin: Rect,
    pub pictures: BTreeSet<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_to_restore: Option<crate::CodeDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_to_restore: Option<crate::CodeDraft>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<Uuid, DocumentLayerNotes>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artwork: Option<Box<DocumentReferenceArtwork>>,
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
            ReferenceKind::Image { picture, name, artwork } => {
                ensure(
                    project.has_picture(*picture),
                    "A reference picture is not in this project.",
                )?;
                validate_text(name, "Picture name", crate::limits::MAX_NAME_CHARS, false)?;
                if let Some(artwork)=artwork { project.validate_document_reference(artwork)?; }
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
    OpenOverlay { settings: OverlaySettings },
    ScrollToSection { settings: ScrollToSectionSettings },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScrollToSectionSettings {
    /// Only a generated Behaviour action owns the pointer itself. Existing
    /// annotated pointers retain their original kind when the action is removed.
    #[serde(default)]
    pub owned: bool,
    #[serde(default)]
    pub previous_kind: PointerKind,
}

#[derive(Debug,Clone,Copy,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum OverlayPlacement { #[default] Center, Left, Right, Top, Bottom }

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct OverlaySettings {
    pub placement: OverlayPlacement,
    pub dim: bool,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub close: Option<Uuid>,
    /// Only a generated Behaviour action owns the pointer itself. Existing
    /// annotated pointers retain their original kind when the action is removed.
    #[serde(default)] pub owned: bool,
    #[serde(default)] pub previous_kind: PointerKind,
}

impl Pointer {
    pub fn overlay(&self)->Option<&OverlaySettings>{
        match &self.play {Some(PlayAction::OpenOverlay{settings})=>Some(settings),_=>None}
    }
    pub fn scroll_to_section(&self) -> Option<&ScrollToSectionSettings> {
        match &self.play {
            Some(PlayAction::ScrollToSection { settings }) => Some(settings),
            _ => None,
        }
    }
    pub fn has_builtin_web_action(&self) -> bool {
        self.overlay().is_some() || self.scroll_to_section().is_some()
    }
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

/// Returns true only for ordinary absolute filesystem paths from POSIX
/// (Linux/macOS) or Windows (drive-rooted, verbatim drive `\\?\C:\...`, or
/// UNC `\\server\share` / `\\?\UNC\server\share`), strictly rejecting device
/// namespaces (`\\.\...`, `\\./...`, `\\?\GLOBALROOT\...`, `\\?/GLOBALROOT\...`,
/// `\\?\Device\...`, `\\?\Pipe\...`, `\\?\Volume{...}`), mixed-separator special
/// prefixes, traversal segments (`..`), and control characters.
pub fn is_portable_absolute_path(path: &str) -> bool {
    if path.is_empty()
        || path.contains('\0')
        || path.chars().any(char::is_control)
        || path.split(['/', '\\']).any(|seg| seg == "..")
    {
        return false;
    }
    let normalized = path.replace('\\', "/");
    // Any path whose first two chars are path separators (in any mix of `/` and `\`)
    // is a Windows UNC, Verbatim, or Device namespace — parse strictly!
    if let Some(after_slashes) = normalized.strip_prefix("//") {
        let mut parts = after_slashes.split('/');
        let first = parts.next().unwrap_or("");
        // Strictly reject device namespaces (`\\.\`, `\\./`, `//.\`, `//./`, `/\.`, etc.).
        if first == "." {
            return false;
        }
        // Verbatim namespace: ONLY allow canonical `\\?\<Drive>:\...` or `\\?\UNC\<server>\<share>...`
        // (never mixed `\\?/` or `//?/` and never GLOBALROOT/Device/Pipe/Volume).
        if first == "?" {
            let Some(rest) = path.strip_prefix(r"\\?\") else {
                return false;
            };
            let rest_lower = rest.to_ascii_lowercase();
            if rest_lower.starts_with("globalroot")
                || rest_lower.starts_with("device")
                || rest_lower.starts_with("pipe")
                || rest_lower.starts_with("volume")
            {
                return false;
            }
            let bytes = rest.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\'
            {
                return true;
            }
            if let Some(unc) = rest.strip_prefix(r"UNC\").or_else(|| rest.strip_prefix(r"unc\")) {
                let mut unc_parts = unc.split(['\\', '/']).filter(|s| !s.is_empty());
                let Some(server) = unc_parts.next() else {
                    return false;
                };
                let Some(share) = unc_parts.next() else {
                    return false;
                };
                return server != "." && server != "?" && share != "." && share != "?";
            }
            return false;
        }
        // Ordinary Windows UNC share (`\\server\share...`), requiring leading `\\`
        // and non-empty ordinary server + share names.
        if !path.starts_with(r"\\") {
            return false;
        }
        let share = parts.find(|s| !s.is_empty());
        return !first.is_empty()
            && first != "."
            && first != "?"
            && !matches!(share, None | Some("." | "?"));
    }
    // Ordinary POSIX absolute path (single leading `/`, never `//` or `/\`).
    if path.starts_with('/') {
        return true;
    }
    // Ordinary Windows drive-rooted path (`C:\...` or `C:/...`).
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    false
}

/// Validates that `path` is both portable-absolute and a safe local-host
/// absolute directory path on the running OS.
///
/// On Windows, accepts ordinary drive paths (`C:\...`, `C:/...`), verbatim
/// disk paths (`\\?\C:\...`), and ordinary or verbatim UNC share roots and
/// descendants (`\\server\share`, `\\server\share\`, `\\?\UNC\server\share`,
/// `\\?\UNC\server\share\nested`) without requiring a redundant `RootDir`
/// component on UNC share roots, while strictly rejecting `DeviceNS`, generic
/// `Verbatim`, mixed-separator device spellings, and special `.`/`?` aliases.
pub fn is_safe_host_absolute_dir(path: &std::path::Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    if !is_portable_absolute_path(raw) || !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut comps = path.components();
        let Some(Component::Prefix(prefix)) = comps.next() else {
            return false;
        };
        match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {
                matches!(comps.next(), Some(Component::RootDir))
            }
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                let server_ok = !matches!(server.to_str(), None | Some("" | "." | ".." | "?"));
                let share_ok = !matches!(share.to_str(), None | Some("" | "." | ".." | "?"));
                server_ok && share_ok
            }
            Prefix::DeviceNS(_) | Prefix::Verbatim(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        true
    }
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
                && (is_portable_absolute_path(&self.destination)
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
        if let Some(settings)=self.overlay(){
            ensure(self.kind==PointerKind::Change,"An overlay action must be a change pointer.")?;
            ensure(matches!((&self.from,&self.to),
                (PointerSource::Element{page_id:a,element_id:x,size_id:Some(s)},
                 PointerTarget::Element{page_id:b,element_id:y,size_id:Some(t)}) if a==b&&s==t&&x!=y&&settings.close!=Some(*x)&&settings.close!=Some(*y)),
                "Choose distinct trigger and overlay layers in the same layout.")?;
        }
        if self.scroll_to_section().is_some() {
            ensure(
                self.kind == PointerKind::Change,
                "A scroll-to-section action must be a change pointer.",
            )?;
            ensure(
                matches!(
                    (&self.from, &self.to),
                    (
                        PointerSource::Element {
                            page_id: a,
                            element_id: x,
                            size_id: Some(s),
                        },
                        PointerTarget::Element {
                            page_id: b,
                            element_id: y,
                            size_id: Some(t),
                        }
                    ) if a == b && s == t && x != y
                ),
                "Choose distinct trigger and target layers in the same layout.",
            )?;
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
                && (crate::elements::find_element(&item.elements(), id).is_some()
                    || Project::document_layout_has_layer(item, id))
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
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SlideTransitionKind {
    #[default]
    Fade,
    PushHorizontal,
    PushVertical,
}

impl SlideTransitionKind {
    pub const OPTIONS: &[(&str, &str)] = &[
        ("fade", "Fade"),
        ("pushHorizontal", "Push horizontal"),
        ("pushVertical", "Push vertical"),
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fade => "fade",
            Self::PushHorizontal => "pushHorizontal",
            Self::PushVertical => "pushVertical",
        }
    }

    pub fn from_str_name(value: &str) -> Option<Self> {
        match value.trim() {
            "fade" => Some(Self::Fade),
            "pushHorizontal" | "push-horizontal" => Some(Self::PushHorizontal),
            "pushVertical" | "push-vertical" => Some(Self::PushVertical),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fade => "Fade",
            Self::PushHorizontal => "Push horizontal",
            Self::PushVertical => "Push vertical",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlideTransition {
    pub kind: SlideTransitionKind,
    pub duration: f64,
}

impl SlideTransition {
    pub const MIN_DURATION: f64 = 0.1;
    pub const MAX_DURATION: f64 = 3.0;
    pub const DEFAULT_DURATION: f64 = 0.35;

    pub fn new(kind: SlideTransitionKind, duration: f64) -> Self {
        Self {
            kind,
            duration: (duration * 1000.0).round() / 1000.0,
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure(
            self.duration.is_finite()
                && (Self::MIN_DURATION..=Self::MAX_DURATION).contains(&self.duration),
            "Slide transition duration must be between 0.1s and 3.0s.",
        )
    }
}

impl Default for SlideTransition {
    fn default() -> Self {
        Self {
            kind: SlideTransitionKind::Fade,
            duration: Self::DEFAULT_DURATION,
        }
    }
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
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub transitions: std::collections::BTreeMap<Uuid, SlideTransition>,
}
impl SlideDeckSettings {
    pub fn is_empty(&self) -> bool {
        !self.show_slide_numbers
            && self.master_page_id.is_none()
            && self.presenter_notes.values().all(|note| note.trim().is_empty())
            && self.transitions.is_empty()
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
        for (kind, entry) in self
            .spacing
            .iter()
            .map(|e| ("spacing", e))
            .chain(self.radii.iter().map(|e| ("radii", e)))
            .chain(self.shadows.iter().map(|e| ("shadows", e)))
        {
            ensure(
                !entry.id.is_nil() && ids.insert(entry.id),
                "Design token identifiers must be nonempty and unique.",
            )?;
            validate_text(&entry.name, "Token name", crate::limits::MAX_NAME_CHARS, true)?;
            validate_design_token_value(kind, &entry.value)?;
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

fn css_parens_balanced_and_clean(raw: &str) -> bool {
    if raw.contains([';', '{', '}', '"', '\'', '\\', '\n', '\r'])
        || raw.contains("/*")
        || raw.contains("*/")
    {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("url(") || lower.contains("!important") {
        return false;
    }
    let mut depth = 0i32;
    for ch in raw.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn find_first_css_var(raw: &str) -> Option<(usize, usize)> {
    let bytes = raw.as_bytes();
    let lower = raw.to_ascii_lowercase();
    let lbytes = lower.as_bytes();
    let mut i = 0;
    while i + 4 <= lbytes.len() {
        if &lbytes[i..i + 4] == b"var(" {
            let boundary = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'-'
                    || bytes[i - 1] == b'_');
            if boundary {
                let mut depth = 0i32;
                for (j, &b) in bytes.iter().enumerate().skip(i + 3) {
                    match b {
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some((i, j + 1));
                            }
                        }
                        _ => {}
                    }
                }
                return None;
            }
        }
        i += 1;
    }
    None
}

fn split_var_name_and_fallback(inner: &str) -> Option<(&str, Option<&str>)> {
    let mut depth = 0usize;
    let mut comma_pos = None;
    for (i, b) in inner.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                comma_pos = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (name, fallback) = match comma_pos {
        Some(pos) => (inner[..pos].trim(), Some(inner[pos + 1..].trim())),
        None => (inner.trim(), None),
    };
    let valid_name = name.starts_with("--")
        && name.len() > 2
        && name[2..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if !valid_name {
        return None;
    }
    if fallback.is_some_and(str::is_empty) {
        return None;
    }
    Some((name, fallback))
}

fn split_top_level_css_whitespace(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = raw.as_bytes();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth += 1;
            }
            b')' => depth = depth.saturating_sub(1),
            b' ' | b'\t' | b'\n' | b'\r' if depth == 0 => {
                if let Some(s) = start.take() {
                    parts.push(&raw[s..i]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(i);
                }
            }
        }
    }
    if let Some(s) = start {
        parts.push(&raw[s..]);
    }
    parts
}

fn split_top_level_css_slash(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, b) in raw.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'/' if depth == 0 => {
                parts.push(raw[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(raw[start..].trim());
    parts
}

fn has_nonzero_unitless_top_level_length(raw: &str) -> bool {
    let mut input = cssparser::ParserInput::new(raw);
    let mut parser = cssparser::Parser::new(&mut input);
    while let Ok(token) = parser.next() {
        if let cssparser::Token::Number { value, .. } = token
            && *value != 0.0
        {
            return true;
        }
    }
    false
}

fn css_length_text_is_negative(css_text: &str) -> bool {
    let trimmed = css_text.trim();
    let Some(rest) = trimmed.strip_prefix('-') else {
        return false;
    };
    let end = rest
        .bytes()
        .take_while(|b| b.is_ascii_digit() || *b == b'.')
        .count();
    if end == 0 {
        return false;
    }
    rest[..end].parse::<f64>().is_ok_and(|n| n > 0.0)
}

fn is_negative_css_length(len: &lightningcss::values::length::Length) -> bool {
    use lightningcss::stylesheet::PrinterOptions;
    use lightningcss::traits::ToCss;
    len.to_css_string(PrinterOptions::default())
        .is_ok_and(|s| css_length_text_is_negative(&s))
}

fn is_negative_css_length_percentage(
    len: &lightningcss::values::length::LengthPercentage,
) -> bool {
    use lightningcss::stylesheet::PrinterOptions;
    use lightningcss::traits::ToCss;
    len.to_css_string(PrinterOptions::default())
        .is_ok_and(|s| css_length_text_is_negative(&s))
}

fn parse_spacing_with_lightningcss(raw: &str) -> bool {
    use lightningcss::traits::Parse;
    use lightningcss::values::length::LengthPercentage;
    if has_nonzero_unitless_top_level_length(raw) {
        return false;
    }
    let mut input = cssparser::ParserInput::new(raw);
    let mut parser = cssparser::Parser::new(&mut input);
    let mut count = 0usize;
    while !parser.is_exhausted() {
        if count >= 4 {
            return false;
        }
        if LengthPercentage::parse(&mut parser).is_err() {
            return false;
        }
        count += 1;
    }
    (1..=4).contains(&count)
}

fn parse_radius_with_lightningcss(raw: &str) -> bool {
    use lightningcss::properties::{Property, PropertyId};
    use lightningcss::stylesheet::ParserOptions;
    use lightningcss::vendor_prefix::VendorPrefix;
    if has_nonzero_unitless_top_level_length(raw) {
        return false;
    }
    // Reject explicit negative lengths on top-level border-radius atoms.
    let halves = split_top_level_css_slash(raw);
    if !(1..=2).contains(&halves.len())
        || halves.iter().any(|half| {
            let parts = split_top_level_css_whitespace(half);
            parts.is_empty() || parts.iter().any(|p| p.starts_with('-'))
        })
    {
        return false;
    }
    match Property::parse_string(
        PropertyId::BorderRadius(VendorPrefix::None),
        raw,
        ParserOptions::default(),
    ) {
        Ok(Property::BorderRadius(br, _)) => ![
            &br.top_left.0,
            &br.top_left.1,
            &br.top_right.0,
            &br.top_right.1,
            &br.bottom_right.0,
            &br.bottom_right.1,
            &br.bottom_left.0,
            &br.bottom_left.1,
        ]
        .into_iter()
        .any(is_negative_css_length_percentage),
        _ => false,
    }
}

fn parse_shadow_with_lightningcss(raw: &str) -> bool {
    use lightningcss::properties::{Property, PropertyId};
    use lightningcss::stylesheet::ParserOptions;
    use lightningcss::vendor_prefix::VendorPrefix;
    if raw.eq_ignore_ascii_case("none") {
        return true;
    }
    if has_nonzero_unitless_top_level_length(raw) {
        return false;
    }
    match Property::parse_string(
        PropertyId::BoxShadow(VendorPrefix::None),
        raw,
        ParserOptions::default(),
    ) {
        // CSS box-shadow forbids negative blur radius (negative spread IS valid).
        Ok(Property::BoxShadow(shadows, _)) => {
            !shadows.is_empty() && shadows.iter().all(|s| !is_negative_css_length(&s.blur))
        }
        _ => false,
    }
}

fn validate_design_token_inner(kind: &str, raw: &str, depth: usize) -> Result<()> {
    let trimmed = raw.trim();
    ensure(
        !trimmed.is_empty() && depth <= 8 && css_parens_balanced_and_clean(trimmed),
        "Token value cannot contain CSS delimiters, unbalanced parentheses, or empty expressions.",
    )?;
    if let Some((start, end)) = find_first_css_var(trimmed) {
        let inner = &trimmed[start + 4..end - 1];
        let Some((_name, fallback)) = split_var_name_and_fallback(inner) else {
            return Err(Error("CSS var() token must reference a valid --custom-property name with a non-empty fallback if given.".into()));
        };
        let is_whole = start == 0 && end == trimmed.len();
        if let Some(fb) = fallback {
            if is_whole {
                return validate_design_token_inner(kind, fb, depth + 1);
            }
            let substituted = format!("{}{}{}", &trimmed[..start], fb, &trimmed[end..]);
            return validate_design_token_inner(kind, &substituted, depth + 1);
        }
        if is_whole {
            return Ok(());
        }
        let as_length = format!("{}1px{}", &trimmed[..start], &trimmed[end..]);
        if validate_design_token_inner(kind, &as_length, depth + 1).is_ok() {
            return Ok(());
        }
        if matches!(kind, "shadows" | "shadow") {
            let as_color = format!("{}#000000{}", &trimmed[..start], &trimmed[end..]);
            if validate_design_token_inner(kind, &as_color, depth + 1).is_ok() {
                return Ok(());
            }
        }
        return Err(Error("CSS var() expression is not valid in this design token.".into()));
    }

    match kind {
        "spacing" => ensure(
            parse_spacing_with_lightningcss(trimmed),
            "Spacing token value must be a valid CSS length (for example 16px, 1rem, or calc(1rem + 4px)).",
        ),
        "radii" | "radius" => ensure(
            parse_radius_with_lightningcss(trimmed),
            "Radius token value must be a non-negative CSS length (for example 8px, 50%, calc(12px / 2), or var(--radius-md)).",
        ),
        "shadows" | "shadow" => ensure(
            parse_shadow_with_lightningcss(trimmed),
            "Shadow token value must be valid CSS box-shadow syntax (for example 0 4px 12px rgba(0, 0, 0, 0.12) or none).",
        ),
        _ => Err(Error("Unsupported design token category.".into())),
    }
}

/// Authoritative typed CSS syntax validation for Spacing, Radius, and Shadow design tokens.
pub fn validate_design_token_value(kind: &str, value: &str) -> Result<()> {
    validate_text(value, "Token value", 256, true)?;
    validate_design_token_inner(kind, value, 0)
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
    /// Older files stored Dark entries separately, sometimes by name only.
    /// Prefer exact token identity; accept a unique legacy name match until
    /// the token is edited, when the command canonicalizes the pair.
    pub fn dark_colour_style(&self, id: Uuid) -> Option<&ColourStyle> {
        let light=self.colours.iter().find(|c|c.id==id)?;
        self.tokens.dark_colours.iter().find(|c|c.id==id).or_else(||{
            if self.colours.iter().filter(|c|c.name.eq_ignore_ascii_case(&light.name)).count()!=1{return None}
            let mut matches=self.tokens.dark_colours.iter().filter(|c|
                c.name.eq_ignore_ascii_case(&light.name)&&!self.colours.iter().any(|owner|owner.id==c.id));
            let first=matches.next()?;
            matches.next().is_none().then_some(first)
        })
    }

    pub fn effective_css_colour(value:&str)->Option<String>{
        crate::authored_geometry::parse_css_color(value).map(|v|v.unwrap_or_else(||"#00000000".into()))
    }

    pub fn colour_value(&self,id:Uuid,dark:bool)->Option<&str>{
        let light=self.colours.iter().find(|c|c.id==id)?;
        Some(if dark{self.dark_colour_style(id).map_or(light.value.as_str(),|c|c.value.as_str())}else{&light.value})
    }

    pub fn resolve_colours(&self,style:&mut crate::elements::ElementStyle,dark:bool){
        let colour=|id:Option<Uuid>|self.colour_value(id?,dark).map(str::to_owned);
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
    }

    pub fn resolve(&self, style: &mut crate::elements::ElementStyle) {
        self.resolve_colours(style,false);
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
        for transition in self.slide_deck.transitions.values() {
            transition.validate()?;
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

/// Private editor notes, kept out of the authored/exported document.
/// There is no layout, styling, or geometry here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentLayerNotes {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<crate::elements::RequestRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context: Vec<crate::attachments::RequestAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_source: Option<String>,
}

impl DocumentLayerNotes {
    pub(crate) fn collect(
        elements: &[crate::Element],
        notes: &mut BTreeMap<Uuid, Self>,
    ) {
        for element in elements {
            let note = Self {
                requests: element.meta.requests.clone(),
                context: element.meta.context.clone(),
                image_source: element.meta.image_source.clone(),
            };
            if !note.is_empty() { notes.insert(element.id, note); }
            Self::collect(&element.children, notes);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.requests.is_empty() && self.context.is_empty() && self.image_source.is_none()
    }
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub document_layer_notes: BTreeMap<Uuid, BTreeMap<Uuid, DocumentLayerNotes>>,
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

    pub(crate) fn normalize_document_layout_storage(&mut self) -> Result<()> {
        // Do not clone untouched page/layout vectors. Only a legacy command
        // removing the last stored root can leave a now-standalone record.
        let ready: Vec<_> = self.pages.iter().flat_map(|page| page.sizes.iter()
            .filter(|layout| layout.needs_document_normalization())
            .map(|layout| (page.id,layout.id))).collect();
        for (page,size) in ready {
            let layout=self.page_mut(page)?.size_mut(size).expect("normalization scope");
            let code=layout.code().expect("checked standalone code").clone();
            layout.install_document_source(code)?;
        }
        Ok(())
    }

    pub(crate) fn prune_document_layer_notes(&mut self) {
        let pages = &self.pages;
        self.document_layer_notes.retain(|size, notes| {
            let Some(code) = pages.iter().find_map(|page| page.size(*size))
                .and_then(|layout| layout.code()) else { return false };
            let Ok(index) = code.layer_index() else { return false };
            notes.retain(|id, note| !note.is_empty()
                && (index.get(*id).is_some() || code.has_dormant_hook(*id)));
            !notes.is_empty()
        });
    }

    pub(crate) fn prune_slide_deck(&mut self) {
        let slide_ids: BTreeSet<Uuid> = self
            .pages
            .iter()
            .filter(|page| page.output == OutputType::Slide)
            .map(|page| page.id)
            .collect();
        self.styles
            .slide_deck
            .transitions
            .retain(|page_id, _| slide_ids.contains(page_id));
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
                .elements()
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
            &size.elements(),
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
                &size.elements(),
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
        for (size, layer_notes) in &self.document_layer_notes {
            let index = self.pages.iter().find_map(|page| page.size(*size))
                .and_then(|layout| layout.code()).and_then(|code| code.layer_index().ok())
                .ok_or_else(|| Error("Document layer notes require a valid layout.".into()))?;
            for (layer, note) in layer_notes {
                ensure(index.get(*layer).is_some(), "Document layer notes require an existing layer.")?;
                crate::ElementMeta {
                    requests: note.requests.clone(),
                    context: note.context.clone(),
                    image_source: note.image_source.clone(),
                    ..Default::default()
                }.validate()?;
            }
        }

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
                    &size.elements(), self, &mut ids, &mut element_count, element_limit,
                )?;
                if !self.linked.is_empty() {
                    crate::elements::validate_layout_links(
                        self, size.id, &size.elements(), &mut layout_links, &mut ids,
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
    use super::{BoundaryKind, RootElements, SharedSizes};
    use crate::PageCode;
    use uuid::Uuid;

    #[test]
    fn shared_sizes_cow_keeps_untouched_sibling_code_shared() {
        let html = "a".repeat(1024 * 1024);
        let css = "b".repeat(1024 * 1024);
        let js = "c".repeat(1024 * 1024);
        let mut sizes = SharedSizes::from(vec![
            crate::StoredPageSize {
                id: Uuid::new_v4(),
                label: "Desktop".into(),
                width: 1440,
                height: 900,
                kind: BoundaryKind::Page,
                x: 0.0,
                y: 0.0,
                elements: RootElements::default(),
                code: None,
            }.into(),
            crate::StoredPageSize {
                id: Uuid::new_v4(),
                label: "Phone".into(),
                width: 390,
                height: 844,
                kind: BoundaryKind::Page,
                x: 1500.0,
                y: 0.0,
                elements: RootElements::default(),
                code: Some(PageCode { html, css, js }.into()),
            }.into(),
        ]);
        let snapshot = sizes.clone();
        let before = snapshot[1].code().unwrap();
        let (h_ptr, c_ptr, j_ptr) = (
            before.html.as_ptr(),
            before.css.as_ptr(),
            before.js.as_ptr(),
        );
        sizes[0].width = 1280;
        let after = sizes[1].code().unwrap();
        assert_eq!(after.html.as_ptr(), h_ptr);
        assert_eq!(after.css.as_ptr(), c_ptr);
        assert_eq!(after.js.as_ptr(), j_ptr);
        assert_eq!(
            serde_json::to_value(after).unwrap(),
            serde_json::to_value(after.as_ref()).unwrap(),
        );
    }
}

#[cfg(test)]
mod physical_layout_artwork_tests {
    use super::*;

    #[test]
    fn standalone_layouts_never_store_a_parallel_legacy_tree() {
        let source = crate::SharedPageCode::new(crate::PageCode {
            html: "<main>Canonical artwork</main>".into(),
            ..Default::default()
        });
        let mut size: PageSize = StoredPageSize {
            id: Uuid::new_v4(), label: "Desktop".into(), width: 900, height: 650,
            kind: BoundaryKind::Page, x: 0., y: 0., elements: RootElements::default(),
            code: Some(source.clone()),
        }.into();
        assert!(matches!(&size.artwork, FixtureLayoutArtwork::Document(current) if current.same_snapshot(&source)));

        let mut incoming = serde_json::to_value(&size).unwrap();
        let native = crate::empty_element(crate::ElementKind::Box, Rect {
            x: 0., y: 0., width: 20., height: 20.,
        });
        incoming["elements"] = serde_json::to_value(vec![native]).unwrap();
        let historical: PageSize = serde_json::from_value(incoming).unwrap();
        assert!(matches!(&historical.artwork, FixtureLayoutArtwork::Legacy { elements, code: Some(_) } if elements.len() == 1));

        let mut preview = source.clone();
        preview.css = "main { opacity: 0.4; }".into();
        let rendered = size.with_preview_code(preview.clone()).unwrap();
        assert!(rendered.document_source().unwrap().same_snapshot(&preview));
        assert!(size.document_source().unwrap().same_snapshot(&source));
        // Preview drafts cannot reintroduce historical slots despite being
        // temporary. Fixture-only mutation still exercises validation itself.
        preview.html = format!(
            r#"<main><template data-d="{}" data-desegnos-model></template></main>"#,
            Uuid::new_v4(),
        );
        assert!(size.with_preview_code(preview.clone()).is_err());
        assert!(size.document_source().unwrap().same_snapshot(&source));
        size.code_mut().unwrap().html = preview.html.clone();
        assert!(size.validate().unwrap_err().0.contains("cannot use a legacy model placeholder"));
    }

    #[test]
    fn portable_absolute_export_destinations_validate_across_operating_systems() {
        for valid in [
            "/home/alice/exports/my-site",
            "/Users/alice/Desktop/site",
            r"C:\Users\alice\Exports\my-site",
            "D:/Exports/my-site",
            r"\\?\C:\Users\alice\Exports\my-site",
            r"\\?\UNC\fileserver\share",
            r"\\?\UNC\fileserver\share\",
            r"\\?\UNC\fileserver\share\site",
            r"\\fileserver\share",
            r"\\fileserver\share\",
            r"\\fileserver\share\site",
        ] {
            assert!(is_portable_absolute_path(valid), "expected valid portable absolute path: {valid}");
            let record = ExportRecord {
                id: Uuid::new_v4(),
                project_id: Uuid::new_v4(),
                version: 1,
                destination: valid.into(),
                exported_at: "2026-12-26T00:00:00Z".into(),
                pages: vec![],
                pointers: BTreeMap::new(),
                behaviours: BTreeMap::new(),
            };
            record.validate().unwrap_or_else(|e| panic!("ExportRecord failed for {valid}: {e}"));
        }
        #[cfg(windows)]
        {
            for native_valid in [
                r"C:\",
                "C:/",
                r"C:\Users\alice\My Site",
                "D:/Exports/my site",
                r"\\?\C:\",
                r"\\?\C:\Users\alice\Exports",
                r"\\?\UNC\fictional-desegnos-fixture\share",
                r"\\?\UNC\fictional-desegnos-fixture\share\",
                r"\\?\UNC\fictional-desegnos-fixture\share\nested",
                r"\\fictional-desegnos-fixture\share",
                r"\\fictional-desegnos-fixture\share\",
                r"\\fictional-desegnos-fixture\share\nested",
            ] {
                assert!(
                    is_safe_host_absolute_dir(std::path::Path::new(native_valid)),
                    "expected valid Windows host absolute dir: {native_valid}"
                );
            }
            for native_invalid in [
                "/home/alice/exports",
                "C:relative",
                r"\\.\C:\",
                r"\\./pipe\fixture",
                r"\\./C:\fixture",
                r"\\?/GLOBALROOT\fixture",
                r"/\.\pipe\fixture",
                r"/\?\GLOBALROOT\fixture",
                r"\\?\GLOBALROOT\Device\HarddiskVolume1",
                r"\\?\UNC\.\share",
                r"\\?\UNC\?\share",
                r"\\?\UNC\server\.",
                r"\\server\.",
            ] {
                assert!(
                    !is_safe_host_absolute_dir(std::path::Path::new(native_invalid)),
                    "expected rejected Windows host dir: {native_invalid}"
                );
            }
        }
        for invalid in [
            "",
            "relative/path",
            "C:relative-without-slash",
            "/home/alice/../etc/passwd",
            r"C:\Users\alice\..\secret",
            r"\\onlyserver",
            r"\\.\C:\",
            r"\\.\pipe\docker_engine",
            r"\\./pipe\fixture",
            r"\\./C:\fixture",
            r"\\?/GLOBALROOT\fixture",
            r"/\.\pipe\fixture",
            r"/\?\GLOBALROOT\fixture",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1",
            r"\\?\Device\HarddiskVolume1",
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\",
            "//./C:/Users/alice",
            "bad\0path",
        ] {
            assert!(!is_portable_absolute_path(invalid), "expected invalid path rejected: {invalid}");
        }
    }
}
