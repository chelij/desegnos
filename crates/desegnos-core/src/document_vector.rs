//! Edit the SVG document itself. The artwork's path data is the geometry source;
//! only controls which SVG cannot express need editor metadata.
use crate::code_index::{
    escape_html_text, find_closing_raw_tag, find_tag_end, patch_opening_tag_attrs,
};
use crate::{Error, PageCode, PathNode, Rect, Result, VectorPath};
use dom_query::{Document, NodeRef};
use std::{fmt::Write, ops::Range};
use uuid::Uuid;

#[path="document_boolean.rs"]
mod boolean;
pub use boolean::{BooleanCombine,BooleanOperand,BooleanPaint,combine_document_vectors,document_compound_paths,update_document_compound,normalize_compound_paths};
#[path="document_stroke.rs"]
mod stroke;
#[path="document_icon.rs"]
mod icon;
#[path="document_parametric.rs"]
mod parametric;
pub use parametric::{ParametricKind,ParametricShape,insert_document_parametric_shape,document_parametric_shape,update_document_parametric_shape,convert_document_parametric_shape};
pub(crate) use parametric::{refresh_parametric_shape,parametric_from_owner};
pub use icon::{DocumentIconOwnership,document_icon_ownership,insert_document_icon,update_document_icon_paint};
pub use stroke::{DocumentStrokeGeometry,DocumentStrokeEdit,document_stroke_geometry,document_stroke_geometry_for_width,set_document_stroke,document_box_stroke_base};
pub(crate) use stroke::{refresh_vector_markers,refresh_vector_stroke_width,box_stroke_alignment,restore_box_stroke_base,set_box_stroke_align,reconcile_box_stroke_alignments};
const END_HANDLES: &str = "data-d-pen-end-handles";
const CORNERS: &str = "data-d-pen-corners";

#[derive(serde::Serialize, serde::Deserialize)]
struct RoundedCorners {
    path: VectorPath,
    size: [f64; 2],
    radii: crate::elements::CornerRadii,
}

impl RoundedCorners {
    fn painted(&self) -> VectorPath {
        self.path.rounded(self.size[0], self.size[1], self.radii)
    }
}

fn read_corners(node: NodeRef<'_>, d: &str, units: Units) -> Option<RoundedCorners> {
    let data = serde_json::from_str::<RoundedCorners>(&node.attr(CORNERS)?).ok()?;
    data.path.validate().ok()?;
    if !data.size.iter().all(|s| s.is_finite() && *s > 0.) {
        return None;
    }
    // If Code now supplies different artwork, stale editor data is not authoritative.
    (svg_d(&data.painted(), units) == d).then_some(data)
}

/// Render existing model artwork for canonical migration. Normal paths store only painted
/// SVG plus invisible terminal controls. Corner-rounded paths also need the original corners.
pub(crate) fn project_document_pen(
    path: &VectorPath,
    rect: Rect,
    radii: crate::elements::CornerRadii,
) -> (String, String) {
    let units = Units {
        origin: [0.; 2],
        dimensions: [1000.; 2],
    };
    let corners = RoundedCorners {
        path: path.clone(),
        size: [rect.width, rect.height],
        radii,
    };
    let rendered = corners.painted();
    let data = if rendered != *path {
        serde_json::to_string(&corners)
            .ok()
            .map(|s| format!(" {CORNERS}=\"{}\"", attr(&s)))
    } else {
        end_handles(path).map(|s| format!(" {END_HANDLES}=\"{}\"", attr(&s)))
    };
    (svg_d(&rendered, units), data.unwrap_or_default())
}

pub(crate) fn project_document_clip_d(path: &VectorPath) -> String {
    svg_d(path, Units::NORMALIZED)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentVector {
    Pen,
    Clip,
}

/// Editor intent not encoded by SVG geometry itself. Explicit modes remain
/// on the actual path node, while anchors and handles still come solely from d.
#[derive(Clone,Copy,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
#[serde(rename_all="snake_case")]
pub enum VectorHandleMode { Mirrored, AngleOnly, Disconnected }

pub type VectorHandleModes=Vec<(usize,usize,VectorHandleMode)>;
const HANDLE_MODES:&str="data-d-handle-modes";

pub fn document_vector_handle_modes(code:&PageCode,id:Uuid,is_clip:bool)->Result<VectorHandleModes>{
    let doc=Document::from(code.html.as_str());
    let node=if is_clip{clip_path(&doc,id)?}else{layer(&doc,id)?.and_then(pen_svg).and_then(pen_path)};
    let Some(raw)=node.and_then(|n|n.attr(HANDLE_MODES))else{return Ok(Vec::new())};
    let modes=serde_json::from_str::<VectorHandleModes>(&raw).unwrap_or_default();
    Ok(if modes.len()<=2048{modes}else{Vec::new()})
}
pub fn set_document_vector_handle_modes(code:&PageCode,id:Uuid,is_clip:bool,modes:&[(usize,usize,VectorHandleMode)])->Result<PageCode>{
    let doc=Document::from(code.html.as_str());let owner=layer(&doc,id)?.ok_or_else(invalid)?;check_editable(owner)?;
    let node=if is_clip{clip_path(&doc,id)?}else{pen_svg(owner).and_then(pen_path)}.ok_or_else(invalid)?;
    if modes.len()>2048{return Err(invalid())}
    let encoded=(!modes.is_empty()).then(||serde_json::to_string(modes)).transpose().map_err(|_|invalid())?;
    if node.attr(HANDLE_MODES).as_deref()==encoded.as_deref(){return Ok(code.clone())}
    let scope=if is_clip{0..code.html.len()}else{layer_range(&code.html,id)?};
    let mut next=code.clone();next.html=patch_svg_attrs(&code.html,scope,&doc,node,None,&[(HANDLE_MODES,encoded.as_deref())])?;Ok(next)
}

fn invalid() -> Error {
    Error("This SVG cannot be edited with the Pen tool. It is unchanged in Code.".into())
}

fn layer<'a>(doc: &'a Document, id: Uuid) -> Result<Option<NodeRef<'a>>> {
    let selected = doc.select(&format!("[data-d='{id}'],[data-desegnos-id='{id}']"));
    match selected.nodes() {
        [] => Ok(None),
        [node] if node.node_name().as_deref() != Some("template") => Ok(Some(*node)),
        _ => Err(invalid()),
    }
}

fn is_tag(node: &NodeRef<'_>, tag: &str) -> bool {
    node.node_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(tag))
}

pub(crate) fn pen_svg<'a>(layer: NodeRef<'a>) -> Option<NodeRef<'a>> {
    if is_tag(&layer, "svg") {
        return Some(layer);
    }
    let mut svgs = layer
        .children()
        .into_iter()
        .filter(|node| is_tag(node, "svg"));
    let first = svgs.next()?;
    svgs.next().is_none().then_some(first)
}

pub(crate) fn pen_path<'a>(svg: NodeRef<'a>) -> Option<NodeRef<'a>> {
    let mut paths = svg.children().into_iter().filter(|node| {
        (is_tag(node, "path") || is_tag(node, "line")) && !node.has_attr("data-d-seam")
    });
    let first = paths.next()?;
    paths.next().is_none().then_some(first)
}

