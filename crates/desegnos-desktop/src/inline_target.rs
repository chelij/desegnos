use desegnos_core::{BoundaryKind, Command, OutputType, Page, PageSize, Project};
use uuid::Uuid;

pub(super) type Layout = (Uuid, Uuid);

#[derive(Debug, Clone)]
pub(crate) struct EditTarget {
    pub(crate) active: Layout,
    pub(crate) write: Layout,
    pub(crate) adaptation: Option<Adaptation>,
}

#[derive(Debug, Clone)]
pub(crate) struct Adaptation {
    pub(crate) source: Layout,
    pub(crate) new_layout: Option<PageSize>,
    pub(crate) new_page: Option<Page>,
    pub(crate) selected_element_ids: Vec<Uuid>,
}

fn cross_output_preset(
    destination: &str,
) -> Option<(OutputType, &'static str, &'static str, u32, u32)> {
    match destination.trim() {
        "slide" | "slides" | "slide 16:9" | "pitch slide" | "deck slide" | "presentation slide" => {
            Some((OutputType::Slide, "Slide", "Slide 16:9", 1920, 1080))
        }
        "social" | "social post" | "social image" | "instagram post" | "square post"
        | "1080x1080" => Some((OutputType::Image, "Social", "Social 1080×1080", 1080, 1080)),
        "story" | "social story" | "instagram story" | "1080x1920" => {
            Some((OutputType::Image, "Story", "Story 1080×1920", 1080, 1920))
        }
        "og" | "og image" | "landscape social" | "1200x630" => {
            Some((OutputType::Image, "OG Image", "Social 1200×630", 1200, 630))
        }
        _ => None,
    }
}

fn unique_page_path(project: &Project, base: &str) -> String {
    let mut slug = String::from("/");
    for ch in base.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') && slug.len() > 1 {
            slug.push('-');
        }
    }
    let stem = slug.trim_end_matches('-');
    let stem = if stem.len() <= 1 { "/adapted" } else { stem };
    if !project.pages.iter().any(|p| p.path.eq_ignore_ascii_case(stem)) {
        return stem.to_owned();
    }
    for n in 2..=999 {
        let candidate = format!("{stem}-{n}");
        if !project.pages.iter().any(|p| p.path.eq_ignore_ascii_case(&candidate)) {
            return candidate;
        }
    }
    format!("{stem}-{}", Uuid::new_v4().simple())
}

fn words(value: &str) -> &str {
    let mut value = value.trim().trim_end_matches(['.', '!', '?']).trim();
    for article in ["the ", "this ", "a ", "an "] {
        if let Some(rest) = value.strip_prefix(article) {
            value = rest;
            break;
        }
    }
    if let Some(quoted) = value
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
    {
        return quoted;
    }
    value
        .strip_suffix(" layout")
        .or_else(|| value.strip_suffix(" design"))
        .or_else(|| value.strip_suffix(" version"))
        .unwrap_or(value)
        .trim_matches('"')
}

fn equivalent(label: &str, requested: &str) -> bool {
    let normalized = label.trim().to_lowercase();
    normalized == requested
        || matches!(
            (normalized.as_str(), requested),
            ("phone", "mobile") | ("mobile", "phone")
        )
}

fn unique_layout(page: &Page, requested: &str) -> Result<Option<Uuid>, String> {
    let exact = page
        .sizes
        .iter()
        .any(|size| size.label.trim().to_lowercase() == requested);
    let mut sizes = page.sizes.iter().filter(|size| {
        if exact {
            size.label.trim().to_lowercase() == requested
        } else {
            equivalent(&size.label, requested)
        }
    });
    let first = sizes.next().map(|size| size.id);
    if sizes.next().is_some() {
        return Err(format!(
            "More than one layout is called {requested}. Give the layout a unique name first."
        ));
    }
    Ok(first)
}

const DESTINATION_HELP: &str = "Name one source and one destination, such as ‘Adapt Desktop to Mobile.’ To edit a layout directly, select it on the canvas before sending the request.";

fn request_start(mut text: &str) -> &str {
    const PREFIXES: &[&str] = &[
        "please ",
        "please,",
        "could you ",
        "can you ",
        "would you ",
        "will you ",
        "i'd like you to ",
        "i want you to ",
        "i'd like to ",
        "let's ",
    ];
    while let Some(rest) = PREFIXES.iter().find_map(|prefix| text.strip_prefix(prefix)) {
        text = rest.trim_start();
    }
    text
}

