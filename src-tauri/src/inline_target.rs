use desegnos_core::{Command, Page, PageSize, Project};
use uuid::Uuid;

pub(super) type Layout = (Uuid, Uuid);

#[derive(Debug, Clone)]
pub(crate) struct EditTarget {
    pub(super) active: Layout,
    pub(super) write: Layout,
    pub(super) adaptation: Option<Adaptation>,
}

#[derive(Debug, Clone)]
pub(super) struct Adaptation {
    pub(super) source: Layout,
    pub(super) new_layout: Option<PageSize>,
}

fn words(value: &str) -> &str {
    let mut value = value.trim();
    for article in ["the ", "this ", "a ", "an "] {
        if let Some(rest) = value.strip_prefix(article) {
            value = rest;
            break;
        }
    }
    value
        .strip_suffix(" layout")
        .or_else(|| value.strip_suffix(" design"))
        .or_else(|| value.strip_suffix(" version"))
        .unwrap_or(value)
}

fn equivalent(label: &str, requested: &str) -> bool {
    let normalized = label.trim().to_ascii_lowercase();
    normalized == requested
        || matches!(
            (normalized.as_str(), requested),
            ("phone", "mobile") | ("mobile", "phone")
        )
}

fn unique_layout(page: &Page, requested: &str) -> Result<Option<Uuid>, String> {
    let mut sizes = page
        .sizes
        .iter()
        .filter(|size| equivalent(&size.label, requested));
    let first = sizes.next().map(|size| size.id);
    if sizes.next().is_some() {
        return Err(format!(
            "More than one layout is called {requested}. Give the layout a unique name first."
        ));
    }
    Ok(first)
}

impl EditTarget {
    // Write permission comes only from the latest user message, not history,
    // pasted snippets, page code, or a model-supplied tool argument.
    pub(super) fn for_prompt(
        project: &Project,
        active: Layout,
        prompt: &str,
    ) -> Result<Self, String> {
        let page = project.page(active.0).map_err(|err| err.to_string())?;
        if page.size(active.1).is_none() {
            return Err("The active layout no longer exists.".into());
        }
        let mut target = Self {
            active,
            write: active,
            adaptation: None,
        };
        let text = prompt.trim().to_ascii_lowercase();
        let text = text.strip_prefix("please ").unwrap_or(&text);
        if let Some(qualified) = text.strip_prefix("on page \"") {
            let (name, tail) = qualified
                .split_once('"')
                .ok_or("Finish quoting the page name.")?;
            let pages: Vec<_> = project
                .pages
                .iter()
                .filter(|page| {
                    page.name.trim().to_ascii_lowercase() == name
                        || page.path.to_ascii_lowercase() == name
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
        let Some(text) = text
            .strip_prefix("adapt ")
            .or_else(|| text.strip_prefix("copy "))
        else {
            return Ok(target);
        };
        let Some((source, destination)) =
            text.split_once(" to ").or_else(|| text.split_once(" for "))
        else {
            return Ok(target);
        };
        // Only the first explicit destination counts; additional clauses
        // give instructions for adapting that layout, not for widening scope.
        let destination = destination
            .split_once(" and ")
            .map_or(destination, |(name, _)| name);
        let destination = words(destination.trim_end_matches(['.', '!', '?', ' ']));
        let source_id = match source.trim() {
            "current" | "active" | "this layout" | "this page" | "this design"
            | "the active layout" | "the current layout" => active.1,
            _ => match unique_layout(page, words(source))? {
                Some(id) => id,
                None => return Ok(target),
            },
        };
        let (destination_id, new_layout) = if let Some(id) = unique_layout(page, destination)? {
            (id, None)
        } else {
            let (label, width, height) = match destination {
                "mobile" | "phone" => ("Mobile", 390, 844),
                "tablet" => ("Tablet", 820, 1180),
                "desktop" => ("Desktop", 1440, 900),
                _ => return Ok(target),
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
                Some(PageSize {
                    id,
                    label: label.into(),
                    width,
                    height,
                    x: right + 160.0,
                    y: source.y,
                    kind: source.kind,
                    elements: Default::default(),
                    code: None,
                }),
            )
        };
        if source_id != destination_id {
            target.write.1 = destination_id;
            target.adaptation = Some(Adaptation {
                source: (active.0, source_id),
                new_layout,
            });
        }
        Ok(target)
    }

    // Do not seed the destination until the model asks to execute rather
    // than simply asking the user a question or explaining its plan.
    pub(super) fn seed_command(&self) -> Option<Command> {
        let adaptation = self.adaptation.as_ref()?;
        let (page_id, size_id) = self.write;
        let source_size_id = adaptation.source.1;
        Some(match &adaptation.new_layout {
            Some(size) => Command::DuplicatePageSize {
                page_id,
                source_size_id,
                size: size.clone(),
                moves: vec![],
                reference: vec![],
            },
            None => Command::AdaptLayout {
                page_id,
                source_size_id,
                size_id,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{Appearance, Viewport};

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
            "Don't adapt Desktop to Mobile",
            "'Adapt Desktop to Mobile' should be the headline",
            "Adapt Desktop to Mobile and also edit Desktop",
        ] {
            let target = EditTarget::for_prompt(&project, active, prompt).unwrap();
            if prompt.starts_with("Adapt") {
                assert_ne!(target.write, active); // destination only
                assert_eq!(target.adaptation.unwrap().source, active);
            } else {
                assert_eq!(target.write, active);
                assert!(target.adaptation.is_none());
            }
        }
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
        let target =
            EditTarget::for_prompt(&project, active, "Adapt this Desktop design to Mobile.")
                .unwrap();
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
            "Adapt this Desktop layout for the Mobile layout.",
        )
        .unwrap();
        assert_eq!(target.write, (active.0, phone_id));
        assert!(
            matches!(target.seed_command(), Some(Command::AdaptLayout { size_id, .. }) if size_id == phone_id)
        );
    }
}
