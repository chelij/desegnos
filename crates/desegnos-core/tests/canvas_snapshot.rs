use desegnos_core::{Appearance, CanvasTemplate, ElementKind, ElementLayout, OutputType, Project, Rect, StackAlign, StackDirection, StackJustify, canvas_snapshot, direct_export_bundle, empty_element};

#[test]
fn native_canvas_uses_export_paint_and_flow_geometry() {
    let mut project=Project::untitled("Native canvas".into(),Appearance::Light,CanvasTemplate::Website).unwrap();
    let page=&mut project.pages[0];page.sizes.truncate(1);
    let mut parent=empty_element(ElementKind::Box,Rect{x:100.,y:80.,width:360.,height:180.});
    parent.layout=ElementLayout::Stack{direction:StackDirection::Row,gap:12.,padding:16.,align:StackAlign::Start,justify:StackJustify::Start,wrap:false};
    let mut first=empty_element(ElementKind::Text,Rect{x:0.,y:0.,width:120.,height:40.});first.text="Native text".into();
    let first_id=first.id;let second=empty_element(ElementKind::Ellipse,Rect{x:0.,y:0.,width:80.,height:60.});let second_id=second.id;
    parent.children=vec![first,second];page.sizes[0].replace_legacy_elements(vec![parent].into());let page_id=page.id;let size_id=page.sizes[0].id;
    let native=canvas_snapshot(&project,page_id,size_id).unwrap();
    assert!(native.bounds[&first_id].x>=116.);assert!(native.bounds[&first_id].y>=96.);
    assert!(native.bounds[&second_id].x>=native.bounds[&first_id].x+132.);
    assert!(native.svg.contains("<svg"));
    project.pages[0].output=OutputType::Image;
    let exported=direct_export_bundle(&project,&[page_id]).unwrap();
    let svg=exported.files.iter().find(|(name,_)|name.ends_with(".svg")).unwrap().1;
    assert_eq!(native.svg.as_bytes(),svg);
}
