use super::*;
use crate::widgets::ChoiceOption;
use desegnos_core::{Decision, Element, Scope};
use gpui_component::select::{Select, SelectEvent};

// A visual view of the brand: the colour and font rules the AI follows, values found on the
// canvas, and samples rendered with the project's own styles.
const COLOUR_ROLES: [&str; 4] = [
    "Primary colour",
    "Accent colour",
    "Text colour",
    "Background colour",
];
const FONT_ROLES: [&str; 2] = ["Heading font", "Body font"];
const FONT_CHOICES: [&str; 7] = [
    "system-ui, sans-serif",
    "Georgia, serif",
    "\"Helvetica Neue\", Arial, sans-serif",
    "\"Trebuchet MS\", sans-serif",
    "\"Palatino Linotype\", Palatino, serif",
    "\"Courier New\", monospace",
    "Verdana, sans-serif",
];

struct SiteStyles {
    colours: Vec<String>,
    fonts: Vec<String>,
}

impl AppView {
    pub(super) fn style_guide_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let project = self.session.project().clone();
        let found = site_styles(&project);
        let muted = chrome_color(0x666666, cx);
        let mut colours = div().flex().flex_col().gap_3();
        for (index, topic) in COLOUR_ROLES.iter().enumerate() {
            let rule = rule_value(&project, topic);
            let value = rule.and_then(|decision| normal_colour(&decision.value));
            let key = format!("sg-colour-{index}");
            let _ = self.fields.input(
                &key,
                "",
                value.clone().unwrap_or_default(),
                FieldMode::Single,
                window,
                cx,
            );
            let state = self.fields.state(
                &key,
                value.clone().unwrap_or_default(),
                FieldMode::Single,
                window,
                cx,
            );
            let current = value.clone();
            let label = topic.to_string();
            let set = self.panel_button(
                &format!("sg-colour-set-{index}"),
                "Use",
                false,
                false,
                move |s, _, cx| {
                    let typed = s.fields.value(&key, cx);
                    let Some(colour) = normal_colour(&typed) else {
                        s.error = Some("Enter a colour such as #1f2937.".into());
                        cx.notify();
                        return;
                    };
                    s.set_project_rule(&label, &colour, cx);
                },
                cx,
            );
            let clear = self.panel_button(
                &format!("sg-colour-clear-{index}"),
                "Clear",
                false,
                current.is_none(),
                {
                    let topic = topic.to_string();
                    move |s, _, cx| s.clear_project_rule(&topic, cx)
                },
                cx,
            );
            colours = colours.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(32.))
                            .h(px(32.))
                            .flex_shrink_0()
                            .rounded_md()
                            .border_1()
                            .border_color(chrome_color(0xd4d4d4, cx))
                            .bg(match &value {
                                Some(colour) => color(colour),
                                None => chrome_color(0xf5f5f5, cx).into(),
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(16.))
                            .text_color(muted)
                            .child(if value.is_none() { "+" } else { "" }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                        div()
                            .text_size(px(crate::theme::TEXT_SM))
                            .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                            .child(topic.to_string()),
                    )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(value.clone().unwrap_or_else(|| "Not set".into())),
                            ),
                    )
                    .child(
                        div()
                            .w(px(140.))
                            .child(gpui_component::input::Input::new(&state).w_full()),
                    )
                    .child(set)
                    .child(clear),
            );
        }
        content = content
            .child(crate::ui::h3("Colours", cx))
            .child(colours);
        if !found.colours.is_empty() {
            let mut list = div().flex().flex_col().gap_2();
            for colour in &found.colours {
                let used = COLOUR_ROLES
                    .iter()
                    .filter(|topic| {
                        rule_value(&project, topic)
                            .and_then(|decision| normal_colour(&decision.value))
                            .as_deref()
                            == Some(colour.as_str())
                    })
                    .copied()
                    .collect::<Vec<_>>();
                let unset = COLOUR_ROLES
                    .iter()
                    .filter(|topic| !used.contains(topic))
                    .copied()
                    .collect::<Vec<_>>();
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .w(px(14.))
                            .h(px(14.))
                            .flex_shrink_0()
                            .rounded_full()
                            .border_1()
                            .border_color(chrome_color(0xd4d4d4, cx))
                            .bg(color(colour)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child(colour.clone()),
                    );
                if unset.is_empty() {
                    row = row.child(div().text_size(px(11.)).text_color(muted).child(format!(
                                "Already the {}",
                                used.iter()
                                    .map(|topic| topic.to_lowercase())
                                    .collect::<Vec<_>>()
                                    .join(" and ")
                            )));
                } else {
                    for topic in unset {
                        let label = topic.to_string();
                        let value = colour.clone();
                        row = row.child(self.panel_button(
                            &format!("sg-found-{colour}-{topic}"),
                            &format!("Use as {}", topic.to_lowercase()),
                            false,
                            false,
                            move |s, _, cx| s.set_project_rule(&label, &value, cx),
                            cx,
                        ));
                    }
                }
                list = list.child(row);
            }
            content = content
                .child(
                    div().mt(px(crate::theme::SPACE_4)).child(crate::ui::section_label("Used in boundaries", cx)),
                )
                .child(list);
        }
        let mut fonts = div().flex().flex_col().gap_3();
        for (index, topic) in FONT_ROLES.iter().enumerate() {
            let current = rule_value(&project, topic)
                .map(|decision| decision.value.clone())
                .unwrap_or_default();
            let mut choices = vec![ChoiceOption {
                label: "Not set: let the AI choose".into(),
                value: String::new(),
            }];
            let mut seen = BTreeSet::new();
            for choice in std::iter::once(current.clone())
                .chain(found.fonts.iter().cloned())
                .chain(FONT_CHOICES.iter().map(|choice| choice.to_string()))
            {
                if !seen.insert(choice.clone()) {
                    continue;
                }
                let mut label = family(&choice);
                if found.fonts.contains(&choice) {
                    label.push_str(" · used in boundaries");
                }
                choices.push(ChoiceOption {
                    label,
                    value: choice,
                });
            }
            let key = format!("sg-font-{index}");
            let (state, fresh) = self
                .fields
                .labelled_choice(&key, choices, &current, window, cx);
            if fresh {
                let topic = topic.to_string();
                cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event {
                        if value.trim().is_empty() {
                            s.clear_project_rule(&topic, cx);
                        } else {
                            s.set_project_rule(&topic, value, cx);
                        }
                    }
                })
                .detach();
            }
            let mut sample = div()
                .px_3()
                .py_2()
                .border_1()
                .border_color(chrome_color(0xd4d4d4, cx))
                .rounded_md()
                .text_size(px(16.))
                .child(if *topic == "Heading font" {
                    "Heading text"
                } else {
                    "Body text"
                });
            if !current.trim().is_empty() {
                sample = sample.font_family(family(&current));
            }
            fonts = fonts.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_SM))
                            .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                            .child(topic.to_string()),
                    )
                    .child(Select::new(&state).w_full())
                    .child(sample),
            );
        }
        content = content
            .child(crate::ui::h3("Fonts", cx))
            .child(fonts);
        content = content.child(crate::ui::h3("How your canvas looks now", cx));
        if found.colours.is_empty() && found.fonts.is_empty() {
            content = content.child(
                div()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child("Add elements with colour or text styles to see samples."),
            );
        } else {
            content = content.child(samples(&found, cx));
        }
        content.child(self.panel_button(
            "open-project-brief",
            "Open project brief",
            false,
            false,
            |s, _, cx| {
                // React's Style guide opens the brief on Rules, not the last-used tab.
                s.cache.insert("brief-tab".into(), json!("decisions"));
                s.show_panel("project", cx)
            },
            cx,
        ))
    }

    fn set_project_rule(&mut self, topic: &str, value: &str, cx: &mut Context<Self>) {
        let protected = rule_value(self.session.project(), topic)
            .map(|decision| decision.protected)
            .unwrap_or(false);
        self.execute(
            Command::SetDecision {
                topic: topic.into(),
                value: value.into(),
                scope: Scope::Project,
                protected,
            },
            cx,
        );
    }

    fn clear_project_rule(&mut self, topic: &str, cx: &mut Context<Self>) {
        let id = rule_value(self.session.project(), topic).map(|decision| decision.id);
        if let Some(id) = id {
            self.execute(Command::RemoveDecision { decision_id: id }, cx);
        }
    }
}

