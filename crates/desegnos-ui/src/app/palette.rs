use super::*;
use super::actions::keymap;
use super::chrome::{MenuAction, MenuEntry};
use gpui_component::input::{Input, InputEvent};

const RECENT_LIMIT: usize = 6;
const MAX_ROWS: usize = 80;
const PALETTE_IN: Duration = Duration::from_millis(100);

gpui::actions!(desegnos, [PaletteFirst, PaletteLast]);

#[derive(Clone)]
enum PaletteRun {
    Action { action: String, key: String },
    Menu(MenuAction),
}

#[derive(Clone)]
struct PaletteCommand {
    id: String,
    label: String,
    keys: String,
    disabled: bool,
    disabled_reason: String,
    run: PaletteRun,
}

fn fuzzy_score(needle: &str, haystack: &str) -> Option<f64> {
    let mut characters = haystack.chars().enumerate();
    let mut previous = None;
    let mut index = 0;
    let mut score = 0.;
    let mut streak = 0;
    for character in needle.chars() {
        let (found, start) = loop {
            let (position, next) = characters.next()?;
            let before = previous.replace(next);
            if next == character {
                break (position, matches!(before, None | Some(' ' | '-')));
            }
        };
        streak = if found == index { streak + 1 } else { 0 };
        score += 6.
            + if start { 8. } else { 0. }
            + if streak > 1 { 3. } else { 0. }
            - ((found - index) as f64).min(4.);
        index = found + 1;
    }
    Some(score - (index + characters.count()) as f64 * 0.15)
}

fn rank(commands: &[PaletteCommand], query: &str, recents: &[String]) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    let mut scored = Vec::new();
    for (order, command) in commands.iter().enumerate() {
        let score = if needle.is_empty() {
            0.
        } else {
            let Some(score) = fuzzy_score(&needle, &command.label.to_lowercase()) else {
                continue;
            };
            score
        };
        let recent = recents
            .iter()
            .position(|id| id == &command.id)
            .unwrap_or(usize::MAX);
        scored.push((order, score, recent));
    }
    scored.sort_by(|first, second| {
        if !needle.is_empty() {
            second
                .1
                .partial_cmp(&first.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(first.2.cmp(&second.2))
                .then(first.0.cmp(&second.0))
        } else {
            first.2.cmp(&second.2).then(first.0.cmp(&second.0))
        }
    });
    let mut seen = BTreeSet::new();
    let mut unique = Vec::new();
    for (order, _, _) in scored {
        if !seen.insert(commands[order].id.as_str()) {
            continue;
        }
        unique.push(order);
        if unique.len() == MAX_ROWS {
            break;
        }
    }
    unique
}

