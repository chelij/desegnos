//! A document-owned transform origin. The HTML flag records that the optional
//! modifier is enabled even at CSS's default center; geometry stays in CSS.
use crate::{ArtworkTransform, BrowserLayerContainers, CascadeLens, CascadeState, CascadeWriter, Error, LayerAffine, PageCode, Result};
use uuid::Uuid;

pub(crate) const PIVOT_ATTR: &str = "data-desegnos-transform-pivot";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PivotCoordinate {
    Percent(f64),
    Pixels(f64),
}
impl PivotCoordinate {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let (value, percent) = if let Some(n) = raw.strip_suffix('%') {
            (n, true)
        } else if let Some(n) = raw.strip_suffix("px") {
            (n, false)
        } else if raw.parse::<f64>().ok()? == 0. {
            ("0", false)
        } else {
            return None;
        };
        let n = value.trim().parse::<f64>().ok()?;
        (n.is_finite() && n.abs() <= if percent { 10_000. } else { 1_000_000. })
            .then_some(if percent { Self::Percent(n) } else { Self::Pixels(n) })
    }
    pub fn css(self) -> String {
        match self {
            Self::Percent(n) => format!("{n:.4}%").replace(".0000%", "%"),
            Self::Pixels(n) => format!("{n:.4}px").replace(".0000px", "px"),
        }
    }
    pub fn local(self, extent: f64) -> f64 {
        match self { Self::Percent(n) => extent * n / 100., Self::Pixels(n) => n }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DocumentPivot {
    pub x: PivotCoordinate,
    pub y: PivotCoordinate,
}
impl DocumentPivot {
    pub const CENTER: Self = Self::percent(50., 50.);
    pub const fn percent(x: f64, y: f64) -> Self {
        Self { x: PivotCoordinate::Percent(x), y: PivotCoordinate::Percent(y) }
    }
    pub fn parse(value: &str) -> Option<Self> {
        use PivotCoordinate::Percent;
        let value = value.trim().to_ascii_lowercase();
        let mut parts = value.split_whitespace().collect::<Vec<_>>();
        if parts.len() == 3 {
            let z = PivotCoordinate::parse(parts.pop()?)?;
            if z != PivotCoordinate::Pixels(0.) { return None; }
        }
        let x = |s: &str| match s {
            "left" => Some(Percent(0.)), "center" => Some(Percent(50.)), "right" => Some(Percent(100.)),
            _ => PivotCoordinate::parse(s),
        };
        let y = |s: &str| match s {
            "top" => Some(Percent(0.)), "center" => Some(Percent(50.)), "bottom" => Some(Percent(100.)),
            _ => PivotCoordinate::parse(s),
        };
        match parts.as_slice() {
            [a] => if matches!(*a, "top" | "bottom") {
                Some(Self { x: Percent(50.), y: y(a)? })
            } else { Some(Self { x: x(a)?, y: Percent(50.) }) },
            [a, b] => x(a).zip(y(b)).or_else(|| x(b).zip(y(a)))
                .map(|(x,y)| Self { x, y }),
            _ => None,
        }
    }
    pub fn css(self) -> String { format!("{} {}", self.x.css(), self.y.css()) }
    pub fn local(self, size: (f64, f64)) -> (f64, f64) {
        (self.x.local(size.0), self.y.local(size.1))
    }
}

/// Changing origin from O to N leaves the existing visual transform fixed
/// if an appended local translation T equals (N-O) - L^-1(N-O), where L is
/// the measured own linear transform (including individual rotate/scale).
/// The parent transform cancels out of this local equation.
pub fn pivot_compensation(old: (f64,f64), new: (f64,f64), linear: [f64;4]) -> Option<ArtworkTransform> {
    let [a,b,c,d] = linear;
    let inverse = ArtworkTransform::from(LayerAffine([a,b,c,d,0.,0.])).inverse()?;
    let delta = (new.0-old.0,new.1-old.1);
    let back = inverse.point(delta);
    let result = ArtworkTransform::translate(delta.0-back.0,delta.1-back.1).centered()?;
    result.is_valid().then_some(result)
}

impl CascadeWriter {
    /// Set or remove the optional modifier without changing shared authored
    /// declarations. Use a caller-measured local compensation to change pivot
    /// without a jump of already-rotated/scaled art.
    pub fn set_document_pivot(
        code: &mut PageCode, id: Uuid, width: f64, pivot: Option<DocumentPivot>,
        compensation: ArtworkTransform, geometry: Option<&BrowserLayerContainers>,
    ) -> Result<()> {
        let mut next = code.clone();
        if !compensation.is_identity() {
            let lens = CascadeLens::new(&next.html, &next.css, width);
            let lens = if let Some(geometry) = geometry { lens.with_container_geometry(geometry) } else { lens };
            // An inherited or state-dependent transform cannot be silently
            // flattened into a resting override.
            let raw = lens.get(id, CascadeState::Default, "transform").map(|d|d.raw_value).unwrap_or_default();
            if matches!(raw.as_str(), "inherit" | "unset" | "revert" | "revert-layer") {
                return Err(Error("This layer inherits its transform. Edit it in Code first.".into()));
            }
            let matrix = compensation.css();
            let value = if raw.trim().is_empty() || matches!(raw.as_str(), "none" | "initial") { matrix }
                else { format!("{raw} {matrix}") };
            let written = Self::write_scoped_property_with_geometry(&next.html,&next.css,id,width,CascadeState::Default,"transform",&value,geometry);
            if !written.verified { return Err(Error("Could not preserve the current artwork transform. Edit its CSS first.".into())); }
            next.css = written.css;
        }
        let written = if let Some(pivot) = pivot {
            Self::write_scoped_property_with_geometry(&next.html,&next.css,id,width,CascadeState::Default,"transform-origin",&pivot.css(),geometry)
        } else {
            Self::remove_or_suppress_property_with_geometry(&next.html,&next.css,id,width,CascadeState::Default,"transform-origin","50% 50%",geometry,false)
        };
        if !written.verified { return Err(Error("Could not isolate this transform origin from authored CSS.".into())); }
        next.css = written.css;
        next.html = crate::code_index::patch_layer_attributes(&next.html,id,&[(PIVOT_ATTR,pivot.map(|_|"true"))])?;
        *code = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_axes_and_compensate_without_geometry_jump() {
        assert_eq!(DocumentPivot::parse("top right"),Some(DocumentPivot::percent(100.,0.)));
        assert_eq!(DocumentPivot::parse("20px 80%").unwrap().local((200.,100.)),(20.,80.));
        assert_eq!(DocumentPivot::parse("center"),Some(DocumentPivot::CENTER));
        assert!(DocumentPivot::parse("10px 20px 2px").is_none());
        let old=(50.,30.);let new=(15.,80.);
        let linear=ArtworkTransform::rotate(27.).compose(ArtworkTransform::scale(0.8,1.3));
        let [a,b,c,d,_,_]=linear.affine().unwrap().0;
        let extra=pivot_compensation(old,new,[a,b,c,d]).unwrap();
        let before=linear.about(old);let after=linear.compose(extra).about(new);
        for p in [(0.,0.),(100.,0.),(100.,100.),(0.,100.)] {
            let a=before.point(p);let b=after.point(p);
            assert!((a.0-b.0).hypot(a.1-b.1)<1e-7);
        }
    }
    #[test]
    fn moving_pivot_appends_only_selected_local_compensation() {
        let a=Uuid::new_v4();let b=Uuid::new_v4();
        let authored=".card{transform:rotate(20deg);transform-origin:20% 70%}";
        let mut code=PageCode{html:format!("<div data-d=\"{a}\" class=\"card\"></div><div data-d=\"{b}\" class=\"card\"></div>"),css:authored.into(),js:"untouched()".into()};
        let rotation=ArtworkTransform::rotate(20.);
        let [a0,b0,c0,d0,_,_]=rotation.affine().unwrap().0;
        let compensation=pivot_compensation((40.,70.),(120.,15.),[a0,b0,c0,d0]).unwrap();
        CascadeWriter::set_document_pivot(&mut code,a,1000.,Some(DocumentPivot::percent(60.,15.)),compensation,None).unwrap();
        let lens=CascadeLens::new(&code.html,&code.css,1000.);
        let selected=lens.get(a,CascadeState::Default,"transform").unwrap().resolved_value;
        let sibling=lens.get(b,CascadeState::Default,"transform").unwrap().resolved_value;
        assert!(selected.contains("rotate(20deg)") && selected.contains("matrix("),"{selected}");
        assert_eq!(sibling,"rotate(20deg)");
        assert!(code.css.contains(authored));
        assert_eq!(code.js,"untouched()");
    }

    #[test]
    fn custom_center_is_distinct_from_removed_shared_origin() {
        let a=Uuid::new_v4();let b=Uuid::new_v4();
        let mut code=PageCode{html:format!("<div data-d=\"{a}\" class=\"shared\"></div><div data-d=\"{b}\" class=\"shared\"></div>"),css:".shared{transform-origin:20% 70%;transform:rotate(20deg)}".into(),js:"/* untouched */".into()};
        CascadeWriter::set_document_pivot(&mut code,a,1000.,Some(DocumentPivot::CENTER),ArtworkTransform::IDENTITY,None).unwrap();
        assert!(code.html.contains(PIVOT_ATTR));
        let lens=CascadeLens::new(&code.html,&code.css,1000.);
        assert_eq!(DocumentPivot::parse(&lens.get(a,CascadeState::Default,"transform-origin").unwrap().resolved_value),Some(DocumentPivot::CENTER));
        assert_eq!(DocumentPivot::parse(&lens.get(b,CascadeState::Default,"transform-origin").unwrap().resolved_value),Some(DocumentPivot::percent(20.,70.)));
        CascadeWriter::set_document_pivot(&mut code,a,1000.,None,ArtworkTransform::IDENTITY,None).unwrap();
        assert!(!code.html.contains(PIVOT_ATTR));
        assert!(code.css.contains(".shared{transform-origin:20% 70%;transform:rotate(20deg)}"));
        assert_eq!(code.js,"/* untouched */");
    }
}