/// Text and button samples using the project's own colours and fonts.
fn samples(found: &SiteStyles, cx: &App) -> Div {
    let colour = found
        .colours
        .first()
        .cloned()
        .unwrap_or_else(|| "#1f2937".into());
    let accent = found
        .colours
        .get(1)
        .cloned()
        .unwrap_or_else(|| colour.clone());
    let heading = found
        .fonts
        .first()
        .map(|font| family(font))
        .unwrap_or_default();
    let body = found
        .fonts
        .get(1)
        .map(|font| family(font))
        .unwrap_or_else(|| heading.clone());
    let mut sample = div()
        .p_4()
        .flex()
        .flex_col()
        .gap_2()
        .border_1()
        .border_color(chrome_color(0xd4d4d4, cx))
        .rounded_md()
        .bg(rgb(0xffffff))
        .text_color(color(&colour));
    if !body.is_empty() {
        sample = sample.font_family(body);
    }
    for (text, size) in [
        ("Main heading", 22.),
        ("Section heading", 18.),
        ("Small heading", 15.),
    ] {
        // The main sample keeps React's `-.4px`, while section and small headings inherit the
        // generic `-.015em` heading tracking.
        let tracking = if text == "Main heading" {
            -0.4 / size
        } else {
            -0.015
        };
        let mut line = div()
            .text_size(px(size))
            .font_weight(FontWeight::BOLD)
            .child(crate::theme::tracked(text, size, tracking));
        if !heading.is_empty() {
            line = line.font_family(heading.clone());
        }
        sample = sample.child(line);
    }
    sample = sample
        .child(
            div()
                .flex()
                .gap_1()
                .text_size(px(14.))
                .child("Body text with")
                .child(div().text_color(color(&accent)).child("a link"))
                .child("."),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(color(&accent))
                        .text_color(rgb(0xffffff))
                        .child("Button"),
                )
                .child(div().text_color(color(&accent)).child("Text link")),
        );
    sample
}

