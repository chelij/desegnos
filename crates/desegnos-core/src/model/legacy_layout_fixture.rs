//! Layout representation used only by tests of retired file formats.
use super::{BoundaryKind, RootElements};
use crate::SharedPageCode;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
pub struct LegacyFixturePageSize {
    pub id: Uuid,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub kind: BoundaryKind,
    pub x: f64,
    pub y: f64,
    pub(super) artwork: FixtureLayoutArtwork,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum FixtureLayoutArtwork {
    Document(SharedPageCode),
    Legacy {
        elements: RootElements,
        code: Option<SharedPageCode>,
    },
}

impl FixtureLayoutArtwork {
    pub(super) fn from_file(elements: RootElements, code: Option<SharedPageCode>) -> Self {
        match code {
            Some(code) if elements.is_empty() && !code.has_model_slots() => Self::Document(code),
            code => Self::Legacy { elements, code },
        }
    }
}
