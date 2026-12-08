use super::*;

impl AppView {
    pub(super) fn assets_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        content = content.child(self.button(
            "add-picture-file",
            "Choose file…",
            |s, _, cx| s.pick_image(cx),
            cx,
        ));
        if !self.fields.contains("asset-search") {
            let input = self
                .fields
                .state("asset-search", "", FieldMode::Single, window, cx);
            cx.subscribe_in(&input, window, |s, _, event, _, cx| {
                if matches!(event, gpui_component::input::InputEvent::Change) {
                    s.cache.remove("asset-page");
                    cx.notify();
                }
            })
            .detach();
        }
        let category = self
            .cache
            .get("asset-category")
            .and_then(Value::as_str)
            .unwrap_or("pictures")
            .to_owned();
        let mut tabs = div().flex().gap_2();
        for (key, label) in [
            ("pictures", "Pictures"),
            ("logos", "Logos"),
            ("photos", "Photos"),
        ] {
            tabs = tabs.child(self.button(
                &format!("assets-{key}"),
                &format!("{}{}", if category == key { "✓ " } else { "" }, label),
                move |s, _, cx| {
                    s.cache.insert("asset-category".into(), json!(key));
                    s.cache.remove("asset-page");
                    cx.notify();
                },
                cx,
            ));
        }
        content = content.child(tabs).child(self.fields.surface_input(
            "asset-search",
            "Search",
            "",
            FieldMode::Single,
            window,
            cx,
        ));
        let query = self.fields.value("asset-search", cx).trim().to_lowercase();
        let project = self.session.project();
        let mut assets: Vec<(Uuid, String, Arc<str>)> = match category.as_str() {
            "logos" => project
                .imported_identity
                .as_ref()
                .map(|identity| {
                    identity
                        .assets
                        .iter()
                        .map(|asset| {
                            (
                                asset.id,
                                asset.name.clone(),
                                Arc::from(asset.data_uri.as_str()),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            "photos" => project
                .imported_identity
                .as_ref()
                .map(|identity| {
                    identity
                        .photos
                        .iter()
                        .map(|photo| (photo.id, photo.name.clone(), photo.data_uri.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            _ => project
                .pictures
                .iter()
                .enumerate()
                .map(|(index, (id, uri))| (*id, format!("Picture {}", index + 1), uri.clone()))
                .collect(),
        };
        assets.retain(|(_, name, _)| name.to_lowercase().contains(&query));
        if assets.is_empty() {
            return content.child("No pictures");
        }
        let page = self
            .cache
            .get("asset-page")
            .and_then(Value::as_u64)
            .unwrap_or_default() as usize;
        let page = page.min((assets.len() - 1) / 40);
        let visible = &assets[page * 40..((page + 1) * 40).min(assets.len())];
        let ids = visible
            .iter()
            .map(|(id, _, _)| *id)
            .collect::<BTreeSet<_>>();
        self.asset_thumbnails.retain(|id, _| ids.contains(id));
        let mut grid = div().flex().flex_wrap().gap_3();
        for (id, name, uri) in visible {
            let mut tile = div().w(px(140.)).flex().flex_col().gap_1();
            let mut picture = div().h(px(100.)).w_full().bg(chrome_color(0xf5f5f5, cx));
            if let Some(Some(image)) = self.asset_thumbnails.get(id) {
                picture = picture.child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                );
            }
            let (id, name, uri) = (*id, name.clone(), uri.clone());
            tile = tile.child(picture).child(name.clone()).child(self.button(
                &format!("place-asset-{id}"),
                "Insert",
                move |s, _, cx| s.place_asset(id, name.clone(), uri.clone(), cx),
                cx,
            ));
            grid = grid.child(tile);
        }
        let slots = 4usize.saturating_sub(self.asset_loading);
        if slots > 0 {
            let pending = visible
                .iter()
                .map(|(id, _, uri)| {
                    (!self.asset_thumbnails.contains_key(id)).then(|| (*id, uri.clone()))
                })
                .collect::<Vec<_>>();
            if pending.iter().any(Option::is_some) {
                let view = cx.weak_entity();
                let project = self.session.project().id;
                grid = grid.on_children_prepainted(move |bounds, window, cx| {
                    let viewport = window.content_mask().bounds;
                    let nearby = viewport.dilate(px(120.));
                    let cards = bounds.iter().zip(&pending);
                    let jobs = cards
                        .clone()
                        .filter(|(card, _)| card.intersects(&viewport))
                        .chain(cards.filter(|(card, _)| {
                            !card.intersects(&viewport) && card.intersects(&nearby)
                        }))
                        .filter_map(|(_, item)| item.clone())
                        .take(slots)
                        .collect::<Vec<_>>();
                    if !jobs.is_empty() {
                        let view = view.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = view.update(cx, |app, cx| {
                                if app.panel == Some("assets") && app.session.project().id == project {
                                    for (id, uri) in jobs {
                                        app.load_asset_thumbnail(id, uri, cx);
                                    }
                                }
                            });
                        });
                    }
                });
            }
        }
        content = content.child(grid);
        let mut navigation = div().flex().gap_2();
        if page > 0 {
            navigation = navigation.child(self.button(
                "assets-previous",
                "Previous",
                move |s, _, cx| {
                    s.cache.insert("asset-page".into(), json!(page - 1));
                    cx.notify();
                },
                cx,
            ));
        }
        if (page + 1) * 40 < assets.len() {
            navigation = navigation.child(self.button(
                "assets-next",
                "Next",
                move |s, _, cx| {
                    s.cache.insert("asset-page".into(), json!(page + 1));
                    cx.notify();
                },
                cx,
            ));
        }
        content.child(navigation)
    }

    fn load_asset_thumbnail(&mut self, id: Uuid, uri: Arc<str>, cx: &mut Context<Self>) {
        if self.asset_loading >= 4 || self.asset_thumbnails.contains_key(&id) {
            return;
        }
        self.asset_thumbnails.insert(id, None);
        self.asset_loading += 1;
        let project = self.session.project().id;
        cx.spawn(async move |app, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    let (mime, bytes) = desegnos_core::thumbnail_bytes(&uri, 320).ok()??;
                    Some(Arc::new(Image::from_bytes(
                        ImageFormat::from_mime_type(mime)?,
                        bytes,
                    )))
                })
                .await;
            let _ = app.update(cx, |s, cx| {
                if s.session.project().id != project {
                    return;
                }
                s.asset_loading = s.asset_loading.saturating_sub(1);
                s.asset_thumbnails.insert(id, image);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn placement_target(&self) -> Option<(Uuid, Uuid)> {
        self.selected
            .map(|(p, _, s)| (p, s))
            .or(self.boundary)
            .or_else(|| {
                self.session
                    .project()
                    .pages
                    .first()
                    .and_then(|p| p.sizes.first().map(|s| (p.id, s.id)))
            })
    }

    fn place_asset(&mut self, id: Uuid, name: String, uri: Arc<str>, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        let project = self.session.project().id;
        let target = self.placement_target();
        let Some((page_id, size_id)) = target else {
            self.error = Some("Add a boundary before placing a picture.".into());
            cx.notify();
            return;
        };
        cx.spawn(async move |app, cx| {
            let dimensions = cx
                .background_executor()
                .spawn(async move { Project::picture_dimensions(&uri) })
                .await;
            let _ = app.update(cx, |s, cx| {
                if s.session.project().id != project {
                    return;
                }
                let (width, height) = match dimensions {
                    Ok(value) => value,
                    Err(error) => {
                        s.error = Some(error.to_string());
                        cx.notify();
                        return;
                    }
                };
                let scale = (480. / f64::from(width)).min(1.);
                let mut element = empty_element(
                    ElementKind::Image,
                    Rect {
                        x: 40.,
                        y: 40.,
                        width: f64::from(width) * scale,
                        height: f64::from(height) * scale,
                    },
                );
                element.image = Some(id);
                element.name = Some(name);
                let selected = element.id;
                let index = s
                    .session
                    .project()
                    .page(page_id)
                    .map(|p| p.elements.len())
                    .unwrap_or_default();
                s.execute(
                    Command::InsertElements {
                        page_id,
                        parent_id: None,
                        index,
                        elements: vec![element],
                        picture_data_uri: None,
                        size_id: Some(size_id),
                    },
                    cx,
                );
                s.selected = Some((page_id, selected, size_id));
                s.additional.clear();
                s.selected_items.clear();
                s.panel = None;
                cx.notify();
            });
        })
        .detach();
    }
}