/// Most-used colours and fonts across the canvas elements.
fn site_styles(project: &Project) -> SiteStyles {
    let mut colours = BTreeMap::new();
    let mut fonts = BTreeMap::new();
    fn walk(
        elements: &[Element],
        colours: &mut BTreeMap<String, usize>,
        fonts: &mut BTreeMap<String, usize>,
    ) {
        for element in elements {
            for value in [
                element.style.fill.as_ref(),
                element.style.stroke.color.as_ref(),
                element.style.shadow.color.as_ref(),
                Some(&element.style.text_style.color),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(colour) = normal_colour(value) {
                    *colours.entry(colour).or_insert(0) += 1;
                }
            }
            let font = &element.style.text_style.font_family;
            if !font.trim().is_empty() {
                *fonts.entry(font.clone()).or_insert(0) += 1;
            }
            walk(&element.children, colours, fonts);
        }
    }
    for page in &project.pages {
        walk(&page.elements, &mut colours, &mut fonts);
    }
    SiteStyles {
        colours: top(colours, 10),
        fonts: top(fonts, 5),
    }
}

fn top(counts: BTreeMap<String, usize>, limit: usize) -> Vec<String> {
    let mut items = counts.into_iter().collect::<Vec<_>>();
    items.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    items
        .into_iter()
        .take(limit)
        .map(|(value, _)| value)
        .collect()
}

/// A colour as `#rrggbb`, matching the forms a project may store.
fn normal_colour(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    if let Some(short) = value.strip_prefix('#') {
        if short.len() == 3 && short.chars().all(|letter| letter.is_ascii_hexdigit()) {
            let digits = short.chars().collect::<Vec<_>>();
            return Some(format!(
                "#{0}{0}{1}{1}{2}{2}",
                digits[0], digits[1], digits[2]
            ));
        }
        if short.len() == 6 && short.chars().all(|letter| letter.is_ascii_hexdigit()) {
            return Some(value);
        }
        return None;
    }
    let start = value.find('(')?;
    let end = value.find(')')?;
    let inner = value.get(start + 1..end)?;
    let parts = inner
        .split(|character: char| character == ',' || character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if parts.len() < 3 {
        return None;
    }
    let mut colour = String::from("#");
    for part in &parts[..3] {
        let channel = part.parse::<u32>().ok()?.min(255);
        colour.push_str(&format!("{channel:02x}"));
    }
    Some(colour)
}

/// The first family in a CSS font list, ready for a native font family.
fn family(value: &str) -> String {
    value
        .split(',')
        .next()
        .unwrap_or(value)
        .trim()
        .trim_matches('"')
        .to_owned()
}

fn rule_value<'a>(project: &'a Project, topic: &str) -> Option<&'a Decision> {
    project.decisions.iter().find(|decision| {
        matches!(decision.scope, Scope::Project) && decision.topic.eq_ignore_ascii_case(topic)
    })
}

#[cfg(test)]
mod tests {
    use super::{family, normal_colour, top};
    use std::collections::BTreeMap;

    #[test]
    fn colours_normalise_to_hex() {
        assert_eq!(normal_colour("#ABC").as_deref(), Some("#aabbcc"));
        assert_eq!(normal_colour("#1F2937").as_deref(), Some("#1f2937"));
        assert_eq!(
            normal_colour("rgb(255, 128, 0)").as_deref(),
            Some("#ff8000")
        );
        assert_eq!(
            normal_colour("rgba(0 128 255 / 50%)").as_deref(),
            Some("#0080ff")
        );
        assert_eq!(normal_colour("rebeccapurple"), None);
        assert_eq!(normal_colour(""), None);
    }

    #[test]
    fn fonts_use_their_first_family() {
        assert_eq!(
            family("\"Helvetica Neue\", Arial, sans-serif"),
            "Helvetica Neue"
        );
        assert_eq!(family("Georgia, serif"), "Georgia");
        assert_eq!(family("system-ui, sans-serif"), "system-ui");
    }

    #[test]
    fn top_counts_keep_the_most_used() {
        let mut counts = BTreeMap::new();
        counts.insert("#111111".to_owned(), 1);
        counts.insert("#222222".to_owned(), 3);
        counts.insert("#333333".to_owned(), 2);
        assert_eq!(top(counts, 2), vec!["#222222", "#333333"]);
    }
}