fn clip_path(doc: &Document, id: Uuid) -> Result<Option<NodeRef<'_>>> {
    let result = doc.select(&format!("clipPath[id='d-clip-{id}'] > path"));
    match result.nodes() {
        [] => Ok(None),
        [path] => Ok(Some(*path)),
        _ => Err(invalid()),
    }
}

#[derive(Clone, Copy)]
struct Units {
    origin: [f64; 2],
    dimensions: [f64; 2],
}

impl Units {
    const NORMALIZED: Self = Self {
        origin: [0.; 2],
        dimensions: [1.; 2],
    };
    fn from_viewbox(svg: NodeRef<'_>) -> Result<Self> {
        let value = svg.attr("viewBox").ok_or_else(invalid)?;
        let values = value
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .map(str::parse::<f64>)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| invalid())?;
        match values[..] {
            [x, y, w, h] if values.iter().all(|v| v.is_finite()) && w > 0. && h > 0. => Ok(Self {
                origin: [x, y],
                dimensions: [w, h],
            }),
            _ => Err(invalid()),
        }
    }
    fn apply(self, [x, y]: [f64; 2]) -> [f64; 2] {
        [
            self.origin[0] + x * self.dimensions[0],
            self.origin[1] + y * self.dimensions[1],
        ]
    }
    fn invert(self, [x, y]: [f64; 2]) -> [f64; 2] {
        [
            (x - self.origin[0]) / self.dimensions[0],
            (y - self.origin[1]) / self.dimensions[1],
        ]
    }
}

