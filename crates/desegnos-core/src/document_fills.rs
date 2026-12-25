//! Editable fills are actual CSS background layers, not a second saved model.
//! An editor-owned variable fallback identifies each added layer inline; the
//! fallback itself is valid CSS paint and remains useful outside Desegnos.
use crate::{
    BrowserLayerContainers, CascadeLens, CascadeState, CascadeWriter, Error, PageCode, Result,
    SharedPageCode,
};
use std::collections::BTreeMap;
use uuid::Uuid;

const PREFIX: &str = "--desegnos-fill-overlay-";
// A CSS fallback identifies the original Fill binding independently of
// overlay count. It carries the actual bottom image, never a second model.
const BASE_COLOUR: &str = "--desegnos-fill-base-colour-";
const BASE_GRADIENT: &str = "--desegnos-fill-base-gradient-";

fn canonical_colour(value: &str) -> Option<String> {
    use lightningcss::traits::Parse;
    use lightningcss::values::color::{CssColor, RGBA};
    let value = value.trim();
    if let Some(id) = value
        .strip_prefix("var(--colour-")
        .and_then(|v| v.strip_suffix(')'))
        .and_then(|v| Uuid::parse_str(v).ok())
    {
        return Some(format!("var(--colour-{id})"));
    }
    let colour = CssColor::parse_string(value).ok()?;
    let rgba = RGBA::try_from(&colour).ok()?;
    Some(if rgba.alpha == 255 {
        format!("#{:02x}{:02x}{:02x}", rgba.red, rgba.green, rgba.blue)
    } else {
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            rgba.red, rgba.green, rgba.blue, rgba.alpha
        )
    })
}

fn solid_colour(paint: &str) -> Option<String> {
    let inner = paint
        .trim()
        .strip_prefix("linear-gradient(")?
        .strip_suffix(')')?;
    let parts = crate::css_ast::split_top_level_commas(inner);
    let [a, b] = parts.as_slice() else {
        return None;
    };
    let first = canonical_colour(a)?;
    (canonical_colour(b)? == first).then_some(first)
}

// Typed image equality canonicalizes CSS aliases but never folds URL bytes
// or custom property identifiers. Variable-bearing values may be normalized
// by the CSS parser, but only an exactly matching serialization is accepted.
fn paint_equivalent(a: &str, b: &str) -> bool {
    use lightningcss::{
        properties::{Property, PropertyId},
        stylesheet::{ParserOptions, PrinterOptions},
    };
    if a.trim() == b.trim() {
        return true;
    }
    if let (Some(a), Some(b)) = (solid_colour(a), solid_colour(b)) {
        return a == b;
    }
    let canonical = |v: &str| {
        Property::parse_string(
            PropertyId::from("background-image"),
            v,
            ParserOptions::default(),
        )
        .ok()?
        .value_to_css_string(PrinterOptions::default())
        .ok()
    };
    matches!((canonical(a),canonical(b)),(Some(a),Some(b)) if a==b)
}

fn base_marker(paint: &str, id: Uuid, gradient: bool) -> String {
    let prefix = if gradient { BASE_GRADIENT } else { BASE_COLOUR };
    format!("var({prefix}{id},{paint})")
}
fn read_base_marker(value: &str) -> Option<(bool, String)> {
    let inner = value.trim().strip_prefix("var(")?.strip_suffix(')')?;
    let arms = crate::css_ast::split_top_level_commas(inner);
    let [name, paint] = arms.as_slice() else {
        return None;
    };
    let name = name.trim();
    let gradient = name
        .strip_prefix(BASE_GRADIENT)
        .is_some_and(|v| Uuid::parse_str(v).is_ok());
    if !gradient
        && !name
            .strip_prefix(BASE_COLOUR)
            .is_some_and(|v| Uuid::parse_str(v).is_ok())
    {
        return None;
    }
    Some((gradient, paint.trim().into()))
}

fn variable_layer_error() -> Error {
    Error(
        "This background uses variable layer settings. Edit it in Code before adding overlays."
            .into(),
    )
}

const LAYER_PROPERTIES: [(&str, &str, &str); 8] = [
    ("background-position-x", "0%", "center"),
    ("background-position-y", "0%", "center"),
    ("background-size", "auto", "cover"),
    ("background-repeat", "repeat", "no-repeat"),
    ("background-attachment", "scroll", "scroll"),
    ("background-origin", "padding-box", "padding-box"),
    ("background-clip", "border-box", "border-box"),
    ("background-blend-mode", "normal", "normal"),
];

