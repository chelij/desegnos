use crate::{ColorFilter, ColorFilterKind, Element, Error, PageCode, Project, Result};
use dom_query::Document;
use uuid::Uuid;

const PIN_PREFIX: &str = "desegnos-tint-pin-";
const LITERAL_PREFIX: &str = "desegnos-tint-";

fn filter_id(token: &str) -> Option<&str> {
    let value = token.trim().strip_prefix("url(")?.strip_suffix(')')?
        .trim().trim_matches(['"', '\'']);
    let id = value.strip_prefix('#')?;
    id.starts_with(LITERAL_PREFIX).then_some(id)
}

fn decode_tint(project: &Project, doc: &Document, id: &str) -> Option<(ColorFilter, Option<Uuid>)> {
    if !id.bytes().all(|b| b.is_ascii_hexdigit() || b.is_ascii_lowercase() || b == b'-') {
        return None;
    }
    let (tail, bits) = id.rsplit_once('-')?;
    let strength = f64::from_bits(u64::from_str_radix(bits, 16).ok()?);
    if !(0.001..=1.).contains(&strength) { return None; }
    let filters = doc.select(&format!(r#"svg[data-desegnos-tint-defs] filter[id="{id}"]"#));
    let [node] = filters.nodes() else { return None; };
    let (kind, pin) = if let Some(bound) = tail.strip_prefix(PIN_PREFIX) {
        if node.has_attr("data-desegnos-pinned-tint") {
            let pin = Uuid::parse_str(bound).ok()?;
            let pin_value = project.styles.colours.iter().find(|style| style.id == pin)?;
            (ColorFilterKind::tint_from_hex(&pin_value.value)?, Some(pin))
        } else {
            let literal = node.attr("data-desegnos-tint-literal")?;
            (ColorFilterKind::tint_from_hex(&literal)?, None)
        }
    } else {
        let rgba = tail.strip_prefix(LITERAL_PREFIX)?;
        if rgba.len() != 8 { return None; }
        (ColorFilterKind::tint_from_hex(&format!("#{rgba}"))?, None)
    };
    let filter = ColorFilter { kind, strength };
    if pin.is_none() {
        let values = filter.matrix().iter().map(|value| format!("{value:.4}"))
            .collect::<Vec<_>>().join(" ");
        let actual = node.children_it(false).find(|child|
            child.node_name().is_some_and(|tag| tag.eq_ignore_ascii_case("feColorMatrix"))
        )?.attr("values")?;
        if actual.as_ref() != values { return None; }
    }
    Some((filter, pin))
}

fn simple_filter(token: &str) -> Option<ColorFilter> {
    let (name, amount) = token.split_once('(')?;
    let amount = amount.trim().strip_suffix(')')?.trim();
    let kind = match name {
        "grayscale" => ColorFilterKind::Grayscale,
        "sepia" => ColorFilterKind::Sepia,
        "invert" => ColorFilterKind::Invert,
        _ => return None,
    };
    let strength: f64 = if amount.is_empty() {
        1.
    } else if let Some(value) = amount.strip_suffix('%') {
        value.trim().parse::<f64>().ok()? / 100.
    } else {
        amount.parse().ok()?
    };
    (strength.is_finite() && (0. ..=1.).contains(&strength)).then_some(ColorFilter { kind, strength })
}

const INACTIVE_TINT_ATTR: &str = "data-d-inactive-tint";

fn read_inactive_tint(project: &Project, html: &str, layer: Uuid) -> Option<(ColorFilter, Option<Uuid>)> {
    if !html.contains(INACTIVE_TINT_ATTR) { return None; }
    let dom = Document::from(html);
    let nodes = dom.select(&format!(r#"[data-d="{layer}"],[data-desegnos-id="{layer}"]"#));
    let [node] = nodes.nodes() else { return None; };
    let raw = node.attr(INACTIVE_TINT_ATTR)?;
    let (colour, strength) = raw.split_once('|')?;
    let strength: f64 = strength.parse().ok()?;
    if !(0. ..=0.001).contains(&strength) { return None; }
    let pin = colour.strip_prefix("var(--colour-")
        .and_then(|value| value.strip_suffix(')'))
        .and_then(|value| Uuid::parse_str(value).ok());
    let literal = match pin {
        Some(id) => project.styles.colours.iter().find(|style| style.id == id)?.value.as_str(),
        None => colour,
    };
    let kind = ColorFilterKind::tint_from_hex(literal)?;
    Some((ColorFilter { kind, strength }, pin))
}

pub fn read_element_document_filter(
    project: &Project,
    code: &crate::SharedPageCode,
    layer: Uuid,
    viewport_width_px: f64,
) -> Option<(ColorFilter, Option<Uuid>)> {
    let raw = crate::CascadeLens::from_shared(code, viewport_width_px)
        .get(layer, crate::CascadeState::Default, "filter")
        .map(|decl| decl.resolved_value)
        .unwrap_or_default();
    read_document_filter(project, &code.html, layer, &raw)
}

#[derive(Clone, Debug)]
pub struct DocumentFilterPreview {
    pub filter: Option<ColorFilter>,
    tokens: Vec<String>,
    slot: Option<usize>,
}

impl DocumentFilterPreview {
    pub fn value_with_tint(&self, replacement: Option<&str>) -> String {
        let mut tokens = self.tokens.clone();
        match (self.slot, replacement) {
            (Some(index), Some(value)) => tokens[index] = value.to_owned(),
            (Some(index), None) => { tokens.remove(index); }
            (None, Some(value)) => tokens.push(value.to_owned()),
            (None, None) => {}
        }
        if tokens.is_empty() { "none".into() } else { tokens.join(" ") }
    }
}

pub fn document_filter_preview(
    project: &Project, code: &crate::SharedPageCode, layer: Uuid, width: f64,
) -> DocumentFilterPreview {
    document_filter_preview_with_geometry(project,code,layer,width,None)
}
pub fn document_filter_preview_with_geometry(
    project:&Project,code:&crate::SharedPageCode,layer:Uuid,width:f64,geometry:Option<&crate::BrowserLayerContainers>,
)->DocumentFilterPreview{
    let lens=crate::CascadeLens::from_shared(code,width);
    let lens=if let Some(g)=geometry{lens.with_container_geometry(g)}else{lens};
    let raw=lens.get(layer,crate::CascadeState::Default,"filter")
        .map(|decl|decl.resolved_value).unwrap_or_default();
    let filter = read_document_filter(project, &code.html, layer, &raw).map(|(filter, _)| filter);
    let tokens:Vec<String>=filter_list_tokens(&raw).into_iter().filter(|t|!t.eq_ignore_ascii_case("none")).collect();
    let tint=filter.filter(|effect|matches!(effect.kind,ColorFilterKind::Tint(_)));
    let slot=tint.and_then(|effect|colour_filter_slot(project,&Document::from(code.html.as_str()),&tokens,Some(effect)));
    DocumentFilterPreview { filter, tokens, slot }
}

fn colour_filter_slot(project: &Project, doc: &Document, tokens: &[String], filter: Option<ColorFilter>) -> Option<usize> {
    tokens.iter().position(|token| {
        if let Some(id) = filter_id(token) { return decode_tint(project, doc, id).is_some(); }
        simple_filter(token).is_some_and(|effect| filter == Some(effect))
    })
}

pub(crate) fn read_document_filter(
    project: &Project, html: &str, layer: Uuid, raw: &str,
) -> Option<(ColorFilter, Option<Uuid>)> {
    let tokens = crate::authored_geometry::split_css_tokens(raw);
    if raw.contains(LITERAL_PREFIX) {
        let doc = Document::from(html);
        if let Some(tint) = tokens.iter().filter_map(|token| filter_id(token))
            .find_map(|id| decode_tint(project, &doc, id))
        {
            return Some(tint);
        }
    }
    read_inactive_tint(project, html, layer)
        .or_else(|| tokens.into_iter().find_map(simple_filter).map(|filter| (filter, None)))
}

#[cfg(test)]
pub(crate) fn patch_document_filter(
    project:&Project,code:&mut PageCode,before:&Element,after:&Element,width:f64,
)->Result<()>{
    patch_document_filter_with_geometry(project,code,before,after,width,None)
}
pub(crate) fn patch_document_filter_with_geometry(
    project:&Project,code:&mut PageCode,before:&Element,after:&Element,width:f64,
    geometry:Option<&crate::BrowserLayerContainers>,
)->Result<()>{
    let shared = crate::SharedPageCode::new(code.clone());
    let mut chain = CssFilterChain::parse_for_project(
        Some(project),
        &shared,
        after.id,
        width,
        "filter",
        None,
        geometry,
    )?;
    let doc = Document::from(code.html.as_str());
    let adding_tint = after.style.color_filter.is_some_and(|f| matches!(f.kind,ColorFilterKind::Tint(_)))
        && !before.style.color_filter.is_some_and(|f| matches!(f.kind,ColorFilterKind::Tint(_)));
    let previous_slot = if adding_tint {
        None
    } else {
        chain.find_slot(|expanded| colour_filter_slot(project, &doc, expanded, before.style.color_filter))
    };
    let active_change = before.style.color_filter != after.style.color_filter
        || before.style.references.tint != after.style.references.tint;
    if active_change {
        let inactive = after.style.color_filter.and_then(|filter| {
            let ColorFilterKind::Tint([r, g, b, a]) = filter.kind else { return None; };
            (filter.strength <= 0.001).then(|| {
                let value = after.style.references.tint.map_or_else(
                    || format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
                    |pin| format!("var(--colour-{pin})"),
                );
                format!("{value}|{}", filter.strength)
            })
        });
        code.html = crate::code_index::patch_layer_attributes(&code.html, after.id, &[
            (INACTIVE_TINT_ATTR, inactive.as_deref()),
        ])?;
        let mut desired = None;
        if let Some(filter) = after.style.color_filter.filter(|filter| filter.strength > 0.001) {
            if matches!(filter.kind, ColorFilterKind::Tint(_)) {
                let pin = crate::web_codegen::pinned_tint_id(&after.style);
                let id = pin.clone().or_else(|| filter.tint_id()).expect("active tint");
                let defs = doc.select(&format!(r#"svg[data-desegnos-tint-defs] filter[id="{id}"]"#));
                if !defs.exists() {
                    let mut definition = filter.svg_definition(&id);
                    if pin.is_some() {
                        definition = definition.replacen("<filter ", "<filter data-desegnos-pinned-tint=\"\" ", 1);
                    }
                    let svg = format!(r#"<svg data-desegnos-tint-defs="" aria-hidden="true" width="0" height="0" style="position:absolute;pointer-events:none"><defs>{definition}</defs></svg>"#);
                    let at = code.html.to_ascii_lowercase().rfind("</body>").unwrap_or(code.html.len());
                    code.html.insert_str(at, &svg);
                } else if decode_tint(project, &doc, &id).is_none() {
                    return Err(Error("An authored filter already owns this tint ID.".into()));
                }
                desired = Some(format!("url(#{id})"));
            } else {
                let mut effect = crate::empty_element(crate::ElementKind::Box, after.rect);
                effect.style.color_filter = Some(filter);
                desired = crate::web_codegen::sidebar_style(&effect).remove("filter")
                    .filter(|v| v != "none");
            }
        }
        match (previous_slot, desired) {
            (Some(slot), value) => chain.replace_slot(slot, value),
            (None, Some(value)) => chain.add_part(value, adding_tint),
            (None, None) => {}
        }
    }
    if before.style.layer_blur != after.style.layer_blur {
        chain.set_blur_px(after.style.layer_blur, VarFilterPolicy::DetachSingleVarExpansion)?;
    }
    let after_delete = crate::CascadeWriter::remove_scoped_property(
        &code.css,
        after.id,
        crate::CascadeState::Default,
        "filter",
    );
    if chain.is_empty() {
        let res = crate::CascadeWriter::remove_or_suppress_property_with_geometry(
            &code.html,
            &code.css,
            after.id,
            width,
            crate::CascadeState::Default,
            "filter",
            "none",geometry,false,
        );
        if !res.verified {
            return Err(Error("The authored filter wins over this edit. Change that filter in CSS.".into()));
        }
        code.css = res.css;
        return Ok(());
    }
    let desired = chain.to_css();
    let underlying_source=crate::SharedPageCode::new(PageCode{html:code.html.clone(),css:after_delete.clone(),js:code.js.clone()});
    let lens=crate::CascadeLens::from_shared(&underlying_source,width);
    let lens=if let Some(g)=geometry{lens.with_container_geometry(g)}else{lens};
    let underlying=lens.get(after.id,crate::CascadeState::Default,"filter");
    let matches_underlying = underlying.is_some_and(|decl| {
        crate::css_ast::css_values_equivalent("filter", &decl.raw_value, &desired)
            || crate::css_ast::css_values_equivalent("filter", &decl.resolved_value, &desired)
    });
    if matches_underlying {
        code.css = after_delete;
        return Ok(());
    }
    let res = crate::CascadeWriter::write_scoped_property_with_geometry(
        &code.html,
        &code.css,
        after.id,
        width,
        crate::CascadeState::Default,
        "filter",
        &desired,geometry,
    );
    if !res.verified {
        return Err(Error("The authored filter wins over this edit. Change that filter in CSS.".into()));
    }
    code.css = res.css;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhotoFilterKind { Brightness, Contrast, Saturation, Hue, Grayscale, Sepia, Invert }

impl PhotoFilterKind {
    pub const ALL: [Self; 7] = [Self::Brightness, Self::Contrast, Self::Saturation, Self::Hue,
        Self::Grayscale, Self::Sepia, Self::Invert];
    pub const fn css_name(self) -> &'static str {
        match self { Self::Brightness=>"brightness",Self::Contrast=>"contrast",Self::Saturation=>"saturate",
            Self::Hue=>"hue-rotate",Self::Grayscale=>"grayscale",Self::Sepia=>"sepia",Self::Invert=>"invert" }
    }
    pub const fn label(self) -> &'static str {
        match self { Self::Brightness=>"Brightness",Self::Contrast=>"Contrast",Self::Saturation=>"Saturation",
            Self::Hue=>"Hue",Self::Grayscale=>"Grayscale",Self::Sepia=>"Sepia",Self::Invert=>"Invert" }
    }
    pub const fn initial(self) -> f64 { if matches!(self,Self::Hue){0.}else{100.} }
    pub const fn rail(self) -> (f64,f64) {
        match self { Self::Hue=>(-180.,180.),Self::Brightness|Self::Contrast|Self::Saturation=>(0.,200.),_=>(0.,100.) }
    }
    pub const fn unit(self) -> &'static str { if matches!(self,Self::Hue){"°"}else{"%"} }
    pub const fn max(self) -> Option<f64> {
        match self { Self::Grayscale|Self::Sepia|Self::Invert=>Some(100.),_=>None }
    }
    pub const fn min(self) -> Option<f64> { if matches!(self,Self::Hue){None}else{Some(0.)} }
    pub fn accepts(self, value:f64)->bool {
        value.is_finite() && self.min().is_none_or(|min|value>=min) && self.max().is_none_or(|max|value<=max)
    }
    fn token(self,value:f64)->String {
        let suffix=if matches!(self,Self::Hue){"deg"}else{"%"};
        format!("{}({}{suffix})",self.css_name(),if value==0.{0.}else{value})
    }
    pub fn from_name(name:&str)->Option<Self> { Self::ALL.into_iter().find(|k| k.css_name()==name) }
    fn of_token(token:&str)->Option<Self> {
        let (name,_)=token.split_once('(')?;
        Self::from_name(&name.trim().to_ascii_lowercase())
    }
    fn amount(self, token:&str)->Option<f64> {
        let (_,arg)=token.split_once('(')?;
        let arg=arg.trim().strip_suffix(')')?.trim().to_ascii_lowercase();
        if arg.is_empty(){return Some(self.initial());}
        let v=if matches!(self,Self::Hue) {
            crate::authored_geometry::parse_css_angle_deg(&arg)?
        }else if let Some(p)=arg.strip_suffix('%') {p.trim().parse().ok()?}
        else {arg.parse::<f64>().ok()?*100.};
        if !v.is_finite() || self.min().is_some_and(|min|v<min){return None;}
        Some(self.max().map_or(v,|max|v.min(max)))
    }
}

fn filter_list_tokens(raw:&str)->Vec<String>{
    let mut tokens=vec![];
    let (mut depth,mut quote,mut escaped,mut start)=(0usize,None,false,None);
    for (i,c) in raw.char_indices(){
        if escaped{escaped=false;continue;}
        if c=='\\'{if start.is_none(){start=Some(i);}escaped=true;continue;}
        if let Some(q)=quote{if c==q{quote=None;}continue;}
        if c=='"'||c=='\''{if start.is_none(){start=Some(i);}quote=Some(c);continue;}
        match c{
            '('=>{if start.is_none(){start=Some(i);}depth+=1;},
            ')'=>{depth=depth.saturating_sub(1);},
            c if c.is_ascii_whitespace()&&depth==0=>{
                if let Some(s)=start.take(){tokens.push(raw[s..i].to_owned());}
            },
            _=>{if start.is_none(){start=Some(i);}}
        }
    }
    if let Some(s)=start{tokens.push(raw[s..].to_owned());}
    tokens
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VarFilterPolicy {
    PreserveTokenOrRefuse,
    DetachSingleVarExpansion,
}

#[derive(Debug,Clone)]
struct FilterPart { raw:String, expanded:Vec<String> }

#[derive(Debug,Clone,Default)]
pub(crate) struct CssFilterChain { parts:Vec<FilterPart> }

impl CssFilterChain {
    pub(crate) fn is_empty(&self) -> bool { self.parts.is_empty() }

    pub(crate) fn to_css(&self) -> String {
        if self.parts.is_empty() {
            "none".into()
        } else {
            self.parts.iter().map(|p| p.raw.as_str()).collect::<Vec<_>>().join(" ")
        }
    }

    pub(crate) fn find_slot(
        &self,
        mut matcher: impl FnMut(&[String]) -> Option<usize>,
    ) -> Option<(usize, usize)> {
        self.parts
            .iter()
            .enumerate()
            .find_map(|(i, p)| matcher(&p.expanded).map(|j| (i, j)))
    }

    pub(crate) fn replace_slot(&mut self, (i, j): (usize, usize), desired: Option<String>) {
        let mut expanded = self.parts[i].expanded.clone();
        let replacement = desired
            .map(|value| filter_list_tokens(&value))
            .unwrap_or_default();
        expanded.splice(j..=j, replacement);
        self.parts.splice(
            i..=i,
            expanded
                .into_iter()
                .map(|raw| FilterPart { expanded: vec![raw.clone()], raw }),
        );
    }

    pub(crate) fn add_part(&mut self, value: String, append: bool) {
        let part = FilterPart {
            expanded: filter_list_tokens(&value),
            raw: value,
        };
        if append {
            self.parts.push(part);
        } else {
            self.parts.insert(0, part);
        }
    }

    pub(crate) fn set_blur_px(&mut self, blur_px: f64, policy: VarFilterPolicy) -> Result<()> {
        let slots: Vec<(usize, usize)> = self
            .parts
            .iter()
            .enumerate()
            .flat_map(|(i, p)| {
                p.expanded.iter().enumerate().filter_map(move |(j, f)| {
                    f.to_ascii_lowercase().starts_with("blur(").then_some((i, j))
                })
            })
            .collect();
        if slots.len() > 1 {
            return Err(Error("Edit multiple blur functions in CSS.".into()));
        }
        let active = blur_px > 0.001;
        match (slots.first().copied(), active) {
            (Some((i, j)), active) => {
                let is_whole_list_var = !self.parts[i]
                    .raw
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("blur(");
                if is_whole_list_var && policy == VarFilterPolicy::PreserveTokenOrRefuse {
                    return Err(Error(
                        "This filter uses a CSS variable that includes blur(...). Edit it in Code so unrelated tokens stay linked."
                            .into(),
                    ));
                }
                self.replace_slot((i, j), active.then(|| format!("blur({blur_px}px)")));
            }
            (None, true) => self.add_part(format!("blur({blur_px}px)"), true),
            (None, false) => {}
        }
        Ok(())
    }

    pub(crate) fn parse_for_project(
        project: Option<&Project>,
        code: &crate::SharedPageCode,
        id: Uuid,
        width: f64,
        property: &str,
        fallback_property: Option<&str>,
        geometry: Option<&crate::BrowserLayerContainers>,
    ) -> Result<Self> {
        let mut lens = match project {
            Some(project) => crate::CascadeLens::for_project(project, code, width),
            None => crate::CascadeLens::from_shared(code, width),
        };
        if let Some(g) = geometry {
            lens = lens.with_container_geometry(g);
        }
        let decl = lens
            .get(id, crate::CascadeState::Default, property)
            .or_else(|| {
                fallback_property.and_then(|fb| lens.get(id, crate::CascadeState::Default, fb))
            });
        let Some(decl) = decl else {
            return Ok(Self::default());
        };
        let raw = decl.raw_value.trim();
        let resolved = decl.resolved_value.trim();
        if matches!(resolved.to_ascii_lowercase().as_str(), "none" | "initial" | "unset" | "") {
            return Ok(Self::default());
        }
        if matches!(resolved.to_ascii_lowercase().as_str(), "inherit" | "revert" | "revert-layer") {
            return Err(Error("Edit the inherited filter in CSS.".into()));
        }
        let vars = if raw.to_ascii_lowercase().contains("var(") {
            let (_, _, mut vars) = geometry.map_or_else(
                || crate::authored_geometry::layer_base_declarations_priorities_and_vars(code, width),
                |g| crate::authored_geometry::measured_layer_declarations(code, id, width, g),
            );
            let local = vars.remove(&id).unwrap_or_default();
            lens.merge_project_vars(local)
        } else {
            Default::default()
        };
        let parts = filter_list_tokens(raw)
            .into_iter()
            .map(|raw| {
                let expanded = if raw.to_ascii_lowercase().contains("var(") {
                    crate::authored_geometry::resolve_css_vars(&raw, &vars)
                } else {
                    raw.clone()
                };
                FilterPart {
                    raw,
                    expanded: filter_list_tokens(&expanded),
                }
            })
            .collect::<Vec<_>>();
        let joined = parts
            .iter()
            .flat_map(|p| p.expanded.iter())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        let valid_function_token = |t: &str| {
            if !t.contains('(') {
                return false;
            }
            !t.trim().to_ascii_lowercase().starts_with("var(")
        };
        if !crate::css_ast::css_values_equivalent(property, &joined, resolved)
            || parts.iter().any(|p| {
                p.expanded.is_empty() || p.expanded.iter().any(|t| !valid_function_token(t))
            })
        {
            return Err(Error("This custom filter chain needs editing in CSS.".into()));
        }
        Ok(Self { parts })
    }
}

#[derive(Debug,Clone,Default)]
pub struct PhotoFilterChain { chain:CssFilterChain }

impl PhotoFilterChain {
    pub fn kinds(&self)->Vec<PhotoFilterKind>{
        let mut out=vec![];
        for kind in self.chain.parts.iter().flat_map(|p|&p.expanded).filter_map(|t|PhotoFilterKind::of_token(t)){
            if !out.contains(&kind){out.push(kind);}
        }
        out
    }
    pub fn contains(&self,kind:PhotoFilterKind)->bool{self.kinds().contains(&kind)}
    fn matching(&self,kind:PhotoFilterKind)->Vec<(usize,usize)>{
        self.chain.parts.iter().enumerate().flat_map(|(i,p)|p.expanded.iter().enumerate()
            .filter_map(move |(j,t)|(PhotoFilterKind::of_token(t)==Some(kind)).then_some((i,j)))).collect()
    }
    pub fn value(&self,kind:PhotoFilterKind)->Option<f64>{
        let hits=self.matching(kind);
        let [(i,j)]=hits.as_slice() else{return None;};
        kind.amount(&self.chain.parts[*i].expanded[*j])
    }
    pub fn editable(&self,kind:PhotoFilterKind)->bool{
        !self.contains(kind)||self.value(kind).is_some()
    }
    fn edited_value(&self,kind:PhotoFilterKind,value:Option<f64>)->Result<Option<String>>{
        if value.is_some_and(|v|!kind.accepts(v)){return Err(Error(format!("Invalid {} value.",kind.label())));}
        let hits=self.matching(kind);
        if hits.len()>1 || (hits.len()==1 && self.value(kind).is_none()){
            return Err(Error(format!("Edit repeated or custom {} functions in CSS.",kind.label())));
        }
        if value.is_some_and(|v|self.value(kind).is_some_and(|old|(old-v).abs()<1e-9)){return Ok(None);}
        let mut next = self.chain.clone();
        match (hits.first().copied(),value){
            (None,None)=>return Ok(None),
            (None,Some(v))=>next.add_part(kind.token(v), true),
            (Some(slot),v)=>next.replace_slot(slot, v.map(|v| kind.token(v))),
        }
        Ok(Some(next.to_css()))
    }
}

pub fn read_photo_filter_chain(code:&crate::SharedPageCode,id:Uuid,width:f64,
    geometry:Option<&crate::BrowserLayerContainers>)->Result<PhotoFilterChain>{
    let chain = CssFilterChain::parse_for_project(None, code, id, width, "filter", None, geometry)?;
    Ok(PhotoFilterChain { chain })
}

pub fn patch_photo_filter(code:&mut PageCode,id:Uuid,width:f64,kind:PhotoFilterKind,
    value:Option<f64>,geometry:Option<&crate::BrowserLayerContainers>)->Result<bool>{
    let shared=crate::SharedPageCode::new(code.clone());
    let chain=read_photo_filter_chain(&shared,id,width,geometry)?;
    let Some(desired)=chain.edited_value(kind,value)? else{return Ok(false);};
    let state=crate::CascadeState::Default;
    let clean=crate::CascadeWriter::remove_scoped_property(&code.css,id,state,"filter");
    let underlying=crate::SharedPageCode::new(PageCode{html:code.html.clone(),css:clean.clone(),js:code.js.clone()});
    let lens=crate::CascadeLens::from_shared(&underlying,width);
    let lens=if let Some(g)=geometry{lens.with_container_geometry(g)}else{lens};
    if lens.get(id,state,"filter").is_some_and(|decl|
        crate::css_ast::css_values_equivalent("filter",&decl.raw_value,&desired))
        || (desired=="none" && lens.get(id,state,"filter").is_none()){
        let changed=code.css!=clean;
        code.css=clean;
        return Ok(changed);
    }
    let result=crate::CascadeWriter::write_scoped_property_with_geometry(
        &code.html,&code.css,id,width,state,"filter",&desired,geometry);
    if !result.verified{return Err(Error("A stronger authored filter wins. Edit that filter in CSS.".into()));}
    let changed=code.css!=result.css;
    code.css=result.css;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;



    #[test]
    fn measured_container_filter_edits_preserve_active_branch_and_variable_blur(){
        let project=Project::new("Filters".into(),crate::Viewport{width:1440,height:900},crate::Appearance::Light).unwrap();
        let mut before=crate::empty_element(crate::ElementKind::Box,crate::Rect{x:0.,y:0.,width:100.,height:100.});
        let a=before.id;
        let mut code=PageCode{html:format!(r#"<section><div data-d="{a}" class="shape"></div></section>"#),
            css:"section{container-type:inline-size;width:600px;--effects:contrast(115%) blur(2px)} .shape{filter:var(--effects)} @container (min-width:700px){.shape{filter:brightness(130%) blur(4px)}}".into(),js:String::new()};
        let wide=crate::BrowserLayerContainers{outer:vec![crate::BrowserContainer{names:vec![],width:720.}],child:None};
        let narrow=crate::BrowserLayerContainers{outer:vec![crate::BrowserContainer{names:vec![],width:600.}],child:None};
        let read=|code:&PageCode,g|read_photo_filter_chain(&crate::SharedPageCode::new(code.clone()),a,1440.,Some(g)).unwrap();
        assert_eq!(read(&code,&wide).value(PhotoFilterKind::Brightness),Some(130.));
        assert_eq!(read(&code,&narrow).value(PhotoFilterKind::Contrast),Some(115.));
        let mut wide_code=code.clone();
        assert!(patch_photo_filter(&mut wide_code,a,1440.,PhotoFilterKind::Saturation,Some(85.),Some(&wide)).unwrap());
        assert_eq!(read(&wide_code,&wide).value(PhotoFilterKind::Brightness),Some(130.));
        assert_eq!(read(&wide_code,&wide).value(PhotoFilterKind::Saturation),Some(85.));
        let shared=crate::SharedPageCode::new(wide_code);
        let raw=crate::CascadeLens::from_shared(&shared,1440.).with_container_geometry(&wide).get(a,crate::CascadeState::Default,"filter").unwrap().resolved_value;
        assert!(raw.contains("blur(4px)"),"{raw}");
        before.style.layer_blur=2.;
        let mut after=before.clone();after.style.layer_blur=6.;
        patch_document_filter_with_geometry(&project,&mut code,&before,&after,1440.,Some(&narrow)).unwrap();
        let shared=crate::SharedPageCode::new(code.clone());
        let raw=crate::CascadeLens::from_shared(&shared,1440.).with_container_geometry(&narrow).get(a,crate::CascadeState::Default,"filter").unwrap().resolved_value;
        assert!(raw.contains("contrast")&&raw.contains("blur(6px)")&&!raw.contains("blur(2px)"),"{raw}");
        let mut tinted=after.clone();tinted.style.color_filter=Some(ColorFilter{kind:ColorFilterKind::Tint([67,133,255,255]),strength:1.});
        patch_document_filter_with_geometry(&project,&mut code,&after,&tinted,1440.,Some(&narrow)).unwrap();
        let shared=crate::SharedPageCode::new(code);
        let preview=document_filter_preview_with_geometry(&project,&shared,a,1440.,Some(&narrow));
        assert!(preview.filter.is_some_and(|f|matches!(f.kind,ColorFilterKind::Tint(_))));
        let value=preview.value_with_tint(Some("url(#test)"));
        assert!(value.contains("contrast")&&value.contains("blur(6px)")&&value.contains("url(#test)"),"{value}");
    }

    #[test]
    fn photo_filters_stack_in_order_and_remove_only_the_targeted_function() {
        let a=Uuid::new_v4();let b=Uuid::new_v4();
        let html=format!(r#"<main><div class="shared" data-d="{a}"></div><div class="shared" data-d="{b}"></div></main>"#);
        let css=".shared{filter:brightness(110%) contrast(115%) saturate(85%) url(#custom) drop-shadow(1px 2px 3px #222) blur(2px)} .shared:hover{filter:invert(50%)}".to_owned();
        let mut code=PageCode{html,css:css.clone(),js:String::new()};
        let read=|c:&PageCode,id|read_photo_filter_chain(&crate::SharedPageCode::new(c.clone()),id,960.,None).unwrap();
        assert_eq!(read(&code,a).kinds(),vec![PhotoFilterKind::Brightness,PhotoFilterKind::Contrast,PhotoFilterKind::Saturation]);
        assert!((read(&code,a).value(PhotoFilterKind::Brightness).unwrap()-110.).abs()<1e-6);
        for (kind,value) in [(PhotoFilterKind::Hue,45.),(PhotoFilterKind::Grayscale,35.),(PhotoFilterKind::Sepia,25.),(PhotoFilterKind::Invert,30.)]{
            assert!(patch_photo_filter(&mut code,a,960.,kind,Some(value),None).unwrap());
        }
        let before=code.clone();
        assert!(patch_photo_filter(&mut code,a,960.,PhotoFilterKind::Contrast,None,None).unwrap());
        assert!(!read(&code,a).contains(PhotoFilterKind::Contrast));
        let shared=crate::SharedPageCode::new(code.clone());
        let lens=crate::CascadeLens::from_shared(&shared,960.);
        let own=lens.get(a,crate::CascadeState::Default,"filter").unwrap().resolved_value;
        let other=lens.get(b,crate::CascadeState::Default,"filter").unwrap().resolved_value;
        assert!(own.contains("url(#custom)")||own.contains("url(\"#custom\")"),"{own}");
        assert!(own.contains("drop-shadow")&&own.contains("blur("),"{own}");
        let indexes=["brightness","saturate","url(","drop-shadow","blur(","hue-rotate","grayscale","sepia","invert"]
            .map(|token|own.find(token).unwrap());
        assert!(indexes.windows(2).all(|w|w[0]<w[1]),"{own}");
        assert!(other.contains("contrast")&&!other.contains("hue-rotate"));
        assert!(lens.get(a,crate::CascadeState::Hover,"filter").unwrap().resolved_value.contains("invert"));
        assert!(!patch_photo_filter(&mut code,a,960.,PhotoFilterKind::Hue,Some(45.),None).unwrap());
        assert_ne!(code,before);
        assert!(code.css.contains(".shared"));
    }

    #[test]
    fn photo_filter_variables_preserve_unedited_expressions_and_detach_only_changed_slot() {
        let a=Uuid::new_v4();let b=Uuid::new_v4();
        let mut code=PageCode{
            html:format!(r#"<div class="shared" data-d="{a}"></div><div class="shared" data-d="{b}"></div>"#),
            css:":root{--bright:110%;--pair:contrast(115%) saturate(85%)}.shared{filter:brightness(var(--bright)) var(--pair) blur(2px)}".into(),
            js:String::new(),
        };
        let shared=crate::SharedPageCode::new(code.clone());
        let chain=read_photo_filter_chain(&shared,a,960.,None).unwrap();
        assert_eq!(chain.value(PhotoFilterKind::Brightness),Some(110.));
        assert_eq!(chain.value(PhotoFilterKind::Contrast),Some(115.));
        assert!(patch_photo_filter(&mut code,a,960.,PhotoFilterKind::Invert,Some(0.),None).unwrap());
        let shared=crate::SharedPageCode::new(code.clone());
        let lens=crate::CascadeLens::from_shared(&shared,960.);
        let raw=lens.get(a,crate::CascadeState::Default,"filter").unwrap().raw_value;
        assert!(raw.contains("var(--bright)")&&raw.contains("var(--pair)"),"{raw}");
        assert!(patch_photo_filter(&mut code,a,960.,PhotoFilterKind::Contrast,None,None).unwrap());
        let shared=crate::SharedPageCode::new(code.clone());
        let lens=crate::CascadeLens::from_shared(&shared,960.);
        let raw=lens.get(a,crate::CascadeState::Default,"filter").unwrap().raw_value;
        assert!(raw.contains("var(--bright)")&&!raw.contains("var(--pair)")&&raw.contains("saturate"),"{raw}");
        assert!(lens.get(b,crate::CascadeState::Default,"filter").unwrap().raw_value.contains("var(--pair)"));
        assert_eq!(read_photo_filter_chain(&shared,a,960.,None).unwrap().value(PhotoFilterKind::Invert),Some(0.));
    }

    #[test]
    fn photo_filter_duplicate_custom_or_invalid_values_do_not_mutate_source() {
        let a=Uuid::new_v4();
        let mut code=PageCode{html:format!(r#"<div data-d="{a}" class="shape"></div>"#),
            css:".shape{filter:grayscale(20%) grayscale(40%) hue-rotate(.5turn) brightness(2.5)}".into(),js:String::new()};
        let chain=read_photo_filter_chain(&crate::SharedPageCode::new(code.clone()),a,960.,None).unwrap();
        assert!(!chain.editable(PhotoFilterKind::Grayscale));
        assert_eq!(chain.value(PhotoFilterKind::Hue),Some(180.));
        assert_eq!(chain.value(PhotoFilterKind::Brightness),Some(250.));
        let before=code.clone();
        assert!(patch_photo_filter(&mut code,a,960.,PhotoFilterKind::Grayscale,None,None).is_err());
        assert!(patch_photo_filter(&mut code,a,960.,PhotoFilterKind::Brightness,Some(-5.),None).is_err());
        assert_eq!(code,before);
        assert!(patch_photo_filter(&mut code,a,960.,PhotoFilterKind::Hue,Some(-45.),None).unwrap());
        assert!(code.css.contains("grayscale"));
    }

    #[test]
    fn adding_and_removing_tint_preserves_direct_colour_adjustments() {
        let project=Project::new("Stack".into(),crate::Viewport{width:960,height:540},crate::Appearance::Light).unwrap();
        let mut before=crate::empty_element(crate::ElementKind::Box,crate::Rect{x:0.,y:0.,width:100.,height:100.});
        before.style.color_filter=Some(ColorFilter{kind:ColorFilterKind::Grayscale,strength:0.4});
        before.style.layer_blur=2.;
        let a=before.id;
        let mut code=PageCode{html:format!(r#"<div data-d="{a}" class="shape"></div>"#),
            css:".shape{filter:grayscale(40%) contrast(115%) blur(2px)}".into(),js:String::new()};
        let mut tinted=before.clone();
        tinted.style.color_filter=Some(ColorFilter{kind:ColorFilterKind::Tint([67,133,255,255]),strength:1.});
        patch_document_filter(&project,&mut code,&before,&tinted,960.).unwrap();
        let shared=crate::SharedPageCode::new(code.clone());
        let lens=crate::CascadeLens::from_shared(&shared,960.);
        let raw=lens.get(a,crate::CascadeState::Default,"filter").unwrap().resolved_value;
        assert!(raw.contains("grayscale")&&raw.contains("contrast")&&raw.contains("blur(")&&raw.contains("desegnos-tint"),"{raw}");
        let mut cleared=tinted.clone();cleared.style.color_filter=None;
        patch_document_filter(&project,&mut code,&tinted,&cleared,960.).unwrap();
        let shared=crate::SharedPageCode::new(code);
        let lens=crate::CascadeLens::from_shared(&shared,960.);
        let raw=lens.get(a,crate::CascadeState::Default,"filter").unwrap().resolved_value;
        assert!(raw.contains("grayscale")&&raw.contains("contrast")&&raw.contains("blur(")&&!raw.contains("desegnos-tint"),"{raw}");
    }

    #[test]
    fn removing_layer_blur_reveals_the_shared_filter_after_an_editor_edit() {
        use crate::{Appearance, Command, ElementPatch, Session};
        let project = Project::new(
            "Shared filter".into(), crate::Viewport { width: 1280, height: 720 }, Appearance::Light,
        ).unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        let layer = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let css = "button { filter: grayscale(0.3); }";
        let mut session = Session::new(project).unwrap();
        session.execute(session.project().revision, Command::SetLayoutCode {
            page_id, size_id, code: PageCode {
                html: format!(r#"<button data-d="{layer}">A</button><button data-d="{sibling}">B</button>"#),
                css: css.into(), js: String::new(),
            },
        }).unwrap();
        let apply_blur = |session: &mut Session, amount| {
            let mut view = crate::document_layer_projection(session.project(), page_id, size_id, layer).unwrap();
            view.style.layer_blur = amount;
            session.execute(session.project().revision, Command::UpdateElements {
                page_id, patches: vec![ElementPatch {
                    id: layer, size_id: Some(size_id), style: Some(view.style), ..Default::default()
                }],
            }).unwrap();
        };
        let source = |session: &Session| session.project().page(page_id).unwrap()
            .size(size_id).unwrap().code().unwrap().css.clone();
        apply_blur(&mut session, 4.0);
        let with_blur = source(&session);
        assert!(with_blur.contains("blur("));
        session.end_history_step();
        apply_blur(&mut session, 0.0);
        assert_eq!(source(&session).trim(), css);
        session.undo().unwrap();
        assert_eq!(source(&session), with_blur);
    }

    #[test]
    fn read_element_document_filter_reads_committed_tint_and_cleared_state() {
        let project = crate::Project::blank("Tint test".into(), crate::Appearance::Light).unwrap();
        let layer_id = Uuid::new_v4();
        let tint_kind = ColorFilterKind::tint_from_hex("#20a060").unwrap();
        let filter = ColorFilter { kind: tint_kind, strength: 0.65 };
        let tint_id = filter.tint_id().unwrap();
        let def = filter.svg_definition(&tint_id);
        let code = crate::SharedPageCode::new(PageCode {
            html: format!(
                r#"<!doctype html><html><body><div data-d="{layer_id}"></div><svg data-desegnos-tint-defs="" aria-hidden="true" width="0" height="0"><defs>{def}</defs></svg></body></html>"#
            ),
            css: format!(r#"[data-d="{layer_id}"] {{ filter: url(#{tint_id}); }}"#),
            js: String::new(),
        });
        let (read, pin) = read_element_document_filter(&project, &code, layer_id, 1440.0)
            .expect("committed tint must be read from PageCode");
        assert_eq!(read.kind.tint_hex().as_deref(), Some("#20a060"));
        assert!((read.strength - 0.65).abs() < 1e-6);
        assert_eq!(pin, None);
        let chain = format!(r#"[data-d="{layer_id}"] {{ filter: blur(2px) url(#{tint_id}) drop-shadow(1px 2px 3px black); }}"#);
        let chained = crate::SharedPageCode::new(PageCode {
            html: code.html.clone(), css: chain, js: String::new(),
        });
        let preview = document_filter_preview(&project, &chained, layer_id, 1440.0);
        assert_eq!(preview.filter, Some(filter));
        let hovered = preview.value_with_tint(Some("url(#preview)"));
        let cleared = preview.value_with_tint(None);
        assert!(hovered.starts_with("blur(2px) url(#preview) drop-shadow("), "{hovered}");
        assert_eq!(hovered.replace(" url(#preview)", ""), cleared);
        assert!(!cleared.contains(&tint_id));


        let cleared = crate::SharedPageCode::new(PageCode {
            html: format!(r#"<!doctype html><html><body><div data-d="{layer_id}"></div></body></html>"#),
            css: format!(r#"[data-d="{layer_id}"] {{ filter: none; }}"#),
            js: String::new(),
        });
        assert_eq!(read_element_document_filter(&project, &cleared, layer_id, 1440.0), None);
    }

    #[test]
    fn unified_css_filter_chain_preserves_order_and_enforces_var_policy() {
        let id = Uuid::new_v4();
        let per_item = crate::SharedPageCode::new(PageCode {
            html: format!(r#"<main><div data-d="{id}"></div></main>"#),
            css: format!(
                r#":root {{ --lum: 1.25; --sat: 1.4; }}
[data-d="{id}"] {{ backdrop-filter: brightness(var(--lum)) blur(10px) saturate(var(--sat)); }}"#
            ),
            js: String::new(),
        });
        let mut chain = CssFilterChain::parse_for_project(
            None,
            &per_item,
            id,
            1440.0,
            "backdrop-filter",
            Some("-webkit-backdrop-filter"),
            None,
        )
        .expect("parse per-item var backdrop-filter");
        chain.set_blur_px(4.0, VarFilterPolicy::PreserveTokenOrRefuse).unwrap();
        assert_eq!(
            chain.to_css(),
            "brightness(var(--lum)) blur(4px) saturate(var(--sat))"
        );
        chain.set_blur_px(0.0, VarFilterPolicy::PreserveTokenOrRefuse).unwrap();
        assert_eq!(
            chain.to_css(),
            "brightness(var(--lum)) saturate(var(--sat))"
        );

        let whole_var = crate::SharedPageCode::new(PageCode {
            html: format!(r#"<main><div data-d="{id}"></div></main>"#),
            css: format!(
                r#":root {{ --fx: blur(10px) saturate(1.4); }}
[data-d="{id}"] {{ backdrop-filter: var(--fx); }}"#
            ),
            js: String::new(),
        });
        let mut strict = CssFilterChain::parse_for_project(
            None,
            &whole_var,
            id,
            1440.0,
            "backdrop-filter",
            Some("-webkit-backdrop-filter"),
            None,
        )
        .expect("parse whole-list var backdrop-filter");
        assert!(
            strict.set_blur_px(6.0, VarFilterPolicy::PreserveTokenOrRefuse).is_err(),
            "PreserveTokenOrRefuse must refuse flattening whole-list var(--fx)"
        );
        strict.set_blur_px(6.0, VarFilterPolicy::DetachSingleVarExpansion).unwrap();
        assert_eq!(strict.to_css(), "blur(6px) saturate(1.4)");
    }
}
