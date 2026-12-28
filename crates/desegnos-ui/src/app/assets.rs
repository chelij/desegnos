use super::*;

const UI_ICON_PAGE:usize=40;
impl AppView {
    fn ui_icon_tab(&self)->bool{
        self.cache.get("asset-category").and_then(Value::as_str)==Some("icons")
            &&self.cache.get("asset-icon-kind").and_then(Value::as_str)!=Some("brand")
    }
    fn reset_asset_scroll(&self) {
        self.asset_scroll.set_offset(point(px(0.),px(0.)));
    }
    fn set_asset_page(&mut self,page:usize,cx:&mut Context<Self>) {
        self.cache.insert("asset-page".into(),json!(page));
        self.reset_asset_scroll();
        cx.notify();
    }
    pub(super) fn open_icon_library(&mut self,cx:&mut Context<Self>){
        self.cache.insert("asset-category".into(),json!("icons"));
        self.cache.insert("asset-icon-kind".into(),json!("ui"));
        self.cache.insert("asset-focus-search".into(),json!(true));
        self.cache.remove("asset-page");
        self.reset_asset_scroll();
        self.fields.reset("asset-search");
        self.show_panel("assets",cx);
    }
    fn arm_ui_icon(&mut self,slug:&str,window:&mut Window,cx:&mut Context<Self>){
        if desegnos_core::lucide_icon(slug).is_none(){return;}
        self.flush_properties(cx);
        let project=self.session.project().id;
        let session=self.session.history().session_id;
        self.cache.insert("insert-icon".into(),json!({"slug":slug,"projectId":project,"sessionId":session}));
        self.cache.insert("insert-kind".into(),json!("ui-icon"));
        self.panel=None;
        self.set_tool("insert");
        window.focus(&self.focus);
        cx.notify();
    }
    fn ui_icon_assets_panel(&mut self,mut content:Stateful<Div>,query:&str,cx:&mut Context<Self>)->(Stateful<Div>,Option<AnyElement>){
        let entries=desegnos_core::search_lucide_icons(query);
        if entries.is_empty(){return (content.child(div().text_color(crate::theme::tokens(cx).muted).text_size(px(crate::theme::TEXT_SM)).child("No icons match this search.")),None);}
        let page=(self.cache.get("asset-page").and_then(Value::as_u64).unwrap_or_default() as usize).min((entries.len()-1)/UI_ICON_PAGE);
        let first=page*UI_ICON_PAGE;let last=((page+1)*UI_ICON_PAGE).min(entries.len());
        let t=crate::theme::tokens(cx);
        let mut grid=div().w_full().flex().flex_wrap().gap(px(crate::theme::SPACE_2));
        for entry in &entries[first..last]{
            let slug=entry.slug;let name=entry.label();
            let tile=div().id(SharedString::from(format!("ui-icon-{slug}")))
                .w(px(92.)).h(px(66.)).min_w(px(0.)).flex_none().flex().flex_col().items_center().justify_center()
                .gap(px(crate::theme::SPACE_2)).px(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM)).border_1().border_color(t.border_soft)
                .text_color(t.text).cursor_pointer().focusable().tab_stop(true)
                .focus(move|d|d.border_color(t.accent)).hover(move|d|d.bg(t.surface_muted))
                .active(move|d|d.bg(t.surface_sunken))
                .tooltip(crate::ui::tip(name.clone()))
                .child(gpui::svg().path(SharedString::from(format!("ui-icons/{slug}.svg"))).w(px(24.)).h(px(24.)).text_color(t.text))
                .child(div().w_full().truncate().text_center().text_size(px(crate::theme::TEXT_XS)).child(name))
                .on_click(cx.listener(move|s,_,window,cx|s.arm_ui_icon(slug,window,cx)));
            grid=grid.child(tile);
        }
        // Page controls stay in the floating card footer while results scroll.
        // Reset the actual scroll handle, not the panel identity: the focused
        // navigation button and search input remain live across page changes.
        let prev=if page>0 {self.button("ui-icons-previous","Previous",move|s,window,cx|{
            s.set_asset_page(page-1,cx);
            if page==1 && let Some(input)=s.fields.existing_state("asset-search") {window.focus(&input.read(cx).focus_handle(cx));}
        },cx)} else {crate::ui::disabled(crate::ui::button("ui-icons-previous","Previous",cx))};
        let next=if last<entries.len(){let final_page=last+UI_ICON_PAGE>=entries.len();
            self.button("ui-icons-next","Next",move|s,window,cx|{
                s.set_asset_page(page+1,cx);
                if final_page && let Some(input)=s.fields.existing_state("asset-search") {window.focus(&input.read(cx).focus_handle(cx));}
            },cx)
        }else{crate::ui::disabled(crate::ui::button("ui-icons-next","Next",cx))};
        let navigation=div().w_full().min_w(px(0.)).flex().flex_wrap().items_center().gap(px(crate::theme::SPACE_2))
            .child(prev)
            .child(div().id("lucide-license").flex_1().min_w(px(64.)).text_center().text_size(px(crate::theme::TEXT_XS)).text_color(t.muted)
                .tooltip(crate::ui::tip("Lucide 1.8.0: ISC license; Feather-derived icons MIT. Notices included with exported SVG."))
                .child(format!("{}–{} of {}",first+1,last,entries.len())))
            .child(next);
        content=content.child(grid);
        let footer=(entries.len()>UI_ICON_PAGE).then(||navigation.into_any_element());
        if footer.is_none(){content=content.child(div().id("lucide-license").text_size(px(crate::theme::TEXT_XS)).text_color(t.muted)
            .tooltip(crate::ui::tip("Lucide 1.8.0: ISC license; Feather-derived icons MIT. Notices included with exported SVG."))
            .child(format!("{}–{} of {}",first+1,last,entries.len())));}
        (content,footer)
    }

    pub(super) fn assets_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Stateful<Div>,Option<AnyElement>) {
        let category = self
            .cache
            .get("asset-category")
            .and_then(Value::as_str)
            .unwrap_or("pictures")
            .to_owned();
        let category=if category=="logos"{"icons".to_owned()}else{category};
        if category == "pictures" {
            content = content.child(self.button(
                "add-picture-file",
                "Add picture…",
                |s, _, cx| s.pick_image(cx),
                cx,
            ));
        }
        if !self.fields.contains("asset-search") {
            let input = self
                .fields
                .state("asset-search", "", FieldMode::Single, window, cx);
            cx.subscribe_in(&input, window, |s, _, event, window, cx| {
                if matches!(event, gpui_component::input::InputEvent::Change) {
                    s.cache.remove("asset-page");
                    s.reset_asset_scroll();
                    cx.notify();
                }else if matches!(event,gpui_component::input::InputEvent::PressEnter{secondary:false})
                    &&s.panel==Some("assets")&&s.ui_icon_tab(){
                    let query=s.fields.value("asset-search",cx);
                    let entries=desegnos_core::search_lucide_icons(&query);
                    let page=s.cache.get("asset-page").and_then(Value::as_u64).unwrap_or_default() as usize;
                    if let Some(first)=entries.get(page.saturating_mul(UI_ICON_PAGE)).or_else(||entries.first()){
                        s.arm_ui_icon(first.slug,window,cx);
                    }
                }
            })
            .detach();
        }
        let mut tabs = div().flex().flex_wrap().gap_2();
        for (key, label) in [
            ("pictures", "Pictures"),
            ("blocks", "Blocks"),
            ("icons", "Icons & Logos"),
            ("photos", "Photos"),
        ] {
            let btn = self.button(
                &format!("assets-{key}"),
                label,
                move |s, _, cx| {
                    if key=="icons"&&s.cache.get("asset-category").and_then(Value::as_str)!=Some("icons"){
                        s.cache.insert("asset-icon-kind".into(),json!("ui"));
                        s.fields.reset("asset-search");
                        s.cache.insert("asset-focus-search".into(),json!(true));
                    }
                    s.cache.insert("asset-category".into(), json!(key));
                    s.cache.remove("asset-page");
                    s.reset_asset_scroll();
                    cx.notify();
                },
                cx,
            );
            tabs = tabs.child(if category == key {
                crate::ui::active(btn, cx)
            } else {
                btn
            });
        }
        content=content.child(tabs);
        let icon_tab=self.cache.get("asset-icon-kind").and_then(Value::as_str).unwrap_or("ui").to_owned();
        if category=="icons"{
            let icon_tabs = [("ui", "UI Icons"), ("brand", "Brand Logos")];
            let active_icon_idx = icon_tabs.iter().position(|(k, _)| icon_tab == *k).unwrap_or(0);
            let (icon_handles, icon_disabled) = self.roving_handles(
                "asset-icon-tabs",
                &["ui", "brand"],
                active_icon_idx,
                &[false, false],
                cx,
            );
            let mut choices=crate::ui::segmented_track(cx).w_full();
            for (idx, (key,label)) in icon_tabs.into_iter().enumerate() {
                let btn = crate::ui::segmented_button(format!("asset-icon-tab-{key}"),label,icon_tab==key,crate::theme::CONTROL_SM,cx)
                    .on_click(cx.listener(move|s,_,_,cx|{
                        s.cache.insert("asset-icon-kind".into(),json!(key));
                        s.cache.remove("asset-page");s.reset_asset_scroll();cx.notify();
                    }));
                choices = choices.child(Self::attach_roving_keys(
                    btn,
                    idx,
                    icon_handles.clone(),
                    icon_disabled.clone(),
                    move |s, target, _, cx| {
                        let next_key = icon_tabs[target].0;
                        s.cache.insert("asset-icon-kind".into(), json!(next_key));
                        s.cache.remove("asset-page");
                        s.reset_asset_scroll();
                        cx.notify();
                    },
                    cx,
                ));
            }
            content=content.child(choices);
        }
        let has_query = !self.fields.value("asset-search", cx).is_empty();
        if let Some(state)=self.fields.existing_state("asset-search"){
            let t=crate::theme::tokens(cx);
            let mut header_row = div().w_full().flex().items_center().justify_between();
            header_row = header_row.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.muted)
                    .child("Search"),
            );
            if has_query {
                header_row = header_row.child(
                    crate::ui::dock_link_action("asset-search-clear", "Clear", cx).on_click(
                        cx.listener(|s, _, window, cx| {
                            if let Some(st) = s.fields.existing_state("asset-search") {
                                st.update(cx, |input, cx| {
                                    input.set_value(String::new(), window, cx);
                                });
                            }
                            s.cache.remove("asset-page");
                            s.reset_asset_scroll();
                            cx.notify();
                        }),
                    ),
                );
            }
            content = content.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(header_row)
                    .child(crate::ui::field_input(&state, cx).min_w(px(160.))),
            );
        }
        if self.cache.remove("asset-focus-search").is_some()&&let Some(state)=self.fields.existing_state("asset-search"){
            let focus=state.read(cx).focus_handle(cx);
            let entity=cx.entity().downgrade();
            window.on_next_frame(move|window,cx|{let _=entity.update(cx,|s,_|{if s.panel==Some("assets"){window.focus(&focus);}});});
        }
        let query = self.fields.value("asset-search", cx).trim().to_lowercase();
        if category=="icons"&&icon_tab=="ui"{return self.ui_icon_assets_panel(content,&query,cx);}
        let category=if category=="icons"{"logos".to_owned()}else{category};
        if category == "blocks" {
            let t = crate::theme::tokens(cx);
            let blocks: Vec<_> = super::starter_blocks::STARTER_BLOCKS
                .iter()
                .filter(|b| {
                    query.is_empty()
                        || b.label.to_lowercase().contains(&query)
                        || b.summary.to_lowercase().contains(&query)
                })
                .collect();
            if blocks.is_empty() {
                return (content.child("No blocks"),None);
            }
            let mut list = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_2));
            for block in blocks {
                let block_id = block.id;
                let row = div()
                    .id(SharedString::from(format!("asset-block-{block_id}")))
                    .w_full()
                    .px(px(crate::theme::SPACE_3))
                    .py(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border_soft)
                    .bg(t.surface_raised)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(crate::theme::SPACE_2))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_SM))
                                    .text_color(t.text)
                                    .child(block.label),
                            )
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .text_color(t.muted)
                                    .child(block.summary),
                            ),
                    )
                    .child(
                        crate::ui::button(format!("insert-asset-block-{block_id}"), "Insert", cx)
                            .on_click(cx.listener(move |s, _, window, cx| {
                                s.insert_starter_block(block_id, window, cx);
                            })),
                    );
                list = list.child(row);
            }
            return (content.child(list),None);
        }
        let logo_cat = self
            .cache
            .get("asset-logo-category")
            .and_then(Value::as_str)
            .unwrap_or("all")
            .to_owned();
        let has_imported_logos = self
            .session
            .project()
            .imported_identity
            .as_ref()
            .is_some_and(|id| !id.assets.is_empty());
        if category == "logos" {
            let mut cat_bar = div().flex().flex_wrap().gap_1();
            for &(key, label) in super::logo_library::LOGO_CATEGORIES {
                if key == "imported" && !has_imported_logos && logo_cat != "imported" {
                    continue;
                }
                let btn = self.button(
                    &format!("logo-cat-{key}"),
                    label,
                    move |s, _, cx| {
                        s.cache.insert("asset-logo-category".into(), json!(key));
                        s.cache.remove("asset-page");
                        s.reset_asset_scroll();
                        cx.notify();
                    },
                    cx,
                );
                cat_bar = cat_bar.child(if logo_cat == key {
                    crate::ui::active(btn, cx)
                } else {
                    btn
                });
            }
            content = content.child(cat_bar);
        }
        let project = self.session.project();
        let assets: Vec<(Uuid, String, Arc<str>)> = match category.as_str() {
            "logos" => {
                let mut list: Vec<(Uuid, String, Arc<str>)> =
                    if logo_cat == "all" || logo_cat == "imported" {
                        project
                            .imported_identity
                            .as_ref()
                            .map(|identity| {
                                identity
                                    .assets
                                    .iter()
                                    .filter(|asset| asset.name.to_lowercase().contains(&query))
                                    .map(|asset| {
                                        (
                                            asset.id,
                                            asset.name.clone(),
                                            Arc::from(asset.data_uri.as_str()),
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                if logo_cat != "imported" {
                    for entry in super::logo_library::LOGO_LIBRARY {
                        if (logo_cat == "all" || entry.category == logo_cat)
                            && entry.matches_query(&query)
                        {
                            list.push((entry.id(), entry.name.to_owned(), entry.data_uri()));
                        }
                    }
                }
                list
            }
            "photos" => project
                .imported_identity
                .as_ref()
                .map(|identity| {
                    identity
                        .photos
                        .iter()
                        .filter(|photo| photo.name.to_lowercase().contains(&query))
                        .map(|photo| (photo.id, photo.name.clone(), photo.data_uri.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            _ => {
                let names = project_picture_names(project);
                project
                    .pictures
                    .iter()
                    .enumerate()
                    .map(|(index, (id, pic))| {
                        (
                            *id,
                            picture_display_name(&names, *id, index),
                            pic.data_uri(),
                        )
                    })
                    .filter(|(_, name, _)| name.to_lowercase().contains(&query))
                    .collect()
            }
        };
        if assets.is_empty() {
            let empty_msg = match category.as_str() {
                "logos" => "No logos",
                "photos" => "No photos",
                _ => "No pictures",
            };
            return (content.child(empty_msg), None);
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
            let mut picture = if category == "logos" {
                div()
                    .h(px(100.))
                    .w_full()
                    .flex_none().flex().items_center().justify_center().overflow_hidden()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(crate::theme::tokens(cx).border_soft)
                    .bg(rgb(0xf4f5f7))
            } else {
                div().h(px(100.)).w_full().bg(chrome_color(0xf5f5f5, cx))
            };
            if let Some(Some(image)) = self.asset_thumbnails.get(id) {
                picture = picture.child(
                    img(image.clone())
                        .when(category=="logos", |image|image.w(px(76.)).h(px(76.)).flex_none())
                        .when(category!="logos", |image|image.size_full())
                        .object_fit(ObjectFit::Contain),
                );
            }
            let (id, name, uri) = (*id, name.clone(), uri.clone());
            tile = tile
                .child(picture)
                .child(
                    div()
                        .id(SharedString::from(format!("asset-name-{id}")))
                        .w_full()
                        .truncate()
                        .text_size(px(crate::theme::TEXT_XS))
                        .tooltip(crate::ui::tip(name.clone()))
                        .child(name.clone()),
                )
                .child(self.button(
                    &format!("place-asset-{id}"),
                    "Insert",
                    move |s, _, cx| s.place_asset(id, name.clone(), uri.clone(), cx),
                    cx,
                ));
            grid = grid.child(tile);
        }
        let slots = 4usize.saturating_sub(self.asset_loading);
        if slots > 0 {
            let jobs: Vec<(Uuid, Arc<str>)> = visible
                .iter()
                .filter(|(id, _, _)| !self.asset_thumbnails.contains_key(id))
                .take(slots)
                .map(|(id, _, uri)| (*id, uri.clone()))
                .collect();
            for (id, uri) in jobs {
                self.load_asset_thumbnail(id, uri, cx);
            }
        }
        content = content.child(grid);
        let mut navigation = div().flex().gap_2();
        if assets.len() > 40 {
            let prev = if page > 0 {
                self.button(
                    "assets-previous",
                    "Previous",
                    move |s, _, cx| {
                        s.set_asset_page(page - 1, cx);
                    },
                    cx,
                )
            } else {
                crate::ui::disabled(crate::ui::button("assets-previous", "Previous", cx))
            };
            let next = if (page + 1) * 40 < assets.len() {
                self.button(
                    "assets-next",
                    "Next",
                    move |s, _, cx| {
                        s.set_asset_page(page + 1, cx);
                    },
                    cx,
                )
            } else {
                crate::ui::disabled(crate::ui::button("assets-next", "Next", cx))
            };
            navigation = navigation.child(prev).child(next);
        }
        (content.child(navigation),None)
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
                    let (mime, bytes) = match desegnos_core::thumbnail_bytes(&uri, 320).ok()? {
                        Some(thumb) => thumb,
                        None => desegnos_core::limits::decode_image_data_uri(&uri).ok()?,
                    };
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
        let uri_for_insert = uri.clone();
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
                let needs_store = !s.session.project().has_picture(id);
                let mut element = empty_element(
                    ElementKind::Image,
                    Rect {
                        x: 40.,
                        y: 40.,
                        width: f64::from(width) * scale,
                        height: f64::from(height) * scale,
                    },
                );
                if !needs_store {
                    element.image = Some(id);
                }
                element.name = Some(name);
                let selected = element.id;
                let index = s.insertion_index(page_id, size_id);
                s.execute(
                    Command::InsertElements {
                        page_id,
                        parent_id: None,
                        index,
                        elements: vec![element],
                        picture_data_uri: needs_store.then(|| uri_for_insert.to_string()),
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

fn is_url_source(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("file://")
}

fn extract_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cleaned = if is_url_source(trimmed) {
        trimmed.split(['?', '#']).next().unwrap_or(trimmed)
    } else {
        trimmed
    };
    let base = cleaned
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(cleaned)
        .trim();
    (!base.is_empty()).then(|| base.to_owned())
}

fn collect_element_picture_names(
    elements: &[desegnos_core::Element],
    preferred: &mut BTreeMap<Uuid, String>,
    fallback: &mut BTreeMap<Uuid, String>,
) {
    for element in elements {
        if let Some(id) = element.image {
            if let Some(source) = element.meta.image_source.as_deref()
                && let Some(name) = extract_filename(source)
            {
                preferred.entry(id).or_insert(name);
            }
            if let Some(name) = element.name.as_deref()
                && let Some(clean) = extract_filename(name)
            {
                fallback.entry(id).or_insert(clean);
            }
        }
        collect_element_picture_names(&element.children, preferred, fallback);
    }
}

fn project_picture_names(project: &Project) -> BTreeMap<Uuid, String> {
    let mut preferred = BTreeMap::new();
    let mut fallback = BTreeMap::new();
    for page in &project.pages {
        for size in &page.sizes {
            desegnos_core::with_editor_layout_elements(project,page,size.id,|layers|
                collect_element_picture_names(layers,&mut preferred,&mut fallback));
        }
    }
    for def in project.linked.values() {
        collect_element_picture_names(
            std::slice::from_ref(&def.master),
            &mut preferred,
            &mut fallback,
        );
    }
    for item in &project.reference {
        if let desegnos_core::ReferenceKind::Image { picture, name, .. } = &item.kind
            && let Some(clean) = extract_filename(name)
        {
            preferred.entry(*picture).or_insert(clean);
        }
    }
    if let Some(identity) = &project.imported_identity {
        for asset in &identity.assets {
            if let Some(clean) = extract_filename(&asset.name) {
                preferred.entry(asset.id).or_insert(clean);
            }
        }
        for photo in &identity.photos {
            if let Some(clean) = extract_filename(&photo.name) {
                preferred.entry(photo.id).or_insert(clean);
            }
        }
    }
    for (id, name) in fallback {
        preferred.entry(id).or_insert(name);
    }
    preferred
}

fn picture_display_name(names: &BTreeMap<Uuid, String>, id: Uuid, index: usize) -> String {
    names
        .get(&id)
        .cloned()
        .unwrap_or_else(|| format!("Picture {}", index + 1))
}

#[cfg(test)]
mod tests {
    use super::{extract_filename, picture_display_name, project_picture_names};
    use desegnos_core::{
        Appearance, CanvasTemplate, ElementKind, Project, Rect, ReferenceItem, ReferenceKind,
        empty_element,
    };
    use uuid::Uuid;

    #[test]
    fn extract_filename_handles_paths_urls_and_plain_names() {
        assert_eq!(
            extract_filename("/home/user/Photos/hero-banner.png").as_deref(),
            Some("hero-banner.png")
        );
        assert_eq!(
            extract_filename(r"C:\Users\alex\Downloads\logo.svg").as_deref(),
            Some("logo.svg")
        );
        assert_eq!(
            extract_filename("https://cdn.example.com/img/team.webp?w=800#top").as_deref(),
            Some("team.webp")
        );
        assert_eq!(
            extract_filename("https://example.com/hero.png?w=800#top").as_deref(),
            Some("hero.png")
        );
        assert_eq!(
            extract_filename("Screen#1.png").as_deref(),
            Some("Screen#1.png")
        );
        assert_eq!(
            extract_filename("/tmp/Who?.png").as_deref(),
            Some("Who?.png")
        );
        assert_eq!(
            extract_filename("/home/user/Photos/Screen#1.png").as_deref(),
            Some("Screen#1.png")
        );
        assert_eq!(extract_filename("   "), None);
    }

    #[test]
    fn migrated_image_keeps_its_original_filename_without_a_legacy_layer() {
        let mut old=Project::untitled("Image source".into(),Appearance::Light,CanvasTemplate::Website).unwrap();
        let picture=Uuid::new_v4();
        let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2" fill="red"/></svg>"#;
        old.pictures.insert(picture,desegnos_core::PictureData::from_bytes("image/svg+xml",svg.as_slice()).unwrap());
        let mut image=empty_element(ElementKind::Image,Rect { x:20.,y:20.,width:100.,height:100. });
        image.image=Some(picture);
        image.name=Some("Picture 1".into());
        image.meta.image_source=Some("https://example.invalid/images/hero-photo.svg?size=2".into());
        old.pages[0].sizes[0].legacy_elements_mut().push(image);
        let project=desegnos_core::prepare_document_projects(&old).unwrap();
        assert!(project.has_only_document_layouts());
        let names=project_picture_names(&project);
        assert_eq!(picture_display_name(&names,picture,0),"hero-photo.svg");
    }

    #[test]
    fn project_picture_names_resolves_element_source_reference_and_fallback() {
        let mut project = Project::untitled("Assets".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
        let pic_source = Uuid::new_v4();
        let pic_named = Uuid::new_v4();
        let pic_ref = Uuid::new_v4();
        let pic_unknown = Uuid::new_v4();

        let mut el_source = empty_element(
            ElementKind::Image,
            Rect { x: 0., y: 0., width: 100., height: 100. },
        );
        el_source.image = Some(pic_source);
        el_source.name = Some("Layer 1".into());
        el_source.meta.image_source = Some("/tmp/uploads/product-shot.jpg".into());

        let mut el_named = empty_element(
            ElementKind::Image,
            Rect { x: 0., y: 0., width: 100., height: 100. },
        );
        el_named.image = Some(pic_named);
        el_named.name = Some("brand-mark.svg".into());

        project.pages[0].sizes[0]
            .legacy_elements_mut()
            .extend([el_source, el_named]);
        project.reference.push(ReferenceItem {
            id: Uuid::new_v4(),
            rect: Rect { x: 0., y: 0., width: 100., height: 100. },
            kind: ReferenceKind::Image {
                artwork:None,
                picture: pic_ref,
                name: "/home/user/moodboard/palette.png".into(),
            },
        });

        let names = project_picture_names(&project);
        assert_eq!(picture_display_name(&names, pic_source, 0), "product-shot.jpg");
        assert_eq!(picture_display_name(&names, pic_named, 1), "brand-mark.svg");
        assert_eq!(picture_display_name(&names, pic_ref, 2), "palette.png");
        assert_eq!(picture_display_name(&names, pic_unknown, 3), "Picture 4");
    }
}