#[derive(Debug, Clone)]
pub struct FillOverlay {
    pub id: Uuid,
    /// CSS image function; solid swatches are equal-stop linear gradients.
    pub paint: String,
    pub alpha: f64,
}
impl PartialEq for FillOverlay {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.alpha == other.alpha
            && paint_equivalent(&self.paint, &other.paint)
    }
}
impl FillOverlay {
    pub fn new(id: Uuid) -> Self {
        Self {
            id,
            paint: "linear-gradient(#000000,#000000)".into(),
            alpha: 0.35,
        }
    }
    pub fn colour(&self) -> Option<String> {
        solid_colour(&self.paint)
    }
    pub fn with_colour(mut self, value: &str) -> Result<Self> {
        if let Some(colour) = canonical_colour(value) {
            self.paint = format!("linear-gradient({colour},{colour})");
        } else if let Some(gradient) = crate::CssGradient::parse(value) {
            self.paint = gradient.to_css();
        } else {
            return Err(Error("Enter a colour or a supported gradient.".into()));
        }
        Ok(self)
    }
    pub fn with_image(mut self, value: &str) -> Result<Self> {
        let raw = value.trim();
        if raw.is_empty()
            || raw
                .chars()
                .any(|c| matches!(c, '\n' | '\r' | '\0' | '"' | '\\'))
        {
            return Err(Error("Enter a valid image URL.".into()));
        }
        self.paint = format!("url(\"{raw}\")");
        Ok(self)
    }
    pub fn image(&self) -> Option<&str> {
        self.paint
            .strip_prefix("url(")?
            .strip_suffix(')')
            .map(|v| v.trim().trim_matches(['\"', '\'']))
    }
    fn token(&self) -> Result<String> {
        if !self.alpha.is_finite() || !(0.0..=1.0).contains(&self.alpha) {
            return Err(Error("Overlay opacity must be 0–100%.".into()));
        }
        let image = if self.alpha == 1. {
            self.paint.clone()
        } else {
            format!(
                "-webkit-cross-fade({},linear-gradient(transparent,transparent),{}%)",
                self.paint,
                ((1. - self.alpha) * 10000.).round() / 100.
            )
        };
        Ok(format!("var({PREFIX}{},{image})", self.id))
    }
    fn from_token(token: &str) -> Option<Self> {
        let inner = token.trim().strip_prefix("var(")?.strip_suffix(')')?;
        let arms = crate::css_ast::split_top_level_commas(inner);
        let [name, fallback] = arms.as_slice() else {
            return None;
        };
        let id = Uuid::parse_str(name.trim().strip_prefix(PREFIX)?).ok()?;
        let fallback = fallback.trim();
        let (paint, alpha) = if let Some(inner) = fallback
            .strip_prefix("-webkit-cross-fade(")
            .and_then(|v| v.strip_suffix(')'))
        {
            let arms = crate::css_ast::split_top_level_commas(inner);
            let [paint, transparent, fade] = arms.as_slice() else {
                return None;
            };
            if transparent.trim() != "linear-gradient(transparent,transparent)" {
                return None;
            }
            (
                paint.trim(),
                ((1. - fade.trim().strip_suffix('%')?.parse::<f64>().ok()? / 100.) * 10000.)
                    .round()
                    / 10000.,
            )
        } else {
            (fallback, 1.)
        };
        (alpha.is_finite() && (0.0..=1.0).contains(&alpha)).then(|| Self {
            id,
            paint: paint.into(),
            alpha,
        })
    }
}

