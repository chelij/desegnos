use super::*;

impl AppView {
    fn review_choice(&self, key: String, label: &str, default: bool, cx: &Context<Self>) -> Stateful<Div> {
        let enabled = self
            .cache
            .get(&key)
            .and_then(Value::as_bool)
            .unwrap_or(default);
        self.button(
            &format!("pick-{key}"),
            &format!("{}{label}", if enabled { "✓ " } else { "○ " }),
            move |s, _, cx| {
                s.cache.insert(key.clone(), json!(!enabled));
                cx.notify();
            },
            cx,
        )
    }
    fn review_picture(&mut self, key: &str, uri: &str) -> Option<Div> {
        if !self.import_images.contains_key(key) {
            let (mime, bytes) = desegnos_core::limits::decode_image_data_uri(uri).ok()?;
            let format = ImageFormat::from_mime_type(mime)?;
            self.import_images
                .insert(key.into(), Arc::new(Image::from_bytes(format, bytes)));
        }
        Some(
            div().h(px(100.)).w_full().child(
                img(self.import_images[key].clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
        )
    }
    pub(super) fn identity_review(
        &mut self,
        mut content: Stateful<Div>,
        analysis: &Value,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let candidate = &analysis["candidate"];
        let source = &analysis["source"];
        content = content.child(div().font_weight(FontWeight::BOLD).child("Logos"));
        for file in source["files"].as_array().cloned().unwrap_or_default() {
            let asset = &file["asset"];
            let Some(id) = asset["id"].as_str() else {
                continue;
            };
            if let Some(uri) = asset["dataUri"].as_str()
                && let Some(picture) = self.review_picture(id, uri)
            {
                content = content.child(picture);
            }
            let recommended = candidate["logoAssetIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&asset["id"]));
            content = content.child(self.review_choice(
                format!("review-logo-{id}"),
                asset["name"].as_str().unwrap_or("Logo"),
                recommended,
                cx,
            ));
        }
        content = content.child(div().font_weight(FontWeight::BOLD).child("Photos"));
        for photo in source["photos"].as_array().cloned().unwrap_or_default() {
            let Some(id) = photo["id"].as_str() else {
                continue;
            };
            if let Some(uri) = photo["thumbnail"].as_str()
                && let Some(picture) = self.review_picture(id, uri)
            {
                content = content.child(picture);
            }
            let description = candidate["photos"]
                .as_array()
                .and_then(|items| items.iter().find(|p| p["id"] == photo["id"]))
                .and_then(|p| p["description"].as_str())
                .unwrap_or("");
            content = content
                .child(self.review_choice(
                    format!("review-photo-{id}"),
                    photo["name"].as_str().unwrap_or("Photo"),
                    true,
                    cx,
                ))
                .child(description.to_owned());
        }
        content = content.child(div().font_weight(FontWeight::BOLD).child("Content"));
        for (index, item) in candidate["content"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            content = content
                .child(self.review_choice(
                    format!("review-item-{index}"),
                    item["title"].as_str().unwrap_or("Item"),
                    true,
                    cx,
                ))
                .child(item["summary"].as_str().unwrap_or_default().to_owned());
        }
        content = content.child(div().font_weight(FontWeight::BOLD).child("Source pages"));
        for page in source["pages"].as_array().cloned().unwrap_or_default() {
            let Some(path) = page["path"].as_str() else {
                continue;
            };
            content = content.child(self.review_choice(
                format!("review-page-{path}"),
                page["title"].as_str().unwrap_or(path),
                false,
                cx,
            ));
        }
        content = content.child(self.review_choice(
            "review-attach-pages".into(),
            "Attach context to matching boundaries",
            true,
            cx,
        ));
        for warning in candidate["warnings"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            if let Some(message) = warning.as_str() {
                content = content.child(message.to_owned());
            }
        }
        content.child(self.button("import-brand","Import reviewed context",|s,_,cx| {
            let analysis=s.cache.get("identity-analysis").cloned().unwrap_or_default();
            let candidate=&analysis["candidate"];let source=&analysis["source"];
            let enabled=|key:&str,default|s.cache.get(key).and_then(Value::as_bool).unwrap_or(default);
            let findings=candidate["findings"].as_array().cloned().unwrap_or_default().iter().enumerate().filter(|(i,_)|enabled(&format!("finding-{i}"),true)).map(|(i,_)|i).collect::<Vec<_>>();
            let logos=source["files"].as_array().cloned().unwrap_or_default().iter().filter_map(|f|f["asset"]["id"].as_str()).filter(|id|enabled(&format!("review-logo-{id}"),candidate["logoAssetIds"].as_array().is_some_and(|ids|ids.contains(&json!(id))))).map(str::to_owned).collect::<Vec<_>>();
            let photos=source["photos"].as_array().cloned().unwrap_or_default().iter().filter_map(|p|p["id"].as_str()).filter(|id|enabled(&format!("review-photo-{id}"),true)).map(str::to_owned).collect::<Vec<_>>();
            let items=candidate["content"].as_array().cloned().unwrap_or_default().iter().enumerate().filter(|(i,_)|enabled(&format!("review-item-{i}"),true)).map(|(i,_)|i).collect::<Vec<_>>();
            let pages=source["pages"].as_array().cloned().unwrap_or_default().iter().filter_map(|p|p["path"].as_str()).filter(|path|enabled(&format!("review-page-{path}"),false)).map(str::to_owned).collect::<Vec<_>>();
            let attach=enabled("review-attach-pages",true);
            s.invoke("import_context",json!({"revision":s.session.project().revision,"identityAnalysisId":analysis["jobId"],"identityFindingIndices":findings,"identityAssetIds":logos,"identityPhotoIds":photos,"identityItemIndices":items,"identityPagePaths":pages,"attachMatchingPages":attach}),cx);
        },cx))
    }
}
