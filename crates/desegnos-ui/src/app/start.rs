use super::*;
use crate::{icons::icon, theme, ui};

fn preview_asset(kind: CanvasTemplate) -> &'static str {
    match kind {
        CanvasTemplate::Blank => "icons/start-blank.svg",
        CanvasTemplate::Website => "icons/start-website.svg",
        CanvasTemplate::AppScreen => "icons/start-app-screen.svg",
        CanvasTemplate::SlideDeck => "icons/start-slide-deck.svg",
        CanvasTemplate::SocialImage => "icons/start-social-image.svg",
    }
}

fn folder_of(path: &str) -> String {
    let slash = path.rfind(['/', '\\']);
    match slash {
        None => path.to_owned(),
        Some(0) => "/".to_owned(),
        Some(index) => path[..index].to_owned(),
    }
}

/// `.recovery-details p`: "Edited 5 min ago · project.desegnos", or "· Never saved".
fn recovery_detail(recovery: &Value) -> String {
    let mut label = match recovery["editedAtMs"].as_u64() {
        None | Some(0) => "Unsaved draft".to_owned(),
        Some(edited_at_ms) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis() as u64)
                .unwrap_or(0);
            let minutes = now.saturating_sub(edited_at_ms) / 60_000;
            if minutes < 1 {
                "Edited just now".to_owned()
            } else if minutes < 60 {
                format!("Edited {minutes} min ago")
            } else if minutes < 60 * 24 {
                format!("Edited {} hr ago", minutes / 60)
            } else {
                format!("Edited {} days ago", minutes / (60 * 24))
            }
        }
    };
    match recovery["savedPath"].as_str().filter(|path| !path.is_empty()) {
        Some(path) => {
            label.push_str(" · ");
            label.push_str(path.rsplit(['/', '\\']).next().unwrap_or(path));
        }
        None => label.push_str(" · Never saved"),
    }
    label
}

fn opened_label(opened_at_ms: u64) -> String {
    if opened_at_ms == 0 {
        return "Earlier".into();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    let minutes = now.saturating_sub(opened_at_ms) / 60_000;
    if minutes < 1 {
        "Just now".into()
    } else if minutes < 60 {
        format!("{minutes} min ago")
    } else if minutes < 60 * 24 {
        format!("{} hr ago", minutes / 60)
    } else if minutes < 60 * 24 * 7 {
        let days = minutes / (60 * 24);
        format!("{days} day{} ago", if days == 1 { "" } else { "s" })
    } else {
        chrono::DateTime::from_timestamp_millis(opened_at_ms as i64)
            .map(|date| date.format("%b %-d, %Y").to_string())
            .unwrap_or_else(|| "Earlier".into())
    }
}

/// `openedTitle()` in `StartPage.tsx`: the exact open time, empty when unknown.
fn opened_title(opened_at_ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(opened_at_ms as i64)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%-m/%-d/%Y, %-I:%M:%S %p")
                .to_string()
        })
        .unwrap_or_default()
}

/// `editedAgo()` in `RecoveryList.tsx`: how long ago a recovery was edited.
fn edited_ago(edited_at_ms: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    let minutes = now.saturating_sub(edited_at_ms) / 60_000;
    if minutes < 1 {
        "Edited just now".into()
    } else if minutes < 60 {
        format!("Edited {minutes} min ago")
    } else if minutes < 60 * 24 {
        format!("Edited {} hr ago", minutes / 60)
    } else {
        format!("Edited {} days ago", minutes / (60 * 24))
    }
}

/// Enter and Space activate a focused control, as a native button does.
fn pressed(event: &KeyDownEvent) -> bool {
    matches!(event.keystroke.key.as_str(), "enter" | "space" | " ")
}

impl AppView {
    /// The focus handle for one Home control, reused across frames so Tab keeps its place.
    fn start_handle(&mut self, key: &str, cx: &mut Context<Self>) -> FocusHandle {
        if let Some(handle) = self.start_focus.get(key) {
            return handle.clone();
        }
        let handle = cx.focus_handle().tab_stop(true);
        self.start_focus.insert(key.to_owned(), handle.clone());
        handle
    }

