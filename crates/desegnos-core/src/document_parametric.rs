//! Parametric intent is validated against the actual SVG path. The path is
//! the artwork; metadata is discarded when authored geometry no longer agrees.
use super::*;
use serde::{Deserialize,Serialize};
const PARAMETRIC:&str="data-d-parametric-shape";
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="lowercase")]
pub enum ParametricKind {Polygon,Star}
impl ParametricKind {pub fn label(self)->&'static str{match self{Self::Polygon=>"Polygon",Self::Star=>"Star"}}}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct ParametricShape{
    pub kind:ParametricKind,
    pub count:u32,
    pub inner_ratio:f64,
    pub rotation:f64,
    pub corner_radius:f64,
    pub size:[f64;2],
}
impl ParametricShape{
    pub fn new(kind:ParametricKind,width:f64,height:f64)->Self{Self{kind,count:5,inner_ratio:0.5,rotation:0.,corner_radius:0.,size:[width,height]}}
    fn validate(self)->Result<()>{
        crate::validation::ensure((3..=60).contains(&self.count),"Choose 3–60 sides or points.")?;
        crate::validation::ensure(self.inner_ratio.is_finite()&&(0.05..=0.95).contains(&self.inner_ratio),"Inner ratio must be 5–95%.")?;
        crate::validation::ensure(self.rotation.is_finite(),"Shape rotation must be finite.")?;
        crate::validation::ensure(self.size.iter().all(|v|v.is_finite()&&*v>0.),"Choose measurable shape bounds.")?;
        crate::elements::CornerRadii::uniform(self.corner_radius).validate()
    }
    /// The unrounded contour is inscribed in the SVG viewport. A square
    /// viewport is a regular polygon/star, even with an odd number of sides.
    pub fn path(self)->Result<VectorPath>{
        self.validate()?;
        let n=if self.kind==ParametricKind::Star{self.count*2}else{self.count};
        let nodes=(0..n).map(|i|{
            let a=(self.rotation.rem_euclid(360.)-90.).to_radians()+std::f64::consts::TAU*f64::from(i)/f64::from(n);
            let r=if self.kind==ParametricKind::Star&&i%2==1 {self.inner_ratio*0.5}else{0.5};
            PathNode::corner(0.5+a.cos()*r,0.5+a.sin()*r)
        }).collect();
        let path=VectorPath{nodes,closed:true};
        let mut rounded=path.rounded(self.size[0],self.size[1],crate::elements::CornerRadii::uniform(self.corner_radius));
        // At the maximum non-overlapping radius neighbouring tangent points
        // coincide. Merge them, retaining both tangent controls and the exact
        // painted curves, so Edit Points never shows stacked duplicate anchors.
        let near=|a:&PathNode,b:&PathNode|(a.x-b.x).hypot(a.y-b.y)<1e-10;
        let mut clean:Vec<PathNode>=Vec::with_capacity(rounded.nodes.len());
        for node in rounded.nodes{
            if let Some(previous)=clean.last_mut().filter(|p|near(p,&node)){
                previous.out_handle=node.out_handle;
            }else{clean.push(node);}
        }
        if clean.len()>2&&near(&clean[0],clean.last().unwrap()){
            let last=clean.pop().unwrap();clean[0].in_handle=last.in_handle;
        }
        rounded.nodes=clean;rounded.validate()?;Ok(rounded)
    }
}
pub fn document_parametric_shape(code:&PageCode,id:Uuid)->Option<ParametricShape>{
    if !code.html.contains(PARAMETRIC){return None;}
    let doc=Document::from(code.html.as_str());
    parametric_from_owner(layer(&doc,id).ok().flatten()?)
}
pub(crate) fn parametric_from_owner(owner:NodeRef<'_>)->Option<ParametricShape>{
    let svg=pen_svg(owner)?;
    let node=pen_path(svg)?;
    let intent=serde_json::from_str::<ParametricShape>(&node.attr(PARAMETRIC)?).ok()?;
    let units=Units::from_viewbox(svg).ok()?;
    (svg_d(&intent.path().ok()?,units)==node.attr("d")?.as_ref()).then_some(intent)
}
pub fn insert_document_parametric_shape(code:&PageCode,id:Uuid,rect:Rect,intent:ParametricShape,fill:&str)->Result<PageCode>{
    crate::elements::validate_element_rect(&rect)?;
    let intent=ParametricShape{size:[rect.width,rect.height],..intent};
    let path=intent.path()?;
    validate_svg_paint(fill)?;
    let doc=Document::from(code.html.as_str());
    crate::validation::ensure(!id.is_nil()&&layer(&doc,id)?.is_none(),"This vector layer ID is already used.")?;
    let d=svg_d(&path,Units::NORMALIZED);
    let metadata=attr(&serde_json::to_string(&intent).map_err(|_|invalid())?);
    let name=intent.kind.label();
    let markup=format!("<svg xmlns=\"http://www.w3.org/2000/svg\" data-d=\"{id}\" data-d-kind=\"path\" data-d-name=\"{name}\" viewBox=\"0 0 1 1\" preserveAspectRatio=\"none\" aria-hidden=\"true\" style=\"display:block;overflow:visible\"><path d=\"{d}\" fill=\"{}\" vector-effect=\"non-scaling-stroke\" {PARAMETRIC}=\"{metadata}\"/></svg>",attr(fill));
    let mut draft=code.clone();draft.html=append_markup(&code.html,&markup,true)?;
    let css=[("position", "absolute".into()),("left",format!("{}px",rect.x)),("top",format!("{}px",rect.y)),("width",format!("{}px",rect.width)),("height",format!("{}px",rect.height))].into_iter().map(|(key,value)|(key.into(),Some(value))).collect();
    draft.css=crate::patch_managed_css(&code.css,&id.to_string(),None,&css);
    Ok(draft)
}
pub fn update_document_parametric_shape(code:&PageCode,id:Uuid,intent:ParametricShape)->Result<PageCode>{
    let prior=document_parametric_shape(code,id).ok_or_else(||Error("This shape’s path has changed in Code. Edit its points instead.".into()))?;
    crate::validation::ensure(intent.kind==prior.kind,"Choose the original shape type.")?;
    let doc=Document::from(code.html.as_str());let owner=layer(&doc,id)?.ok_or_else(invalid)?;check_editable(owner)?;
    let svg=pen_svg(owner).ok_or_else(invalid)?;let node=pen_path(svg).ok_or_else(invalid)?;let units=Units::from_viewbox(svg)?;
    let d=svg_d(&intent.path()?,units);let metadata=serde_json::to_string(&intent).map_err(|_|invalid())?;
    let mut draft=code.clone();draft.html=patch_svg_attrs(&code.html,layer_range(&code.html,id)?,&doc,node,None,&[("d",Some(&d)),(PARAMETRIC,Some(&metadata))])?;
    // Outside stroke masks depend on the measured viewport.
    refresh_vector_markers(&draft,id,Rect{x:0.,y:0.,width:intent.size[0],height:intent.size[1]})
}
pub fn convert_document_parametric_shape(code:&PageCode,id:Uuid)->Result<PageCode>{
    if document_parametric_shape(code,id).is_none(){return Ok(code.clone());}
    let doc=Document::from(code.html.as_str());let owner=layer(&doc,id)?.ok_or_else(invalid)?;check_editable(owner)?;
    let node=pen_svg(owner).and_then(pen_path).ok_or_else(invalid)?;
    let mut draft=code.clone();draft.html=patch_svg_attrs(&code.html,layer_range(&code.html,id)?,&doc,node,None,&[(PARAMETRIC,None)])?;Ok(draft)
}
pub(crate) fn refresh_parametric_shape(code:&PageCode,id:Uuid,rect:Rect)->Result<PageCode>{
    let Some(intent)=document_parametric_shape(code,id)else{return Ok(code.clone())};
    update_document_parametric_shape(code,id,ParametricShape{size:[rect.width,rect.height],..intent})
}
