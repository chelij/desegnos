use desegnos_core::Project;

#[test]
fn vector_dimensions_are_checked_before_native_presentation(){
    let svg=desegnos_core::limits::image_data_uri("image/svg+xml",br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><rect width="320" height="180" fill="#123456"/></svg>"##);
    assert_eq!(Project::picture_dimensions(&svg).unwrap(),(320,180));
    let unsafe_svg=desegnos_core::limits::image_data_uri("image/svg+xml",br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="180"><script>alert(1)</script></svg>"#);
    assert!(Project::picture_dimensions(&unsafe_svg).is_err());
    let huge=desegnos_core::limits::image_data_uri("image/svg+xml",br#"<svg xmlns="http://www.w3.org/2000/svg" width="100000" height="100000"/>"#);
    assert!(Project::picture_dimensions(&huge).is_err());
}