    fn toggle_start_preferences(&mut self, cx: &mut Context<Self>) {
        let open = self
            .cache
            .get("start-preferences")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.cache.insert("start-preferences".into(), json!(!open));
        cx.notify();
    }

    fn start_busy(&self) -> bool {
        self.native_busy || !self.pending.is_empty() || !self.native_queue.is_empty()
    }

    /// `.recovery-confirmation`: the inline warning that replaces a row's discard actions.
    fn recovery_confirmation(ids: &[String], busy: bool, cx: &Context<Self>) -> Div {
        let ids = ids.to_vec();
        let discard =
            ui::danger_button("confirm-discard-recovery", "Discard recovered changes", cx);
        let discard = if busy {
            ui::disabled(discard)
        } else {
            discard.on_click(cx.listener(move |s, _, _, cx| {
                for id in &ids {
                    s.invoke("dismiss_recovery", json!({"projectId": id}), cx);
                }
                s.start_discard = None;
                cx.notify();
            }))
        };
        let cancel = ui::button("cancel-discard-recovery", "Cancel", cx);
        let cancel = if busy {
            ui::disabled(cancel)
        } else {
            cancel.on_click(cx.listener(|s, _, _, cx| {
                s.start_discard = None;
                cx.notify();
            }))
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(theme::SPACE_4))
            .text_size(px(theme::TEXT_SM))
            .child("Discard recovered changes? This cannot be undone.")
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(theme::SPACE_3))
                    .child(discard)
                    .child(cancel),
            )
    }

    /// `.start-preview`: an 8/5 tile on the canvas dot bed with the template outline on top.
    fn start_preview(
        &self,
        kind: CanvasTemplate,
        group: SharedString,
        focused: bool,
        bed: (f32, f32),
        cx: &Context<Self>,
    ) -> Div {
        let t = theme::tokens(cx);
        let dot_colour = t.start_dot;
        // `.start-preview svg` fills the padded bed, and the drawing's 180x120 viewBox
        // keeps its 3:2 ratio (`preserveAspectRatio` meet): contain, then centre.
        let inner_width = (bed.0 - theme::SPACE_3 * 2.).max(0.);
        let inner_height = (bed.1 - theme::SPACE_3 * 2.).max(0.);
        let outline_width = inner_width.min(inner_height * 3. / 2.);
        let outline_height = outline_width * 2. / 3.;
        div()
            .w_full()
            .h_full()
            .p(px(theme::SPACE_3))
            .flex()
            .items_center()
            .justify_center()
            .relative()
            .bg(t.canvas_bed)
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds: Bounds<Pixels>, _, window, _| {
                        // `radial-gradient(circle, var(--start-dot) 1px, transparent 1.2px)`
                        // on an 8px step: a 1px-radius dot, as on the canvas bed.
                        const STEP: f32 = 8.;
                        const RADIUS: f32 = 1.;
                        let mut y = 4.;
                        while y < f32::from(bounds.size.height) {
                            let mut x = 4.;
                            while x < f32::from(bounds.size.width) {
                                let dot = Bounds::new(
                                    point(
                                        bounds.origin.x + px(x - RADIUS),
                                        bounds.origin.y + px(y - RADIUS),
                                    ),
                                    size(px(RADIUS * 2.), px(RADIUS * 2.)),
                                );
                                window.paint_quad(
                                    gpui::fill(dot, dot_colour).corner_radii(px(RADIUS)),
                                );
                                x += STEP;
                            }
                            y += STEP;
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            // `Svg` paints only when its own style carries a colour, so the outline
            // gets the tile's line colour here instead of inheriting it.
            .child(
                svg()
                    .path(preview_asset(kind))
                    .w(px(outline_width))
                    .h(px(outline_height))
                    .text_color(if focused { t.text } else { t.muted })
                    .group_hover(group, move |d| d.text_color(t.text)),
            )
    }

    fn start_tile(
        &mut self,
        template: CanvasTemplate,
        label: &'static str,
        tile: (f32, f32),
        busy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (tile_width, preview_height) = tile;
        let t = theme::tokens(cx);
        let group = SharedString::from(format!("start-tile-{label}"));
        let handle = self.start_handle(&format!("start-tile-{label}"), cx);
        let focused = !busy && handle.is_focused(window);
        let tile = div()
            .id(SharedString::from(format!("start-tile-{label}")))
            .group(group.clone())
            .w(px(tile_width))
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(theme::RADIUS_LG))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .cursor_pointer()
            .when(focused, move |d| {
                d.border_2().border_color(t.focus)
            })
            .hover(move |d| d.border_color(t.accent).shadow(t.shadow_2()))
            .active(move |d| d.border_color(t.accent_strong))
            .child(
                div()
                    .w_full()
                    .h(px(preview_height))
                    .child(self.start_preview(
                        template,
                        group,
                        focused,
                        (tile_width - 2., preview_height),
                        cx,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .py(px(theme::SPACE_3))
                    .px(px(theme::SPACE_5))
                    .border_t_1()
                    .border_color(t.border_soft)
                    .text_size(px(theme::TEXT_MD))
                    // The name sits in a button, whose line height React leaves at the font's
                    // own: one 13 px line.
                    .line_height(px(theme::TEXT_MD))
                    .font_weight(theme::WEIGHT_SEMIBOLD)
                    .text_color(t.text)
                    .truncate()
                    .child(label),
            )
            .on_click(cx.listener(move |s, _, _, cx| s.new_project(template, cx)));
        if busy {
            ui::disabled(tile)
        } else {
            tile.track_focus(&handle)
                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, _, cx| {
                    if pressed(event) {
                        cx.stop_propagation();
                        s.new_project(template, cx);
                    }
                }))
        }
    }

    pub(super) fn render_home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = theme::tokens(cx);
        let busy = self.start_busy();
        let width = f32::from(window.viewport_size().width);
        let compact = width <= 860.;
        // `.start-rail` collapses to an icon-only 52 px strip with a floating
        // preferences card, then the tiles drop to one column.
        let narrow = width <= 620.;
        let rail_width = if narrow {
            52.
        } else if compact {
            168.
        } else {
            theme::START_RAIL_WIDTH
        };
        let columns: usize = if width <= 480. {
            1
        } else if width <= 700. {
            2
        } else if width <= 1180. {
            3
        } else {
            5
        };
        let gap = if compact { theme::SPACE_5 } else { theme::SPACE_6 };
        let padding = if narrow {
            theme::SPACE_6
        } else if width <= 1180. {
            theme::SPACE_7
        } else {
            theme::SPACE_9
        };
        // `.start-content-inner` caps the column at 1280 px, and the tile grid is 1fr
        // inside it, so tiles stop growing once the window passes that width.
        let content_width = (width - rail_width - padding * 2.).min(1280.);
        let tile_width = ((content_width - gap * (columns as f32 - 1.)) / columns as f32).max(80.);
        // `.start-preview` is `aspect-ratio: 8 / 5` of the tile's inner width, padding
        // included, so the bed and the tile are shorter than a 3:2 drawing would be.
        let preview_height = (tile_width - 2.) * 5. / 8.;
        let mut body = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .font_family(theme::FONT_UI)
            .text_size(px(theme::TEXT_SM))
            .text_color(t.text)
            .bg(t.background)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(Self::key_up));
        body = body.child(self.render_header(window, cx));
        body = body.child(div().h(px(TOP as f32)).flex_none());
        let mut rail = div()
            .id("start-rail")
            .w(px(rail_width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(theme::SPACE_6))
            .py(px(if narrow {
                theme::SPACE_5
            } else {
                theme::SPACE_6
            }))
            .px(px(if narrow {
                theme::SPACE_3
            } else {
                theme::SPACE_4
            }))
            .border_r_1()
            .border_color(t.border_soft)
            .bg(t.start_rail)
            .overflow_y_scroll();
        let mut nav = div().flex().flex_col().gap(px(theme::SPACE_1));
        let home = div()
            .h(px(36.))
            .w_full()
            .flex()
            .items_center()
            .gap(px(theme::SPACE_4))
            .px(px(theme::SPACE_4))
            .rounded(px(theme::RADIUS_SM))
            .border_1()
            .border_color(t.accent_mix_32)
            .bg(t.selected)
            .child(icon("home", 16., t.accent_ink));
        nav = nav.child(if narrow {
            home.justify_center().px(px(0.))
        } else {
            home.child(
                div()
                    .text_size(px(theme::TEXT_SM))
                    .font_weight(theme::WEIGHT_MEDIUM)
                    .child("Home"),
            )
        });
        for (id, icon_name, label, action) in [
            ("start-new", "plus", "New", "new"),
            ("start-open", "folder", "Open", "open"),
        ] {
            let handle = self.start_handle(id, cx);
            let focused = !busy && handle.is_focused(window);
            let row = div()
                .id(id)
                .h(px(36.))
                .min_h(px(36.))
                .w_full()
                .flex()
                .items_center()
                .gap(px(theme::SPACE_4))
                .px(px(theme::SPACE_4))
                .rounded(px(theme::RADIUS_SM))
                .border_1()
                .border_color(rgba(0x00000000))
                .text_size(px(theme::TEXT_SM))
                .font_weight(theme::WEIGHT_MEDIUM)
                .text_color(t.text)
                .cursor_pointer()
                .when(focused, move |d| {
                    d.border_2().border_color(t.focus)
                })
                .hover(move |d| d.bg(t.surface_muted))
                .active(move |d| d.bg(t.surface_sunken))
                .child(icon(icon_name, 16., t.muted));
            let row = if narrow {
                row.justify_center().px(px(0.))
            } else {
                row.child(label)
            };
            nav = nav.child(if busy {
                ui::disabled(row)
            } else if action == "new" {
                row.track_focus(&handle)
                    .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                        if pressed(event) {
                            cx.stop_propagation();
                            s.new_project(CanvasTemplate::Blank, cx);
                        }
                    }))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.new_project(CanvasTemplate::Blank, cx)
                    }))
            } else {
                row.track_focus(&handle)
                    .on_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                        if pressed(event) {
                            cx.stop_propagation();
                            s.open(window, cx);
                        }
                    }))
                    .on_click(cx.listener(|s, _, w, cx| s.open(w, cx)))
            });
        }
        rail = rail.child(nav);
        let show_start = self
            .cache
            .get("get_app_settings")
            .is_none_or(|settings| settings["showStartPage"] != false);
        let preferences_open = self
            .cache
            .get("start-preferences")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut floating: Option<Div> = None;
        let mut preferences = div()
            .pt(px(theme::SPACE_3))
            .border_t_1()
            .border_color(t.border_soft)
            .flex()
            .flex_col();
        let preferences_handle = self.start_handle("start-preferences", cx);
        let preferences_focused = preferences_handle.is_focused(window);
        let summary = div()
            .id("start-preferences")
            .h(px(32.))
            .min_h(px(32.))
            .w_full()
            .flex()
            .items_center()
            .gap(px(theme::SPACE_4))
            .rounded(px(theme::RADIUS_SM))
            .text_size(px(theme::TEXT_SM))
            .font_weight(theme::WEIGHT_MEDIUM)
            .cursor_pointer()
            .track_focus(&preferences_handle)
            .when(preferences_focused, move |d| {
                d.border_2().border_color(t.focus)
            })
            .hover(move |d| d.bg(t.surface_muted))
            .child(icon("properties", 16., t.muted));
        let summary = if narrow {
            summary.justify_center().px(px(0.))
        } else {
            let chevron = if preferences_open {
                icon("chevron-right", 14., t.muted)
                    .with_transformation(Transformation::rotate(radians(
                        std::f32::consts::FRAC_PI_2,
                    )))
            } else {
                icon("chevron-right", 14., t.muted)
            };
            summary
                .px(px(theme::SPACE_4))
                .child("Preferences")
                .child(div().flex_1())
                .child(chevron)
        };
        preferences = preferences.child(
            summary
                .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                    if pressed(event) {
                        cx.stop_propagation();
                        s.toggle_start_preferences(cx);
                    }
                }))
                .on_click(cx.listener(|s, _, _, cx| s.toggle_start_preferences(cx))),
        );
        if preferences_open {
            let launch_handle = self.start_handle("start-show-launch", cx);
            let launch_focused = launch_handle.is_focused(window);
            let check = div()
                .w(px(14.))
                .h(px(14.))
                .flex_none()
                .rounded(px(theme::RADIUS_XS))
                .border_1()
                .border_color(if show_start { t.focus } else { t.border })
                .when(launch_focused, move |d| {
                    d.border_2().border_color(t.focus)
                })
                .bg(if show_start { t.accent } else { t.surface_raised })
                .flex()
                .items_center()
                .justify_center()
                .child(if show_start {
                    icon("check", 10., t.accent_on).into_any_element()
                } else {
                    div().into_any_element()
                });
            let launch = div()
                .id("start-show-launch")
                .py(px(theme::SPACE_3))
                .px(px(theme::SPACE_4))
                .flex()
                .items_start()
                .gap(px(theme::SPACE_3))
                .text_size(px(theme::TEXT_SM))
                .text_color(t.muted)
                .cursor_pointer()
                .track_focus(&launch_handle)
                .child(check.mt(px(1.)))
                .child("Show start page on launch")
                .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "space" | " ") {
                        cx.stop_propagation();
                        let value = s
                            .cache
                            .get("get_app_settings")
                            .is_none_or(|settings| settings["showStartPage"] != false);
                        s.invoke("set_show_start_page", json!({"value":!value}), cx);
                    }
                }))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.invoke("set_show_start_page", json!({"value":!show_start}), cx)
                }));
            // `.start-pref` becomes a card floating beside the collapsed rail. It
            // lives outside the rail so it paints over the scrolled content.
            if narrow {
                floating = Some(
                    div()
                        .absolute()
                        .left(px(rail_width + theme::SPACE_3))
                        .bottom(px(theme::SPACE_5))
                        .w(px(220.))
                        .p(px(theme::SPACE_4))
                        .rounded(px(theme::RADIUS_MD))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_raised)
                        .shadow(t.shadow_2())
                        .child(launch.p(px(0.))),
                );
            } else {
                preferences = preferences.child(launch.mt(px(theme::SPACE_3)));
            }
        }
        rail = rail.child(preferences);
        let mut inner = div()
            .w_full()
            .max_w(px(1280.))
            .flex()
            .flex_col()
            .gap(px(if width <= 1180. {
                theme::SPACE_6
            } else {
                theme::SPACE_8
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::SPACE_5))
                    .child(
                        div()
                            .text_size(px(theme::TEXT_LG))
                            // `.start-section-title` inherits the page's 1.45 leading: one
                            // 15 px line, 21.75 px tall, not the text style's 1.618.
                            .line_height(px(theme::TEXT_LG * 1.45))
                            .font_weight(theme::WEIGHT_SEMIBOLD)
                            .child("New"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(gap))
                            .child(self.start_tile(
                                CanvasTemplate::Blank,
                                "Blank canvas",
                                (tile_width, preview_height),
                                busy,
                                window,
                                cx,
                            ))
                            .child(self.start_tile(
                                CanvasTemplate::Website,
                                "Website",
                                (tile_width, preview_height),
                                busy,
                                window,
                                cx,
                            ))
                            .child(self.start_tile(
                                CanvasTemplate::AppScreen,
                                "App screen",
                                (tile_width, preview_height),
                                busy,
                                window,
                                cx,
                            ))
                            .child(self.start_tile(
                                CanvasTemplate::SlideDeck,
                                "Slide deck",
                                (tile_width, preview_height),
                                busy,
                                window,
                                cx,
                            ))
                            .child(self.start_tile(
                                CanvasTemplate::SocialImage,
                                "Social image",
                                (tile_width, preview_height),
                                busy,
                                window,
                                cx,
                            )),
                    ),
            );
        let recoveries = self.recoveries();
        if !recoveries.is_empty() {
            let multiple = recoveries.len() >= 2;
            let all_ids = recoveries
                .iter()
                .filter_map(|recovery| recovery["projectId"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            let confirming = self.start_discard.clone().unwrap_or_default();
            let mut section = div()
                .flex()
                .flex_col()
                .gap(px(theme::SPACE_4))
                .child(
                    div()
                        .text_size(px(theme::TEXT_LG))
                        .font_weight(theme::WEIGHT_SEMIBOLD)
                        .child("Unsaved work"),
                );
            let all_ids: Vec<String> = recoveries
                .iter()
                .map(|recovery| {
                    recovery["projectId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect();
            for recovery in recoveries {
                let id = recovery["projectId"].as_str().unwrap_or_default().to_owned();
                let name = recovery["name"].as_str().unwrap_or("Untitled").to_owned();
                let edited = edited_ago(recovery["editedAtMs"].as_u64().unwrap_or(0));
                let saved = recovery["savedPath"].as_str().map(str::to_owned);
                let subtitle = match &saved {
                    Some(path) => format!(
                        "{edited} · {}",
                        path.rsplit(['/', '\\']).next().unwrap_or(path)
                    ),
                    None => format!("{edited} · Never saved"),
                };
                let mut line = div()
                    .id(SharedString::from(format!("recovery-note-{id}")))
                    .mt(px(3.))
                    .truncate()
                    .text_size(px(theme::TEXT_SM))
                    .text_color(t.muted)
                    .child(subtitle);
                if let Some(path) = saved {
                    line = line.tooltip(ui::tip(path));
                }
                let details = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(theme::WEIGHT_BOLD)
                            .child(name),
                    )
                    .child(line);
                let confirming_this = confirming.len() == 1 && confirming[0] == id;
                let mut header = div()
                    .flex()
                    .items_center()
                    .gap(px(theme::SPACE_3))
                    .child(details);
                if !confirming_this {
                    let recover_id = id.clone();
                    let selected = id.clone();
                    let recover = ui::primary_button(
                        SharedString::from(format!("recover-{recover_id}")),
                        "Recover",
                        cx,
                    );
                    let recover = if busy {
                        ui::disabled(recover)
                    } else {
                        recover.on_click(cx.listener(move |s, _, _, cx| {
                            s.invoke("recover_project", json!({"projectId": recover_id}), cx)
                        }))
                    };
                    let discard = ui::button(
                        SharedString::from(format!("discard-recovery-{selected}")),
                        "Discard recovered changes",
                        cx,
                    );
                    let discard = if busy {
                        ui::disabled(discard)
                    } else {
                        discard.on_click(cx.listener(move |s, _, _, cx| {
                            s.start_discard = Some(vec![selected.clone()]);
                            cx.notify();
                        }))
                    };
                    header = header.child(recover).child(discard);
                }
                let mut row = div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::SPACE_3))
                    .p(px(theme::SPACE_4))
                    .rounded(px(theme::RADIUS_MD))
                    .border_1()
                    .border_color(t.border_soft)
                    .bg(t.surface_raised)
                    .child(header);
                if confirming_this {
                    row = row.child(Self::recovery_confirmation(&confirming, busy, cx));
                }
                section = section.child(row);
            }
            if multiple {
                section = section.child(if confirming.len() > 1 {
                    Self::recovery_confirmation(&confirming, busy, cx)
                } else {
                    let discard = ui::button(
                        "discard-all-recoveries",
                        "Discard all recovered changes",
                        cx,
                    );
                    let discard = if busy {
                        ui::disabled(discard)
                    } else {
                        discard.on_click(cx.listener(move |s, _, _, cx| {
                            s.start_discard = Some(all_ids.clone());
                            cx.notify();
                        }))
                    };
                    div().flex().justify_end().child(discard)
                });
            }
            inner = inner.child(section);
        }
        let mut recents = self
            .cache
            .get("get_recent_projects")
            .and_then(|value| value["projects"].as_array())
            .cloned()
            .unwrap_or_default();
        recents.sort_by(|a, b| {
            let pinned = |entry: &Value| entry["pinned"].as_bool().unwrap_or(false);
            pinned(b)
                .cmp(&pinned(a))
                .then_with(|| {
                    b["openedAtMs"]
                        .as_u64()
                        .unwrap_or(0)
                        .cmp(&a["openedAtMs"].as_u64().unwrap_or(0))
                })
        });
        if !recents.is_empty() {
            let opened_width = if width <= 480. {
                92.
            } else if compact {
                112.
            } else {
                132.
            };
            let actions_width = if width <= 480. {
                60.
            } else if compact {
                68.
            } else {
                76.
            };
            let name_width = (content_width * 0.34).max(120.);
            let mut table = div()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .px(px(theme::SPACE_4))
                        .border_b_1()
                        .border_color(t.border_soft)
                        .text_size(px(theme::TEXT_XS))
                        .font_weight(theme::WEIGHT_SEMIBOLD)
                        .text_color(t.muted)
                        .child(div().w(px(name_width)).child("Name"))
                        .child(div().flex_1().min_w(px(0.)).child("Location"))
                        .child(div().w(px(opened_width)).child("Last opened"))
                        .child(div().w(px(actions_width))),
                );
            for entry in recents {
                let path = entry["path"].as_str().unwrap_or_default().to_owned();
                let name = entry["name"].as_str().unwrap_or("Untitled").to_owned();
                let pinned = entry["pinned"].as_bool().unwrap_or(false);
                let opened = entry["openedAtMs"].as_u64().unwrap_or(0);
                let group = SharedString::from(format!("recent-{path}"));
                let name_tip = path.clone();
                let open_path = path.clone();
                let pin_path = path.clone();
                let forget_path = path.clone();
                let pin_colour = if pinned { t.accent_ink } else { t.muted };
                let pin_id = SharedString::from(format!("recent-pin-{path}"));
                let forget_id = SharedString::from(format!("recent-forget-{path}"));
                let open_focus = self.start_handle(&format!("recent-open-{path}"), cx);
                let pin_focus = self.start_handle(&format!("recent-pin-{path}"), cx);
                let forget_focus = self.start_handle(&format!("recent-forget-{path}"), cx);
                let open_focused = open_focus.is_focused(window);
                let pin_focused = pin_focus.is_focused(window);
                let forget_focused = forget_focus.is_focused(window);
                let row_focused = open_focused || pin_focused || forget_focused;
                let key_open_path = path.clone();
                let key_pin_path = path.clone();
                let key_forget_path = path.clone();
                let row_path = path.clone();
                table = table.child(
                    div()
                        .id(SharedString::from(format!("recent-{path}")))
                        .group(group.clone())
                        .h(px(44.))
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(t.border_soft)
                        .when(row_focused, move |d| d.bg(t.surface_muted))
                        .hover(move |d| d.bg(t.surface_muted))
                        // `.start-recent` opens on a double click anywhere but the actions.
                        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                            if matches!(e, ClickEvent::Mouse(mouse) if mouse.up.click_count >= 2) {
                                s.invoke(
                                    "open_recent_project",
                                    json!({"path":row_path}),
                                    cx,
                                );
                            }
                        }))
                        .child(
                            div()
                                .id(SharedString::from(format!("recent-open-{path}")))
                                .w(px(name_width))
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .h_full()
                                .px(px(theme::SPACE_4))
                                .cursor_pointer()
                                .text_size(px(theme::TEXT_MD))
                                .font_weight(if pinned {
                                    theme::WEIGHT_SEMIBOLD
                                } else {
                                    theme::WEIGHT_MEDIUM
                                })
                                .truncate()
                                .tooltip(ui::tip(name_tip))
                                .track_focus(&open_focus)
                                .when(open_focused, move |d| {
                                    d.border_2().border_color(t.focus)
                                })
                                .child(name)
                                .on_key_down(cx.listener(
                                    move |s, event: &KeyDownEvent, _, cx| {
                                        if pressed(event) {
                                            cx.stop_propagation();
                                            s.invoke(
                                                "open_recent_project",
                                                json!({"path":key_open_path}),
                                                cx,
                                            );
                                        }
                                    },
                                ))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.invoke(
                                        "open_recent_project",
                                        json!({"path":open_path}),
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .truncate()
                                .px(px(theme::SPACE_4))
                                .text_size(px(theme::TEXT_SM))
                                .text_color(t.muted)
                                .child(folder_of(&path)),
                        )
                        .child(
                            div()
                                .w(px(opened_width))
                                .px(px(theme::SPACE_4))
                                .text_size(px(theme::TEXT_SM))
                                .text_color(t.muted)
                                .truncate()
                                .child(opened_label(opened))
                                .when(opened != 0, move |d| {
                                    d.tooltip(ui::tip(opened_title(opened)))
                                }),
                        )
                        .child(
                            div()
                                .w(px(actions_width))
                                .flex()
                                .items_center()
                                .justify_end()
                                .px(px(theme::SPACE_3))
                                .gap(px(theme::SPACE_1))
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(
                                    ui::icon_action(pin_id, "pin", 14., pin_colour, cx)
                                        .tooltip(ui::tip(if pinned { "Unpin" } else { "Pin" }))
                                        .track_focus(&pin_focus)
                                        .when(pin_focused, move |d| {
                                            d.border_2().border_color(t.focus)
                                        })
                                        .on_key_down(cx.listener(
                                            move |s, event: &KeyDownEvent, _, cx| {
                                                if pressed(event) {
                                                    cx.stop_propagation();
                                                    s.invoke(
                                                        "set_recent_project_pin",
                                                        json!({"path":key_pin_path,"pinned":!pinned}),
                                                        cx,
                                                    );
                                                }
                                            },
                                        ))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            s.invoke(
                                                "set_recent_project_pin",
                                                json!({"path":pin_path,"pinned":!pinned}),
                                                cx,
                                            )
                                        })),
                                )
                                .child(
                                    ui::icon_action(
                                        forget_id,
                                        "close",
                                        14.,
                                        t.muted,
                                        cx,
                                    )
                                    .opacity(0.)
                                    .when(row_focused, |d| d.opacity(1.))
                                    .group_hover(group, |d| d.opacity(1.))
                                    .tooltip(ui::tip("Remove from recent projects"))
                                    .track_focus(&forget_focus)
                                    .when(forget_focused, move |d| {
                                        d.border_2().border_color(t.focus)
                                    })
                                    .on_key_down(cx.listener(
                                        move |s, event: &KeyDownEvent, _, cx| {
                                            if pressed(event) {
                                                cx.stop_propagation();
                                                s.invoke(
                                                    "forget_recent_project",
                                                    json!({"path":key_forget_path}),
                                                    cx,
                                                );
                                            }
                                        },
                                    ))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.invoke(
                                            "forget_recent_project",
                                            json!({"path":forget_path}),
                                            cx,
                                        )
                                    })),
                                ),
                        ),
                );
            }
            inner = inner.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::SPACE_4))
                    .child(
                        div()
                            .text_size(px(theme::TEXT_LG))
                            .font_weight(theme::WEIGHT_SEMIBOLD)
                            .child("Recent"),
                    )
                    .child(table),
            );
        }
        let content = div()
            .id("start-content")
            .flex_1()
            .min_w(px(0.))
            .overflow_y_scroll()
            .pt(px(theme::SPACE_8))
            .px(px(padding))
            .pb(px(theme::SPACE_9))
            .child(inner);
        body = body.child(
            div()
                .flex_1()
                .min_h(px(0.))
                .relative()
                .flex()
                .child(rail)
                .child(content)
                .children(floating),
        );
        self.render_overlay(body, window, cx)
    }
}