fn current_layout(name: &str) -> bool {
    matches!(
        name.trim(),
        "current"
            | "active"
            | "this layout"
            | "this page"
            | "this design"
            | "the active layout"
            | "the current layout"
    )
}

fn named_document_layers_in_size(source: &str, active_size: &PageSize) -> Vec<Uuid> {
    let normalized = words(source.trim());
    if normalized.is_empty() {
        return Vec::new();
    }
    if let Some(code) = active_size.document_source() {
        return desegnos_core::find_named_document_layers(code, &normalized);
    }
    Vec::new()
}

fn selection_source(source: &str, active_size: &PageSize, selected: &[Uuid]) -> bool {
    let trimmed = source.trim();
    if matches!(
        trimmed,
        "selection"
            | "this selection"
            | "the selection"
            | "selected"
            | "selected layer"
            | "selected layers"
            | "selected element"
            | "selected elements"
            | "selected section"
            | "this section"
            | "this card"
            | "this element"
            | "this layer"
            | "this component"
            | "this group"
    ) || trimmed.starts_with("selected ")
        || trimmed.starts_with("the selected ")
        || trimmed.starts_with("this selected ")
    {
        return true;
    }
    if selected.is_empty() {
        return false;
    }
    let normalized = words(trimmed);
    if normalized.is_empty() {
        return false;
    }
    if let Some(code) = active_size.document_source() {
        let named = desegnos_core::find_named_document_layers(code, &normalized);
        if selected.iter().any(|id| named.contains(id)) {
            return true;
        }
    }
    fn find_element_in<'a>(
        elements: &'a [desegnos_core::Element],
        id: Uuid,
    ) -> Option<&'a desegnos_core::Element> {
        for el in elements {
            if el.id == id {
                return Some(el);
            }
            if let Some(found) = find_element_in(&el.children, id) {
                return Some(found);
            }
        }
        None
    }
    selected.iter().any(|id| {
        find_element_in(&active_size.elements(), *id).is_some_and(|el| {
            el.name
                .as_deref()
                .is_some_and(|name| name.trim().eq_ignore_ascii_case(normalized))
        })
    })
}

fn layout_name(page: &Page, text: &str) -> bool {
    let name = words(text);
    current_layout(text)
        || matches!(name, "mobile" | "phone" | "desktop" | "tablet")
        || cross_output_preset(name).is_some()
        || page.sizes.iter().any(|size| equivalent(&size.label, name))
}

fn explicit_layout(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|word| matches!(word, "layout" | "layouts"))
}

fn split_at_first<'a>(
    text: &'a str,
    separators: &[&'a str],
) -> Option<(&'a str, &'a str, &'a str)> {
    let (at, separator) = separators
        .iter()
        .copied()
        .filter_map(|separator| text.find(separator).map(|at| (at, separator)))
        .min_by_key(|&(at, _)| at)?;
    Some((&text[..at], separator, text[at + separator.len()..].trim()))
}

const CLAUSE_SEPARATORS: &[&str] = &[
    ". ", "! ", "? ", ".\n", "!\n", "?\n", " and ", " or ", ",", ";", ":", "\n",
];

fn destination_head(text: &str) -> &str {
    split_at_first(text, CLAUSE_SEPARATORS).map_or(text, |(name, _, _)| name)
}

fn destination_name<'a>(page: &Page, text: &'a str) -> Result<&'a str, String> {
    if layout_name(page, text) {
        return Ok(words(text));
    }
    let Some((name, separator, note)) = split_at_first(text, CLAUSE_SEPARATORS) else {
        return Ok(words(text));
    };
    let second = note.trim_start_matches("and ").trim_start_matches("or ");
    if separator == " or " || layout_name(page, destination_head(second)) {
        return Err(format!(
            "Use one destination layout per request. {DESTINATION_HELP}"
        ));
    }
    Ok(words(name))
}