impl AppView {
    pub(super) fn load_recent_commands(&mut self, value: &Value) {
        let Some(ids) = value.get("recentCommands").and_then(Value::as_array) else {
            return;
        };
        self.recent_commands = ids
            .iter()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .take(RECENT_LIMIT)
            .collect();
    }
    fn save_recent_commands(&mut self, cx: &mut Context<Self>) {
        self.invoke(
            "set_recent_commands",
            json!({"value":self.recent_commands}),
            cx,
        );
    }
    fn palette_commands(&self) -> Vec<PaletteCommand> {
        let mut commands = keymap()
            .iter()
            .filter(|binding| binding["action"] != "commandPalette" && binding["palette"] != false)
            .filter_map(|binding| {
                let action = binding["action"].as_str()?.to_owned();
                Some(PaletteCommand {
                    id: format!("action:{action}"),
                    label: if !self.history_trigger_local
                        && matches!(action.as_str(), "undo" | "redo")
                    {
                        self.history_label(action == "redo")
                    } else {
                        binding["label"].as_str().unwrap_or_default().to_owned()
                    },
                    keys: super::actions::shortcut_label(&action),
                    disabled: !self.can_action(&action),
                    disabled_reason: self.disabled_reason(&action),
                    run: PaletteRun::Action {
                        action,
                        key: String::new(),
                    },
                })
            })
            .collect::<Vec<_>>();
        self.palette_menu_commands(&self.menu_entries(), &mut commands);
        for (section, label) in [
            (SettingsSection::Appearance, "Appearance settings"),
            (SettingsSection::Ai, "AI settings"),
            (SettingsSection::WebSearch, "Web Search settings"),
            (SettingsSection::Mcp, "MCP settings"),
        ] {
            commands.push(PaletteCommand {
                id: format!("settings:{}", section.slug()),
                label: label.to_owned(),
                keys: String::new(),
                disabled: false,
                disabled_reason: String::new(),
                run: PaletteRun::Menu(MenuAction::Settings(section)),
            });
        }
        commands
    }
    fn palette_menu_commands(&self, entries: &[MenuEntry], commands: &mut Vec<PaletteCommand>) {
        for entry in entries {
            if entry.separator {
                continue;
            }
            if !entry.children.is_empty() {
                self.palette_menu_commands(&entry.children, commands);
                continue;
            }
            if !entry.shortcut.is_empty() || entry.disabled || matches!(entry.id.as_str(), "undo" | "redo") {
                continue;
            }
            let Some(action) = entry.action.clone() else {
                continue;
            };
            commands.push(PaletteCommand {
                id: format!("menu:{}", entry.id),
                label: entry.label.clone(),
                keys: String::new(),
                disabled: false,
                disabled_reason: String::new(),
                run: PaletteRun::Menu(action),
            });
        }
    }
    fn palette_results(&self, cx: &App) -> Vec<PaletteCommand> {
        let commands = self.palette_commands();
        let query = self.fields.value("command-search", cx);
        rank(&commands, &query, &self.recent_commands)
            .into_iter()
            .map(|index| commands[index].clone())
            .collect()
    }
    fn palette_active_index(&self, results: &[PaletteCommand]) -> Option<usize> {
        let active = self.palette_active.as_deref();
        let selected = active.and_then(|id| {
            results
                .iter()
                .position(|command| command.id == id && !command.disabled)
        });
        selected.or_else(|| results.iter().position(|command| !command.disabled))
    }
    fn palette_runnable(results: &[PaletteCommand]) -> Vec<usize> {
        results
            .iter()
            .enumerate()
            .filter_map(|(index, command)| (!command.disabled).then_some(index))
            .collect()
    }
    pub(super) fn palette_move(&mut self, step: i32, cx: &mut Context<Self>) {
        let results = self.palette_results(cx);
        let runnable = Self::palette_runnable(&results);
        if runnable.is_empty() {
            return;
        }
        let current = self.palette_active_index(&results);
        let position = current
            .and_then(|active| runnable.iter().position(|index| *index == active))
            .unwrap_or(0);
        let next = if step < 0 {
            (position + runnable.len() - 1) % runnable.len()
        } else {
            (position + 1) % runnable.len()
        };
        self.palette_active = Some(results[runnable[next]].id.clone());
        cx.notify();
    }
    pub(super) fn bind_palette_edges(cx: &mut App) {
        let mut bindings=Vec::new();
        for key in super::actions::action_gpui_keys("paletteFirst"){bindings.push(KeyBinding::new(&key,PaletteFirst,Some("Palette > Input")));}
        for key in super::actions::action_gpui_keys("paletteLast"){bindings.push(KeyBinding::new(&key,PaletteLast,Some("Palette > Input")));}
        cx.bind_keys(bindings);
    }
    pub(super) fn palette_edge(&mut self, first: bool, cx: &mut Context<Self>) {
        let results = self.palette_results(cx);
        let runnable = Self::palette_runnable(&results);
        if let Some(index) = if first {
            runnable.first()
        } else {
            runnable.last()
        } {
            self.palette_active = Some(results[*index].id.clone());
            cx.notify();
        }
    }
    pub(super) fn palette_run_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let results = self.palette_results(cx);
        if let Some(active) = self.palette_active_index(&results) {
            self.palette_run(results[active].clone(), window, cx);
        }
    }
    fn palette_run(
        &mut self,
        command: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if command.disabled {
            return;
        }
        self.recent_commands.retain(|id| id != &command.id);
        self.recent_commands.insert(0, command.id.clone());
        self.recent_commands.truncate(RECENT_LIMIT);
        self.save_recent_commands(cx);
        self.input_router.overlays.close_palette();
        self.palette_active = None;
        let history = matches!(&command.run, PaletteRun::Action { action, .. } if action == "undo" || action == "redo");
        if history {
            self.restore_history_trigger_focus(window);
        } else {
            if self.history_trigger_local {
                self.flush_properties(cx);
            }
            self.history_trigger_focus = None;
            self.history_trigger_local = false;
            window.focus(&self.focus);
        }
        match command.run {
            PaletteRun::Action { action, key } => {
                self.perform(&action, &key, window, cx);
            }
            PaletteRun::Menu(action) => self.run_menu(action, window, cx),
        }
        cx.notify();
    }
    pub(super) fn palette_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if !self.fields.contains("command-search") {
            let input = self.fields.state(
                "command-search",
                "",
                FieldMode::Single,
                window,
                cx,
            );
            input.update(cx, |input, cx| {
                input.set_placeholder("Search commands", window, cx);
                input.focus(window, cx);
            });
            cx.subscribe_in(&input, window, |view, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    view.palette_active = None;
                    cx.notify();
                }
            })
            .detach();
        }
        let input = self.fields.state(
            "command-search",
            "",
            FieldMode::Single,
            window,
            cx,
        );
        let results = self.palette_results(cx);
        let active = self.palette_active_index(&results);
        let query = self.fields.value("command-search", cx);
        let t = crate::theme::tokens(cx);
        let mut list = div()
            .id("palette-list")
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(crate::theme::SPACE_2))
            .overflow_y_scroll();
        for (index, command) in results.iter().enumerate() {
            let id = SharedString::from(format!("palette-row-{index}"));
            let selected = index == active.unwrap_or(usize::MAX);
            let mut row = div()
                .id(id)
                .h(px(crate::theme::CONTROL_MD))
                .min_h(px(crate::theme::CONTROL_MD))
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_4))
                .px(px(crate::theme::SPACE_4))
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(t.text)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .whitespace_nowrap()
                        .child(command.label.clone()),
                );
            if !command.keys.is_empty() {
                row = row.child(
                    div()
                        .flex_none()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .whitespace_nowrap()
                        .child(command.keys.clone()),
                );
            }
            if selected {
                row = row.bg(t.selected);
            }
            if command.disabled {
                row = row.opacity(0.4);
                if !command.disabled_reason.is_empty() {
                    let reason = command.disabled_reason.clone();
                    row = row.tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(reason.clone()).build(window, cx)
                    });
                }
            } else {
                let command = command.clone();
                let hover_id = command.id.clone();
                let disabled = command.disabled;
                row = row.cursor_pointer().on_hover(cx.listener(
                    move |view, hovered, _, cx| {
                        if *hovered && !disabled {
                            view.palette_active = Some(hover_id.clone());
                            cx.notify();
                        }
                    },
                ));
                row = row.on_click(cx.listener(
                    move |view, _, window, cx| {
                        view.palette_run(command.clone(), window, cx);
                    },
                ));
            }
            list = list.child(row);
        }
        if results.is_empty() {
            list = list.child(
                div()
                    .p(px(crate::theme::SPACE_4))
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.muted)
                    .child(format!("No commands match “{}”", query.trim())),
            );
        }
        let card = div()
            .w_full()
            .max_w(px(560.))
            .max_h(px((f32::from(window.viewport_size().height) * 0.6).min(460.)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(crate::theme::RADIUS_XL))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .shadow(t.shadow_2())
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_none()
                    .h(px(crate::theme::CONTROL_LG))
                    .min_h(px(crate::theme::CONTROL_LG))
                    .flex()
                    .items_center()
                    .px(px(crate::theme::SPACE_5))
                    .border_b_1()
                    .border_color(t.border_soft)
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .h(px(crate::theme::CONTROL_SM - 2.))
                            .w_full(),
                    ),
            )
            .child(list);
        let card = card;
        let card = if crate::platform::prefers_reduced_motion() {
            card.into_any_element()
        } else {
            card.id(SharedString::from(format!(
                "command-palette-{}",
                self.palette_opens
            )))
            .with_animation(
                SharedString::from(format!("palette-in-{}", self.palette_opens)),
                Animation::new(PALETTE_IN).with_easing(super::panels::ease_standard),
                |element, delta| element.opacity(delta).top(px(-4. * (1. - delta))),
            )
            .into_any_element()
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .cursor(CursorStyle::Arrow)
            .key_context("Palette")
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|view, _: &PaletteFirst, _, cx| view.palette_edge(true, cx)))
            .on_action(cx.listener(|view, _: &PaletteLast, _, cx| view.palette_edge(false, cx)))
            .flex()
            .justify_center()
            .items_start()
            .pt(px((TOP + crate::theme::SPACE_3 as f64) as f32))
            .px(px(crate::theme::SPACE_4))
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, window, cx| {
                if s.input_router.overlays.close_palette() {
                    s.restore_history_trigger_focus(window);
                    cx.notify();
                }
            }))
            .child(card)
    }
    pub(super) fn edit_panel(
        &self,
        mut content: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        for (action, label) in [
            ("copy", "Copy"),
            ("cut", "Cut"),
            ("paste", "Paste"),
            ("duplicate", "Duplicate"),
            ("forward", "Bring forward"),
            ("backward", "Send backward"),
            ("front", "Bring to front"),
            ("back", "Send to back"),
            ("group", "Group"),
            ("ungroup", "Ungroup"),
            ("link", "Link selected layers"),
            ("unlink", "Unlink"),
            ("alignLeft", "Align left"),
            ("alignCentre", "Align centres"),
            ("alignRight", "Align right"),
            ("alignTop", "Align top"),
            ("alignMiddle", "Align middle"),
            ("alignBottom", "Align bottom"),
            ("distributeHorizontal", "Distribute horizontally"),
            ("distributeVertical", "Distribute vertically"),
            ("flipHorizontal", "Flip horizontally"),
            ("flipVertical", "Flip vertically"),
            ("toggleHidden", "Hide/show"),
            ("toggleLocked", "Lock/unlock"),
            ("delete", "Delete"),
        ] {
            content = content.child(self.button(
                &format!("edit-{action}"),
                label,
                move |s, w, cx| {
                    s.panel = None;
                    s.perform(action, "", w, cx);
                },
                cx,
            ));
        }
        content
    }
}

