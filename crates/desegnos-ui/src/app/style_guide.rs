use super::*;
use crate::widgets::ChoiceOption;
use desegnos_core::{Decision, Element, Scope};
use gpui_component::select::SelectEvent;

const COLOUR_ROLES: [&str; 4] = [
    "Primary colour",
    "Accent colour",
    "Text colour",
    "Background colour",
];
const FONT_ROLES: [&str; 2] = ["Heading font", "Body font"];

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
            let label = topic.to_string();
            colours = colours.child(self.colour_field_preview(
                &key,
                topic,
                value.as_deref(),
                false,
                "#1f2937",
                true,
                "style-guide",
                move |s, chosen, _, cx| match chosen {
                    Some(colour) => s.set_project_rule(&label, &colour, cx),
                    None => s.clear_project_rule(&label, cx),
                },
                |_, _| None,
                window,
                cx,
            ));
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
        let available_fonts = super::property_font::canvas_fonts(
            self.cache.get("list_canvas_fonts").unwrap_or(&Value::Null),
        );
        let mut fonts = div().flex().flex_col().gap_3();
        for (index, topic) in FONT_ROLES.iter().enumerate() {
            let current = rule_value(&project, topic)
                .map(|decision| decision.value.clone())
                .unwrap_or_default();
            let choices = style_guide_font_choices(&current, &found.fonts, &available_fonts);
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
                    .child(crate::ui::select(&state, None).w_full())
                    .child(sample),
            );
        }
        content = content
            .child(crate::ui::h3("Fonts", cx))
            .child(fonts);
        content = content
            .child(crate::ui::h3("AI style brief — guides new AI requests", cx))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child("New AI requests follow these roles. Your configured colours and fonts also appear in Properties pickers."),
            );
        let has_decisions = COLOUR_ROLES
            .iter()
            .chain(FONT_ROLES.iter())
            .any(|topic| rule_value(&project, topic).is_some());
        if found.colours.is_empty() && found.fonts.is_empty() && !has_decisions {
            content = content.child(
                div()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child("Add elements with colour or text styles to see samples."),
            );
        } else {
            content = content.child(samples(&project, &found, cx));
        }
        content.child(self.panel_button(
            "open-project-brief",
            "Open project brief",
            false,
            false,
            |s, _, cx| {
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

pub(super) fn style_guide_role_colours(project: &Project) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for topic in COLOUR_ROLES {
        if let Some(hex) = rule_value(project, topic).and_then(|d| normal_colour(&d.value)) {
            out.push((topic.to_owned(), hex));
        }
    }
    out
}

pub(super) fn style_guide_role_fonts(project: &Project) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for topic in FONT_ROLES {
        if let Some(decision) = rule_value(project, topic) {
            let family = decision
                .value
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches(['"', '\''])
                .to_owned();
            if !family.is_empty() && !out.iter().any(|f| f.eq_ignore_ascii_case(&family)) {
                out.push(family);
            }
        }
    }
    out
}

fn hex_luminance(hex: &str) -> f64 {
    let hex = normal_colour(hex).unwrap_or_else(|| "#ffffff".into());
    let bytes = hex.trim_start_matches('#');
    if bytes.len() != 6 {
        return 1.0;
    }
    let ch = |range: std::ops::Range<usize>| {
        let srgb = u8::from_str_radix(&bytes[range], 16).unwrap_or(255) as f64 / 255.0;
        if srgb <= 0.03928 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(0..2) + 0.7152 * ch(2..4) + 0.0722 * ch(4..6)
}

fn contrast_ratio(a: &str, b: &str) -> f64 {
    let (la, lb) = (hex_luminance(a), hex_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SamplePalette {
    bg: String,
    text: String,
    primary: String,
    primary_ink: String,
    accent: String,
}

fn pick_contrast_safe_fallback(bg: &str, candidates: &[&str], min_ratio: f64) -> String {
    if let Some(&first) = candidates
        .iter()
        .find(|&&c| contrast_ratio(c, bg) >= min_ratio)
    {
        return first.to_owned();
    }
    if contrast_ratio("#000000", bg) >= contrast_ratio("#ffffff", bg) {
        "#000000".into()
    } else {
        "#ffffff".into()
    }
}

fn contrast_safe_sample_palette(project: &Project, found: &SiteStyles) -> SamplePalette {
    let bg = rule_value(project, "Background colour")
        .and_then(|d| normal_colour(&d.value))
        .or_else(|| {
            project
                .pages
                .first()
                .and_then(|p| normal_colour(&p.background))
        })
        .unwrap_or_else(|| "#ffffff".into());
    let dark_beats_light = contrast_ratio("#111827", &bg) >= contrast_ratio("#ffffff", &bg);
    let fallback_ink = if dark_beats_light {
        pick_contrast_safe_fallback(&bg, &["#1f2937", "#111827", "#000000", "#ffffff"], 4.5)
    } else {
        pick_contrast_safe_fallback(&bg, &["#f9fafb", "#ffffff", "#000000"], 4.5)
    };
    let fallback_primary = if dark_beats_light {
        pick_contrast_safe_fallback(
            &bg,
            &["#1d4ed8", "#1e3a8a", "#111827", "#000000", "#ffffff"],
            3.0,
        )
    } else {
        pick_contrast_safe_fallback(
            &bg,
            &["#60a5fa", "#93c5fd", "#dbeafe", "#ffffff", "#000000"],
            3.0,
        )
    };
    let fallback_accent = if dark_beats_light {
        pick_contrast_safe_fallback(
            &bg,
            &["#1d4ed8", "#1e3a8a", "#0f172a", "#000000", "#ffffff"],
            4.5,
        )
    } else {
        pick_contrast_safe_fallback(
            &bg,
            &["#60a5fa", "#93c5fd", "#dbeafe", "#ffffff", "#000000"],
            4.5,
        )
    };
    let text = rule_value(project, "Text colour")
        .and_then(|d| normal_colour(&d.value))
        .filter(|c| contrast_ratio(c, &bg) >= 4.5)
        .or_else(|| {
            found
                .colours
                .iter()
                .find(|c| contrast_ratio(c, &bg) >= 4.5)
                .cloned()
        })
        .unwrap_or(fallback_ink);
    let primary_decision = rule_value(project, "Primary colour")
        .and_then(|d| normal_colour(&d.value))
        .filter(|c| contrast_ratio(c, &bg) >= 3.0);
    let accent_decision = rule_value(project, "Accent colour")
        .and_then(|d| normal_colour(&d.value))
        .filter(|c| contrast_ratio(c, &bg) >= 4.5);
    let primary = primary_decision
        .clone()
        .or_else(|| {
            rule_value(project, "Accent colour")
                .and_then(|d| normal_colour(&d.value))
                .filter(|c| contrast_ratio(c, &bg) >= 3.0)
        })
        .or_else(|| {
            found
                .colours
                .iter()
                .find(|c| *c != &text && contrast_ratio(c, &bg) >= 3.0)
                .cloned()
        })
        .or_else(|| {
            found
                .colours
                .iter()
                .find(|c| contrast_ratio(c, &bg) >= 3.0)
                .cloned()
        })
        .unwrap_or(fallback_primary);
    let accent = accent_decision
        .or_else(|| primary_decision.filter(|c| contrast_ratio(c, &bg) >= 4.5))
        .or_else(|| {
            found
                .colours
                .iter()
                .find(|c| *c != &text && contrast_ratio(c, &bg) >= 4.5)
                .cloned()
        })
        .or_else(|| {
            (contrast_ratio(&primary, &bg) >= 4.5).then(|| primary.clone())
        })
        .unwrap_or(fallback_accent);
    let primary_ink = if contrast_ratio("#ffffff", &primary) >= contrast_ratio("#111827", &primary)
    {
        "#ffffff".into()
    } else {
        "#111827".into()
    };
    SamplePalette {
        bg,
        text,
        primary,
        primary_ink,
        accent,
    }
}

fn samples(project: &Project, found: &SiteStyles, cx: &App) -> Div {
    let palette = contrast_safe_sample_palette(project, found);
    let bg = palette.bg;
    let colour = palette.text;
    let primary = palette.primary;
    let button_ink = palette.primary_ink;
    let accent = palette.accent;
    let heading = rule_value(project, "Heading font")
        .map(|d| family(&d.value))
        .filter(|f| !f.is_empty())
        .or_else(|| found.fonts.first().map(|font| family(font)))
        .unwrap_or_default();
    let body = rule_value(project, "Body font")
        .map(|d| family(&d.value))
        .filter(|f| !f.is_empty())
        .or_else(|| found.fonts.get(1).map(|font| family(font)))
        .unwrap_or_else(|| heading.clone());
    let mut sample = div()
        .p_4()
        .flex()
        .flex_col()
        .gap_2()
        .border_1()
        .border_color(chrome_color(0xd4d4d4, cx))
        .rounded_md()
        .bg(color(&bg))
        .text_color(color(&colour));
    if !body.is_empty() {
        sample = sample.font_family(body);
    }
    for (text, size) in [
        ("Main heading", 22.),
        ("Section heading", 18.),
        ("Small heading", 15.),
    ] {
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
                        .bg(color(&primary))
                        .text_color(color(&button_ink))
                        .child("Button"),
                )
                .child(div().text_color(color(&accent)).child("Text link")),
        );
    sample
}

fn site_styles(project: &Project) -> SiteStyles {
    let mut colours = BTreeMap::new();
    let mut fonts = BTreeMap::new();
    fn walk(
        elements: &[Element],
        colours: &mut BTreeMap<String, usize>,
        fonts: &mut BTreeMap<String, usize>,
        styles: &desegnos_core::ProjectStyles,
    ) {
        for element in elements {
            let mut style=element.style.clone();
            styles.resolve(&mut style);
            for value in [
                style.fill.as_ref(),
                style.stroke.color.as_ref(),
                style.shadow.color.as_ref(),
                Some(&style.text_style.color),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(colour) = normal_colour(value) {
                    *colours.entry(colour).or_insert(0) += 1;
                }
            }
            let font = &style.text_style.font_family;
            if !font.trim().is_empty() {
                *fonts.entry(font.clone()).or_insert(0) += 1;
            }
            walk(&element.children, colours, fonts, styles);
        }
    }
    for page in &project.pages {
        for layout in &page.sizes {
            desegnos_core::with_editor_layout_elements(project,page,layout.id,|layers|
                walk(layers,&mut colours,&mut fonts,&project.styles));
        }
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

fn style_guide_font_choices(
    current: &str,
    found_fonts: &[String],
    canvas_fonts: &[String],
) -> Vec<ChoiceOption> {
    let mut choices = vec![ChoiceOption {
        label: "Not set: let the AI choose".into(),
        value: String::new(),
    }];
    let mut seen = BTreeSet::new();
    let current_trimmed = current.trim();
    for choice in (!current_trimmed.is_empty())
        .then(|| current_trimmed.to_owned())
        .into_iter()
        .chain(found_fonts.iter().cloned())
        .chain(canvas_fonts.iter().cloned())
    {
        let key = choice.to_ascii_lowercase();
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        let mut label = family(&choice);
        if found_fonts
            .iter()
            .any(|used| used.eq_ignore_ascii_case(&choice))
        {
            label.push_str(" (used on canvas)");
        }
        choices.push(ChoiceOption {
            label,
            value: choice,
        });
    }
    choices
}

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
    use super::{normal_colour, style_guide_font_choices};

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
    fn style_guide_reads_the_document_cascade_instead_of_empty_legacy_roots() {
        use desegnos_core::{Appearance,ColourStyle,PageCode,Project,Viewport};
        let mut project=Project::new("Style discovery".into(),Viewport { width:800,height:600 },Appearance::Light).unwrap();
        let layer=uuid::Uuid::new_v4();
        let swatch=uuid::Uuid::new_v4();
        project.styles.colours.push(ColourStyle { id:swatch,name:"Ink".into(),value:"#149eb7".into() });
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<main><p data-d="{layer}" class="body-copy">Styled paragraph</p></main>"#),
            css:format!(".body-copy{{font-family:'Space Grotesk';color:var(--colour-{swatch});background-color:#713dd2}}"),
            js:String::new(),
        }.into()));
        assert!(project.has_only_document_layouts());
        let discovered=super::site_styles(&project);
        assert!(discovered.colours.contains(&"#149eb7".into()),"{:?}",discovered.colours);
        assert!(discovered.colours.contains(&"#713dd2".into()),"{:?}",discovered.colours);
        assert!(discovered.fonts.iter().any(|font|font.trim_matches(['\'','"'])=="Space Grotesk"));
    }

    #[test]
    fn style_guide_font_choices_use_canvas_fonts_and_deduplicate() {
        let found = vec!["Inter".to_owned()];
        let canvas = vec!["Archivo".to_owned(), "Inter".to_owned(), "Space Grotesk".to_owned()];
        let choices = style_guide_font_choices("", &found, &canvas);
        let values: Vec<&str> = choices.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(values, vec!["", "Inter", "Archivo", "Space Grotesk"]);
        assert_eq!(choices[1].label, "Inter (used on canvas)");
        assert_eq!(choices[2].label, "Archivo");
    }

    #[test]
    fn style_guide_sample_palette_avoids_white_on_white_and_honors_decisions() {
        use super::{SiteStyles, contrast_ratio, contrast_safe_sample_palette};
        use desegnos_core::{Appearance, Decision, Project, Scope, Viewport};
        use uuid::Uuid;

        let mut project =
            Project::new("Light site".into(), Viewport { width: 800, height: 600 }, Appearance::Light)
                .unwrap();
        let found = SiteStyles {
            colours: vec!["#ffffff".into(), "#f5f5f7".into(), "#888888".into(), "#a0a0a0".into()],
            fonts: vec![],
        };
        let p = contrast_safe_sample_palette(&project, &found);
        assert_eq!(p.bg, "#ffffff");
        assert!(contrast_ratio(&p.text, &p.bg) >= 4.5, "text={} on bg={}", p.text, p.bg);
        assert_ne!(p.text, "#888888");
        assert!(contrast_ratio(&p.primary, &p.bg) >= 3.0, "primary={} on bg={}", p.primary, p.bg);
        assert_ne!(p.primary, "#a0a0a0");
        assert!(contrast_ratio(&p.accent, &p.bg) >= 4.5, "accent={} on bg={}", p.accent, p.bg);
        assert!(contrast_ratio(&p.primary_ink, &p.primary) >= 4.5);

        project.pages[0].background = "#0f172a".into();
        let p_page_bg = contrast_safe_sample_palette(&project, &found);
        assert_eq!(p_page_bg.bg, "#0f172a");
        assert!(contrast_ratio(&p_page_bg.text, &p_page_bg.bg) >= 4.5);

        project.decisions.push(Decision {
            id: Uuid::new_v4(),
            topic: "Background colour".into(),
            value: "#111827".into(),
            scope: Scope::Project,
            protected: false,
            accepted_at_revision: 0,
        });
        project.decisions.push(Decision {
            id: Uuid::new_v4(),
            topic: "Primary colour".into(),
            value: "#a855f7".into(),
            scope: Scope::Project,
            protected: false,
            accepted_at_revision: 0,
        });
        project.decisions.push(Decision {
            id: Uuid::new_v4(),
            topic: "Accent colour".into(),
            value: "#38bdf8".into(),
            scope: Scope::Project,
            protected: false,
            accepted_at_revision: 0,
        });
        let p2 = contrast_safe_sample_palette(&project, &found);
        assert_eq!(p2.bg, "#111827");
        assert_eq!(p2.primary, "#a855f7");
        assert_eq!(p2.accent, "#38bdf8");
        assert!(contrast_ratio(&p2.text, &p2.bg) >= 4.5);

        let empty = SiteStyles { colours: vec![], fonts: vec![] };
        for bg in [
            "#000000", "#333333", "#666666", "#767676", "#777777", "#888888", "#999999", "#cccccc",
            "#ffffff",
        ] {
            let mut sweep = Project::new(
                "Mid Gray".into(),
                Viewport { width: 800, height: 600 },
                Appearance::Light,
            )
            .unwrap();
            sweep.pages[0].background = bg.into();
            let pal = contrast_safe_sample_palette(&sweep, &empty);
            assert!(
                contrast_ratio(&pal.text, &pal.bg) >= 4.5,
                "bg={bg} text={} ratio={}",
                pal.text,
                contrast_ratio(&pal.text, &pal.bg)
            );
            assert!(
                contrast_ratio(&pal.accent, &pal.bg) >= 4.5,
                "bg={bg} accent={} ratio={}",
                pal.accent,
                contrast_ratio(&pal.accent, &pal.bg)
            );
            assert!(
                contrast_ratio(&pal.primary, &pal.bg) >= 3.0,
                "bg={bg} primary={} ratio={}",
                pal.primary,
                contrast_ratio(&pal.primary, &pal.bg)
            );
            assert!(
                contrast_ratio(&pal.primary_ink, &pal.primary) >= 4.5,
                "bg={bg} primary={} ink={} ratio={}",
                pal.primary,
                pal.primary_ink,
                contrast_ratio(&pal.primary_ink, &pal.primary)
            );
        }
    }
}