fn other_layout_intent(page: &Page, active: Uuid, text: &str) -> bool {
    let names_another = |name: &str| {
        layout_name(page, name) && unique_layout(page, words(name)).ok().flatten() != Some(active)
    };
    let starts_with_layout = |text: &str| {
        let text = text.strip_prefix("the ").unwrap_or(text);
        page.sizes.iter().any(|size| {
            size.id != active
                && text
                    .strip_prefix(&size.label.trim().to_lowercase())
                    .is_some_and(|tail| tail.starts_with([' ', ':', ',']))
        }) || ["mobile", "phone", "desktop", "tablet"]
            .into_iter()
            .any(|name| {
                names_another(name)
                    && text
                        .strip_prefix(name)
                        .is_some_and(|tail| tail.starts_with([' ', ':', ',']))
            })
    };
    text.strip_prefix("on ").is_some_and(starts_with_layout)
        || text
            .rsplit_once(" on ")
            .is_some_and(|(_, name)| names_another(name))
        || text
            .strip_prefix("make ")
            .and_then(|rest| rest.split_once(" match "))
            .is_some_and(|(destination, source)| {
                layout_name(page, destination) && layout_name(page, source)
            })
        || [
            "on all layouts",
            "to all layouts",
            "on both layouts",
            "to both layouts",
        ]
        .into_iter()
        .any(|phrase| text.trim_end_matches(['.', '!', '?']).ends_with(phrase))
}
impl EditTarget {
    #[cfg(test)]
    pub(super) fn for_prompt(
        project: &Project,
        active: Layout,
        prompt: &str,
    ) -> Result<Self, String> {
        Self::for_prompt_with_selection(project, active, &[], prompt)
    }

