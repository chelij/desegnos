use crate::{
    BrowserLayerContainers, CascadeLens, CascadeState, CascadeWriter, Error, PageCode, Result,
    SharedPageCode,
};
use std::collections::BTreeMap;
use uuid::Uuid;

const PREFIX: &str = "--desegnos-fill-overlay-";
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
    resolved_images: Vec<String>,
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
            return Err(Error(
                "This fill stack has no base binding. Edit it in Code.".into(),
            ));
        }
        let raw_base = self.images[i].trim();
        let resolved_base = self
            .resolved_images
            .get(i)
            .map(String::as_str)
            .unwrap_or(raw_base);
        let is_dot_pattern = crate::elements::is_css_dot_pattern(raw_base)
            || crate::elements::is_css_dot_pattern(resolved_base);
        let lower = raw_base.to_ascii_lowercase();
        let gradient = self.images.len() == 1
            && !is_dot_pattern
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
        Self::read_with_styles(code, None, id, width, geometry)
    }

    fn read_with_styles(
        code: &SharedPageCode,
        styles: Option<&crate::ProjectStyles>,
        id: Uuid,
        width: f64,
        geometry: Option<&BrowserLayerContainers>,
    ) -> Result<Self> {
        let unclipped=crate::document_mask::unclipped_background(code,id);
        let code=unclipped.as_ref().unwrap_or(code);
        let mut lens = CascadeLens::from_shared(code, width);
        if let Some(styles) = styles {
            lens = lens.with_project_styles(styles);
        }
        let lens = if let Some(g) = geometry {
            lens.with_container_geometry(g)
        } else {
            lens
        };
        let state = CascadeState::Default;
        if code.has_container_queries() && geometry.is_none() {
            let has_container_bg = code.css_ast().rules.iter().any(|rule| {
                rule.has_container_query()
                    && rule.declarations.iter().any(|d| d.property == "background" || d.property.starts_with("background-"))
            });
            if has_container_bg {
                return Err(Error(
                    "Wait for the container layout to finish measuring before stacking fills.".into(),
                ));
            }
        }
        let bg_shorthand_var = lens
            .get(id, state, "background")
            .filter(|d| crate::authored_geometry::has_css_var_function(&d.raw_value));
        let decl = lens.get(id, state, "background-image");
        let raw_img = decl.as_ref().map_or("none", |d| d.raw_value.as_str());
        let resolved_img = decl.as_ref().map_or("none", |d| d.resolved_value.as_str());
        let raw_is_bg_shorthand_var = bg_shorthand_var
            .as_ref()
            .is_some_and(|bg| bg.raw_value.trim() == raw_img.trim());
        if (raw_is_bg_shorthand_var && crate::authored_geometry::has_css_var_function(resolved_img))
            || (bg_shorthand_var.as_ref().is_some_and(|bg| {
                crate::authored_geometry::has_css_var_function(&bg.resolved_value)
            }) && decl.is_none())
        {
            return Err(Error(
                "This background uses an unresolved shorthand variable. Edit it in Code.".into(),
            ));
        }
        let effective_img = if raw_is_bg_shorthand_var {
            resolved_img
        } else {
            raw_img
        };
        let images = crate::css_ast::split_top_level_commas(effective_img)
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
        if images.is_empty() {
            return Err(Error(
                "This background uses an unsupported image list. Edit it in Code.".into(),
            ));
        }
        let resolved_images: Vec<String> = crate::css_ast::split_top_level_commas(resolved_img)
            .into_iter()
            .map(|s| s.trim().to_owned())
            .collect();
        let resolved_count = resolved_images.len().max(images.len());
        for image in &images {
            if ["inherit", "revert", "revert-layer"]
                .iter()
                .any(|v| image.eq_ignore_ascii_case(v))
            {
                return Err(Error(
                    "This background has inherited layer settings. Edit it in Code.".into(),
                ));
            }
        }
        let bg_pos_var = lens
            .get(id, state, "background-position")
            .filter(|d| {
                crate::authored_geometry::has_css_var_function(&d.raw_value)
                    && !bg_shorthand_var
                        .as_ref()
                        .is_some_and(|bg| bg.raw_value.trim() == d.raw_value.trim())
            });
        let mut attributes = BTreeMap::new();
        if let Some(pos_decl) = bg_pos_var.as_ref() {
            let raw_attr = pos_decl.raw_value.trim();
            let resolved_attr = pos_decl.resolved_value.trim();
            if crate::authored_geometry::has_css_var_function(resolved_attr) && resolved_count > 1 {
                return Err(Error(
                    "This background uses an unresolved multi-layer position variable. Edit it in Code.".into(),
                ));
            }
            let values = crate::css_ast::split_top_level_commas(raw_attr);
            let resolved_values = crate::css_ast::split_top_level_commas(resolved_attr);
            let out = if resolved_values.len() == resolved_count {
                values.into_iter().map(|s| s.trim().to_owned()).collect()
            } else if values.len() == 1 && resolved_values.len() == 1 {
                vec![raw_attr.to_owned(); resolved_count]
            } else {
                (0..resolved_count)
                    .map(|i| resolved_values[i % resolved_values.len()].trim().to_owned())
                    .collect()
            };
            attributes.insert("background-position".into(), out);
        }
        for (prop, initial, _) in LAYER_PROPERTIES {
            if bg_pos_var.is_some() && matches!(prop, "background-position-x" | "background-position-y") {
                continue;
            }
            let attr_decl = lens.get(id, state, prop);
            let mut raw_attr = attr_decl
                .as_ref()
                .map_or(initial.to_owned(), |d| d.raw_value.clone());
            let resolved_attr = attr_decl
                .as_ref()
                .map_or(initial.to_owned(), |d| d.resolved_value.clone());
            let from_bg_shorthand_var = bg_shorthand_var
                .as_ref()
                .is_some_and(|bg| bg.raw_value.trim() == raw_attr.trim());
            if from_bg_shorthand_var {
                raw_attr = resolved_attr.clone();
            }
            if raw_attr.trim().eq_ignore_ascii_case("initial")
                || raw_attr.trim().eq_ignore_ascii_case("unset")
            {
                raw_attr = initial.into();
            }
            let values = crate::css_ast::split_top_level_commas(&raw_attr);
            if values.is_empty()
                || ["inherit", "revert", "revert-layer"]
                    .iter()
                    .any(|v| raw_attr.trim().eq_ignore_ascii_case(v))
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
            let out = if crate::authored_geometry::has_css_var_function(&raw_attr) {
                let resolved_values = crate::css_ast::split_top_level_commas(&resolved_attr);
                if values.len() == resolved_count && resolved_values.len() == resolved_count {
                    values.into_iter().map(|s| s.trim().to_owned()).collect()
                } else if crate::authored_geometry::has_css_var_function(&resolved_attr) && resolved_count > 1 {
                    return Err(Error(
                        "This background uses an unresolved multi-layer variable. Edit it in Code.".into(),
                    ));
                } else if resolved_values.len() == resolved_count {
                    values.into_iter().map(|s| s.trim().to_owned()).collect()
                } else if values.len() == 1 && resolved_values.len() == 1 {
                    vec![raw_attr.trim().to_owned(); resolved_count]
                } else {
                    (0..resolved_count)
                        .map(|i| resolved_values[i % resolved_values.len()].trim().to_owned())
                        .collect()
                }
            } else {
                (0..resolved_count)
                    .map(|i| values[i % values.len()].trim().to_owned())
                    .collect()
            };
            attributes.insert(prop.into(), out);
        }
        Ok(Self {
            images,
            resolved_images,
            attributes,
        })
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
                self.images[i] = token.clone();
                if i < self.resolved_images.len() {
                    self.resolved_images[i] = token;
                }
            }
            (Some(i), None) => {
                self.images.remove(i);
                if i < self.resolved_images.len() {
                    self.resolved_images.remove(i);
                }
                for values in self.attributes.values_mut() {
                    if i < values.len() {
                        values.remove(i);
                    }
                }
            }
            (None, Some(value)) => {
                let token = value.token()?;
                self.images.insert(0, token.clone());
                self.resolved_images.insert(0, token);
                for (prop, values) in self.attributes.iter_mut() {
                    let top = if prop == "background-position" {
                        "center"
                    } else {
                        LAYER_PROPERTIES
                            .iter()
                            .find_map(|(k, _, t)| (*k == prop.as_str()).then_some(*t))
                            .unwrap_or("auto")
                    };
                    values.insert(0, top.into());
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

pub(crate) fn merge_base_fill(
    code: &mut PageCode,
    id: Uuid,
    width: f64,
    changes: &mut BTreeMap<String, Option<String>>,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<()> {
    if !changes.contains_key("background")
        && !changes.contains_key("background-color")
        && !changes.contains_key("background-image")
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
    let bg_shorthand_var = lens
        .get(id, CascadeState::Default, "background")
        .filter(|d| crate::authored_geometry::has_css_var_function(&d.raw_value));
    let bg_img_decl = lens.get(id, CascadeState::Default, "background-image");
    let has_managed_stack = bg_img_decl.as_ref().is_some_and(|d| {
        d.raw_value.contains(PREFIX)
            || d.raw_value.contains(BASE_COLOUR)
            || d.raw_value.contains(BASE_GRADIENT)
    });
    let has_pseudo_overlay = find_pseudo_overlay_span(&code.css, id).is_some();
    let has_dot_pattern = bg_img_decl.as_ref().is_some_and(|d| {
        crate::elements::is_css_dot_pattern(&d.raw_value)
            || crate::elements::is_css_dot_pattern(&d.resolved_value)
    }) || bg_shorthand_var
        .as_ref()
        .is_some_and(|d| crate::elements::is_css_dot_pattern(&d.resolved_value));
    let raw_is_bg_shorthand_var = bg_shorthand_var.as_ref().is_some_and(|bg| {
        let lower = bg.resolved_value.to_ascii_lowercase();
        let is_compound = has_dot_pattern
            || has_pseudo_overlay
            || lower.contains("gradient(")
            || lower.contains("url(")
            || lower.contains(',');
        is_compound
            && bg_img_decl
                .as_ref()
                .is_none_or(|d| bg.raw_value.trim() == d.raw_value.trim() || bg.origin == d.origin)
    });
    if !has_managed_stack && !has_dot_pattern && !raw_is_bg_shorthand_var {
        return Ok(());
    }
    let raw_bg_grad = changes
        .get("background")
        .and_then(|v| v.as_deref())
        .or_else(|| changes.get("background-image").and_then(|v| v.as_deref()))
        .filter(|v| {
            !v.eq_ignore_ascii_case("none")
                && !crate::elements::is_css_dot_pattern(v)
                && !v.contains(PREFIX)
                && !v.contains(BASE_COLOUR)
                && !v.contains(BASE_GRADIENT)
                && crate::CssGradient::parse(v).is_some()
        })
        .map(str::to_owned);
    if !has_managed_stack && raw_bg_grad.is_none() {
        if changes
            .get("background-image")
            .is_some_and(|v| v.as_deref().is_none_or(|s| s.trim().eq_ignore_ascii_case("none")))
        {
            changes.remove("background-image");
        }
        return Ok(());
    }
    if raw_bg_grad.is_some() {
        let has_multi_layer_token = [
            "background-image",
            "background-size",
            "background-position",
            "background-position-x",
            "background-position-y",
            "background-repeat",
            "background-clip",
            "background-origin",
            "background-attachment",
        ]
        .iter()
        .any(|prop| {
            lens.get(id, CascadeState::Default, prop).is_some_and(|d| {
                crate::authored_geometry::has_css_var_function(&d.raw_value)
                    && crate::css_ast::split_top_level_commas(&d.raw_value).len()
                        != crate::css_ast::split_top_level_commas(&d.resolved_value).len()
            })
        });
        if raw_is_bg_shorthand_var || has_multi_layer_token {
            return Err(Error(
                "This background comes from a CSS variable shorthand or multi-layer token. Edit that variable or layer in Code so linked tokens stay live.".into(),
            ));
        }
    }
    let mut stack = BackgroundStack::read(&shared, id, width, geometry)?;
    let Some((i, raw_was_gradient, paint)) = stack.base_index().or_else(|| {
        (!has_managed_stack && !stack.images.is_empty()).then(|| {
            let last = stack.images.len() - 1;
            (last, false, stack.images[last].clone())
        })
    }) else {
        return Err(Error(
            "This fill stack has no base binding. Edit it in Code.".into(),
        ));
    };
    let resolved_paint = stack
        .resolved_images
        .get(i)
        .map(String::as_str)
        .unwrap_or(&paint);
    let paint_is_dot = crate::elements::is_css_dot_pattern(&paint)
        || crate::elements::is_css_dot_pattern(resolved_paint);
    let was_gradient = raw_was_gradient && !paint_is_dot;
    if changes
        .get("background-clip")
        .is_some_and(|v| v.as_deref() == Some("text"))
    {
        return Err(Error(
            "Remove the fill stack in Code before changing to gradient text.".into(),
        ));
    }
    let bg_img_gradient = changes
        .get("background-image")
        .and_then(|v| v.as_deref())
        .filter(|v| {
            !v.eq_ignore_ascii_case("none")
                && !crate::elements::is_css_dot_pattern(v)
                && !v.contains(PREFIX)
                && !v.contains(BASE_COLOUR)
                && !v.contains(BASE_GRADIENT)
                && crate::CssGradient::parse(v).is_some()
        })
        .map(str::to_owned);
    if bg_img_gradient.is_some()
        || changes
            .get("background-image")
            .is_some_and(|v| v.as_deref().is_none_or(|s| s.trim().eq_ignore_ascii_case("none")))
    {
        changes.remove("background-image");
    }
    let gradient_change = changes.remove("background").flatten().or(bg_img_gradient);
    let colour_change = changes.remove("background-color").flatten();
    let value = gradient_change.or(colour_change);
    let gradient = value
        .as_deref()
        .filter(|v| crate::CssGradient::parse(v).is_some() && !crate::elements::is_css_dot_pattern(v))
        .map(str::to_owned);
    let is_gradient = gradient.is_some();
    if let Some(gradient) = gradient.as_deref() {
        if was_gradient || paint == "none" {
            stack.images[i] = base_marker(gradient, id, true);
        } else {
            stack.images[i] = paint;
            stack.images.push(base_marker(gradient, id, true));
            for (attr, list) in stack.attributes.iter_mut() {
                let next_val = match attr.as_str() {
                    "background-size" => "100% 100%".to_owned(),
                    "background-position" => "0% 0%".to_owned(),
                    "background-repeat" => "no-repeat".to_owned(),
                    _ => list.get(i).or_else(|| list.last()).cloned().unwrap_or_default(),
                };
                list.push(next_val);
            }
        }
        changes.insert("background-color".into(), Some("transparent".into()));
    } else {
        if was_gradient {
            stack.images[i] = base_marker("none", id, false);
        } else if raw_was_gradient && paint_is_dot {
            stack.images[i] = base_marker(&paint, id, false);
        }
        changes.insert(
            "background-color".into(),
            Some(value.unwrap_or_else(|| "transparent".into())),
        );
    }
    if find_inline_stack_span(&code.css, id).is_some() || (!has_managed_stack && is_gradient) {
        write_inline_stack_block(code, None, id, width, &stack, geometry)?;
    } else {
        changes.extend(stack.declarations());
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct BaseFillProjection {
    gradient: Option<String>,
    colour: Option<(String,String)>,
}
impl BaseFillProjection {
    pub(crate) fn from_values(raw_images:&str,resolved_images:&str,colour:Option<(String,String)>)->Option<Self>{
        let layers=crate::css_ast::split_top_level_commas(raw_images);
        let (i,(gradient,paint))=layers.iter().enumerate().find_map(|(i,s)|read_base_marker(s).map(|b|(i,b)))?;
        let resolved_layers=crate::css_ast::split_top_level_commas(resolved_images);
        let resolved=resolved_layers.get(i).map_or(paint.as_str(),|s|s.trim());
        let is_dot = crate::elements::is_css_dot_pattern(&paint)
            || crate::elements::is_css_dot_pattern(resolved);
        if gradient && !is_dot {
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
    read_fill_overlays_with_styles(code, None, id, width, geometry)
}

pub fn read_fill_overlays_for_project(
    project: &crate::Project,
    code: &SharedPageCode,
    id: Uuid,
    width: f64,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<Vec<FillOverlay>> {
    read_fill_overlays_with_styles(code, Some(&project.styles), id, width, geometry)
}

const PSEUDO_OVERLAY_START_PREFIX: &str = "/* desegnos-fill-overlay:";
const PSEUDO_OVERLAY_END_PREFIX: &str = "/* end desegnos-fill-overlay:";
const INLINE_STACK_START_PREFIX: &str = "/* desegnos-fill-stack:";
const INLINE_STACK_END_PREFIX: &str = "/* end desegnos-fill-stack:";

fn pseudo_overlay_markers(id: Uuid) -> (String, String) {
    (
        format!("{PSEUDO_OVERLAY_START_PREFIX}{id} */"),
        format!("{PSEUDO_OVERLAY_END_PREFIX}{id} */"),
    )
}

fn inline_stack_markers(id: Uuid) -> (String, String) {
    (
        format!("{INLINE_STACK_START_PREFIX}{id} */"),
        format!("{INLINE_STACK_END_PREFIX}{id} */"),
    )
}

fn find_marked_span(css: &str, start_marker: &str, end_marker: &str) -> Option<std::ops::Range<usize>> {
    let start = css.find(start_marker)?;
    let end_pos = css[start..].find(end_marker)? + start + end_marker.len();
    let end = if css[end_pos..].starts_with('\n') {
        end_pos + 1
    } else {
        end_pos
    };
    let start = if start > 0 && css.as_bytes()[start - 1] == b'\n' && end == css.len() {
        start - 1
    } else {
        start
    };
    Some(start..end)
}

fn find_pseudo_overlay_span(css: &str, id: Uuid) -> Option<std::ops::Range<usize>> {
    let (start_marker, end_marker) = pseudo_overlay_markers(id);
    find_marked_span(css, &start_marker, &end_marker)
}

pub(crate) fn find_inline_stack_span(css: &str, id: Uuid) -> Option<std::ops::Range<usize>> {
    let (start_marker, end_marker) = inline_stack_markers(id);
    find_marked_span(css, &start_marker, &end_marker)
}

fn read_pseudo_overlays(css: &str, id: Uuid) -> Option<Vec<FillOverlay>> {
    let span = find_pseudo_overlay_span(css, id)?;
    let block = &css[span];
    let raw_images = crate::page_code::scan_blocks(block)
        .into_iter()
        .rev()
        .find_map(|b| {
            crate::page_code::parse_declarations(&block[b.body_start..b.body_end])
                .into_iter()
                .rev()
                .find(|(k, _)| k.eq_ignore_ascii_case("background-image"))
                .map(|(_, v)| v)
        })?;
    Some(
        crate::css_ast::split_top_level_commas(raw_images.trim())
            .into_iter()
            .filter_map(|s| FillOverlay::from_token(s.trim()))
            .collect(),
    )
}

fn strip_pseudo_overlay(css: &str, id: Uuid) -> String {
    let Some(span) = find_pseudo_overlay_span(css, id) else {
        return css.to_owned();
    };
    let mut out = String::with_capacity(css.len() - (span.end - span.start));
    out.push_str(&css[..span.start]);
    out.push_str(&css[span.end..]);
    out
}

fn strip_inline_stack(css: &str, id: Uuid) -> String {
    let Some(span) = find_inline_stack_span(css, id) else {
        return css.to_owned();
    };
    let mut out = String::with_capacity(css.len() - (span.end - span.start));
    out.push_str(&css[..span.start]);
    out.push_str(&css[span.end..]);
    out
}

pub(crate) fn extract_fill_overlay_blocks_for_copy(
    css: &str,
    ids: &std::collections::BTreeSet<Uuid>,
) -> Vec<String> {
    let mut blocks = Vec::new();
    for &id in ids {
        if let Some(span) = find_pseudo_overlay_span(css, id) {
            let block = css[span].trim();
            if !block.is_empty() {
                blocks.push(block.to_owned());
            }
        }
        if let Some(span) = find_inline_stack_span(css, id) {
            let block = css[span].trim();
            if !block.is_empty() {
                blocks.push(block.to_owned());
            }
        }
    }
    blocks
}

pub(crate) fn strip_fill_overlay_blocks_for_copy(
    css: &str,
    ids: &std::collections::BTreeSet<Uuid>,
) -> String {
    let mut out = css.to_owned();
    for &id in ids {
        out = strip_pseudo_overlay(&out, id);
        out = strip_inline_stack(&out, id);
    }
    out
}

pub(crate) fn remap_fill_overlay_block(
    block: &str,
    uuid_map: &BTreeMap<Uuid, Uuid>,
) -> Option<String> {
    let trimmed = block.trim();
    if !trimmed.starts_with(PSEUDO_OVERLAY_START_PREFIX)
        && !trimmed.starts_with(INLINE_STACK_START_PREFIX)
    {
        return None;
    }
    let mut out = trimmed.to_owned();
    for (old, new) in uuid_map {
        out = out.replace(&old.to_string(), &new.to_string());
    }
    Some(out)
}

pub(crate) fn try_patch_inline_stack_background_image(
    code: &mut PageCode,
    styles: Option<&crate::ProjectStyles>,
    id: Uuid,
    width: f64,
    next_background_image: &str,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<bool> {
    if find_inline_stack_span(&code.css, id).is_none() {
        return Ok(false);
    }
    let shared = SharedPageCode::new(code.clone());
    let mut stack = BackgroundStack::read_with_styles(&shared, styles, id, width, geometry)?;
    let next_images: Vec<String> = crate::css_ast::split_top_level_commas(next_background_image)
        .into_iter()
        .map(|s| s.trim().to_owned())
        .collect();
    if next_images.len() != stack.images.len() {
        return Ok(false);
    }
    stack.images = next_images;
    write_inline_stack_block(code, styles, id, width, &stack, geometry)?;
    Ok(true)
}

fn is_replaced_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "input"
            | "select"
            | "textarea"
            | "img"
            | "video"
            | "audio"
            | "canvas"
            | "iframe"
            | "object"
            | "embed"
            | "svg"
            | "br"
            | "hr"
    )
}

fn resolve_visual_host_node<'a>(
    doc: &'a dom_query::Document,
    id: Uuid,
    wrapped: bool,
) -> Option<(dom_query::NodeRef<'a>, String)> {
    let sel = if wrapped {
        format!(
            r#"[data-d="{id}"] > button:only-child, [data-d="{id}"] > a:only-child, [data-d="{id}"] > input:only-child, [data-d="{id}"] > select:only-child, [data-d="{id}"] > textarea:only-child, [data-desegnos-id="{id}"] > button:only-child, [data-desegnos-id="{id}"] > a:only-child, [data-desegnos-id="{id}"] > input:only-child, [data-desegnos-id="{id}"] > select:only-child, [data-desegnos-id="{id}"] > textarea:only-child"#
        )
    } else {
        format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#)
    };
    let nodes = doc.select(&sel);
    let node = *nodes.nodes().first()?;
    let tag = node
        .node_name()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    Some((node, tag))
}

fn combined_authored_css(code: &SharedPageCode) -> String {
    let mut out = strip_all_pseudo_overlays(&code.css);
    if let Some(inline_css) = crate::authored_geometry::inline_style_css(&code.html) {
        out.push('\n');
        out.push_str(&inline_css);
    }
    out
}

fn strip_pseudo_for_collision_match(selector: &str) -> String {
    let mut s = selector.to_owned();
    for tok in [
        "::before",
        ":before",
        "::after",
        ":after",
        "::marker",
        ":focus-within",
        ":focus-visible",
        ":hover",
        ":focus",
        ":active",
        ":disabled",
        ":checked",
        ":visited",
        ":target",
    ] {
        loop {
            let lower = s.to_ascii_lowercase();
            let Some(pos) = lower.find(tok) else { break };
            s.replace_range(pos..pos + tok.len(), "");
        }
    }
    s.trim().to_owned()
}

fn strip_all_pseudo_overlays(css: &str) -> String {
    let mut out = css.to_owned();
    for (start_prefix, end_prefix) in [
        (PSEUDO_OVERLAY_START_PREFIX, PSEUDO_OVERLAY_END_PREFIX),
        (INLINE_STACK_START_PREFIX, INLINE_STACK_END_PREFIX),
    ] {
        while let Some(start) = out.find(start_prefix) {
            let Some(end_rel) = out[start..].find(end_prefix) else {
                break;
            };
            let end_prefix_pos = start + end_rel;
            let Some(close_rel) = out[end_prefix_pos..].find("*/") else {
                break;
            };
            let mut end = end_prefix_pos + close_rel + 2;
            if out[end..].starts_with('\n') {
                end += 1;
            }
            out.replace_range(start..end, "");
        }
    }
    out
}

fn has_authored_before_pseudo(code: &SharedPageCode, id: Uuid, wrapped: bool) -> bool {
    let doc = crate::page_code::cached_dom_for_html(code.html.as_str());
    let Some((target, _)) = resolve_visual_host_node(&doc, id, wrapped) else {
        return false;
    };
    let stripped_shared = SharedPageCode::new(PageCode {
        html: code.html.clone(),
        css: combined_authored_css(code),
        js: String::new(),
    });
    stripped_shared.css_ast().rules.iter().any(|rule| {
        rule.selectors.iter().any(|arm| {
            let full_lower = arm.full_selector.to_ascii_lowercase();
            if !full_lower.contains("::before") && !full_lower.contains(":before") {
                return false;
            }
            let cleaned = strip_pseudo_for_collision_match(&arm.full_selector);
            if cleaned.is_empty() {
                return true;
            }
            match dom_query::Matcher::new(&cleaned) {
                Ok(matcher) => doc.select_matcher(&matcher).nodes().iter().any(|n| n.id == target.id),
                Err(_) => true,
            }
        })
    })
}

fn has_potentially_absolute_descendant_or_pseudo(
    code: &SharedPageCode,
    id: Uuid,
    wrapped: bool,
) -> bool {
    let doc = crate::page_code::cached_dom_for_html(code.html.as_str());
    let Some((target, _)) = resolve_visual_host_node(&doc, id, wrapped) else {
        return false;
    };
    let descendant_ids: std::collections::HashSet<_> = target
        .descendants_it()
        .filter(|n| n.is_element() && n.id != target.id)
        .map(|n| n.id)
        .collect();
    for node in target.descendants_it().filter(|n| n.is_element() && n.id != target.id) {
        if let Some(style_attr) = node.attr("style") {
            let lower = style_attr.to_ascii_lowercase();
            if lower.contains("position")
                && (lower.contains("absolute") || lower.contains("var("))
            {
                return true;
            }
        }
    }
    let stripped_shared = SharedPageCode::new(PageCode {
        html: code.html.clone(),
        css: combined_authored_css(code),
        js: String::new(),
    });
    for rule in &stripped_shared.css_ast().rules {
        let sets_absolute = rule.declarations.iter().any(|d| {
            d.property.eq_ignore_ascii_case("position") && {
                let v = d.value.trim().to_ascii_lowercase();
                v.contains("absolute") || v.contains("var(")
            }
        });
        if !sets_absolute {
            continue;
        }
        for arm in &rule.selectors {
            let full_lower = arm.full_selector.to_ascii_lowercase();
            let is_pseudo = full_lower.contains("::before")
                || full_lower.contains(":before")
                || full_lower.contains("::after")
                || full_lower.contains(":after");
            let cleaned = strip_pseudo_for_collision_match(&arm.full_selector);
            if cleaned.is_empty() {
                if is_pseudo || !descendant_ids.is_empty() {
                    return true;
                }
                continue;
            }
            match dom_query::Matcher::new(&cleaned) {
                Ok(matcher) => {
                    if doc.select_matcher(&matcher).nodes().iter().any(|n| {
                        descendant_ids.contains(&n.id) || (is_pseudo && n.id == target.id)
                    }) {
                        return true;
                    }
                }
                Err(_) => return true,
            }
        }
    }
    false
}

fn host_creates_stacking_context(lens: &CascadeLens<'_>, id: Uuid) -> bool {
    let get = |prop| {
        lens.get(id, CascadeState::Default, prop)
            .map(|d| d.resolved_value.trim().to_ascii_lowercase())
    };
    if get("isolation").as_deref() == Some("isolate") {
        return true;
    }
    if let Some(op) = get("opacity")
        && op.parse::<f64>().is_ok_and(|v| v < 1.0)
    {
        return true;
    }
    for prop in ["transform", "filter", "backdrop-filter", "clip-path", "perspective"] {
        if let Some(v) = get(prop)
            && !v.is_empty()
            && v != "none"
        {
            return true;
        }
    }
    if let Some(bm) = get("mix-blend-mode")
        && !bm.is_empty()
        && bm != "normal"
    {
        return true;
    }
    if let Some(c) = get("contain")
        && (c.contains("layout") || c.contains("paint") || c.contains("strict") || c.contains("content"))
    {
        return true;
    }
    let pos = get("position").unwrap_or_default();
    let is_positioned = matches!(pos.as_str(), "relative" | "absolute" | "fixed" | "sticky");
    if is_positioned
        && let Some(z) = get("z-index")
        && z.parse::<i64>().is_ok()
    {
        return true;
    }
    false
}

fn value_is_potentially_negative_z_index(value: &str) -> bool {
    let v = crate::css_ast::strip_css_important(value).trim().to_ascii_lowercase();
    v.starts_with('-') || v.contains("var(") || v.contains("calc(")
}

fn has_negative_z_index_descendant_or_pseudo(
    code: &SharedPageCode,
    id: Uuid,
    wrapped: bool,
) -> bool {
    let doc = dom_query::Document::from(code.html.as_str());
    let Some((target, _)) = resolve_visual_host_node(&doc, id, wrapped) else {
        return false;
    };
    let descendant_ids: std::collections::HashSet<_> = target
        .descendants_it()
        .filter(|n| n.is_element() && n.id != target.id)
        .map(|n| n.id)
        .collect();
    for node in target.descendants_it().filter(|n| n.is_element() && n.id != target.id) {
        if let Some(style_attr) = node.attr("style") {
            for (k, v) in crate::page_code::parse_declarations(&style_attr) {
                if k.eq_ignore_ascii_case("z-index") && value_is_potentially_negative_z_index(&v) {
                    return true;
                }
            }
        }
    }
    let stripped_shared = SharedPageCode::new(PageCode {
        html: code.html.clone(),
        css: combined_authored_css(code),
        js: String::new(),
    });
    for rule in &stripped_shared.css_ast().rules {
        let has_neg_z = rule.declarations.iter().any(|d| {
            d.property.eq_ignore_ascii_case("z-index")
                && value_is_potentially_negative_z_index(&d.value)
        });
        if !has_neg_z {
            continue;
        }
        for arm in &rule.selectors {
            let full_lower = arm.full_selector.to_ascii_lowercase();
            let is_pseudo = full_lower.contains("::before")
                || full_lower.contains(":before")
                || full_lower.contains("::after")
                || full_lower.contains(":after");
            let cleaned = strip_pseudo_for_collision_match(&arm.full_selector);
            if cleaned.is_empty() {
                if is_pseudo || !descendant_ids.is_empty() {
                    return true;
                }
                continue;
            }
            match dom_query::Matcher::new(&cleaned) {
                Ok(matcher) => {
                    if doc.select_matcher(&matcher).nodes().iter().any(|n| {
                        descendant_ids.contains(&n.id) || (is_pseudo && n.id == target.id)
                    }) {
                        return true;
                    }
                }
                Err(_) => return true,
            }
        }
    }
    false
}

fn needs_independent_pseudo_overlay(
    code: &SharedPageCode,
    styles: Option<&crate::ProjectStyles>,
    id: Uuid,
    width: f64,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<bool> {
    if find_pseudo_overlay_span(&code.css, id).is_some() {
        return Ok(true);
    }
    let unclipped = crate::document_mask::unclipped_background(code, id);
    let code = unclipped.as_ref().unwrap_or(code);
    if code.has_container_queries() && geometry.is_none() {
        let has_container_bg = code.css_ast().rules.iter().any(|rule| {
            rule.has_container_query()
                && rule
                    .declarations
                    .iter()
                    .any(|d| d.property == "background" || d.property.starts_with("background-"))
        });
        if has_container_bg {
            return Err(Error(
                "Wait for the container layout to finish measuring before stacking fills.".into(),
            ));
        }
    }
    let mut lens = CascadeLens::from_shared(code, width);
    if let Some(styles) = styles {
        lens = lens.with_project_styles(styles);
    }
    if let Some(g) = geometry {
        lens = lens.with_container_geometry(g);
    }
    let state = CascadeState::Default;
    let bg_shorthand_var = lens
        .get(id, state, "background")
        .filter(|d| crate::authored_geometry::has_css_var_function(&d.raw_value));
    if let Some(bg) = bg_shorthand_var.as_ref() {
        if crate::authored_geometry::has_css_var_function(&bg.resolved_value) {
            return Err(Error(
                "This background uses an unresolved shorthand variable. Edit it in Code.".into(),
            ));
        }
        if crate::authored_geometry::parse_colour_var(&bg.raw_value).is_none() {
            return Ok(true);
        }
    }
    let decl = lens.get(id, state, "background-image");
    let raw_img = decl.as_ref().map_or("none", |d| d.raw_value.as_str());
    let resolved_img = decl.as_ref().map_or("none", |d| d.resolved_value.as_str());
    let resolved_count = crate::css_ast::split_top_level_commas(resolved_img)
        .len()
        .max(crate::css_ast::split_top_level_commas(raw_img).len());
    let raw_img_has_whole_layer_var = crate::css_ast::split_top_level_commas(raw_img)
        .iter()
        .any(|layer| layer.trim().to_ascii_lowercase().starts_with("var("));
    for prop in [
        "background-position",
        "background-position-x",
        "background-position-y",
        "background-size",
        "background-repeat",
        "background-attachment",
        "background-origin",
        "background-clip",
        "background-blend-mode",
    ] {
        if let Some(d) = lens.get(id, state, prop)
            && crate::authored_geometry::has_css_var_function(&d.raw_value)
        {
            if crate::authored_geometry::has_css_var_function(&d.resolved_value)
                && resolved_count > 1
            {
                return Err(Error(
                    "This background uses an unresolved multi-layer variable. Edit it in Code."
                        .into(),
                ));
            }
            let resolved_values = crate::css_ast::split_top_level_commas(&d.resolved_value);
            if resolved_count > 1
                || raw_img_has_whole_layer_var
                || (resolved_values.len() != 1 && resolved_values.len() != resolved_count)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn write_pseudo_overlay_block(
    code: &mut PageCode,
    styles: Option<&crate::ProjectStyles>,
    id: Uuid,
    width: f64,
    overlays: &[FillOverlay],
    geometry: Option<&BrowserLayerContainers>,
) -> Result<bool> {
    let base_css = strip_pseudo_overlay(&code.css, id);
    if overlays.is_empty() {
        let changed = base_css != code.css;
        code.css = base_css;
        return Ok(changed);
    }
    let wrapped = crate::page_code::is_wrapped_control_html(&code.html, id);
    let doc = dom_query::Document::from(code.html.as_str());
    let visual_tag = resolve_visual_host_node(&doc, id, wrapped)
        .map(|(_, tag)| tag)
        .unwrap_or_default();
    if is_replaced_void_tag(&visual_tag) {
        return Err(Error(format!(
            "Fill overlays over a variable shorthand or cyclic background cannot use ::before on <{visual_tag}> controls. Edit the background in Code."
        )));
    }
    let base_shared = SharedPageCode::new(PageCode {
        html: code.html.clone(),
        css: base_css.clone(),
        js: code.js.clone(),
    });
    if has_authored_before_pseudo(&base_shared, id, wrapped) {
        return Err(Error(
            "This layer already uses ::before alongside a variable background shorthand or cyclic list. Edit it in Code."
                .into(),
        ));
    }
    let mut lens = CascadeLens::from_shared(&base_shared, width);
    if let Some(styles) = styles {
        lens = lens.with_project_styles(styles);
    }
    if let Some(g) = geometry {
        lens = lens.with_container_geometry(g);
    }
    let pos_decl = lens.get(id, CascadeState::Default, "position");
    let pos = pos_decl
        .as_ref()
        .map(|d| d.resolved_value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let needs_relative = pos.is_empty() || pos == "static";
    if needs_relative && has_potentially_absolute_descendant_or_pseudo(&base_shared, id, wrapped) {
        return Err(Error(
            "This static container has an absolutely positioned child or pseudo-element, so adding an independent fill overlay would move it. Set position: relative on the container or edit the overlay in Code."
                .into(),
        ));
    }
    if !host_creates_stacking_context(&lens, id)
        && has_negative_z_index_descendant_or_pseudo(&base_shared, id, wrapped)
    {
        return Err(Error(
            "This layer has a negative z-index descendant, so adding an independent fill overlay would change stacking order. Edit the overlay in Code."
                .into(),
        ));
    }
    let tokens = overlays
        .iter()
        .map(FillOverlay::token)
        .collect::<Result<Vec<_>>>()?
        .join(", ");
    let (start_marker, end_marker) = pseudo_overlay_markers(id);
    let host_props = if needs_relative {
        "isolation: isolate; position: relative;"
    } else {
        "isolation: isolate;"
    };
    let (host_selector, before_selector) = if wrapped {
        (
            format!(
                "[data-d=\"{id}\"] > :is(button, a):only-child, [data-desegnos-id=\"{id}\"] > :is(button, a):only-child"
            ),
            format!(
                "[data-d=\"{id}\"] > :is(button, a):only-child::before, [data-desegnos-id=\"{id}\"] > :is(button, a):only-child::before"
            ),
        )
    } else {
        (
            format!("[data-d=\"{id}\"], [data-desegnos-id=\"{id}\"]"),
            format!("[data-d=\"{id}\"]::before, [data-desegnos-id=\"{id}\"]::before"),
        )
    };
    let block = format!(
        "{start_marker}\n{host_selector} {{ {host_props} }}\n{before_selector} {{ content: \"\"; position: absolute; inset: 0; border-radius: inherit; pointer-events: none; z-index: -1; background-image: {tokens}; background-size: cover; background-position: center; background-repeat: no-repeat; }}\n{end_marker}\n"
    );
    let mut next_css = base_css;
    if !next_css.is_empty() && !next_css.ends_with('\n') {
        next_css.push('\n');
    }
    next_css.push_str(&block);
    if needs_relative {
        let static_blocked = if wrapped {
            let doc = dom_query::Document::from(code.html.as_str());
            if let Some((host_node, _)) = resolve_visual_host_node(&doc, id, true) {
                let inline_static = host_node.attr("style").is_some_and(|raw| {
                    crate::css_ast::parse_inline_style_declarations(&raw)
                        .into_iter()
                        .any(|d| {
                            d.property == "position"
                                && crate::css_ast::strip_css_important(&d.value)
                                    .trim()
                                    .eq_ignore_ascii_case("static")
                        })
                });
                let important_static = {
                    let combined = combined_authored_css(&base_shared);
                    let parsed = crate::css_ast::CssDocument::parse(&combined);
                    parsed.rules.iter().any(|rule| {
                        let sets_important_static = rule.declarations.iter().any(|d| {
                            d.property == "position"
                                && d.important
                                && crate::css_ast::strip_css_important(&d.value)
                                    .trim()
                                    .eq_ignore_ascii_case("static")
                        });
                        sets_important_static
                            && rule.selectors.iter().any(|arm| {
                                !arm.has_non_base_pseudo
                                    && arm.states.is_empty()
                                    && doc.select(&arm.base_selector).nodes().iter().any(|n| n.id == host_node.id)
                            })
                    })
                };
                inline_static || important_static
            } else {
                true
            }
        } else {
            let verify_shared = SharedPageCode::new(PageCode {
                html: code.html.clone(),
                css: next_css.clone(),
                js: code.js.clone(),
            });
            let mut verify_lens = CascadeLens::from_shared(&verify_shared, width);
            if let Some(styles) = styles {
                verify_lens = verify_lens.with_project_styles(styles);
            }
            if let Some(g) = geometry {
                verify_lens = verify_lens.with_container_geometry(g);
            }
            let actual_pos = verify_lens
                .get(id, CascadeState::Default, "position")
                .map(|d| d.resolved_value.trim().to_ascii_lowercase())
                .unwrap_or_default();
            actual_pos.is_empty() || actual_pos == "static"
        };
        if static_blocked {
            return Err(Error(
                "A stronger position: static rule prevents an independent fill overlay from staying within this layer. Edit it in Code."
                    .into(),
            ));
        }
    }
    let changed = next_css != code.css;
    code.css = next_css;
    Ok(changed)
}

fn stack_matches_expected(actual: &BackgroundStack, expected: &BackgroundStack) -> bool {
    let same_images = actual.images.len() == expected.images.len()
        && actual
            .images
            .iter()
            .zip(&expected.images)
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
    same_images
        && actual.attributes.iter().all(|(prop, values)| {
            expected.attributes.get(prop).is_some_and(|wanted| {
                crate::css_ast::css_values_equivalent(
                    prop,
                    &values.join(", "),
                    &wanted.join(", "),
                )
            })
        })
}

fn write_inline_stack_block(
    code: &mut PageCode,
    styles: Option<&crate::ProjectStyles>,
    id: Uuid,
    width: f64,
    stack: &BackgroundStack,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<bool> {
    let base_css = CascadeWriter::remove_scoped_property(
        &strip_inline_stack(&code.css, id),
        id,
        CascadeState::Default,
        "background-image",
    );
    let wrapped = crate::page_code::is_wrapped_control_html(&code.html, id);
    let (start_marker, end_marker) = inline_stack_markers(id);
    let selector = if wrapped {
        format!(
            "[data-d=\"{id}\"] {}, [data-desegnos-id=\"{id}\"] {}",
            crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX,
            crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX
        )
    } else {
        format!("[data-d=\"{id}\"], [data-desegnos-id=\"{id}\"]")
    };
    let decls = stack.declarations();
    for important in [false, true] {
        let suffix = if important { " !important" } else { "" };
        let body = decls
            .iter()
            .filter_map(|(k, v)| v.as_deref().map(|val| format!("  {k}: {val}{suffix};")))
            .collect::<Vec<_>>()
            .join("\n");
        let block = format!("{start_marker}\n{selector} {{\n{body}\n}}\n{end_marker}\n");
        let mut candidate_css = base_css.clone();
        if !candidate_css.is_empty() && !candidate_css.ends_with('\n') {
            candidate_css.push('\n');
        }
        candidate_css.push_str(&block);
        let candidate = PageCode {
            html: code.html.clone(),
            css: candidate_css,
            js: code.js.clone(),
        };
        if let Ok(actual) = BackgroundStack::read_with_styles(
            &SharedPageCode::new(candidate.clone()),
            styles,
            id,
            width,
            geometry,
        ) && stack_matches_expected(&actual, stack)
        {
            let changed = candidate.css != code.css;
            code.css = candidate.css;
            return Ok(changed);
        }
    }
    Err(Error(
        "A stronger background rule prevents this overlay. Edit it in Code.".into(),
    ))
}

fn read_fill_overlays_with_styles(
    code: &SharedPageCode,
    styles: Option<&crate::ProjectStyles>,
    id: Uuid,
    width: f64,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<Vec<FillOverlay>> {
    if let Some(overlays) = read_pseudo_overlays(&code.css, id) {
        return Ok(overlays);
    }
    let mut lens = CascadeLens::from_shared(code, width);
    if let Some(styles) = styles {
        lens = lens.with_project_styles(styles);
    }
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
    patch_fill_overlay_with_styles(code, None, id, width, overlay_id, value, geometry)
}

pub fn patch_fill_overlay_for_project(
    project: &crate::Project,
    code: &mut PageCode,
    id: Uuid,
    width: f64,
    overlay_id: Uuid,
    value: Option<FillOverlay>,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<bool> {
    patch_fill_overlay_with_styles(
        code,
        Some(&project.styles),
        id,
        width,
        overlay_id,
        value,
        geometry,
    )
}

pub fn reorder_fill_overlay(
    project: &crate::Project,
    code: &mut PageCode,
    id: Uuid,
    width: f64,
    overlay_id: Uuid,
    delta: isize,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<bool> {
    if let Some(mut overlays) = read_pseudo_overlays(&code.css, id) {
        let Some(pos) = overlays.iter().position(|o| o.id == overlay_id) else {
            return Ok(false);
        };
        let target_pos = (pos as isize + delta)
            .clamp(0, overlays.len().saturating_sub(1) as isize) as usize;
        if target_pos == pos {
            return Ok(false);
        }
        overlays.swap(pos, target_pos);
        return write_pseudo_overlay_block(
            code,
            Some(&project.styles),
            id,
            width,
            &overlays,
            geometry,
        );
    }
    let shared = SharedPageCode::new(code.clone());
    let mut stack = BackgroundStack::read_with_styles(&shared, Some(&project.styles), id, width, geometry)?;
    let overlay_positions: Vec<usize> = stack
        .images
        .iter()
        .enumerate()
        .filter_map(|(i, s)| FillOverlay::from_token(s).map(|_| i))
        .collect();
    let Some(pos_in_overlays) = overlay_positions.iter().position(|&idx| {
        FillOverlay::from_token(&stack.images[idx]).is_some_and(|v| v.id == overlay_id)
    }) else {
        return Ok(false);
    };
    let target_pos = (pos_in_overlays as isize + delta)
        .clamp(0, overlay_positions.len().saturating_sub(1) as isize) as usize;
    if target_pos == pos_in_overlays {
        return Ok(false);
    }
    let from = overlay_positions[pos_in_overlays];
    let to = overlay_positions[target_pos];
    stack.images.swap(from, to);
    for values in stack.attributes.values_mut() {
        if from < values.len() && to < values.len() {
            values.swap(from, to);
        }
    }
    let mut next = code.clone();
    write_inline_stack_block(&mut next, Some(&project.styles), id, width, &stack, geometry)?;
    let changed = next != *code;
    *code = next;
    Ok(changed)
}

fn patch_fill_overlay_with_styles(
    code: &mut PageCode,
    styles: Option<&crate::ProjectStyles>,
    id: Uuid,
    width: f64,
    overlay_id: Uuid,
    value: Option<FillOverlay>,
    geometry: Option<&BrowserLayerContainers>,
) -> Result<bool> {
    let shared = SharedPageCode::new(code.clone());
    let has_pseudo = read_pseudo_overlays(&code.css, id).is_some();
    let has_inline = find_inline_stack_span(&code.css, id).is_some() || {
        let mut lens = CascadeLens::from_shared(&shared, width);
        if let Some(styles) = styles {
            lens = lens.with_project_styles(styles);
        }
        if let Some(g) = geometry {
            lens = lens.with_container_geometry(g);
        }
        lens.get(id, CascadeState::Default, "background-image")
            .is_some_and(|d| d.raw_value.contains(PREFIX))
    };
    if has_pseudo
        || (!has_inline
            && value.is_some()
            && needs_independent_pseudo_overlay(&shared, styles, id, width, geometry)?)
    {
        let mut overlays = read_pseudo_overlays(&code.css, id).unwrap_or_default();
        let found = overlays.iter().position(|o| o.id == overlay_id);
        match (found, value) {
            (Some(i), Some(next_ov)) => {
                if overlays[i] == next_ov {
                    return Ok(false);
                }
                overlays[i] = next_ov;
            }
            (Some(i), None) => {
                overlays.remove(i);
            }
            (None, Some(next_ov)) => {
                overlays.insert(0, next_ov);
            }
            (None, None) => return Ok(false),
        }
        return write_pseudo_overlay_block(code, styles, id, width, &overlays, geometry);
    }
    let mut stack = BackgroundStack::read_with_styles(&shared, styles, id, width, geometry)?;
    let removing = value.is_none();
    if value.is_some() {
        stack.mark_base(id)?;
    }
    if !stack.replace(overlay_id, value)? {
        return Ok(false);
    }
    if removing && stack.overlays().is_empty() {
        let mut stripped = code.clone();
        if find_inline_stack_span(&stripped.css, id).is_some() {
            stripped.css = strip_inline_stack(&stripped.css, id);
        } else {
            stripped.css = CascadeWriter::remove_scoped_property(
                &stripped.css,
                id,
                CascadeState::Default,
                "background-image",
            );
            stripped.css = CascadeWriter::remove_scoped_property(
                &stripped.css,
                id,
                CascadeState::Default,
                "background-position",
            );
            for (prop, _, _) in LAYER_PROPERTIES {
                stripped.css = CascadeWriter::remove_scoped_property(
                    &stripped.css,
                    id,
                    CascadeState::Default,
                    prop,
                );
            }
        }
        let stripped_shared = SharedPageCode::new(stripped.clone());
        if let Ok(restored) =
            BackgroundStack::read_with_styles(&stripped_shared, styles, id, width, geometry)
        {
            let mut expected_base: Vec<String> = stack
                .images
                .iter()
                .map(|img| read_base_marker(img).map_or_else(|| img.clone(), |(_, p)| p))
                .collect();
            if expected_base.len() > 1 && expected_base.last().is_some_and(|s| s == "none") {
                expected_base.pop();
            }
            let matches_images = restored.images.len() == expected_base.len()
                && restored
                    .images
                    .iter()
                    .zip(&expected_base)
                    .all(|(a, b)| paint_equivalent(a, b));
            let matches_attrs = restored.attributes.len() == stack.attributes.len()
                && stack.attributes.iter().all(|(prop, expected_vals)| {
                    let expected_slice = &expected_vals[..expected_base.len().min(expected_vals.len())];
                    restored.attributes.get(prop).is_some_and(|restored_vals| {
                        crate::css_ast::css_values_equivalent(
                            prop,
                            &restored_vals.join(", "),
                            &expected_slice.join(", "),
                        )
                    })
                });
            if matches_images && matches_attrs {
                let changed = stripped != *code;
                *code = stripped;
                return Ok(changed);
            }
        }
    }
    let mut next = code.clone();
    write_inline_stack_block(&mut next, styles, id, width, &stack, geometry)?;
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
            ".card{--dot:#334155;--grid:24px;background-image:radial-gradient(var(--dot) 1px, transparent 1px);background-size:var(--grid) var(--grid)}",
        ] {
            let (mut code, id, _) = fixture(css);
            let prior = code.clone();
            let overlay = Uuid::new_v4();
            patch_fill_overlay(
                &mut code,
                id,
                1440.,
                overlay,
                Some(FillOverlay::new(overlay)),
                None,
            )
            .unwrap_or_else(|e| panic!("expected overlay support for {css}, got {e}"));
            assert_eq!(read_fill_overlays(&SharedPageCode::new(code.clone()), id, 1440., None).unwrap().len(), 1);
            patch_fill_overlay(&mut code, id, 1440., overlay, None, None).unwrap();
            assert_eq!(read_fill_overlays(&SharedPageCode::new(code.clone()), id, 1440., None).unwrap().len(), 0);
            assert_eq!(code.css.trim(), prior.css.trim(), "removing last overlay must restore original css for {css}");
        }
        for css in [
            ".card{background-image:url(a.png)}@container (min-width:500px){.card{background-position:right}}",
            ".card{background-image:url(a.png),url(b.png);background-position:var(--missing-pos)}",
            ".card{background:var(--missing-bg)}",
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