#[derive(Debug, Clone)]
pub struct BackgroundStack {
    images: Vec<String>,
    attributes: BTreeMap<String, Vec<String>>,
}
impl BackgroundStack {
    pub fn overlays(&self) -> Vec<FillOverlay> {
        self.images
            .iter()
            .filter_map(|s| FillOverlay::from_token(s))
            .collect()
    }
    fn base_index(&self) -> Option<(usize, bool, String)> {
        self.images
            .iter()
            .enumerate()
            .find_map(|(i, v)| read_base_marker(v).map(|(gradient, paint)| (i, gradient, paint)))
    }
    fn mark_base(&mut self, id: Uuid) -> Result<()> {
        if self.base_index().is_some() {
            return Ok(());
        }
        // Only a single original gradient is the pre-existing gradient Fill.
        // Mixed authored images remain independent and the Fill is the colour.
        let Some(i) = self
            .images
            .iter()
            .rposition(|s| FillOverlay::from_token(s).is_none())
        else {
            return Err(Error(
                "This fill stack has no base layer. Edit it in Code.".into(),
            ));
        };
        if !self.overlays().is_empty() {
            // Earlier unmarked stacks can only be interpreted reliably when
            // the underlying Fill is unambiguously a colour. Never guess an
            // arbitrary authored gradient is the original editable Fill.
            return Err(Error(
                "This fill stack has no base binding. Edit it in Code.".into(),
            ));
        }
        let lower = self.images[i].trim().to_ascii_lowercase();
        let gradient = self.images.len() == 1
            && (lower.starts_with("linear-gradient(") || lower.starts_with("radial-gradient("));
        self.images[i] = base_marker(&self.images[i], id, gradient);
        Ok(())
    }
    fn read(
        code: &SharedPageCode,
        id: Uuid,
        width: f64,
        geometry: Option<&BrowserLayerContainers>,
    ) -> Result<Self> {
        let unclipped=crate::document_mask::unclipped_background(code,id);
        let code=unclipped.as_ref().unwrap_or(code);
        let lens = CascadeLens::from_shared(code, width);
        let lens = if let Some(g) = geometry {
            lens.with_container_geometry(g)
        } else {
            lens
        };
        let state = CascadeState::Default;
        let decl = lens.get(id, state, "background-image");
        let raw = decl.as_ref().map_or("none", |d| d.raw_value.as_str());
        let resolved = decl.as_ref().map_or("none", |d| d.resolved_value.as_str());
        let images = crate::css_ast::split_top_level_commas(raw)
            .into_iter()
            .map(|s| {
                let s = s.trim();
                if s.eq_ignore_ascii_case("initial") || s.eq_ignore_ascii_case("unset") {
                    "none".into()
                } else {
                    s.to_owned()
                }
            })
            .collect::<Vec<_>>();
        if images.is_empty()
            || images.len() != crate::css_ast::split_top_level_commas(resolved).len()
        {
            return Err(Error(
                "This background uses an indirect image list. Edit it in Code.".into(),
            ));
        }
        // Variables supplying a shorthand/list can alter the number of
        // items or x/y decomposition when edited later. Refuse before writing
        // any of the list, rather than freezing their current expansion.
        for shorthand in ["background", "background-position"] {
            if let Some(bg) = lens.get(id, state, shorthand)
                && crate::authored_geometry::has_css_var_function(&bg.raw_value)
                && !(shorthand == "background"
                    && canonical_colour(&bg.raw_value)
                        .is_some_and(|v| v.starts_with("var(--colour-"))
                    && canonical_colour(&bg.resolved_value).is_some_and(|v| v.starts_with('#')))
            {
                return Err(variable_layer_error());
            }
        }
        // A width/container-dependent image list would be replaced by the
        // current list at every size. A colour-only conditional is independent
        // of the overlay and needs no rewriting. Leave dynamic lists authored.
        let wrapped = crate::page_code::is_wrapped_control_html(&code.html, id);
        if code.combined_css_ast().rules.iter().any(|rule| {
            rule.has_responsive_condition()
                && rule.declarations.iter().any(|d| {
                    matches!(
                        d.property.as_str(),
                        "all" | "background" | "background-image" | "background-position"
                    ) || LAYER_PROPERTIES
                        .iter()
                        .any(|(prop, _, _)| *prop == d.property)
                })
                && rule.selectors.iter().any(|arm| {
                    crate::authored_geometry::scoped_selector_matches_hook(
                        &code.html,
                        &rule.scopes,
                        &arm.base_selector,
                        id,
                        wrapped,
                    )
                })
        }) {
            return Err(Error(
                "This background changes with layout size. Edit its layers in Code.".into(),
            ));
        }
        for image in &images {
            if ["inherit", "revert", "revert-layer"]
                .iter()
                .any(|v| image.eq_ignore_ascii_case(v))
            {
                return Err(Error(
                    "This background has inherited layer settings. Edit it in Code.".into(),
                ));
            }
            if FillOverlay::from_token(image).is_none()
                && read_base_marker(image).is_none()
                && image
                    .trim()
                    .get(..4)
                    .is_some_and(|p| p.eq_ignore_ascii_case("var("))
            {
                return Err(variable_layer_error());
            }
        }
        let mut attributes = BTreeMap::new();
        for (prop, initial, _) in LAYER_PROPERTIES {
            let mut raw = lens
                .get(id, state, prop)
                .map_or(initial.to_owned(), |d| d.raw_value);
            if crate::authored_geometry::has_css_var_function(&raw) {
                return Err(variable_layer_error());
            }
            if raw.trim().eq_ignore_ascii_case("initial")
                || raw.trim().eq_ignore_ascii_case("unset")
            {
                raw = initial.into();
            }
            let values = crate::css_ast::split_top_level_commas(&raw);
            if values.is_empty()
                || ["inherit", "revert", "revert-layer"]
                    .iter()
                    .any(|v| raw.trim().eq_ignore_ascii_case(v))
            {
                return Err(Error(
                    "This background has inherited layer settings. Edit it in Code.".into(),
                ));
            }
            if prop == "background-clip"
                && values.iter().any(|v| v.trim().eq_ignore_ascii_case("text"))
            {
                return Err(Error(
                    "A text-clipped fill cannot be stacked here. Edit it in Code.".into(),
                ));
            }
            attributes.insert(
                prop.into(),
                (0..images.len())
                    .map(|i| values[i % values.len()].trim().to_owned())
                    .collect(),
            );
        }
        Ok(Self { images, attributes })
    }
    fn replace(&mut self, id: Uuid, value: Option<FillOverlay>) -> Result<bool> {
        let found = self
            .images
            .iter()
            .position(|s| FillOverlay::from_token(s).is_some_and(|v| v.id == id));
        match (found, value) {
            (Some(i), Some(value)) => {
                let token = value.token()?;
                if FillOverlay::from_token(&self.images[i]).as_ref() == Some(&value) {
                    return Ok(false);
                }
                self.images[i] = token;
            }
            (Some(i), None) => {
                self.images.remove(i);
                for values in self.attributes.values_mut() {
                    values.remove(i);
                }
            }
            (None, Some(value)) => {
                self.images.insert(0, value.token()?);
                for (prop, _, top) in LAYER_PROPERTIES {
                    self.attributes.get_mut(prop).unwrap().insert(0, top.into());
                }
            }
            (None, None) => return Ok(false),
        }
        Ok(true)
    }
    fn declarations(&self) -> BTreeMap<String, Option<String>> {
        let mut out = BTreeMap::from([("background-image".into(), Some(self.images.join(", ")))]);
        out.extend(
            self.attributes
                .iter()
                .map(|(k, v)| (k.clone(), Some(v.join(", ")))),
        );
        out
    }
}