    pub(super) fn for_prompt_with_selection(
        project: &Project,
        active: Layout,
        selected_element_ids: &[Uuid],
        prompt: &str,
    ) -> Result<Self, String> {
        let page = project.page(active.0).map_err(|err| err.to_string())?;
        let active_size = page
            .size(active.1)
            .ok_or_else(|| "The active layout no longer exists.".to_owned())?;
        let mut target = Self {
            active,
            write: active,
            adaptation: None,
        };
        let text = prompt
            .trim()
            .to_lowercase()
            .replace(['“', '”'], "\"")
            .replace('’', "'");
        let text = request_start(&text);
        if let Some(qualified) = text.strip_prefix("on page \"") {
            let (name, tail) = qualified
                .split_once('"')
                .ok_or("Finish quoting the page name.")?;
            let pages: Vec<_> = project
                .pages
                .iter()
                .filter(|page| {
                    page.name.trim().to_lowercase() == name || page.path.to_lowercase() == name
                })
                .collect();
            let [page] = pages.as_slice() else {
                return Err("Name exactly one destination page.".into());
            };
            let size = if let Some(named) = tail.strip_prefix(" layout \"") {
                let (label, remaining) = named
                    .split_once('"')
                    .ok_or("Finish quoting the layout name.")?;
                if !remaining.starts_with(':') {
                    return Err("Put a colon after the destination layout.".into());
                }
                unique_layout(page, label)?.ok_or("The destination layout was not found.")?
            } else if let [only] = page.sizes.as_slice()
                && tail.starts_with(':')
            {
                only.id
            } else {
                return Err(
                    "For another page, specify its layout: On page \"Name\" layout \"Mobile\": …"
                        .into(),
                );
            };
            target.write = (page.id, size);
            return Ok(target);
        }
        let adaptation = ["adapt ", "copy "]
            .into_iter()
            .find_map(|verb| text.strip_prefix(verb));
        let suspected = [
            "move ",
            "convert ",
            "port ",
            "duplicate ",
            "make a copy of ",
        ]
        .into_iter()
        .find_map(|verb| text.strip_prefix(verb));
        let Some(expression) = adaptation.or(suspected) else {
            if other_layout_intent(page, active.1, text) {
                return Err(DESTINATION_HELP.into());
            }
            return Ok(target);
        };
        let (source, destination_text) = if let Some((src, _, dst)) =
            split_at_first(expression, &[" to ", " for ", " into "])
        {
            (src, dst)
        } else if let Some(dst) = ["to ", "for ", "into "]
            .into_iter()
            .find_map(|prep| expression.strip_prefix(prep))
        {
            ("", dst)
        } else {
            if layout_name(page, expression) || explicit_layout(expression) {
                return Err(DESTINATION_HELP.into());
            }
            return Ok(target);
        };
        let source = source.strip_prefix("from ").unwrap_or(source);
        let is_selection_source = selection_source(source, active_size, selected_element_ids);
        let named_doc_selection = if !is_selection_source
            && !source.is_empty()
            && !current_layout(source)
            && !layout_name(page, source)
        {
            named_document_layers_in_size(source, active_size)
        } else {
            Vec::new()
        };
        if !is_selection_source
            && named_doc_selection.is_empty()
            && !source.is_empty()
            && !layout_name(page, source)
            && !layout_name(page, destination_head(destination_text))
            && !layout_name(page, destination_text)
            && !explicit_layout(source)
            && !explicit_layout(destination_text)
        {
            return Ok(target);
        }
        if adaptation.is_none() {
            return Err(DESTINATION_HELP.into());
        }
        let destination = destination_name(page, destination_text)?;
        let (source_id, resolved_selection): (Uuid, Vec<Uuid>) = if is_selection_source {
            if selected_element_ids.is_empty() {
                return Err("Select a layer or section on the canvas first to adapt the selection.".into());
            }
            (active.1, selected_element_ids.to_vec())
        } else if !named_doc_selection.is_empty() {
            (active.1, named_doc_selection)
        } else if source.is_empty() {
            (active.1, selected_element_ids.to_vec())
        } else if current_layout(source) {
            (active.1, vec![])
        } else {
            let id = unique_layout(page, words(source))?
                .ok_or_else(|| format!("The source layout was not found. {DESTINATION_HELP}"))?;
            (id, vec![])
        };
        if let Some((output, suffix, label, width, height)) = cross_output_preset(destination) {
            let source_size = page.size(source_id).expect("resolved source");
            let right = project
                .pages
                .iter()
                .flat_map(|page| &page.sizes)
                .map(|layout| layout.x + f64::from(layout.width))
                .chain(
                    project
                        .reference
                        .iter()
                        .map(|item| item.rect.x + item.rect.width),
                )
                .fold(source_size.x, f64::max);
            let new_page_id = Uuid::new_v4();
            let new_size_id = Uuid::new_v4();
            let page_name = format!("{} ({suffix})", page.name);
            let path = unique_page_path(project, &page_name);
            let new_page = Page {
                id: new_page_id,
                name: page_name,
                path,
                output,
                included: true,
                background: page.background.clone(),
                appearance: page.appearance,
                sizes: vec![desegnos_core::PageSize::new_layout_draft(
                    new_size_id, label.into(), width, height, BoundaryKind::Screen,
                    right + 160.0, source_size.y,
                )].into(),
            };
            target.write = (new_page_id, new_size_id);
            target.adaptation = Some(Adaptation {
                source: (active.0, source_id),
                new_layout: None,
                new_page: Some(new_page),
                selected_element_ids: resolved_selection,
            });
            return Ok(target);
        }
        let (destination_id, new_layout) = if let Some(id) = unique_layout(page, destination)? {
            (id, None)
        } else {
            let (label, width, height) = match destination {
                "mobile" | "phone" => ("Mobile", 390, 844),
                "tablet" => ("Tablet", 820, 1180),
                "desktop" => ("Desktop", 1440, 900),
                _ => {
                    return Err(format!(
                        "The destination layout was not found. {DESTINATION_HELP}"
                    ));
                }
            };
            let id = Uuid::new_v4();
            let source = page.size(source_id).expect("resolved source");
            let right = project
                .pages
                .iter()
                .flat_map(|page| &page.sizes)
                .map(|layout| layout.x + f64::from(layout.width))
                .chain(
                    project
                        .reference
                        .iter()
                        .map(|item| item.rect.x + item.rect.width),
                )
                .fold(source.x, f64::max);
            (
                id,
                Some(desegnos_core::PageSize::new_layout_draft(
                    id, label.into(), width, height, source.kind, right + 160.0, source.y,
                )),
            )
        };
        if source_id == destination_id {
            return Err("Source and destination are the same layout. Choose a different destination, or edit that layout directly.".into());
        }
        target.write.1 = destination_id;
        target.adaptation = Some(Adaptation {
            source: (active.0, source_id),
            new_layout,
            new_page: None,
            selected_element_ids: resolved_selection,
        });
        Ok(target)
    }

    pub(super) fn destination_label(&self, project: &Project) -> Option<String> {
        if self.write == self.active && self.adaptation.is_none() {
            return None;
        }
        if let Some(new_page) = self
            .adaptation
            .as_ref()
            .and_then(|adaptation| adaptation.new_page.as_ref())
            && let Some(size) = new_page.sizes.first()
        {
            return Some(format!("{} · {}", new_page.name, size.label));
        }
        let page = project.page(self.write.0).ok()?;
        let size = page
            .size(self.write.1)
            .or_else(|| self.adaptation.as_ref()?.new_layout.as_ref())?;
        Some(format!("{} · {}", page.name, size.label))
    }