/// Render with shortest-roundtrip floating point text, not the display-rounded CSS precision.
fn svg_d(path: &VectorPath, units: Units) -> String {
    let fmt = |p: [f64; 2]| {
        let [x, y] = units.apply(p);
        format!("{x} {y}")
    };
    let at = |n: PathNode| [n.x, n.y];
    let first = path.nodes[0];
    let mut out = format!("M {}", fmt(at(first)));
    let segments = path
        .nodes
        .iter()
        .copied()
        .zip(path.nodes.iter().copied().cycle().skip(1));
    let count = path.nodes.len() - usize::from(!path.closed);
    for (a, b) in segments.take(count) {
        match (a.out_handle, b.in_handle) {
            (None, None) => write!(out, " L {}", fmt(at(b))),
            (outgoing, incoming) => write!(
                out,
                " C {} {} {}",
                fmt(outgoing.unwrap_or(at(a))),
                fmt(incoming.unwrap_or(at(b))),
                fmt(at(b)),
            ),
        }
        .expect("writing to String");
    }
    if path.closed {
        out.push_str(" Z");
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token {
    Command(u8),
    Number(f64),
}

fn path_tokens(mut source: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    while !source.is_empty() {
        source = source.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let bytes = source.as_bytes();
        let Some(&first) = bytes.first() else { break };
        if first.is_ascii_alphabetic() {
            tokens.push(Token::Command(first));
            source = &source[1..];
        } else {
            let mut end = usize::from(matches!(first, b'+' | b'-'));
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            if bytes.get(end) == Some(&b'.') {
                end += 1;
                while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
            }
            if end > 0 && matches!(bytes.get(end), Some(b'e' | b'E')) {
                end += 1;
                if matches!(bytes.get(end), Some(b'+' | b'-')) {
                    end += 1;
                }
                while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
            }
            if end == 0 {
                return None;
            }
            let value = source[..end]
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())?;
            tokens.push(Token::Number(value));
            source = &source[end..];
        }
        if tokens.len() > 512 * 7 + 4 {
            return None;
        }
    }
    Some(tokens)
}

fn parse_d(d: &str, units: Units) -> Result<VectorPath> {
    let tokens = path_tokens(d).ok_or_else(invalid)?;
    let mut it = tokens.into_iter().peekable();
    let node = |it: &mut std::iter::Peekable<std::vec::IntoIter<Token>>| -> Result<[f64; 2]> {
        let (Some(Token::Number(x)), Some(Token::Number(y))) = (it.next(), it.next()) else {
            return Err(invalid());
        };
        Ok(units.invert([x, y]))
    };
    if it.next() != Some(Token::Command(b'M')) {
        return Err(invalid());
    }
    let [x, y] = node(&mut it)?;
    let mut nodes = vec![PathNode::corner(x, y)];
    let mut closing = false;
    while let Some(Token::Command(command)) = it.next() {
        if command == b'Z' || command == b'z' {
            if it.next().is_some() {
                return Err(invalid());
            }
            closing = true;
            break;
        }
        let (out_handle, in_handle) = match command {
            b'C' => (Some(node(&mut it)?), Some(node(&mut it)?)),
            b'L' => (None, None),
            _ => return Err(invalid()),
        };
        let [x, y] = node(&mut it)?;
        let tail = nodes.last_mut().expect("starts with M");
        tail.out_handle = out_handle.filter(|p| *p != [tail.x, tail.y]);
        let incoming = in_handle.filter(|p| *p != [x, y]);
        if [x, y] == [nodes[0].x, nodes[0].y]
            && matches!(it.peek(), Some(Token::Command(b'Z' | b'z')))
        {
            nodes[0].in_handle = incoming;
        } else {
            nodes.push(PathNode {
                x,
                y,
                in_handle: incoming,
                out_handle: None,
            });
        }
        if it
            .peek()
            .is_some_and(|item| matches!(item, Token::Number(_)))
        {
            return Err(invalid()); // Additional implicit segments are not generated by Pen.
        }
    }
    let path = VectorPath {
        nodes,
        closed: closing,
    };
    path.validate()?;
    Ok(path)
}

fn restore_ends(path: &mut VectorPath, node: NodeRef<'_>) -> Result<()> {
    if !path.closed
        && let Some(data) = node.attr(END_HANDLES)
    {
        let [incoming, outgoing] =
            serde_json::from_str::<[Option<[f64; 2]>; 2]>(&data).map_err(|_| invalid())?;
        path.nodes[0].in_handle = incoming;
        path.nodes.last_mut().expect("valid SVG path").out_handle = outgoing;
        path.validate()?;
    }
    Ok(())
}

fn end_handles(path: &VectorPath) -> Option<String> {
    if path.closed {
        return None;
    }
    let values = [path.nodes.first()?.in_handle, path.nodes.last()?.out_handle];
    values
        .iter()
        .any(Option::is_some)
        .then(|| serde_json::to_string(&values).expect("validated finite handles"))
}

pub fn document_vector_path(
    code: &PageCode,
    id: Uuid,
    kind: DocumentVector,
) -> Result<Option<VectorPath>> {
    let doc = Document::from(code.html.as_str());
    let Some(owner) = layer(&doc, id)? else {
        return Ok(None);
    };
    let (path_node, units) = match kind {
        DocumentVector::Pen => {
            if owner.attr("data-d-icon").is_some_and(|v|v.starts_with("lucide:")) {return Ok(None);}
            let Some(svg) = pen_svg(owner) else {
                return Ok(None);
            };
            let Some(path) = pen_path(svg).filter(|node| is_tag(node, "path")) else {
                return Ok(None);
            };
            (path, Units::from_viewbox(svg)?)
        }
        DocumentVector::Clip => {
            let Some(path) = clip_path(&doc, id)? else {
                return Ok(None);
            };
            (path, Units::NORMALIZED)
        }
    };
    let d = path_node.attr("d").ok_or_else(invalid)?;
    if kind == DocumentVector::Pen
        && let Some(corners) = read_corners(path_node, &d, units)
    {
        return Ok(Some(corners.path));
    }
    let mut path = parse_d(&d, units)?;
    restore_ends(&mut path, path_node)?;
    Ok(Some(path))
}

/// Resolve a single visible SVG contour into the mask wrapper's measured
/// border box. Never fall back to a rectangle for an unsupported SVG shape:
/// the editor's ordinary projection may classify an uneditable path as Box.
pub fn document_mask_vector(code:&crate::SharedPageCode,id:Uuid,rect:Rect,width:f64)->Result<Option<VectorPath>>{
    let Some(mut paths)=document_vector_contours(code,id,rect,width)? else{return Ok(None)};
    if paths.len()!=1{return Err(Error("A mask needs one closed contour. Use a single shape or edit its clip in Code.".into()));}
    Ok(paths.pop())
}
fn document_vector_contours(
    code:&crate::SharedPageCode,id:Uuid,rect:Rect,width:f64,
)->Result<Option<Vec<VectorPath>>>{
    let doc=Document::from(code.html.as_str());
    let Some(owner)=layer(&doc,id)? else{return Ok(None);};
    let declared=code.layer_index()?.get(id).is_some_and(|entry|
        matches!(entry.editor_kind.as_deref(),Some("path"|"line")));
    if !is_tag(&owner,"svg")&&!declared{return Ok(None);}
    let unsupported=||Error("This SVG mask needs one closed, editable M/L/C contour. Multiple contours, unsupported commands or internal transforms need Code.".into());
    let svg=pen_svg(owner).ok_or_else(unsupported)?;
    let path_node=pen_path(svg).filter(|node|is_tag(node,"path")).ok_or_else(unsupported)?;
    // Reject additional drawable children and inner coordinate systems.
    // Native Pen's anti-alias seam is not separate mask geometry.
    if svg.children().iter().any(|node|node.is_element()&&node.id!=path_node.id
        && !(node.has_attr("data-d-seam")||node.has_attr("data-d-stroke-decoration")||is_tag(node,"defs")||is_tag(node,"title")||is_tag(node,"desc"))){
        return Err(unsupported());
    }
    let invalid_attr=|node:NodeRef<'_>,name:&str|node.attr(name).is_some_and(|v|!v.trim().is_empty()&&v.trim()!="none");
    if ["transform","clip-path","mask"].iter().any(|name|invalid_attr(path_node,name))||
        (svg.id!=owner.id&&["transform","clip-path","mask"].iter().any(|name|invalid_attr(svg,name))){
        return Err(unsupported());
    }
    let forbidden=|name:&str,value:&str|matches!(name,"transform"|"rotate"|"scale"|"translate"|"clip-path"|"mask"|"mask-image"|"d")
        && value.trim()!="none";
    let rules=crate::CssDocument::parse(&code.css);
    for node in std::iter::once(path_node).chain((svg.id!=owner.id).then_some(svg)){
        if node.attr("style").is_some_and(|style|crate::css_ast::parse_inline_style_declarations(&style)
            .iter().any(|d|forbidden(&d.property,&d.value))){return Err(unsupported());}
        if rules.rules.iter().any(|rule|rule.declarations.iter().any(|d|forbidden(&d.property,&d.value))
            && rule.selectors.iter().any(|sel|doc.try_select(&sel.base_selector).is_some_and(|selected|
                selected.nodes().iter().any(|candidate|candidate.id==node.id)))){
            return Err(unsupported());
        }
    }
    let lens=crate::CascadeLens::from_shared(code,width);
    for prop in ["clip-path","mask-image","-webkit-mask-image"]{
        if lens.get(id,crate::CascadeState::Default,prop).is_some_and(|d|d.resolved_value.trim()!="none"){
            return Err(Error("This SVG already has a custom CSS clip or mask. Edit its contour in Code.".into()));
        }
    }
    if svg.id!=owner.id{
        // The editable native Pen wrapper fills its border box with SVG.
        // Padding/borders would make the source viewport smaller than the
        // measured wrapper geometry; refuse instead of stretching the path.
        for prop in ["padding-top","padding-right","padding-bottom","padding-left","border-top-width","border-right-width","border-bottom-width","border-left-width"]{
            if lens.get(id,crate::CascadeState::Default,prop).is_some_and(|d|!matches!(d.resolved_value.trim(),"0"|"0px"|"none")){
                return Err(Error("The SVG wrapper has padding or borders. Use its SVG layer directly as a mask.".into()));
            }
        }
        for axis in ["width","height"]{
            let inline=svg.attr("style").and_then(|raw|crate::css_ast::parse_inline_style_declarations(&raw).into_iter().find(|d|d.property==axis).map(|d|d.value));
            let css=rules.rules.iter().rev().find_map(|rule|{
                if rule.selectors.iter().any(|sel|doc.try_select(&sel.base_selector).is_some_and(|selection|selection.nodes().iter().any(|node|node.id==svg.id))){
                    rule.declarations.iter().rev().find(|d|d.property==axis).map(|d|d.value.clone())
                }else{None}
            });
            let value=inline.or(css).or_else(||svg.attr(axis).map(|v|v.to_string()));
            if value.as_deref().is_none_or(|v|v.trim()!="100%"){
                return Err(Error("The inner SVG does not fill its wrapper. Use the SVG layer itself as a mask.".into()));
            }
        }
    }
    let units=Units::from_viewbox(svg).map_err(|_|unsupported())?;
    let d=path_node.attr("d").ok_or_else(unsupported)?;
    // Use the rendered path including rounded native corners, rather than
    // their editable pre-rounding metadata.
    let mut paths=boolean::parse_contours(&d,units).map_err(|_|unsupported())?;
    if paths.iter().any(|p|!p.closed||p.nodes.len()<2){return Err(Error("Close the vector path before using it as a mask.".into()));}
    let raw=svg.attr("preserveAspectRatio");
    let mut parts=raw.as_deref().unwrap_or("xMidYMid meet").split_ascii_whitespace();
    let align=parts.next().unwrap_or("xMidYMid");
    if align!="none"{
        let mode=parts.next().unwrap_or("meet");
        // A slice can cut the original geometry at the SVG viewport. A
        // single normalized clip path does not encode that intersection.
        if mode!="meet"||parts.next().is_some(){return Err(Error("Use SVG preserveAspectRatio meet or none for an editable mask.".into()));}
        let ax=if align.starts_with("xMin"){0.}else if align.starts_with("xMid"){0.5}else if align.starts_with("xMax"){1.}else{return Err(unsupported());};
        let ay=if align.ends_with("YMin"){0.}else if align.ends_with("YMid"){0.5}else if align.ends_with("YMax"){1.}else{return Err(unsupported());};
        let scale=(rect.width/units.dimensions[0]).min(rect.height/units.dimensions[1]);
        let sx=units.dimensions[0]*scale/rect.width;let sy=units.dimensions[1]*scale/rect.height;
        let map=|p:[f64;2]|[p[0]*sx+(1.-sx)*ax,p[1]*sy+(1.-sy)*ay];
        for n in paths.iter_mut().flat_map(|p|&mut p.nodes){let [x,y]=map([n.x,n.y]);n.x=x;n.y=y;n.in_handle=n.in_handle.map(map);n.out_handle=n.out_handle.map(map);}
    }
    for path in &paths{path.validate()?;}
    Ok(Some(paths))
}

pub fn document_vector_line(code: &PageCode, id: Uuid) -> Result<Option<VectorPath>> {
    let doc = Document::from(code.html.as_str());
    let Some(svg) = layer(&doc, id)?.and_then(pen_svg) else {
        return Ok(None);
    };
    let Some(line) = pen_path(svg).filter(|node| is_tag(node, "line")) else {
        return Ok(None);
    };
    let units = Units::from_viewbox(svg)?;
    let coord = |key: &str| -> Result<f64> {
        line.attr(key)
            .map_or(Ok(0.), |value| value.parse::<f64>().map_err(|_| invalid()))
    };
    let [x1, y1] = units.invert([coord("x1")?, coord("y1")?]);
    let [x2, y2] = units.invert([coord("x2")?, coord("y2")?]);
    let path = VectorPath {
        nodes: vec![PathNode::corner(x1, y1), PathNode::corner(x2, y2)],
        closed: false,
    };
    path.validate()?;
    Ok(Some(path))
}

/// SVG presentation values, kept as written so paint servers and CSS variables
/// never round-trip through a hex swatch or a resolved browser color.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPenPaint {
    pub fill: Option<String>,
    pub stroke: Option<String>,
    pub stroke_width: Option<String>,
    pub line_style: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DocumentPenPaintEdit<'a> {
    Fill(Option<&'a str>),
    Stroke(Option<&'a str>),
    StrokeWidth(f64),
}

pub fn document_pen_paint(code: &PageCode, id: Uuid) -> Result<Option<DocumentPenPaint>> {
    let doc = Document::from(code.html.as_str());
    let Some(node) = layer(&doc, id)?.and_then(pen_svg).and_then(pen_path) else {
        return Ok(None);
    };
    Ok(Some(DocumentPenPaint {
        fill: node.attr("data-d-pen-closed-fill").map(|s|s.to_string()).or_else(||stroke::original_vector_paint(node,"fill")),
        stroke: stroke::original_vector_paint(node,"stroke"),
        stroke_width: stroke::original_vector_paint(node,"stroke-width"),
        line_style: stroke::vector_line_style(node),
    }))
}

fn validate_svg_paint(value: &str) -> Result<()> {
    use lightningcss::properties::{Property, PropertyId, svg::SVGPaint};
    use lightningcss::stylesheet::ParserOptions;
    use lightningcss::traits::Parse;
    let parsed = SVGPaint::parse_string(value);
    let supported = match parsed {
        Ok(SVGPaint::Url { url, .. }) => url.url.starts_with('#') && url.url.len() > 1,
        Ok(_) => true,
        Err(_) => {
            matches!(
                value,
                "inherit" | "initial" | "unset" | "revert" | "revert-layer"
            ) || (value.starts_with("var(")
                && !value.contains([';', '{', '}'])
                && Property::parse_string(PropertyId::Fill, value, ParserOptions::default())
                    .is_ok())
        }
    };
    crate::validation::ensure(
        supported,
        "Use a CSS colour, a CSS variable, or an SVG paint defined in this document.",
    )
}

/// Change one property on the SVG paint node without serializing the surrounding document.
/// Clearing paint writes SVG's explicit 'none' rather than exposing inherited defaults.
pub fn update_document_pen_paint(
    code: &PageCode,
    id: Uuid,
    edit: DocumentPenPaintEdit<'_>,
) -> Result<PageCode> {
    let doc = Document::from(code.html.as_str());
    let owner = layer(&doc, id)?.ok_or_else(invalid)?;
    check_editable(owner)?;
    let svg = pen_svg(owner).ok_or_else(invalid)?;
    let node = pen_path(svg).ok_or_else(invalid)?;
    // A presentation attribute cannot win against a declaration on this node;
    // do not claim a successful change when an inline binding owns the value.
    let is_inline_owned = |name: &str| {
        node.attr("style").is_some_and(|style| {
            style
                .split(';')
                .filter_map(|decl| decl.split_once(':'))
                .any(|(prop, _)| prop.trim().eq_ignore_ascii_case(name))
        })
    };
    let width;
    let (key, value, reset_auto_stroke) = match edit {
        DocumentPenPaintEdit::Fill(value) => {
            let path = node.attr("d").ok_or_else(invalid)?;
            let units = Units::from_viewbox(svg)?;
            let value = value.unwrap_or("none").trim();
            validate_svg_paint(value)?;
            let key = if owner.has_attr("data-d-compound") || parse_d(&path, units)?.closed {
                "fill"
            } else {
                "data-d-pen-closed-fill"
            };
            (key, value, false)
        }
        DocumentPenPaintEdit::Stroke(value) => {
            let value = value.unwrap_or("none").trim();
            validate_svg_paint(value)?;
            ("stroke", value, true)
        }
        DocumentPenPaintEdit::StrokeWidth(value) => {
            crate::validation::ensure(
                value.is_finite() && (0. ..=8192.).contains(&value),
                "Stroke width must be a finite number between 0 and 8192 pixels.",
            )?;
            width = value.to_string();
            ("stroke-width", width.as_str(), true)
        }
    };
    crate::validation::ensure(
        !is_inline_owned(key),
        "This SVG paint is set in inline CSS. Edit that declaration in Code.",
    )?;
    stroke::require_presentation(code,&doc,node,&[key])?;
    let managed = stroke::aligned_paint_edit(node,key,value);
    let mut edits = vec![(key, Some(managed.as_ref().map_or(value,|v|v.0.as_str())))];
    if let Some((_,receipt))=&managed{edits.push((receipt,Some(value)));}
    if key=="stroke-width" && !node.has_attr("vector-effect") && !node.has_attr("data-d-stroke-start") && !node.has_attr("data-d-stroke-end"){edits.push(("vector-effect",Some("non-scaling-stroke")));}
    if reset_auto_stroke {
        edits.push(("data-d-pen-auto-stroke", None));
    }
    let mut updated = code.clone();
    updated.html = patch_svg_attrs(
        &code.html,
        layer_range(&code.html, id)?,
        &doc,
        node,
        None,
        &edits,
    )?;
    Ok(updated)
}

/// A discrete vector gesture is one checked layout draft, not a Code typing burst.
pub fn document_vector_command(
    page_id: Uuid,
    size_id: Uuid,
    before: &PageCode,
    after: PageCode,
) -> crate::Command {
    let edit = |old: &str, text: String| {
        (old != text).then(|| crate::CodeDraft {
            expected: old.to_owned(),
            text,
        })
    };
    crate::Command::ApplyCodeDrafts {
        layouts: vec![crate::LayoutCodeDraft {
            page_id,
            size_id,
            html: edit(&before.html, after.html),
            css: edit(&before.css, after.css),
            js: edit(&before.js, after.js),
        }],
    }
}

fn check_editable(node: NodeRef<'_>) -> Result<()> {
    crate::validation::ensure(
        std::iter::once(node)
            .chain(node.ancestors_it(None))
            .all(|n| n.attr("data-d-locked").as_deref() != Some("true")),
        "Unlock the layer before editing its points.",
    )
}

fn tag_spans(html: &str, wanted: &str, closing: bool) -> Vec<Range<usize>> {
    let bytes = html.as_bytes();
    let mut at = 0;
    let mut spans = Vec::new();
    while let Some(rel) = html[at..].find('<') {
        let start = at + rel;
        if html[start..].starts_with("<!--") {
            at = html[start + 4..]
                .find("-->")
                .map_or(html.len(), |i| start + 4 + i + 3);
            continue;
        }
        let close = find_tag_end(bytes, start + 1);
        if close >= bytes.len() {
            break;
        }
        let end = close + 1;
        let tag = html[start + 1..close].trim();
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or_default();
        let is_end = tag.starts_with('/');
        if closing == is_end && name.eq_ignore_ascii_case(wanted) {
            spans.push(start..end);
        }
        at = if !is_end
            && ["script", "style", "textarea", "xmp"]
                .iter()
                .any(|s| name.eq_ignore_ascii_case(s))
        {
            find_closing_raw_tag(html, end, &name.to_ascii_lowercase())
        } else {
            end
        };
    }
    spans
}

fn dom_matches(candidate: &str, expected: &Document) -> bool {
    let parsed = Document::from(candidate);
    parsed.quirks_mode.get() == expected.quirks_mode.get() && parsed.html() == expected.html()
}

fn append_markup(html: &str, markup: &str, at_canvas: bool) -> Result<String> {
    let doc = Document::from(html);
    let generated_root = at_canvas
        .then(|| {
            doc.select(".desegnos-viewport > main.desegnos-page")
                .nodes()
                .first()
                .copied()
        })
        .flatten();
    let root = generated_root
        .or_else(|| doc.select("body").nodes().first().copied())
        .ok_or_else(invalid)?;
    root.append_html(markup);
    let closing = if generated_root.is_some() {
        "main"
    } else {
        "body"
    };
    for at in tag_spans(html, closing, true)
        .into_iter()
        .map(|span| span.start)
        .rev()
        .chain(std::iter::once(html.len()))
    {
        let mut candidate = html.to_owned();
        candidate.insert_str(at, markup);
        if dom_matches(&candidate, &doc) {
            return Ok(candidate);
        }
    }
    Err(invalid())
}

fn patch_svg_attrs(
    html: &str,
    scope: Range<usize>,
    doc: &Document,
    node: NodeRef<'_>,
    replacement_tag: Option<&str>,
    edits: &[(&str, Option<&str>)],
) -> Result<String> {
    let old_tag = node.node_name().ok_or_else(invalid)?;
    if let Some(replacement) = replacement_tag {
        node.rename(replacement);
    }
    for (key, value) in edits {
        if let Some(value) = value {
            node.set_attr(key, value);
        } else {
            node.remove_attr(key);
        }
    }
    let scoped = &html[scope.clone()];
    for span in tag_spans(scoped, &old_tag, false).into_iter().rev() {
        let start = scope.start + span.start;
        let len = span.len();
        let mut candidate = html.to_owned();
        patch_opening_tag_attrs(&mut candidate, start, len, edits)?;
        if let Some(replacement) = replacement_tag {
            candidate.replace_range(start + 1..start + 1 + old_tag.len(), replacement);
            // Most vector geometry is self-closing, but an authored SVG can spell </line>.
            if !scoped[span.clone()].ends_with("/>") {
                for closing in tag_spans(&scoped[span.end..], &old_tag, true) {
                    let at = scope.start + span.end + closing.start + 2;
                    let offset = candidate.len() as isize - html.len() as isize;
                    let Some(at) = at.checked_add_signed(offset) else {
                        continue;
                    };
                    let mut closed = candidate.clone();
                    closed.replace_range(at..at + old_tag.len(), replacement);
                    if dom_matches(&closed, doc) {
                        return Ok(closed);
                    }
                }
            }
        }
        if dom_matches(&candidate, doc) {
            return Ok(candidate);
        }
    }
    Err(invalid())
}

fn layer_range(html: &str, id: Uuid) -> Result<Range<usize>> {
    let slices = crate::focused_page_html(html, &[id]);
    let [slice] = slices.as_slice() else {
        return Err(invalid());
    };
    let start = slice.element.as_ptr() as usize - html.as_ptr() as usize;
    Ok(start..start + slice.element.len())
}

fn attr(value: &str) -> String {
    escape_html_text(value).replace('"', "&quot;")
}

/// Create a free-positioned inline SVG on the selected document layout.
pub fn insert_document_pen(
    code: &PageCode,
    id: Uuid,
    name: &str,
    rect: Rect,
    path: &VectorPath,
) -> Result<PageCode> {
    insert_document_pen_with_fill(code, id, name, rect, path, "#d9d9d9")
}

/// Same document insert with the active Pen fill selected by the editor.
pub fn insert_document_pen_with_fill(
    code: &PageCode,
    id: Uuid,
    name: &str,
    rect: Rect,
    path: &VectorPath,
    fill: &str,
) -> Result<PageCode> {
    crate::elements::validate_element_rect(&rect)?;
    path.validate()?;
    let doc = Document::from(code.html.as_str());
    crate::validation::ensure(
        !id.is_nil() && layer(&doc, id)?.is_none(),
        "This vector layer ID is already used.",
    )?;
    let d = svg_d(path, Units::NORMALIZED);
    let ends = end_handles(path).map_or_else(String::new, |ends| {
        format!(" {END_HANDLES}=\"{}\"", attr(&ends))
    });
    let paint = if path.closed {
        format!("fill=\"{}\"", attr(fill))
    } else {
        r##"fill="none" stroke="#111111" stroke-width="2" vector-effect="non-scaling-stroke" stroke-linecap="round" stroke-linejoin="round""##.into()
    };
    let markup = format!(
        "<div data-d=\"{id}\" data-d-name=\"{}\"><svg width=\"100%\" height=\"100%\" viewBox=\"0 0 1 1\" preserveAspectRatio=\"none\" aria-hidden=\"true\" style=\"display:block;overflow:visible\"><path d=\"{d}\" {paint}{ends}/></svg></div>",
        attr(name),
    );
    let mut draft = code.clone();
    draft.html = append_markup(&code.html, &markup, true)?;
    let css = [
        ("position".into(), Some("absolute".into())),
        ("left".into(), Some(format!("{}px", rect.x))),
        ("top".into(), Some(format!("{}px", rect.y))),
        ("width".into(), Some(format!("{}px", rect.width))),
        ("height".into(), Some(format!("{}px", rect.height))),
    ]
    .into_iter()
    .collect();
    draft.css = crate::patch_managed_css(&code.css, &id.to_string(), None, &css);
    Ok(draft)
}

/// Replace only the layer's SVG geometry (or convert its line to path) and apply
/// the measured freeform bounds change to the exact same scoped document.
pub fn update_document_pen(
    code: &PageCode,
    id: Uuid,
    before: Rect,
    after: Rect,
    path: &VectorPath,
    layout_width: f64,
) -> Result<PageCode> {
    path.validate()?;
    crate::elements::validate_element_rect(&before)?;
    crate::elements::validate_element_rect(&after)?;
    let doc = Document::from(code.html.as_str());
    let owner = layer(&doc, id)?.ok_or_else(invalid)?;
    if owner.has_attr("data-d-compound"){return Err(Error("Edit all compound contours together.".into()));}
    check_editable(owner)?;
    let svg = pen_svg(owner).ok_or_else(invalid)?;
    let node = pen_path(svg).ok_or_else(invalid)?;
    let units = Units::from_viewbox(svg)?;
    let line = is_tag(&node, "line");
    let previous_d = node.attr("d");
    let corners = previous_d
        .as_deref()
        .and_then(|d| read_corners(node, d, units));
    let old_closed = if let Some(corners) = &corners {
        corners.path.closed
    } else if line {
        false
    } else {
        parse_d(previous_d.as_deref().ok_or_else(invalid)?, units)?.closed
    };
    if old_closed!=path.closed && let Some(g)=document_stroke_geometry(code,id){
        let mut cleaned=code.clone();
        if old_closed && g.align!="center"{cleaned=set_document_stroke(&cleaned,id,layout_width,before,DocumentStrokeEdit::Align("center"))?;}
        if !old_closed && g.start!="none"{cleaned=set_document_stroke(&cleaned,id,layout_width,before,DocumentStrokeEdit::Start("none"))?;}
        if !old_closed && g.end!="none"{cleaned=set_document_stroke(&cleaned,id,layout_width,before,DocumentStrokeEdit::End("none"))?;}
        if cleaned!=*code{return update_document_pen(&cleaned,id,before,after,path,layout_width);}
    }
    let corners = corners.map(|corners| RoundedCorners {
        path: path.clone(),
        size: [after.width, after.height],
        radii: corners.radii,
    });
    let (d, corner_attr) = if let Some(corners) = corners {
        (
            svg_d(&corners.painted(), units),
            serde_json::to_string(&corners).ok(),
        )
    } else {
        (svg_d(path, units), None)
    };
    let ends = end_handles(path);
    let mut edits = vec![
        ("d", Some(d.as_str())),
        ("data-d-parametric-shape",None),
        (END_HANDLES, ends.as_deref()),
        (CORNERS, corner_attr.as_deref()),
    ];
    let closed_fill = node.attr("data-d-pen-closed-fill").map(|s| s.to_string());
    let current_fill = node.attr("fill").map(|s| s.to_string());
    if line {
        edits.extend([("x1", None), ("y1", None), ("x2", None), ("y2", None)]);
        if !path.closed {
            edits.push(("fill", Some("none")));
        }
    }
    let stroke_restore = node
        .attr("data-d-pen-auto-stroke")
        .and_then(|value| serde_json::from_str::<[Option<String>; 2]>(&value).ok());
    let stroke_prior = [
        node.attr("stroke").map(|s| s.to_string()),
        node.attr("stroke-width").map(|s| s.to_string()),
    ];
    let stroke_prior_encoded = serde_json::to_string(&stroke_prior).expect("strings serialize");
    if old_closed != path.closed {
        if path.closed {
            edits.push((
                "fill",
                closed_fill
                    .as_deref()
                    .or(current_fill.as_deref())
                    .or(Some("none")),
            ));
            edits.push(("data-d-pen-closed-fill", None));
            if let Some([stroke, width]) = &stroke_restore {
                // Explicit changes the user made while open win over the temporary defaults.
                if node.attr("stroke").as_deref() == Some("#111111")
                    && node.attr("stroke-width").as_deref() == Some("2")
                {
                    edits.extend([
                        ("stroke", stroke.as_deref()),
                        ("stroke-width", width.as_deref()),
                    ]);
                }
                edits.push(("data-d-pen-auto-stroke", None));
            }
        } else {
            edits.extend([
                ("fill", Some("none")),
                ("data-d-pen-closed-fill", current_fill.as_deref()),
            ]);
            if !node.has_attr("stroke") || node.attr("stroke").as_deref() == Some("none") {
                edits.extend([
                    ("stroke", Some("#111111")),
                    ("stroke-width", Some("2")),
                    (
                        "data-d-pen-auto-stroke",
                        Some(stroke_prior_encoded.as_str()),
                    ),
                ]);
            }
        }
    }
    let mut draft = code.clone();
    draft.html = patch_svg_attrs(
        &code.html,
        layer_range(&code.html, id)?,
        &doc,
        node,
        line.then_some("path"),
        &edits,
    )?;
    // The old paint-only seam strip was calculated from previous native neighbors.
    // Do not leave it at its old coordinates after changing this path.
    if previous_d.as_deref() != Some(d.as_str())
        && svg.children().iter().any(|n| n.has_attr("data-d-seam"))
    {
        let updated = Document::from(draft.html.as_str());
        if let Some(svg) = layer(&updated, id)?.and_then(pen_svg)
            && let Some(seam) = svg
                .children()
                .into_iter()
                .find(|n| n.has_attr("data-d-seam"))
        {
            draft.html = remove_svg_node(&draft.html, &updated, seam)?;
        }
    }
    crate::authored_geometry::place_in_document(&mut draft, id, before, after, layout_width, true)?;
    refresh_vector_markers(&draft,id,after)
}

pub(crate) fn clip_rule(id: Uuid) -> String {
    format!(
        "\n/* desegnos:vector-clip {id} */\n[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{clip-path:url(#d-clip-{id})!important;}}\n"
    )
}

fn remove_svg_node(html: &str, doc: &Document, node: NodeRef<'_>) -> Result<String> {
    let tag = node.node_name().ok_or_else(invalid)?;
    node.remove_from_parent();
    let closes = tag_spans(html, &tag, true);
    for open in tag_spans(html, &tag, false).into_iter().rev() {
        if html[open.clone()].ends_with("/>") {
            let mut candidate = html.to_owned();
            candidate.replace_range(open.clone(), "");
            if dom_matches(&candidate, doc) {
                return Ok(candidate);
            }
        } else {
            for range in closes.iter().filter(|span| span.start >= open.end) {
                let mut candidate = html.to_owned();
                candidate.replace_range(open.start..range.end, "");
                if dom_matches(&candidate, doc) {
                    return Ok(candidate);
                }
            }
        }
    }
    Err(invalid())
}

/// Apply, edit or remove the named layer's SVG clip, preserving other CSS and definitions.
pub fn set_document_clip(code: &PageCode, id: Uuid, path: Option<&VectorPath>) -> Result<PageCode> {
    let doc = Document::from(code.html.as_str());
    let owner = layer(&doc, id)?.ok_or_else(invalid)?;
    check_editable(owner)?;
    let existing = clip_path(&doc, id)?;
    let mut draft = code.clone();
    let rule = clip_rule(id);
    if let Some(path) = path {
        path.validate()?;
        crate::validation::ensure(
            path.closed && path.nodes.len() >= 3,
            "A clip must be a closed shape.",
        )?;
        let d = svg_d(path, Units::NORMALIZED);
        if let Some(node) = existing {
            draft.html = patch_svg_attrs(
                &code.html,
                0..code.html.len(),
                &doc,
                node,
                None,
                &[("d", Some(&d))],
            )?;
        } else {
            let markup = format!(
                "<svg data-d-vector-clip=\"{id}\" aria-hidden=\"true\" width=\"0\" height=\"0\" style=\"position:absolute;pointer-events:none\"><defs><clipPath id=\"d-clip-{id}\" clipPathUnits=\"objectBoundingBox\"><path d=\"{d}\"/></clipPath></defs></svg>"
            );
            draft.html = append_markup(&code.html, &markup, false)?;
        }
        if !draft.css.contains(&rule) {
            draft.css.push_str(&rule);
        }
    } else if let Some(node) = existing {
        let host = doc.select(&format!("svg[data-d-vector-clip='{id}']"));
        let owned_definition = node.parent().ok_or_else(invalid)?;
        let removable = match host.nodes() {
            [host] if host.children().as_slice().first().is_some_and(|defs| {
                host.children().len() == 1
                    && is_tag(defs, "defs")
                    && matches!(defs.children().as_slice(), [only] if only.id == owned_definition.id)
            }) => *host,
            _ => owned_definition,
        };
        draft.html = remove_svg_node(&code.html, &doc, removable)?;
        draft.css = code.css.replacen(&rule, "", 1);
    }
    Ok(draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn location() -> Rect {
        Rect {
            x: 12.187231,
            y: 21.281727,
            width: 207.,
            height: 116.,
        }
    }

    fn open_path() -> VectorPath {
        VectorPath {
            closed: false,
            nodes: vec![
                PathNode {
                    x: 0.045619171727,
                    y: -0.0123,
                    in_handle: Some([-0.0729132223, 0.298272]),
                    out_handle: Some([0.171722871771, 0.41817]),
                },
                PathNode::corner(0.7548151576, 0.482871),
                PathNode {
                    x: 1.,
                    y: 1.,
                    in_handle: None,
                    out_handle: Some([1.04, 1.035718]),
                },
            ],
        }
    }

    fn fixture(id: Uuid) -> PageCode {
        PageCode {
            html: format!(
                r#"<!DOCTYPE html><html lang='id'><head><title>Édit</title></head><body>
<!-- exact <body> --> <img data-d='{id}' alt="photo > icon" class='asset'>
<script>globalThis.example = '</body><path d="M0 0"/>'</script>
</body></html>"#
            ),
            css: ".asset { clip-path: inset(2%); filter: grayscale(.2) }".into(),
            js: "globalThis.exact = 'é';".into(),
        }
    }

    #[test]
    fn document_vector_pen_retains_exact_controls_and_authored_source_through_updates() {
        let fixture = fixture(Uuid::new_v4());
        let id = Uuid::new_v4();
        let path = open_path();
        let placed =
            insert_document_pen(&fixture, id, "Pen \"& detail", location(), &path).unwrap();
        assert!(placed.css.starts_with(&fixture.css));
        assert!(placed.css.contains("left: 12.187231px"));
        assert!(placed.html.contains("Pen &quot;&amp; detail"));
        assert!(
            placed
                .html
                .contains(&fixture.html[..fixture.html.rfind("</body>").unwrap()])
        );
        assert_eq!(placed.js, fixture.js);
        assert_eq!(
            document_vector_path(&placed, id, DocumentVector::Pen).unwrap(),
            Some(path.clone())
        );
        assert!(!placed.html.contains("data-desegnos-model"));
        assert!(insert_document_pen(&placed, id, "Duplicated", location(), &path).is_err());

        let mut modified = path.clone();
        modified.nodes[1].x = 0.615718728138;
        modified.nodes[1].in_handle = Some([0.32, 0.518617]);
        let resized = Rect {
            width: 225.25,
            ..location()
        };
        let updated =
            update_document_pen(&placed, id, location(), resized, &modified, 1440.).unwrap();
        assert!(updated.css.starts_with(&placed.css));
        assert!(updated.css.contains("225.25px"));
        assert_eq!(
            document_vector_path(&updated, id, DocumentVector::Pen).unwrap(),
            Some(modified)
        );
        // An HTML draft without the current stable hook cannot accidentally update another layer.
        assert!(
            update_document_pen(
                &updated,
                Uuid::new_v4(),
                location(),
                location(),
                &path,
                1440.
            )
            .is_err()
        );
    }

    #[test]
    fn document_vector_clips_are_exact_isolated_and_restore_the_previous_source_when_removed() {
        let id = Uuid::new_v4();
        let fixture = fixture(id);
        let mut path = open_path();
        path.closed = true;
        let clipped = set_document_clip(&fixture, id, Some(&path)).unwrap();
        assert_eq!(
            document_vector_path(&clipped, id, DocumentVector::Clip).unwrap(),
            Some(path.clone())
        );
        assert!(clipped.css.starts_with(&fixture.css));
        assert!(clipped.css.contains(&format!("url(#d-clip-{id})")));
        assert!(clipped.html.contains(&format!(
            "<img data-d='{id}' alt=\"photo > icon\" class='asset'>"
        )));
        assert_eq!(clipped.js, fixture.js);
        path.nodes[1].x -= 0.008481441;
        let updated = set_document_clip(&clipped, id, Some(&path)).unwrap();
        assert_eq!(updated.css, clipped.css);
        assert_eq!(
            document_vector_path(&updated, id, DocumentVector::Clip).unwrap(),
            Some(path)
        );
        assert_eq!(set_document_clip(&updated, id, None).unwrap(), fixture);
        let locked = PageCode {
            html: fixture.html.replace("<img", "<img data-d-locked='true'"),
            ..fixture
        };
        assert!(set_document_clip(&locked, id, Some(&open_path())).is_err());
    }

    #[test]
    fn document_vector_converts_a_legacy_line_without_mutating_another_svg_or_script() {
        let id = Uuid::new_v4();
        let other = r#"<svg><line x1="2" x2="5" y1="4" y2="9" stroke="pink"/></svg>"#;
        let code = PageCode {
            html: format!(
                r#"<!doctype html><body>{other}<div data-d='{id}'><svg viewBox='0 0 320 16'><line x1='0' y1='8' x2='320' y2='8' stroke='#345678' stroke-width='4'></line></svg><script>window.source='<line/>'</script></div></body>"#
            ),
            ..PageCode::default()
        };
        let mut line = document_vector_line(&code, id).unwrap().unwrap();
        assert_eq!(
            line.nodes,
            vec![PathNode::corner(0., 0.5), PathNode::corner(1., 0.5)]
        );
        line.nodes[0].out_handle = Some([0.2, 0.625]);
        line.nodes.insert(1, PathNode::corner(0.5, 0.75));
        let result = update_document_pen(&code, id, location(), location(), &line, 1440.).unwrap();
        assert!(result.html.contains(other));
        assert!(result.html.contains("stroke='#345678' stroke-width='4'"));
        assert!(
            result
                .html
                .contains("<script>window.source='<line/>'</script>")
        );
        let read = document_vector_path(&result, id, DocumentVector::Pen)
            .unwrap()
            .unwrap();
        assert_eq!(line, read);
        assert!(document_vector_line(&result, id).unwrap().is_none());
    }

    #[test]
    fn document_vector_migration_retains_editable_rounded_corners_unless_the_user_changed_d() {
        let id = Uuid::new_v4();
        let radii = crate::elements::CornerRadii::uniform(18.);
        let triangle = VectorPath {
            nodes: vec![
                PathNode::corner(0., 0.),
                PathNode::corner(1., 0.),
                PathNode::corner(0.5, 1.),
            ],
            closed: true,
        };
        let (d, extra) = project_document_pen(&triangle, location(), radii);
        assert!(extra.contains(CORNERS));
        let code = PageCode {
            html: format!(
                r##"<!doctype html><body><div data-d="{id}"><svg viewBox="0 0 1000 1000"><path fill="#365787" d="{d}"{extra}/></svg></div></body>"##
            ),
            ..PageCode::default()
        };
        assert_eq!(
            document_vector_path(&code, id, DocumentVector::Pen).unwrap(),
            Some(triangle.clone())
        );
        let mut changed = triangle.clone();
        changed.nodes[1].y = 0.12;
        let updated =
            update_document_pen(&code, id, location(), location(), &changed, 1440.).unwrap();
        assert_eq!(
            document_vector_path(&updated, id, DocumentVector::Pen).unwrap(),
            Some(changed)
        );

        let authored_d = "M 0 0 L 950 0 L 500 1000 Z";
        let authored = PageCode {
            html: code.html.replacen(&d, authored_d, 1),
            ..code
        };
        let read = document_vector_path(&authored, id, DocumentVector::Pen)
            .unwrap()
            .unwrap();
        assert_eq!(read.nodes[1], PathNode::corner(0.95, 0.));
        assert_ne!(read, triangle);
    }

    #[test]
    fn document_vector_gesture_commits_one_layout_and_undo_restores_its_exact_source() {
        use crate::{Appearance, Command, Project, Session, Viewport};
        let mut project = Project::new(
            "Pen transaction".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut phone = project.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.label = "Phone".into();
        phone.width = 390;
        phone.x = 1500.;
        phone.replace_file_code(Some(fixture(Uuid::new_v4()).into()));
        project.pages[0].sizes.push(phone);
        let mut session = Session::new(project).unwrap();
        let page_id = session.project().pages[0].id;
        let size_id = session.project().pages[0].sizes[0].id;
        let sibling = session.project().pages[0].sizes.get(1).cloned();
        let id = Uuid::new_v4();
        let before = fixture(id);
        session
            .execute(
                session.project().revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: before.clone(),
                },
            )
            .unwrap();
        let path = open_path();
        let pen_id = Uuid::new_v4();
        let inserted =
            insert_document_pen_with_fill(&before, pen_id, "Curve", location(), &path, "#9b73cc")
                .unwrap();
        let read = |session: &Session| {
            session
                .project()
                .page(page_id)
                .unwrap()
                .size(size_id)
                .unwrap()
                .code().map(|source| source.as_ref())
                .unwrap()
                .clone()
        };
        session
            .execute(
                session.project().revision,
                document_vector_command(page_id, size_id, &before, inserted.clone()),
            )
            .unwrap();
        assert_eq!(
            document_vector_path(&read(&session), pen_id, DocumentVector::Pen).unwrap(),
            Some(path)
        );
        session.undo().unwrap();
        assert_eq!(read(&session), before);
        session.redo().unwrap();
        assert_eq!(read(&session), inserted);
        assert_eq!(session.project().pages[0].sizes.get(1).cloned(), sibling);
    }

    #[test]
    fn document_vector_paint_changes_one_attribute_and_keeps_gradients_and_tokens() {
        let id = Uuid::new_v4();
        let triangle = VectorPath {
            nodes: vec![
                PathNode::corner(0., 0.),
                PathNode::corner(1., 0.),
                PathNode::corner(0.5, 1.),
            ],
            closed: true,
        };
        let defs =
            "<defs><linearGradient id='leaf'><stop stop-color='#28b869'/></linearGradient></defs>";
        let code = PageCode {
            html: format!(
                r##"<!doctype html><body><div data-d='{id}'><svg viewBox='0 0 1 1'>{defs}<path fill='url(#leaf)' d='M0,0 L1,0 L.5,1 Z'/></svg></div></body>"##
            ),
            css: ":root { --ink: oklch(50% 0.21 270) }".into(),
            js: "const unmodified = '✓';".into(),
        };
        let stroke =
            update_document_pen_paint(&code, id, DocumentPenPaintEdit::Stroke(Some("var(--ink)")))
                .unwrap();
        assert_eq!(
            document_pen_paint(&stroke, id)
                .unwrap()
                .unwrap()
                .fill
                .as_deref(),
            Some("url(#leaf)")
        );
        assert_eq!(
            document_pen_paint(&stroke, id)
                .unwrap()
                .unwrap()
                .stroke
                .as_deref(),
            Some("var(--ink)")
        );
        assert!(stroke.html.contains(defs));
        assert_eq!(stroke.css, code.css);
        assert_eq!(stroke.js, code.js);
        assert!(
            update_document_pen_paint(
                &stroke,
                id,
                DocumentPenPaintEdit::Fill(Some("linear-gradient(red, blue)"))
            )
            .is_err()
        );
        assert!(
            update_document_pen_paint(&stroke, id, DocumentPenPaintEdit::StrokeWidth(f64::NAN))
                .is_err()
        );

        let mut open = triangle.clone();
        open.closed = false;
        let opened =
            update_document_pen(&stroke, id, location(), location(), &open, 1440.).unwrap();
        let recolored = update_document_pen_paint(
            &opened,
            id,
            DocumentPenPaintEdit::Fill(Some("oklch(70% 0.17 30)")),
        )
        .unwrap();
        assert!(recolored.html.contains("fill=\"none\""));
        let closed =
            update_document_pen(&recolored, id, location(), location(), &triangle, 1440.).unwrap();
        assert_eq!(
            document_pen_paint(&closed, id)
                .unwrap()
                .unwrap()
                .fill
                .as_deref(),
            Some("oklch(70% 0.17 30)")
        );
        assert!(closed.html.contains(defs));
        assert!(closed.html.contains("stroke=\"var(--ink)\""));
    }
}