#[cfg(test)]
mod tests {
    use super::{fuzzy_score, rank, PaletteCommand, PaletteRun, MAX_ROWS};

    fn command(id: &str, label: &str) -> PaletteCommand {
        PaletteCommand {
            id: id.into(),
            label: label.into(),
            keys: String::new(),
            disabled: false,
            disabled_reason: String::new(),
            run: PaletteRun::Action {
                action: id.into(),
                key: String::new(),
            },
        }
    }

    #[test]
    fn fuzzy_score_prefers_word_starts_and_prefixes() {
        assert_eq!(fuzzy_score("zzz", "open project"), None);
        assert!(fuzzy_score("op", "open project") > fuzzy_score("op", "export options"));
        assert!(fuzzy_score("open", "open project").unwrap() > 20.);
    }

    #[test]
    fn fuzzy_score_counts_unicode_characters_and_word_boundaries() {
        assert_eq!(fuzzy_score("é", "a-é"), Some(12. - 3. * 0.15));
        assert_eq!(fuzzy_score("ab", "a🌊b"), Some(19. - 3. * 0.15));
        assert_eq!(fuzzy_score("é🌊", "é🌊"), Some(23. - 2. * 0.15));
        assert_eq!(fuzzy_score("ä", "a"), None);
    }

    #[test]
    fn ranking_puts_recents_first_without_a_query() {
        let commands = vec![command("a", "Alpha"), command("b", "Beta")];
        assert_eq!(rank(&commands, "", &["b".into()]), vec![1, 0]);
        assert_eq!(rank(&commands, "", &[]), vec![0, 1]);
    }

    #[test]
    fn ranking_sorts_by_score_then_recent_then_order() {
        let commands = vec![
            command("a", "Open project"),
            command("b", "Export"),
            command("c", "Open file"),
        ];
        let ranked = rank(&commands, "open", &["c".into(), "a".into()]);
        assert_eq!(ranked, vec![2, 0]);
        let ranked = rank(&commands, "e", &[]);
        assert_eq!(ranked[0], 1);
    }

    #[test]
    fn ranking_drops_duplicate_ids_and_stops_at_the_row_limit() {
        let commands = (0..MAX_ROWS + 5)
            .map(|index| command(&format!("id-{index}"), &format!("Command {index}")))
            .collect::<Vec<_>>();
        let ranked = rank(&commands, "", &[]);
        assert_eq!(ranked.len(), MAX_ROWS);
    }
}