    pub(super) fn seed_command(&self) -> Option<Command> {
        let adaptation = self.adaptation.as_ref()?;
        if let Some(page) = &adaptation.new_page {
            return Some(Command::AdaptBoundaryToOutput {
                source_page_id: adaptation.source.0,
                source_size_id: adaptation.source.1,
                page: page.clone(),
                selected_element_ids: adaptation.selected_element_ids.clone(),
            });
        }
        let (page_id, size_id) = self.write;
        let source_size_id = adaptation.source.1;
        match &adaptation.new_layout {
            Some(size) => Some(Command::DuplicatePageSize {
                page_id,
                source_size_id,
                size: size.clone(),
                moves: vec![],
                reference: vec![],
            }),
            None if adaptation.selected_element_ids.is_empty() => Some(Command::AdaptLayout {
                page_id,
                source_size_id,
                size_id,
            }),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{Appearance, ElementKind, Rect, Viewport, empty_element};

    fn setup() -> (Project, Layout) {
        let mut project = Project::new(
            "Layouts".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        project.pages[0].sizes[0].label = "Desktop".into();
        let active = (project.home_page_id, project.pages[0].base_size_id());
        (project, active)
    }

    #[test]
    fn authorizes_the_named_layout_not_incidental_mentions() {
        let (project, active) = setup();
        for prompt in [
            "Make this button red for mobile",
            "Copy the mobile menu label to the sidebar",
            "Adapt this paragraph to a conversational tone",
            "Don't adapt Desktop to Mobile",
            "'Adapt Desktop to Mobile' should be the headline",
        ] {
            let target = EditTarget::for_prompt(&project, active, prompt).unwrap();
            assert_eq!(target.write, active);
            assert!(target.adaptation.is_none());
        }
        let target = EditTarget::for_prompt(
            &project,
            active,
            "Adapt Desktop to Mobile and also edit Desktop",
        )
        .unwrap();
        assert_ne!(target.write, active);
        assert_eq!(target.adaptation.unwrap().source, active);
    }

    #[test]
    fn an_explicit_destination_page_does_not_open_all_its_layouts() {
        let (mut project, active) = setup();
        let mut about = project.pages[0].clone();
        about.id = Uuid::new_v4();
        about.name = "About us".into();
        about.path = "/about".into();
        about.sizes[0].id = Uuid::new_v4();
        let mut mobile = about.sizes[0].clone();
        mobile.label = "Phone".into();
        mobile.id = Uuid::new_v4();
        mobile.width = 390;
        let destination = (about.id, mobile.id);
        about.sizes.push(mobile);
        project.pages.push(about);
        let qualified = EditTarget::for_prompt(
            &project,
            active,
            r#"On page "About us" layout "Mobile": change the heading."#,
        )
        .unwrap();
        assert_eq!(qualified.write, destination);
        assert_eq!(qualified.active, active);
        assert!(qualified.adaptation.is_none());
        assert!(
            EditTarget::for_prompt(
                &project,
                active,
                r#"On page "About us": change the heading."#
            )
            .is_err()
        );
        let normal =
            EditTarget::for_prompt(&project, active, "Mention the About us page in this card.")
                .unwrap();
        assert_eq!(normal.write, active);
    }

    #[test]
    fn explicit_adaptation_resolves_an_existing_phone_or_creates_mobile() {
        let (mut project, active) = setup();
        let mut source_layer = empty_element(
            ElementKind::Text,
            Rect {
                x: 20.,
                y: 40.,
                width: 180.,
                height: 40.,
            },
        );
        source_layer.text = "Desktop artwork".into();
        let source_id = source_layer.id;
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id: active.0,
                    size_id: Some(active.1),
                    parent_id: None,
                    index: 0,
                    elements: vec![source_layer],
                    picture_data_uri: None,
                },
            )
            .unwrap();
        let target =
            EditTarget::for_prompt(&project, active, "Could you adapt Desktop to Mobile?").unwrap();
        assert_eq!(
            target.destination_label(&project),
            Some(format!("{} · Mobile", project.pages[0].name))
        );
        assert!(matches!(
            target.seed_command(),
            Some(Command::DuplicatePageSize { .. })
        ));
        let mut phone = target.adaptation.unwrap().new_layout.unwrap();
        phone.label = "Phone".into();
        let phone_id = phone.id;
        project.pages[0].sizes.push(phone);
        let target = EditTarget::for_prompt(
            &project,
            active,
            "Would you please adapt this Desktop layout for the Mobile layout?",
        )
        .unwrap();
        assert_eq!(target.write, (active.0, phone_id));
        assert_eq!(
            target.destination_label(&project),
            Some(format!("{} · Phone", project.pages[0].name))
        );
        assert!(
            matches!(target.seed_command(), Some(Command::AdaptLayout { size_id, .. }) if size_id == phone_id)
        );
        let before = project.clone();
        let after = project
            .apply(project.revision, target.seed_command().unwrap())
            .unwrap();
        assert_eq!(
            after.pages[0].size(active.1),
            before.pages[0].size(active.1)
        );
        let phone_art = &after.pages[0].size(phone_id).unwrap().elements()[0];
        assert_eq!(phone_art.text, "Desktop artwork");
        assert_ne!(phone_art.id, source_id);
    }

    #[test]
    fn unclear_layout_intent_does_not_fall_back_to_the_anchor() {
        let (project, active) = setup();
        for prompt in [
            "Could you adapt Desktop?",
            "Could you adapt Unknown to Mobile?",
            "Could you adapt Desktop to Unknown?",
            "Adapt Desktop to Mobile and Tablet.",
            "Adapt Desktop to Mobile or Tablet.",
            "Adapt Desktop to Desktop.",
            "Could you copy the desktop CTA into Mobile?",
            "Move Desktop into Mobile.",
            "Make the Mobile layout match Desktop.",
            "On Mobile, change the button color.",
            "Change the button color on Mobile.",
            "Make this change on both layouts.",
        ] {
            assert!(
                EditTarget::for_prompt(&project, active, prompt).is_err(),
                "{prompt}"
            );
        }
    }

    #[test]
    fn mobile_and_phone_named_layouts_remain_independently_addressable() {
        let (mut project, active) = setup();
        let mut mobile = project.pages[0].sizes[0].clone();
        mobile.id = Uuid::new_v4();
        mobile.label = "Mobile".into();
        let mut phone = mobile.clone();
        phone.id = Uuid::new_v4();
        phone.label = "Phone".into();
        let (mobile_id, phone_id) = (mobile.id, phone.id);
        project.pages[0].sizes.extend([mobile, phone]);
        assert_eq!(
            EditTarget::for_prompt(&project, active, "Adapt Desktop to Mobile")
                .unwrap()
                .write
                .1,
            mobile_id
        );
        assert_eq!(
            EditTarget::for_prompt(&project, active, "Adapt Desktop to Phone")
                .unwrap()
                .write
                .1,
            phone_id
        );
    }

    #[test]
    fn cross_output_adaptation_creates_detached_slide_and_social_boundaries() {
        let (mut project, active) = setup();
        let mut hero = empty_element(
            ElementKind::Text,
            Rect {
                x: 40.,
                y: 40.,
                width: 600.,
                height: 80.,
            },
        );
        hero.text = "Launch Week".into();
        project.pages[0].sizes[0].replace_legacy_elements(vec![hero].into());
        project.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: "<section class=\"hero\">Launch Week</section>".into(),
                css: ".hero { color: var(--token-brand); }".into(),
                js: String::new(),
            }
            .into(),
        ));

        let slide_target =
            EditTarget::for_prompt(&project, active, "Adapt Desktop to Slide").unwrap();
        assert_ne!(slide_target.write.0, active.0);
        let seed = slide_target.seed_command().expect("cross-output seed command");
        let with_slide = project.apply(project.revision, seed).unwrap();
        assert_eq!(with_slide.pages.len(), 2);
        let slide = with_slide.page(slide_target.write.0).unwrap();
        assert_eq!(slide.output, OutputType::Slide);
        assert_eq!(slide.sizes[0].width, 1920);
        assert_eq!(slide.sizes[0].height, 1080);
        assert!(
            slide.sizes[0]
                .code()
                .unwrap()
                .css
                .contains("var(--token-brand)")
        );
        assert_eq!(with_slide.pages[0].output, OutputType::Webpage);
        assert_eq!(with_slide.pages[0].sizes[0].width, 1440);

        let social_target =
            EditTarget::for_prompt(&with_slide, active, "Adapt this page to Social post").unwrap();
        let social_seed = social_target.seed_command().expect("social seed command");
        let with_social = with_slide.apply(with_slide.revision, social_seed).unwrap();
        let social = with_social.page(social_target.write.0).unwrap();
        assert_eq!(social.output, OutputType::Image);
        assert_eq!(social.sizes[0].width, 1080);
        assert_eq!(social.sizes[0].height, 1080);
    }

    #[test]
    fn des384_named_document_section_adapts_hero_to_mobile_and_social_without_legacy_elements() {
        let (mut project, active) = setup();
        let hero_id = Uuid::from_u128(0x3840_0001);
        let pricing_id = Uuid::from_u128(0x3840_0002);
        project.pages[0].sizes[0].replace_legacy_elements(Vec::new().into());
        project.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: format!(
                    r#"<main class="desegnos-page"><section data-d="{hero_id}" data-d-name="Hero" class="hero-section"><h1>Launch</h1></section><section data-d="{pricing_id}" data-d-name="Pricing" class="pricing"><h2>$19</h2></section></main>"#
                ),
                css: ".hero-section { padding: 80px; }".into(),
                js: String::new(),
            }
            .into(),
        ));
        assert!(project.pages[0].sizes[0].elements().is_empty());

        // 1. Selected Hero + "Adapt Hero to Social" carries hero_id selection on pure PageCode
        let selected_social = EditTarget::for_prompt_with_selection(
            &project,
            active,
            &[hero_id],
            "Adapt Hero to Social",
        )
        .expect("Adapt Hero to Social with selection");
        assert_eq!(
            selected_social
                .adaptation
                .as_ref()
                .map(|a| a.selected_element_ids.as_slice()),
            Some(&[hero_id][..])
        );

        // 2. Even without pre-selecting Hero, "Adapt Hero to Social" resolves Hero by PageCode name/class
        let unselected_social =
            EditTarget::for_prompt(&project, active, "Adapt Hero to Social")
                .expect("Adapt Hero to Social by section name");
        assert_eq!(
            unselected_social
                .adaptation
                .as_ref()
                .map(|a| a.selected_element_ids.as_slice()),
            Some(&[hero_id][..])
        );

        // 3. "Adapt Hero to Mobile" creates Mobile layout cleanly instead of failing with "The source layout was not found"
        let mobile_target = EditTarget::for_prompt_with_selection(
            &project,
            active,
            &[hero_id],
            "Adapt Hero to Mobile",
        )
        .expect("Adapt Hero to Mobile");
        assert!(
            mobile_target
                .adaptation
                .as_ref()
                .and_then(|a| a.new_layout.as_ref())
                .is_some_and(|l| l.width == 390)
        );
        assert_eq!(
            mobile_target
                .adaptation
                .as_ref()
                .map(|a| a.selected_element_ids.as_slice()),
            Some(&[hero_id][..]),
            "responsive section adaptation must retain selected_element_ids"
        );

        // 4. Multi-sentence prompt onto an existing Phone layout parses cleanly and keeps Phone snapshot intact (seed_command == None)
        let phone_id = Uuid::from_u128(0x3840_0099);
        let mut phone_size = desegnos_core::PageSize::new_document(
            phone_id,
            "Phone".into(),
            390,
            844,
            BoundaryKind::Page,
            1600.0,
            0.0,
        );
        phone_size.replace_file_code(Some(
            desegnos_core::PageCode {
                html: format!(
                    r#"<main class="desegnos-page"><nav data-d="{}" class="nav">Nav</nav><section data-d="{hero_id}" data-d-name="Hero" class="hero-section"><h1>Old</h1></section></main>"#,
                    Uuid::from_u128(0x3840_0098)
                ),
                css: ".nav { height: 56px; }\n.hero-section { padding: 24px; }".into(),
                js: String::new(),
            }
            .into(),
        ));
        project.pages[0].sizes.push(phone_size);

        let multi_sentence = EditTarget::for_prompt(
            &project,
            active,
            "Adapt Hero to Mobile. Keep the other existing Phone layers and change only hero headline.",
        )
        .expect("multi-sentence Adapt Hero to Mobile must resolve existing Phone layout");
        assert_eq!(multi_sentence.write, (active.0, phone_id));
        assert_eq!(
            multi_sentence
                .adaptation
                .as_ref()
                .map(|a| a.selected_element_ids.as_slice()),
            Some(&[hero_id][..])
        );
        assert!(
            multi_sentence.seed_command().is_none(),
            "section adaptation onto an existing Phone layout must not overwrite Phone via full AdaptLayout"
        );
    }
}