/// Preserve the stable base Fill binding as well as the other authored
/// images. The binding lives in the actual CSS fallback, including when the
/// last overlay has been removed.
pub(crate) fn merge_base_fill(
    code: &PageCode,
    id: Uuid,
    width: f64,
    changes: &mut BTreeMap<String, Option<String>>,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<()> {
    if (!code.css.contains(PREFIX)
        && !code.css.contains(BASE_COLOUR)
        && !code.css.contains(BASE_GRADIENT))
        || (!changes.contains_key("background") && !changes.contains_key("background-color"))
    {
        return Ok(());
    }
    let shared = SharedPageCode::new(code.clone());
    let lens = CascadeLens::from_shared(&shared, width);
    let lens = if let Some(g) = geometry {
        lens.with_container_geometry(g)
    } else {
        lens
    };
    // Unrelated layers can have unrepresentable backgrounds; do not block
    // their base Fill edits merely because another layer has an overlay.
    if !lens
        .get(id, CascadeState::Default, "background-image")
        .is_some_and(|d| {
            d.raw_value.contains(PREFIX)
                || d.raw_value.contains(BASE_COLOUR)
                || d.raw_value.contains(BASE_GRADIENT)
        })
    {
        return Ok(());
    }
    let mut stack = BackgroundStack::read(&shared, id, width, geometry)?;
    let Some((i, was_gradient, paint)) = stack.base_index() else {
        return Err(Error(
            "This fill stack has no base binding. Edit it in Code.".into(),
        ));
    };
    if changes
        .get("background-clip")
        .is_some_and(|v| v.as_deref() == Some("text"))
    {
        return Err(Error(
            "Remove the fill stack in Code before changing to gradient text.".into(),
        ));
    }
    let gradient_change = changes.remove("background").flatten();
    let colour_change = changes.remove("background-color").flatten();
    let value = gradient_change.or(colour_change);
    let gradient = value
        .as_deref()
        .filter(|v| crate::CssGradient::parse(v).is_some());
    if let Some(gradient) = gradient {
        if was_gradient || paint == "none" {
            stack.images[i] = base_marker(gradient, id, true);
        } else {
            stack.images[i] = paint;
            // The bottom background layer's clipping determines how the
            // colour is painted. Keep the same attribute when adding a base
            // gradient underneath independent authored images.
            stack.images.push(base_marker(gradient, id, true));
            for list in stack.attributes.values_mut() {
                list.push(list[i].clone());
            }
        }
        changes.insert("background-color".into(), Some("transparent".into()));
    } else {
        if was_gradient {
            stack.images[i] = base_marker("none", id, false);
        }
        changes.insert(
            "background-color".into(),
            Some(value.unwrap_or_else(|| "transparent".into())),
        );
    }
    changes.extend(stack.declarations());
    Ok(())
}

/// The marker controls which actual CSS background value belongs to Fill.
/// A batched document reader and the selected-layer geometry reader share
/// this projection, so neither needs to infer a gradient from the stack.
#[derive(Debug, Clone)]
pub(crate) struct BaseFillProjection {
    gradient: Option<String>,
    colour: Option<(String,String)>,
}
impl BaseFillProjection {
    pub(crate) fn from_values(raw_images:&str,resolved_images:&str,colour:Option<(String,String)>)->Option<Self>{
        let layers=crate::css_ast::split_top_level_commas(raw_images);
        let (i,(gradient,paint))=layers.iter().enumerate().find_map(|(i,s)|read_base_marker(s).map(|b|(i,b)))?;
        if gradient{
            let resolved_layers=crate::css_ast::split_top_level_commas(resolved_images);
            let resolved=resolved_layers.get(i).map_or(paint.as_str(),|s|s.trim());
            Some(Self{gradient:Some(crate::CssGradient::parse(resolved).map(|g|g.to_css()).unwrap_or_else(||resolved.to_owned())),colour:None})
        }else{Some(Self{gradient:None,colour})}
    }
    pub(crate) fn apply(&self,style:&mut crate::ElementStyle){
        style.fill=self.gradient.clone();style.references.fill=None;
        if let Some((raw,resolved))=&self.colour{
            let values=BTreeMap::from([("background-color".into(),raw.clone())]);
            crate::authored_geometry::apply_css_style_changes(None,&values,style,None);
            if style.fill.is_none() && style.references.fill.is_none(){
                let values=BTreeMap::from([("background-color".into(),resolved.clone())]);
                crate::authored_geometry::apply_css_style_changes(None,&values,style,None);
            }
        }
    }
}

/// Resolve only the explicitly identified original Fill for the current
/// selection, including live measured container geometry.
pub(crate) fn project_base_fill(lens:&CascadeLens<'_>,id:Uuid,style:&mut crate::ElementStyle){
    let Some(images)=lens.get(id,CascadeState::Default,"background-image")else{return;};
    if !images.raw_value.contains("--desegnos-fill-base-"){return;}
    let colour=lens.get(id,CascadeState::Default,"background-color").map(|d|(d.raw_value,d.resolved_value));
    if let Some(projection)=BaseFillProjection::from_values(&images.raw_value,&images.resolved_value,colour){
        projection.apply(style);
    }
}

pub fn read_overlay_base_gradient(
    code: &SharedPageCode,
    id: Uuid,
    width: f64,
    geometry: Option<&BrowserLayerContainers>,
) -> Option<String> {
    let stack = BackgroundStack::read(code, id, width, geometry).ok()?;
    let (_, gradient, paint) = stack.base_index()?;
    gradient.then_some(paint)
}

pub fn read_fill_overlays(
    code: &SharedPageCode,
    id: Uuid,
    width: f64,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<Vec<FillOverlay>> {
    let lens = CascadeLens::from_shared(code, width);
    let lens = if let Some(g) = geometry {
        lens.with_container_geometry(g)
    } else {
        lens
    };
    Ok(lens
        .get(id, CascadeState::Default, "background-image")
        .map(|d| {
            crate::css_ast::split_top_level_commas(&d.raw_value)
                .iter()
                .filter_map(|s| FillOverlay::from_token(s))
                .collect()
        })
        .unwrap_or_default())
}
pub fn patch_fill_overlay(
    code: &mut PageCode,
    id: Uuid,
    width: f64,
    overlay_id: Uuid,
    value: Option<FillOverlay>,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<bool> {
    let shared = SharedPageCode::new(code.clone());
    let mut stack = BackgroundStack::read(&shared, id, width, geometry)?;
    if value.is_some() {
        stack.mark_base(id)?;
    }
    if !stack.replace(overlay_id, value)? {
        return Ok(false);
    }
    let mut next = code.clone();
    CascadeWriter::apply_inspector_declarations_with_geometry(
        &mut next,
        id,
        width,
        stack.declarations(),
        geometry,
    )?;
    let actual = BackgroundStack::read(&SharedPageCode::new(next.clone()), id, width, geometry)?;
    let same_images = actual.images.len() == stack.images.len()
        && actual
            .images
            .iter()
            .zip(&stack.images)
            .all(|(actual, wanted)| {
                match (
                    FillOverlay::from_token(actual),
                    FillOverlay::from_token(wanted),
                ) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) => match (read_base_marker(actual), read_base_marker(wanted)) {
                        (Some((a, ap)), Some((b, bp))) => a == b && paint_equivalent(&ap, &bp),
                        (None, None) => paint_equivalent(actual, wanted),
                        _ => false,
                    },
                    _ => false,
                }
            });
    if !same_images
        || actual.attributes.iter().any(|(prop, values)| {
            !crate::css_ast::css_values_equivalent(
                prop,
                &values.join(", "),
                &stack.attributes[prop].join(", "),
            )
        })
    {
        return Err(Error(
            "A stronger background rule prevents this overlay. Edit it in Code.".into(),
        ));
    }
    let changed = next != *code;
    *code = next;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(css: &str) -> (PageCode, Uuid, Uuid) {
        let id = Uuid::new_v4();
        let peer = Uuid::new_v4();
        (
            PageCode {
                html: format!(
                    "<div data-d=\"{id}\" class=\"card\"></div><div data-d=\"{peer}\" class=\"card\"></div>"
                ),
                css: css.into(),
                js: String::new(),
            },
            id,
            peer,
        )
    }
    fn style(code: &PageCode, id: Uuid) -> crate::ElementStyle {
        let base = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 0.,
                y: 0.,
                width: 400.,
                height: 240.,
            },
        )
        .style;
        CascadeLens::new(&code.html, &code.css, 1440.).element_style(id, &base)
    }
    #[test]
    fn radial_spotlight_geometry_survives_overlay_and_stop_edits() {
        use lightningcss::traits::Parse;
        use lightningcss::values::gradient::Gradient;
        let (mut code,id,_)=fixture(".card{background-color:#332211}");
        let first=Uuid::new_v4();let second=Uuid::new_v4();
        let inputs=[
            "radial-gradient(circle at 20% 30%, #ff0000 0%, transparent 100%)",
            "radial-gradient(ellipse 35% 25% at right 20px bottom 30px, #0000ff 0%, transparent 100%)",
        ];
        for (overlay,input) in [(first,inputs[0]),(second,inputs[1])]{
            let desired=FillOverlay::new(overlay).with_colour(input).unwrap();
            patch_fill_overlay(&mut code,id,1440.,overlay,Some(desired),None).unwrap();
            let current=read_fill_overlays(&SharedPageCode::new(code.clone()),id,1440.,None).unwrap().remove(0);
            let Gradient::Radial(a)=Gradient::parse_string(input).unwrap()else{panic!("radial")};
            let Gradient::Radial(b)=Gradient::parse_string(&current.paint).unwrap()else{panic!("radial")};
            assert_eq!(a.shape,b.shape);assert_eq!(a.position,b.position);
            let mut panel=crate::CssGradient::parse(&current.paint).unwrap();
            panel.stops[0].color="#123456".into();
            panel.stops[1].position=75.;
            let adjusted=current.with_colour(&panel.to_css()).unwrap();
            patch_fill_overlay(&mut code,id,1440.,overlay,Some(adjusted),None).unwrap();
            let current=read_fill_overlays(&SharedPageCode::new(code.clone()),id,1440.,None).unwrap().remove(0);
            let Gradient::Radial(c)=Gradient::parse_string(&current.paint).unwrap()else{panic!("radial")};
            assert_eq!(a.shape,c.shape);assert_eq!(a.position,c.position);
            assert_eq!(crate::CssGradient::parse(&current.paint).unwrap().stops[1].position,75.);
        }
        assert_eq!(read_fill_overlays(&SharedPageCode::new(code.clone()),id,1440.,None).unwrap().len(),2);
        // Omitted colour stops are distributed only between their nearest
        // explicitly positioned stops, not evenly across the whole gradient.
        let g=crate::CssGradient::parse("linear-gradient(33.125deg, red 10%, green, blue 50%, white)").unwrap();
        assert_eq!(g.stops.iter().map(|s|s.position.round() as u32).collect::<Vec<_>>(),[10,30,50,100]);
        assert!(g.to_css().contains("33.125deg"));
    }

    #[test]
    fn batched_base_projection_matches_selected_read_for_shared_copied_and_overridden_markers(){
        let (mut code,id,peer)=fixture(".card{background:#aabbcc}");
        let overlay=Uuid::new_v4();
        patch_fill_overlay(&mut code,id,1440.,overlay,Some(FillOverlay::new(overlay)),None).unwrap();
        let source=SharedPageCode::new(code.clone());
        let copied=BackgroundStack::read(&source,id,1440.,None).unwrap();
        // A copy's marker fallback keeps the original overlay/base UUID;
        // ownership is the copied hook's winning declaration.
        CascadeWriter::apply_inspector_declarations(&mut code,peer,1440.,copied.declarations()).unwrap();
        let shared=SharedPageCode::new(code.clone());
        let projected=CascadeLens::document_base_fills(&shared,1440.);
        assert_eq!(projected.len(),2);
        for target in [id,peer]{
            let mut actual=crate::empty_element(crate::ElementKind::Box,crate::Rect{x:0.,y:0.,width:100.,height:80.}).style;
            projected[&target].apply(&mut actual);
            assert_eq!(actual.fill,style(&code,target).fill);
            assert_eq!(actual.references.fill,style(&code,target).references.fill);
        }
        // A stronger inline shorthand must win rather than project a stale
        // background-image marker's former Fill.
        code.html=code.html.replace(&format!("data-d=\"{peer}\""),&format!("data-d=\"{peer}\" style=\"background:#cc3311!important\""));
        let projected=CascadeLens::document_base_fills(&SharedPageCode::new(code),1440.);
        assert!(projected.contains_key(&id));
        assert!(!projected.contains_key(&peer));
    }

    #[test]
    fn colour_aliases_commit_and_read_back_without_confusing_asset_or_pin_identity() {
        let (mut code, id, peer) =
            fixture(".card{background-color:#008800;background-image:url(Asset.PNG)}");
        let bottom = Uuid::new_v4();
        let top = Uuid::new_v4();
        for overlay in [
            FillOverlay::new(bottom).with_colour("blue").unwrap(),
            FillOverlay::new(top),
        ] {
            patch_fill_overlay(&mut code, id, 1440., overlay.id, Some(overlay), None).unwrap();
        }
        for (input, expected) in [
            ("#ff0000", "#ff0000"),
            ("rgb(0, 0, 255)", "#0000ff"),
            ("white", "#ffffff"),
            ("#f00", "#ff0000"),
            ("transparent", "#00000000"),
            ("rgba(0, 255, 0, .5)", "#00ff0080"),
        ] {
            let next = FillOverlay::new(top).with_colour(input).unwrap();
            patch_fill_overlay(&mut code, id, 1440., top, Some(next), None).unwrap();
            let shared = SharedPageCode::new(code.clone());
            let overlays = read_fill_overlays(&shared, id, 1440., None).unwrap();
            assert_eq!(overlays.len(), 2);
            assert_eq!(overlays[0].colour().as_deref(), Some(expected), "{input}");
            assert_eq!(overlays[1].id, bottom);
            assert!(
                read_fill_overlays(&shared, peer, 1440., None)
                    .unwrap()
                    .is_empty()
            );
        }
        let gradient = FillOverlay::new(top)
            .with_colour("radial-gradient(circle, black 0%, transparent 100%)")
            .unwrap();
        patch_fill_overlay(&mut code, id, 1440., top, Some(gradient.clone()), None).unwrap();
        assert_eq!(
            read_fill_overlays(&SharedPageCode::new(code.clone()), id, 1440., None).unwrap()[0],
            gradient
        );
        let pin = Uuid::new_v4();
        let pinned = FillOverlay::new(top)
            .with_colour(&format!("var(--colour-{pin})"))
            .unwrap();
        patch_fill_overlay(&mut code, id, 1440., top, Some(pinned.clone()), None).unwrap();
        assert_eq!(
            read_fill_overlays(&SharedPageCode::new(code.clone()), id, 1440., None).unwrap()[0],
            pinned
        );
        assert!(!paint_equivalent("url(Asset.PNG)", "url(asset.png)"));
        assert!(!paint_equivalent(
            "url(data:image/png;base64,AAA)",
            "url(data:image/png;base64,aaa)"
        ));
        assert!(!paint_equivalent(
            "linear-gradient(var(--Paint),var(--Paint))",
            "linear-gradient(var(--paint),var(--paint))"
        ));
    }

    #[test]
    fn base_colour_binding_survives_stacking_edits_and_last_removal() {
        let original = ".card{background-color:#332211;background-image:linear-gradient(135deg,#12345666,#abcdef66),url(Texture.PNG);background-size:cover,contain;background-position:top left,bottom right;background-repeat:no-repeat,repeat-x}";
        let (mut code, id, peer) = fixture(original);
        let overlay = Uuid::new_v4();
        assert_eq!(style(&code, id).fill.as_deref(), Some("#332211"));
        patch_fill_overlay(
            &mut code,
            id,
            1440.,
            overlay,
            Some(FillOverlay::new(overlay)),
            None,
        )
        .unwrap();
        assert_eq!(style(&code, id).fill.as_deref(), Some("#332211"));
        let change = |code: &mut PageCode, property: &str, value: &str| {
            CascadeWriter::apply_inspector_declarations(
                code,
                id,
                1440.,
                BTreeMap::from([(property.into(), Some(value.into()))]),
            )
            .unwrap()
        };
        change(&mut code, "background-color", "#ca8c45");
        assert_eq!(style(&code, id).fill.as_deref(), Some("#ca8c45"));
        assert_eq!(style(&code, peer).fill.as_deref(), Some("#332211"));
        let stack = |code: &PageCode| {
            BackgroundStack::read(&SharedPageCode::new(code.clone()), id, 1440., None).unwrap()
        };
        let layers = stack(&code);
        assert_eq!(layers.images.len(), 3);
        assert!(paint_equivalent(
            &layers.images[1],
            "linear-gradient(135deg,#12345666,#abcdef66)"
        ));
        let (_, gradient, paint) = layers.base_index().unwrap();
        assert!(!gradient);
        assert!(paint_equivalent(&paint, "url(Texture.PNG)"));
        assert!(
            layers.attributes["background-size"]
                .last()
                .unwrap()
                .contains("contain")
        );
        change(
            &mut code,
            "background",
            "linear-gradient(90deg,#111111,#222222)",
        );
        assert_eq!(stack(&code).images.len(), 4);
        assert!(style(&code, id).fill.unwrap().contains("linear-gradient"));
        CascadeWriter::apply_inspector_declarations(
            &mut code,
            id,
            1440.,
            BTreeMap::from([
                ("background".into(), None),
                ("background-color".into(), Some("#123456".into())),
            ]),
        )
        .unwrap();
        assert_eq!(style(&code, id).fill.as_deref(), Some("#123456"));
        patch_fill_overlay(&mut code, id, 1440., overlay, None, None).unwrap();
        assert_eq!(style(&code, id).fill.as_deref(), Some("#123456"));
        change(&mut code, "background-color", "#bbccdd");
        let layers = stack(&code);
        assert_eq!(style(&code, id).fill.as_deref(), Some("#bbccdd"));
        assert!(
            layers
                .images
                .iter()
                .any(|s| paint_equivalent(s, "linear-gradient(135deg,#12345666,#abcdef66)"))
        );
        assert!(
            layers
                .images
                .iter()
                .any(|s| paint_equivalent(s, "url(Texture.PNG)"))
        );
        assert!(code.css.contains(original));
    }

    #[test]
    fn single_original_gradient_is_the_base_and_other_layer_attributes_stay_intact() {
        let (mut code, id, peer) = fixture(
            ".card{background:linear-gradient(135deg,#123456,#abcdef) center / cover no-repeat #332211}",
        );
        let overlay = Uuid::new_v4();
        let initial = style(&code, id).fill;
        assert!(initial.as_deref().unwrap().contains("linear-gradient"));
        patch_fill_overlay(
            &mut code,
            id,
            1440.,
            overlay,
            Some(FillOverlay::new(overlay)),
            None,
        )
        .unwrap();
        assert_eq!(style(&code, id).fill, initial);
        CascadeWriter::apply_inspector_declarations(
            &mut code,
            id,
            1440.,
            BTreeMap::from([(
                "background".into(),
                Some("radial-gradient(circle,#abcdef,#123456)".into()),
            )]),
        )
        .unwrap();
        assert!(style(&code, id).fill.unwrap().contains("radial-gradient"));
        assert_eq!(style(&code, peer).fill, initial);
        patch_fill_overlay(&mut code, id, 1440., overlay, None, None).unwrap();
        assert!(style(&code, id).fill.unwrap().contains("radial-gradient"));
        CascadeWriter::apply_inspector_declarations(
            &mut code,
            id,
            1440.,
            BTreeMap::from([
                ("background".into(), None),
                ("background-color".into(), Some("#123456".into())),
            ]),
        )
        .unwrap();
        assert_eq!(style(&code, id).fill.as_deref(), Some("#123456"));
        assert_eq!(style(&code, peer).fill, initial);
    }

    #[test]
    fn variable_layer_shorthand_and_list_refusal_is_atomic() {
        for css in [
            ".card{--pos:left,right;background-image:url(a.png),url(b.png);background-position:var(--pos)}",
            ".card{--pos:left,right;background-image:url(a.png),url(b.png);background-position:VAR(--pos)}",
            ".card{--size:30px,40px;background-image:url(a.png),url(b.png);background-size:var(--size)}",
            ".card{--bg:url(a.png) left / cover no-repeat;background:var(--bg)}",
            ".card{--image:url(a.png);background-image:var(--image)}",
            ".card{background-image:url(a.png)}@media(max-width:900px){.card{background-image:url(b.png)}}",
            ".card{background-image:url(a.png)}@container (min-width:500px){.card{background-position:right}}",
        ] {
            let (mut code, id, _) = fixture(css);
            let prior = code.clone();
            let overlay = Uuid::new_v4();
            let result = patch_fill_overlay(
                &mut code,
                id,
                1440.,
                overlay,
                Some(FillOverlay::new(overlay)),
                None,
            );
            assert!(result.is_err(), "{css}: {result:?}");
            assert_eq!(code, prior);
        }
        let (mut code, id, peer) = fixture(
            ".card{--paint:#332211;background-color:var(--paint);background-image:url(a.png)}",
        );
        let overlay = Uuid::new_v4();
        patch_fill_overlay(
            &mut code,
            id,
            1440.,
            overlay,
            Some(FillOverlay::new(overlay)),
            None,
        )
        .unwrap();
        code.css = code.css.replace("--paint:#332211", "--paint:#ccddaa");
        assert_eq!(style(&code, id).fill.as_deref(), Some("#ccddaa"));
        assert_eq!(style(&code, peer).fill.as_deref(), Some("#ccddaa"));
    }
    #[test]
    fn pinned_base_and_colour_only_responsive_declarations_stay_linked() {
        let pin = Uuid::new_v4();
        let css =
            format!(":root{{--colour-{pin}:#332211}} .card{{background:var(--colour-{pin})}}");
        let (mut code, id, _) = fixture(&css);
        let overlay = Uuid::new_v4();
        patch_fill_overlay(
            &mut code,
            id,
            1440.,
            overlay,
            Some(FillOverlay::new(overlay)),
            None,
        )
        .unwrap();
        assert_eq!(style(&code, id).references.fill, Some(pin));
        let (mut code, id, peer) = fixture(
            ".card{background-color:#112233;background-image:url(a.png)}@media(max-width:900px){.card{background-color:#ccddaa}}",
        );
        patch_fill_overlay(
            &mut code,
            id,
            1440.,
            overlay,
            Some(FillOverlay::new(overlay)),
            None,
        )
        .unwrap();
        for width in [800., 1440.] {
            let lens = CascadeLens::new(&code.html, &code.css, width);
            assert_eq!(
                lens.get(id, CascadeState::Default, "background-color")
                    .unwrap()
                    .resolved_value,
                lens.get(peer, CascadeState::Default, "background-color")
                    .unwrap()
                    .resolved_value
            );
            assert_eq!(
                read_fill_overlays(&SharedPageCode::new(code.clone()), id, width, None)
                    .unwrap()
                    .len(),
                1
            );
        }
    }

    #[test]
    fn stack_preserves_base_and_independent_rows() {
        let id = Uuid::new_v4();
        let peer = Uuid::new_v4();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let mut code = PageCode {
            html: format!(
                "<div data-d=\"{id}\" class=\"card\"></div><div data-d=\"{peer}\" class=\"card\"></div>"
            ),
            css: ".card{background:url(\"hero.png\") center / contain no-repeat #334455}".into(),
            js: String::new(),
        };
        let read = |code: &PageCode, id| {
            read_fill_overlays(&SharedPageCode::new(code.clone()), id, 1440., None).unwrap()
        };
        let first = FillOverlay::new(a).with_colour("#ee3311").unwrap();
        let second = FillOverlay::new(b)
            .with_colour("radial-gradient(circle, #fff 0%, #0000 100%)")
            .unwrap();
        assert!(patch_fill_overlay(&mut code, id, 1440., a, Some(first.clone()), None).unwrap());
        assert!(patch_fill_overlay(&mut code, id, 1440., b, Some(second.clone()), None).unwrap());
        assert_eq!(read(&code, id), [second.clone(), first.clone()]);
        assert!(read(&code, peer).is_empty());
        let lens = CascadeLens::new(&code.html, &code.css, 1440.);
        let state = CascadeState::Default;
        assert!(
            lens.get(id, state, "background-size")
                .unwrap()
                .raw_value
                .ends_with("contain")
        );
        let positions = |axis| lens.get(id, state, axis).unwrap().raw_value;
        for axis in ["background-position-x", "background-position-y"] {
            assert!(
                positions(axis).ends_with("center") || positions(axis).ends_with("50%"),
                "{axis}: {}",
                positions(axis)
            );
        }
        assert!(
            lens.get(id, state, "background-image")
                .unwrap()
                .raw_value
                .contains("hero.png")
        );
        assert!(patch_fill_overlay(&mut code, id, 1440., b, None, None).unwrap());
        assert_eq!(read(&code, id), [first.clone()]);
        CascadeWriter::apply_inspector_declarations(
            &mut code,
            id,
            1440.,
            BTreeMap::from([("background-color".into(), Some("#008800".into()))]),
        )
        .unwrap();
        assert_eq!(read(&code, id), [first.clone()]);
        assert!(code.css.contains("hero.png"));
        CascadeWriter::apply_inspector_declarations(
            &mut code,
            id,
            1440.,
            BTreeMap::from([(
                "background".into(),
                Some("linear-gradient(180deg,#112233 0%,#445566 100%)".into()),
            )]),
        )
        .unwrap();
        assert_eq!(read(&code, id), [first.clone()]);
        assert!(
            read_overlay_base_gradient(&SharedPageCode::new(code.clone()), id, 1440., None)
                .is_some()
        );
        let mut image = first.with_image("data:image/png;base64,TEST").unwrap();
        image.alpha = 0.5;
        patch_fill_overlay(&mut code, id, 1440., a, Some(image.clone()), None).unwrap();
        assert_eq!(read(&code, id), [image]);
        patch_fill_overlay(&mut code, id, 1440., a, None, None).unwrap();
        assert!(read(&code, id).is_empty());
        assert!(code.css.contains("hero.png"));
    }
}
