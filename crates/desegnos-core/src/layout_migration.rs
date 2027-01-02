
use crate::{
    Element, Error, PageCode, PageSize, Project, Result,
};
#[cfg(feature = "legacy-layout-fixtures")]
use crate::model::{PlayAction, PointerSource, PointerTarget, RequestTarget};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use uuid::Uuid;

mod detached_play;
mod document_open;
pub(crate) mod document_projection;
mod legacy_v14;
mod v15_defaults;

pub const LEGACY_LAYOUT_SCHEMA_VERSION: u32 = 14;
pub use detached_play::detached_native_play_swap;
pub use document_open::prepare_document_open;
pub(crate) use document_open::{native_free_swap_is_transferable, promote_unblocked_layouts, swap_can_use_document_runtime};
pub const LEGACY_LAYOUT_FIXTURES: bool = cfg!(feature = "legacy-layout-fixtures");

#[cfg(feature = "legacy-layout-fixtures")]
pub use legacy_v14::decode_v14_layouts as migrate_v14_json;
#[cfg(not(feature = "legacy-layout-fixtures"))]
pub fn migrate_v14_json(_: serde_json::Value) -> Result<Project> {
    Err(Error("This project uses an older layout format. Open it in an earlier version of Desegnos.".into()))
}
pub use v15_defaults::{
    boundary_needs_reserved_field_scan, normalize_v15_boundary, normalize_v15_header,
};

type Ids = BTreeMap<Uuid, Uuid>;
#[cfg(feature = "legacy-layout-fixtures")]
type LayoutIds = BTreeMap<(Uuid, Uuid), Ids>;
type Edit = (Range<usize>, String);

pub fn legacy_layout_element_id(
    project_id: Uuid,
    page_id: Uuid,
    size_id: Uuid,
    old_id: Uuid,
) -> Uuid {
    derived_id(project_id, page_id, size_id, old_id, 0)
}

fn derived_id(project: Uuid, page: Uuid, size: Uuid, old: Uuid, attempt: u64) -> Uuid {
    let mut hash = Sha256::new();
    hash.update(b"desegnos:independent-layout:v15\0");
    for value in [project, page, size, old] {
        hash.update(value.as_bytes());
    }
    hash.update(attempt.to_be_bytes());
    let result = hash.finalize();
    let mut bytes: [u8; 16] = result[..16].try_into().expect("SHA-256 has 32 bytes");
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

pub fn duplicate_layout(
    project: &Project,
    page_id: Uuid,
    source_id: Uuid,
    destination: PageSize,
) -> Result<PageSize> {
    duplicate_layout_with_ids(project, page_id, source_id, destination).map(|(layout, _)| layout)
}

pub(crate) fn duplicate_layout_with_ids(
    project: &Project, page_id: Uuid, source_id: Uuid, destination: PageSize,
) -> Result<(PageSize, Ids)> {
    destination.validate()?;
    let page = project.page(page_id)?;
    let source = page
        .size(source_id)
        .ok_or_else(|| Error("This size is not part of the boundary.".into()))?;
    let (fixed, used) = copy_ids(project);
    if used.contains(&destination.id) {
        return Err(Error("Size identifiers must be unique.".into()));
    }
    copy_content(project, page_id, source, destination, fixed, used)
}

pub fn copy_into_layout(
    project: &Project,
    page_id: Uuid,
    source_id: Uuid,
    destination_id: Uuid,
) -> Result<PageSize> {
    if source_id == destination_id {
        return Err(Error("Choose a different destination layout.".into()));
    }
    let page = project.page(page_id)?;
    let source = page
        .size(source_id)
        .ok_or_else(|| Error("This size is not part of the boundary.".into()))?;
    let destination = page
        .size(destination_id)
        .ok_or_else(|| Error("This size is not part of the boundary.".into()))?;
    let (fixed, used) = copy_ids(project);
    copy_content(project, page_id, source, destination.clone(), fixed, used)
        .map(|(destination, _)| destination)
}

fn copy_ids(project: &Project) -> (BTreeSet<Uuid>, BTreeSet<Uuid>) {
    let fixed = non_element_ids(project);
    let mut used = fixed.clone();
    for page in &project.pages {
        for size in &page.sizes {
            collect_ids(&size.elements(), &mut used);
            used.extend(code_ids(size.code().map(|source| source.as_ref())));
            if let Some(code) = size.code() {
                used.extend(code.dormant_ids().iter().copied());
            }
        }
    }
    (fixed, used)
}

fn copy_content(
    project: &Project,
    page_id: Uuid,
    source: &PageSize,
    mut destination: PageSize,
    mut fixed: BTreeSet<Uuid>,
    mut used: BTreeSet<Uuid>,
) -> Result<(PageSize, Ids)> {
    fixed.insert(destination.id);
    used.insert(destination.id);
    let reserved = used.clone();
    let ids = if let Some(from) = source.document_source() {
        let ids = copy_document_ids(project.id, page_id, destination.id, from, &fixed, &reserved, &mut used)?;
        let mapped = |id| ids.get(id).copied()
            .ok_or_else(|| Error(format!("The copied layout is missing logical layer {id}.")));
        let groups = from.logical_groups().iter().map(|(group, members)| {
            Ok((mapped(group)?, members.iter().map(mapped).collect::<Result<Vec<_>>>()?))
        }).collect::<Result<crate::LogicalGroups>>()?;
        let mut dormant = crate::DormantLayers::new();
        for (root, fragment) in from.dormant_layers() {
            let code = rewrite_code(&PageCode {
                html: fragment.html.clone(), css: fragment.css.clone(), js: String::new(),
            }, &ids);
            dormant.insert(mapped(root)?, crate::DormantLayerSource {
                html: code.html, css: code.css, order: fragment.order,
                parent: fragment.parent.as_ref().map(mapped).transpose()?,
            });
        }
        let code = crate::SharedPageCode::new(rewrite_code(from, &ids))
            .with_private_layer_metadata(from.private_layer_metadata().iter().map(|(id,properties)|
                Ok((mapped(id)?,properties.clone()))).collect::<Result<_>>()?)?
            .with_logical_groups(groups)?.with_dormant_layers(dormant)?;
        code.layer_index()?;
        destination.install_document_source(code)?;
        ids
    } else {
        #[cfg(feature = "legacy-layout-fixtures")]
        {
            materialize(
                &mut destination,
                crate::elements::resolve_elements(project, &source.elements()),
                source.code().map(|source| source.as_ref()),
                project.id, page_id, false, &mut used, &reserved, &fixed,
            )
        }
        #[cfg(not(feature = "legacy-layout-fixtures"))]
        return Err(Error("This layout uses an older artwork format.".into()));
    };
    let width = (source.width != destination.width).then_some(destination.width);
    let kind = (source.kind != destination.kind).then_some(destination.kind);
    let height = (source.height != destination.height || kind.is_some())
        .then_some(f64::from(destination.height));
    if (width.is_some() || height.is_some())
        && let Some(before) = destination.document_source()
    {
        let mut transaction = crate::DocTransaction::begin(before);
        transaction.edit_code(|code| {
            crate::page_code::resize_generated_boundary(code, width, height, kind);
            Ok(())
        })?;
        let resized = transaction.commit(before)?;
        destination.install_document_source(resized)?;
    }
    Ok((destination, ids))
}

fn copy_document_ids(
    project: Uuid, page: Uuid, destination: Uuid, source: &crate::SharedPageCode,
    fixed: &BTreeSet<Uuid>, reserved: &BTreeSet<Uuid>, used: &mut BTreeSet<Uuid>,
) -> Result<Ids> {
    let mut map = Ids::new();
    for old in code_ids(Some(source)).into_iter().filter(|id| !fixed.contains(id)) {
        let id = std::iter::once(legacy_layout_element_id(project, page, destination, old))
            .chain((1..=u64::MAX).map(|attempt| derived_id(project, page, destination, old, attempt)))
            .find(|id| !reserved.contains(id) && used.insert(*id))
            .ok_or_else(|| Error("No unused document layer ID is available.".into()))?;
        map.insert(old, id);
    }
    for &old in source.dormant_ids() {
        let id = (0..=u64::MAX).map(|attempt| derived_id(project, page, destination, old, attempt))
            .find(|id| !reserved.contains(id) && used.insert(*id))
            .ok_or_else(|| Error("No unused recovered layer ID is available.".into()))?;
        map.insert(old, id);
    }
    Ok(map)
}

fn collect_ids(elements: &[Element], ids: &mut BTreeSet<Uuid>) {
    for element in elements {
        ids.insert(element.id);
        collect_ids(&element.children, ids);
    }
}

fn non_element_ids(project: &Project) -> BTreeSet<Uuid> {
    let mut ids = non_element_ids_without_references(project);
    for item in &project.reference {
        if let crate::ReferenceKind::Element { element } = &item.kind {
            collect_ids(std::slice::from_ref(element.as_ref()), &mut ids);
        }
    }
    ids
}

fn non_element_ids_without_references(project: &Project) -> BTreeSet<Uuid> {
    let mut ids = BTreeSet::from([project.id]);
    ids.extend(project.pages.iter().map(|page| page.id));
    ids.extend(
        project
            .pages
            .iter()
            .flat_map(|page| page.sizes.iter().map(|size| size.id)),
    );
    ids.extend(project.pictures.keys().copied());
    ids.extend(project.linked.keys().copied());
    ids.extend(project.pointers.iter().map(|pointer| pointer.id));
    ids.extend(project.decisions.iter().map(|decision| decision.id));
    ids.extend(project.exceptions.iter().map(|exception| exception.id));
    for item in &project.reference {
        ids.insert(item.id);
    }
    if let Some(identity) = &project.imported_identity {
        ids.extend(identity.assets.iter().map(|asset| asset.id));
        ids.extend(identity.photos.iter().map(|photo| photo.id));
    }
    ids
}

#[allow(clippy::too_many_arguments)]
#[cfg(feature = "legacy-layout-fixtures")]
fn materialize(
    size: &mut PageSize,
    mut roots: Vec<Element>,
    code: Option<&PageCode>,
    project: Uuid,
    page: Uuid,
    keep_ids: bool,
    used: &mut BTreeSet<Uuid>,
    reserved: &BTreeSet<Uuid>,
    fixed: &BTreeSet<Uuid>,
) -> Ids {
    let mut map = Ids::new();
    let mut assign = |old| {
        if keep_ids && used.insert(old) {
            return old;
        }
        if let Some(id) = std::iter::once(legacy_layout_element_id(project, page, size.id, old))
            .chain((1..=u64::MAX).map(|attempt| derived_id(project, page, size.id, old, attempt)))
            .find(|id| !reserved.contains(id) && used.insert(*id))
        {
            return id;
        }
        unreachable!("fewer than u64::MAX IDs can exist in one project")
    };
    fn visit(nodes: &mut [Element], map: &mut Ids, assign: &mut impl FnMut(Uuid) -> Uuid) {
        for node in nodes {
            let old = node.id;
            node.id = assign(old);
            map.entry(old).or_insert(node.id);
            visit(&mut node.children, map, assign);
        }
    }
    visit(&mut roots, &mut map, &mut assign);
    for id in code_ids(code) {
        if !fixed.contains(&id) {
            map.entry(id).or_insert_with(|| assign(id));
        }
    }
    let code = code.map(|code| rewrite_code(code, &map));
    size.replace_legacy_elements(roots.into());
    size.replace_file_code(code.map(Into::into));
    map
}

#[cfg(feature = "legacy-layout-fixtures")]
fn remap_project_targets(project: &mut Project, maps: &LayoutIds, bases: &BTreeMap<Uuid, Uuid>) {
    let lookup =
        |page, size: Option<Uuid>| maps.get(&(page, size.or_else(|| bases.get(&page).copied())?));
    let remap = |id: &mut Uuid, map: Option<&Ids>| {
        if let Some(replacement) = map.and_then(|map| map.get(id)) {
            *id = *replacement;
        }
    };
    for request in &mut project.requests {
        for target in &mut request.targets {
            if let RequestTarget::Element { page, size, id } = target {
                remap(id, lookup(*page, *size));
            }
        }
    }
    for pointer in &mut project.pointers {
        let from = match &mut pointer.from {
            PointerSource::Element {
                page_id,
                size_id,
                element_id,
            } => {
                let map = lookup(*page_id, *size_id);
                remap(element_id, map);
                map
            }
            PointerSource::Boundary { page_id, size_id } => lookup(*page_id, *size_id),
        };
        let to = match &mut pointer.to {
            PointerTarget::Element {
                page_id,
                size_id,
                element_id,
            } => {
                let map = lookup(*page_id, *size_id);
                remap(element_id, map);
                map
            }
            PointerTarget::Boundary { page_id, size_id } => lookup(*page_id, *size_id),
            _ => None,
        };
        let action = |id: &mut Uuid| {
            if let Some(new) = from
                .and_then(|map| map.get(id))
                .or_else(|| to.and_then(|map| map.get(id)))
            {
                *id = *new;
            }
        };
        match &mut pointer.play {
            Some(
                PlayAction::Show { element }
                | PlayAction::Hide { element }
                | PlayAction::Toggle { element },
            ) => action(element),
            Some(PlayAction::Swap {
                element,
                with_element,
            }) => {
                action(element);
                action(with_element);
            }
            Some(PlayAction::OpenOverlay{settings})=>{
                if let Some(close)=settings.close.as_mut(){action(close)}
            }
            _ => {}
        }
    }
}

fn hook(name: &[u8]) -> bool {
    name.eq_ignore_ascii_case(b"data-d") || name.eq_ignore_ascii_case(b"data-desegnos-id")
}

fn code_ids(code: Option<&PageCode>) -> BTreeSet<Uuid> {
    let mut ids = BTreeSet::new();
    if let Some(code) = code {
        visit_html(&code.html, |name, value| {
            if hook(name)
                && let Ok(id) = Uuid::parse_str(&code.html[value])
                && !id.is_nil()
            {
                ids.insert(id);
            }
        });
    }
    ids
}

fn rewrite_code(code: &PageCode, ids: &Ids) -> PageCode {
    if ids.iter().all(|(old, new)| old == new) {
        return code.clone();
    }
    let mut edits = Vec::new();
    visit_html(&code.html, |name, span| {
        let value = &code.html[span.clone()];
        let next = if hook(name) || name.eq_ignore_ascii_case(b"data-d-vector-clip") {
            replace_id(value, ids)
        } else if name.eq_ignore_ascii_case(b"id") {
            replace_resource_id(value, ids)
        } else if [b"href".as_slice(), b"xlink:href"].iter().any(|attr| name.eq_ignore_ascii_case(attr)) {
            value.strip_prefix('#').and_then(|id| replace_resource_id(id, ids)).map(|id| format!("#{id}"))
        } else if [b"style".as_slice(), b"fill", b"stroke", b"clip-path", b"filter", b"mask"].iter().any(|attr| name.eq_ignore_ascii_case(attr)) {
            let new = splice(value, selector_edits(value, ids));
            (new != value).then_some(new)
        } else if name.eq_ignore_ascii_case(b"class") {
            let new = rewrite_classes(value, ids);
            (new != value).then_some(new)
        } else if name.eq_ignore_ascii_case(b"<style>") {
            let new = splice(value, selector_edits(value, ids));
            (new != value).then_some(new)
        } else if name.eq_ignore_ascii_case(b"<script>") || has(name, 0, b"on") {
            let new = rewrite_script(value, ids);
            (new != value).then_some(new)
        } else {
            None
        };
        if let Some(next) = next {
            edits.push((span, next));
        }
    });
    PageCode {
        html: splice(&code.html, edits),
        css: splice(&code.css, selector_edits(&code.css, ids)),
        js: rewrite_script(&code.js, ids),
    }
}

fn replace_id(old: &str, ids: &Ids) -> Option<String> {
    let id = Uuid::parse_str(old).ok()?;
    let next = ids.get(&id).copied().filter(|next| *next != id)?;
    let mut value = if old.len() == 32 {
        next.simple().to_string()
    } else if old.len() == 36 {
        next.hyphenated().to_string()
    } else {
        return None;
    };
    if old.bytes().any(|c| c.is_ascii_uppercase()) && !old.bytes().any(|c| c.is_ascii_lowercase()) {
        value.make_ascii_uppercase();
    }
    Some(value)
}

fn replace_resource_id(token: &str, ids: &Ids) -> Option<String> {
    for prefix in ["d-clip-", "d-grad-", "d-inset-"] {
        if let Some(id) = token.strip_prefix(prefix) {
            return replace_id(id, ids).map(|value| format!("{prefix}{value}"));
        }
    }
    None
}

fn rewrite_classes(source: &str, ids: &Ids) -> String {
    let mut edits = Vec::new();
    let b = source.as_bytes();
    let mut at = 0;
    while at < b.len() {
        at = whitespace(b, at);
        let end = take(b, at, |ch| !ch.is_ascii_whitespace());
        if b.get(at..end).is_some_and(|token| token.starts_with(b"d-"))
            && let Some(next) = replace_id(&source[at + 2..end], ids)
        {
            edits.push((at + 2..end, next));
        }
        at = end;
    }
    splice(source, edits)
}

fn splice(source: &str, edits: Vec<Edit>) -> String {
    if edits.is_empty() {
        return source.to_owned();
    }
    let mut output = String::with_capacity(source.len());
    let mut last = 0;
    for (range, replacement) in edits {
        output.push_str(&source[last..range.start]);
        output.push_str(&replacement);
        last = range.end;
    }
    output.push_str(&source[last..]);
    output
}

fn take(bytes: &[u8], mut at: usize, accepts: impl Fn(u8) -> bool) -> usize {
    while bytes.get(at).is_some_and(|byte| accepts(*byte)) {
        at += 1;
    }
    at
}

fn whitespace(bytes: &[u8], at: usize) -> usize {
    take(bytes, at, |byte| byte.is_ascii_whitespace())
}

fn find(bytes: &[u8], start: usize, needle: &[u8]) -> usize {
    bytes[start..]
        .windows(needle.len())
        .position(|entry| entry.eq_ignore_ascii_case(needle))
        .map_or(bytes.len(), |offset| start + offset)
}

fn has(bytes: &[u8], at: usize, prefix: &[u8]) -> bool {
    bytes
        .get(at..at + prefix.len())
        .is_some_and(|value| value.eq_ignore_ascii_case(prefix))
}

fn quote_end(bytes: &[u8], mut at: usize, quote: u8, escapes: bool) -> usize {
    while let Some(byte) = bytes.get(at) {
        if *byte == quote {
            break;
        }
        at += if escapes && *byte == b'\\' { 2 } else { 1 };
    }
    at.min(bytes.len())
}

fn tag_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':')
}

fn visit_html(html: &str, mut visit: impl FnMut(&[u8], Range<usize>)) {
    let b = html.as_bytes();
    let mut at = 0;
    while at < b.len() {
        at = find(b, at, b"<");
        if at == b.len() {
            break;
        }
        if has(b, at, b"<!--") {
            at = (find(b, at + 4, b"-->") + 3).min(b.len());
            continue;
        }
        let tag_start = at + 1;
        let tag_end = take(b, tag_start, tag_name);
        if tag_start == tag_end || !b[tag_start].is_ascii_alphabetic() {
            at = tag_start;
            continue;
        }
        at = tag_end;
        loop {
            at = whitespace(b, at);
            match b.get(at) {
                Some(b'>') => {
                    at += 1;
                    break;
                }
                Some(b'/') if b.get(at + 1) == Some(&b'>') => {
                    at += 2;
                    break;
                }
                Some(b'<') | None => break,
                _ => {}
            }
            let name_end = take(b, at, |byte| {
                !byte.is_ascii_whitespace() && !matches!(byte, b'=' | b'/' | b'<' | b'>')
            });
            if name_end == at {
                at += 1;
                continue;
            }
            let name = &b[at..name_end];
            at = whitespace(b, name_end);
            if b.get(at) != Some(&b'=') {
                continue;
            }
            at = whitespace(b, at + 1);
            let Some(&first) = b.get(at) else { break };
            if matches!(first, b'\'' | b'"') {
                let end = quote_end(b, at + 1, first, false);
                visit(name, at + 1..end);
                at = (end + 1).min(b.len());
            } else {
                let end = take(b, at, |byte| {
                    !byte.is_ascii_whitespace() && !matches!(byte, b'<' | b'>')
                });
                visit(name, at..end);
                at = end;
            }
        }
        let tag = &b[tag_start..tag_end];
        let kind = if tag.eq_ignore_ascii_case(b"script") {
            Some((b"<script>".as_slice(), b"</script".as_slice()))
        } else if tag.eq_ignore_ascii_case(b"style") {
            Some((b"<style>".as_slice(), b"</style".as_slice()))
        } else if tag.eq_ignore_ascii_case(b"textarea") {
            Some((b"".as_slice(), b"</textarea".as_slice()))
        } else if tag.eq_ignore_ascii_case(b"title") {
            Some((b"".as_slice(), b"</title".as_slice()))
        } else {
            None
        };
        if let Some((name, closing)) = kind {
            let end = find(b, at, closing);
            if !name.is_empty() {
                visit(name, at..end);
            }
            at = end;
        }
    }
}

pub(crate) fn detach_document_colour(code: &mut PageCode, pin: Uuid, literal: &str) {
    let property = format!("--colour-{pin}");
    code.css = inline_colour_var(&code.css, &property, literal);
    let mut html_edits = Vec::new();
    visit_html(&code.html, |name, span| {
        if [b"<style>".as_slice(), b"style", b"fill", b"stroke", b"color", b"stop-color",
            b"flood-color", b"lighting-color", b"data-d-inactive-tint"].iter().any(|attr| name.eq_ignore_ascii_case(attr))
        {
            let before = &code.html[span.clone()];
            let after = inline_colour_var(before, &property, literal);
            if before != after { html_edits.push((span, after)); }
        }
    });
    if !html_edits.is_empty() { code.html = splice(&code.html, html_edits); }
}

pub(crate) fn detach_document_text_style(code: &mut PageCode, style: &crate::TextStyle) {
    let font_family_css = if style.font_family.trim().is_empty() {
        "sans-serif".to_owned()
    } else if style.font_family.contains(',') {
        style.font_family.clone()
    } else {
        format!("\"{}\", sans-serif", style.font_family.replace('"', ""))
    };
    let font_family_html_attr = if style.font_family.trim().is_empty() {
        "sans-serif".to_owned()
    } else if style.font_family.contains(',') {
        style.font_family.replace('"', "'")
    } else {
        format!("'{}', sans-serif", style.font_family.replace(['"', '\''], ""))
    };
    let css_replacements = [
        (format!("--text-{}-font-family", style.id), font_family_css),
        (format!("--text-{}-font-size", style.id), format!("{}px", style.size)),
        (format!("--text-{}-font-weight", style.id), style.weight.to_string()),
        (format!("--text-{}-line-height", style.id), style.line_height.to_string()),
        (format!("--text-{}-letter-spacing", style.id), format!("{}px", style.letter_spacing)),
        (
            format!("--text-{}-font-style", style.id),
            if style.italic { "italic" } else { "normal" }.to_owned(),
        ),
    ];
    for (property, literal) in &css_replacements {
        code.css = inline_colour_var(&code.css, property, literal);
    }
    let html_attr_replacements = [
        (format!("--text-{}-font-family", style.id), font_family_html_attr),
        (format!("--text-{}-font-size", style.id), format!("{}px", style.size)),
        (format!("--text-{}-font-weight", style.id), style.weight.to_string()),
        (format!("--text-{}-line-height", style.id), style.line_height.to_string()),
        (format!("--text-{}-letter-spacing", style.id), format!("{}px", style.letter_spacing)),
        (
            format!("--text-{}-font-style", style.id),
            if style.italic { "italic" } else { "normal" }.to_owned(),
        ),
    ];
    let mut html_edits = Vec::new();
    visit_html(&code.html, |name, span| {
        let is_style_tag = name.eq_ignore_ascii_case(b"<style>");
        let is_style_attr = name.eq_ignore_ascii_case(b"style");
        if is_style_tag || is_style_attr {
            let before = &code.html[span.clone()];
            let mut after = before.to_owned();
            let attr_quote = is_style_attr
                .then(|| span.start.checked_sub(1).and_then(|i| code.html.as_bytes().get(i).copied()))
                .flatten();
            let table = if is_style_tag || attr_quote == Some(b'\'') {
                &css_replacements
            } else {
                &html_attr_replacements
            };
            for (property, literal) in table {
                after = inline_colour_var(&after, property, literal);
            }
            if is_style_attr {
                match attr_quote {
                    Some(b'\'') => {
                        if after.contains('\'') {
                            after = after.replace('\'', "&#39;");
                        }
                    }
                    Some(b'"') => {
                        if after.contains('"') {
                            after = after.replace('"', "&quot;");
                        }
                    }
                    _ => {
                        if after.contains('"') {
                            after = after.replace('"', "&quot;");
                        }
                        if after.contains('\'') {
                            after = after.replace('\'', "&#39;");
                        }
                    }
                }
            }
            if before != after {
                html_edits.push((span, after));
            }
        }
    });
    if !html_edits.is_empty() {
        code.html = splice(&code.html, html_edits);
    }
}

pub(crate) fn rename_document_colour_alias(code:&mut PageCode,old:&str,new:&str){
    fn rename(css:&str,old:&str,new:&str)->String{
        if !css.contains(old){return css.to_owned()}
        let b=css.as_bytes();let mut i=0;let mut edits=Vec::new();
        let ident=|c:u8|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_')||!c.is_ascii();
        while let Some(&byte)=b.get(i){
            if has(b,i,b"/*"){i=(find(b,i+2,b"*/")+2).min(b.len());}
            else if matches!(byte,b'\''|b'"'){i=(quote_end(b,i+1,byte,true)+1).min(b.len());}
            else if byte==b'\\'{i+=2}
            else if has(b,i,b"url("){i=css_call_end(b,i+4).unwrap_or(b.len());}
            else if b.get(i..i+old.len())==Some(old.as_bytes())&&(i==0||!ident(b[i-1]))
                &&b.get(i+old.len()).is_none_or(|c|!ident(*c)){
                edits.push((i..i+old.len(),new.to_owned()));i+=old.len();
            }else{i+=1}
        }
        splice(css,edits)
    }
    code.css=rename(&code.css,old,new);
    let mut edits=Vec::new();
    visit_html(&code.html,|name,span|{
        if [b"<style>".as_slice(),b"style",b"fill",b"stroke",b"color",b"stop-color",b"flood-color",b"lighting-color",b"data-d-inactive-tint"].iter().any(|attr|name.eq_ignore_ascii_case(attr)){
            let before=&code.html[span.clone()];let after=rename(before,old,new);
            if before!=after{edits.push((span,after));}
        }
    });
    if !edits.is_empty(){code.html=splice(&code.html,edits);}
}

fn inline_colour_var(css: &str, property: &str, literal: &str) -> String {
    if !css.contains(property) { return css.to_owned(); }
    let bytes = css.as_bytes();
    let identifier = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_') || !c.is_ascii();
    let mut edits = Vec::new();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if has(bytes, at, b"/*") {
            at = (find(bytes, at + 2, b"*/") + 2).min(bytes.len());
        } else if matches!(byte, b'\'' | b'"') {
            at = (quote_end(bytes, at + 1, byte, true) + 1).min(bytes.len());
        } else if byte == b'\\' {
            at += 2;
        } else if at == 0 || !identifier(bytes[at - 1]) {
            if has(bytes, at, b"url(") {
                at = css_call_end(bytes, at + 4).unwrap_or(bytes.len());
            } else if has(bytes, at, b"var(") {
                let argument_start = whitespace(bytes, at + 4);
                let argument_end = take(bytes, argument_start, identifier);
                let after = whitespace(bytes, argument_end);
                if bytes.get(argument_start..argument_end) == Some(property.as_bytes())
                    && matches!(bytes.get(after), Some(b')' | b','))
                    && let Some(end) = css_call_end(bytes, at + 4)
                {
                    edits.push((at..end, literal.to_owned()));
                    at = end;
                } else { at += 4; }
            } else { at += 1; }
        } else { at += 1; }
    }
    splice(css, edits)
}

fn css_call_end(bytes: &[u8], mut at: usize) -> Option<usize> {
    let mut depth = 1usize;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 { return Some(at + 1); }
            }
            b'\'' | b'"' => at = quote_end(bytes, at + 1, byte, true),
            b'\\' => at += 1,
            b'/' if has(bytes, at, b"/*") => at = (find(bytes, at + 2, b"*/") + 1).min(bytes.len()),
            _ => {}
        }
        at += 1;
    }
    None
}

fn selector_edits(source: &str, ids: &Ids) -> Vec<Edit> {
    let b = source.as_bytes();
    let mut edits = Vec::new();
    let mut at = 0;
    while let Some(&byte) = b.get(at) {
        match byte {
            b'/' if has(b, at, b"/*") => {
                let end = find(b, at + 2, b"*/");
                let body = &source[at + 2..end];
                let trimmed = body.trim_start();
                for prefix in ["desegnos-position:", "desegnos:vector-clip "] {
                    if let Some(tail) = trimmed.strip_prefix(prefix)
                        && let Some(id) = tail.split_whitespace().next()
                        && let Some(replacement) = replace_id(id, ids)
                    {
                        let start = at + 2 + (body.len() - trimmed.len()) + prefix.len()
                            + (tail.len() - tail.trim_start().len());
                        edits.push((start..start + id.len(), replacement));
                    }
                }
                at = (end + 2).min(b.len());
                continue;
            }
            b'u' | b'U' if has(b, at, b"url(") => {
                let end = find(b, at + 4, b")");
                let raw = &source[at + 4..end];
                let fragment = raw.trim().trim_matches(['"', '\'']);
                if let Some(id) = fragment.strip_prefix('#')
                    && let Some(next) = replace_resource_id(id, ids)
                    && let Some(offset) = raw.find(fragment)
                {
                    let start = at + 4 + offset + 1;
                    edits.push((start..start + id.len(), next));
                }
                at = (end + 1).min(b.len());
                continue;
            }
            b'\'' | b'"' => {
                at = (quote_end(b, at + 1, byte, true) + 1).min(b.len());
                continue;
            }
            b'[' if let Some((span, after)) = selector_attribute(b, at + 1) => {
                at = after;
                if let Some(replacement) = replace_id(&source[span.clone()], ids) {
                    edits.push((span, replacement));
                }
                continue;
            }
            b'.' if has(b, at, b".d-") && b.get(at + 1) == Some(&b'd') => {
                let start = at + 3;
                let end = take(b, start, |byte| {
                    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || !byte.is_ascii()
                });
                if let Some(replacement) = replace_id(&source[start..end], ids) {
                    edits.push((start..end, replacement));
                }
                at = end;
                continue;
            }
            b'\\' => {
                at += 1;
            }
            _ => {}
        }
        at += 1;
    }
    edits
}

fn selector_attribute(bytes: &[u8], start: usize) -> Option<(Range<usize>, usize)> {
    let name = whitespace(bytes, start);
    let end = take(bytes, name, tag_name);
    if !hook(&bytes[name..end]) {
        return None;
    }
    let equals = whitespace(bytes, end);
    if bytes.get(equals) != Some(&b'=') {
        return None;
    }
    let value = whitespace(bytes, equals + 1);
    let quote = [
        b"\\\"".as_slice(),
        b"\\'".as_slice(),
        b"\"".as_slice(),
        b"'".as_slice(),
        b"&quot;".as_slice(),
        b"&apos;".as_slice(),
        b"&#34;".as_slice(),
        b"&#39;".as_slice(),
    ]
    .into_iter()
    .find(|quote| has(bytes, value, quote))
    .unwrap_or_default();
    let start = value + quote.len();
    let end = take(bytes, start, |byte| {
        byte.is_ascii_hexdigit() || byte == b'-'
    });
    if start == end || (!quote.is_empty() && !has(bytes, end, quote)) {
        return None;
    }
    let mut close = whitespace(bytes, end + quote.len());
    if matches!(bytes.get(close), Some(b'i' | b'I' | b's' | b'S')) {
        close = whitespace(bytes, close + 1);
    }
    (bytes.get(close) == Some(&b']')).then_some((start..end, close + 1))
}

fn rewrite_script(source: &str, ids: &Ids) -> String {
    let b = source.as_bytes();
    let mut at = 0;
    let mut edits = Vec::new();
    while let Some(&byte) = b.get(at) {
        if has(b, at, b"//") {
            at = find(b, at + 2, b"\n");
        } else if has(b, at, b"/*") {
            at = (find(b, at + 2, b"*/") + 2).min(b.len());
        } else if matches!(byte, b'\'' | b'"' | b'`') {
            let start = at + 1;
            let end = quote_end(b, start, byte, true);
            let literal = &source[start..end];
            if let Some(class) = literal.strip_prefix("d-")
                && let Some(replacement) = replace_id(class, ids)
            {
                edits.push((start + 2..end, replacement));
            } else if let Some(replacement) = replace_id(literal, ids)
                && is_element_binding(&source[..at])
            {
                edits.push((start..end, replacement));
            } else {
                edits.extend(selector_edits(literal, ids).into_iter().map(
                    |(range, replacement)| (start + range.start..start + range.end, replacement),
                ));
            }
            at = end + 1;
        } else {
            at += 1;
        }
    }
    splice(source, edits)
}

fn is_element_binding(prefix: &str) -> bool {
    let prefix = prefix.trim_end();
    let attribute = |source: &str, method: &str| {
        let source = source.trim_end();
        [
            "'data-d'",
            "\"data-d\"",
            "'data-desegnos-id'",
            "\"data-desegnos-id\"",
        ]
        .into_iter()
        .any(|name| {
            source
                .strip_suffix(name)
                .and_then(|left| left.trim_end().strip_suffix('('))
                .and_then(|left| left.trim_end().strip_suffix(method))
                .is_some_and(|left| left.ends_with('.'))
        })
    };
    if let Some(prefix) = prefix.strip_suffix(',') {
        return attribute(prefix, "setAttribute");
    }
    let Some(prefix) = ["===", "!==", "==", "!="]
        .into_iter()
        .find_map(|operator| prefix.strip_suffix(operator))
        .map(str::trim_end)
    else {
        return false;
    };
    prefix.ends_with(".dataset.d")
        || prefix.ends_with(".dataset.desegnosId")
        || prefix
            .strip_suffix(')')
            .is_some_and(|prefix| attribute(prefix, "getAttribute"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/layout-v14-migration.json"
        ))
        .unwrap()
    }

    fn check_tree(nodes: &[Element], expected: &[Value], ids: &mut BTreeSet<Uuid>) {
        assert_eq!(nodes.len(), expected.len());
        for (node, expected) in nodes.iter().zip(expected) {
            assert!(ids.insert(node.id), "duplicate layout element {}", node.id);
            assert!(node.link.is_none());
            assert_eq!(
                json!([node.rect.x, node.rect.y, node.rect.width, node.rect.height]),
                expected["rect"]
            );
            assert_eq!(
                serde_json::to_value(&node.layout).unwrap(),
                expected["layout"]
            );
            assert_eq!(
                serde_json::to_value(&node.style.fill).unwrap(),
                expected["fill"]
            );
            assert_eq!(json!(node.style.text_style.color), expected["textColor"]);
            assert_eq!(json!(node.text), expected["text"]);
            assert_eq!(json!(node.visible), expected["visible"]);
            check_tree(
                &node.children,
                expected["children"].as_array().unwrap(),
                ids,
            );
        }
    }

    #[test]
    fn golden_v14_migrates_without_changing_source_and_rewrites_qualified_targets() {
        let value = fixture();
        let source = &value["project"];
        let bytes = serde_json::to_vec(source).unwrap();
        let project = migrate_v14_json(source.clone()).unwrap();
        assert_eq!(serde_json::to_vec(source).unwrap(), bytes);
        assert_eq!(migrate_v14_json(source.clone()).unwrap(), project);
        assert_eq!(json!(project.revision), source["revision"]);
        let old = &source["pages"][0];
        let page = &project.pages[0];
        let mut ids = BTreeSet::new();
        for (index, size) in page.sizes.iter().enumerate() {
            let expected = &value["layouts"][index];
            assert_eq!(json!(size.id), expected["sizeId"]);
            check_tree(
                &size.elements(),
                expected["resolvedRoots"].as_array().unwrap(),
                &mut ids,
            );
        }
        assert_eq!(json!(page.sizes[0].code()), old["code"]);
        let mobile = &page.sizes[2];
        let mobile_card = mobile.elements()[1].id;
        let tablet = &page.sizes[1];
        assert!(matches!(
            project.requests[0].targets[0],
            RequestTarget::Element { page: target, size: Some(size), id }
                if target == page.id && size == mobile.id && id == mobile_card
        ));
        assert!(matches!(
            project.pointers[0].from,
            PointerSource::Element { size_id: Some(size), element_id, .. }
                if size == tablet.id && element_id == tablet.elements()[0].id
        ));
        assert!(matches!(
            project.pointers[0].to,
            PointerTarget::Element { size_id: Some(size), element_id, .. }
                if size == mobile.id && element_id == mobile_card
        ));
        let code = mobile.code().unwrap();
        assert!(
            code.html
                .contains(&format!("id=\"card\" data-desegnos-id=\"{mobile_card}\""))
        );
        assert!(
            code.css
                .contains(&format!("[data-desegnos-id='{mobile_card}']"))
        );
        assert!(
            code.js
                .contains(&format!("[data-desegnos-id=\"{mobile_card}\"]"))
        );
        assert!(code.html.contains("Authored only"));
        assert!(code.html.contains("background: #d36d30"));
        assert!(!code.html.contains("70000000-0000-4000-8000-000000000004"));
        assert!(!code.js.contains("70000000-0000-4000-8000-000000000004"));
    }

    #[test]
    fn a_legacy_reference_freezes_the_selected_linked_appearance_in_both_saved_schemas() {
        let mut legacy = fixture()["project"].clone();
        let mobile = legacy["pages"][0]["sizes"][2]["id"].clone();
        let item = Uuid::from_u128(100_001);
        let root = Uuid::from_u128(100_002);
        let mut linked = legacy["pages"][0]["elements"][2].clone();
        linked["id"] = json!(root);
        let appearance = linked["overrides"][mobile.as_str().unwrap()]["rect"].clone();
        assert!(!appearance.is_null());
        let reference = json!({
            "id": item,
            "rect": crate::Rect { x: -300., y: 20., width: 120., height: 60. },
            "kind": {"kind":"element", "size":mobile,"element":linked}
        });
        legacy["reference"] = json!([reference.clone()]);
        legacy["requests"][0]["targets"] = json!([{"kind":"reference","id":item}]);
        let v14_migrated = migrate_v14_json(legacy).unwrap();
        let source = &v14_migrated.reference[0];
        let crate::ReferenceKind::Element { element } = &source.kind else {
            panic!("reference lost its design");
        };
        assert_eq!(element.id, root);
        assert_eq!(element.rect, serde_json::from_value::<crate::Rect>(appearance).unwrap());
        assert!(element.link.is_none() && !element.children.is_empty());
        assert!(matches!(v14_migrated.requests[0].targets[0],
            RequestTarget::Reference { id } if id == item));

        let mut saved = json!(v14_migrated);
        saved["reference"] = json!([reference]);
        normalize_v15_header(&mut saved).unwrap();
        assert!(saved["reference"][0]["kind"].get("size").is_none());
        let reopened: Project = serde_json::from_value(saved).unwrap();
        reopened.validate().unwrap();
        assert_eq!(reopened.reference, v14_migrated.reference);
        assert_eq!(reopened.requests, v14_migrated.requests);
    }

    #[test]
    fn v14_json_rejects_foreign_or_invalid_overrides_and_duplicate_source_ids() {
        let fixture = fixture();
        let source = fixture["project"].clone();
        let mut foreign = source.clone();
        foreign["pages"][0]["elements"][0]["overrides"][Uuid::nil().to_string()] = json!({});
        assert!(migrate_v14_json(foreign).unwrap_err().0.contains("override names a size"));

        let mut invalid = source.clone();
        let mobile = invalid["pages"][0]["sizes"][2]["id"].as_str().unwrap().to_string();
        invalid["pages"][0]["elements"][0]["overrides"][&mobile]["rect"] = json!({
            "x":0, "y":0, "width":-1, "height":20
        });
        assert!(migrate_v14_json(invalid).is_err());

        let mut duplicate = source;
        duplicate["pages"][0]["elements"][1]["id"] = duplicate["pages"][0]["elements"][0]["id"].clone();
        assert!(migrate_v14_json(duplicate).unwrap_err().0.contains("unique"));
    }

    #[test]
    fn duplication_remaps_roots_and_code_without_mutating_either_layout() {
        let project = migrate_v14_json(fixture()["project"].clone()).unwrap();
        let page = &project.pages[0];
        let old = &page.sizes[2];
        let old_bytes = serde_json::to_vec(old).unwrap();
        let other_bytes = serde_json::to_vec(&page.sizes[0]).unwrap();
        let mut dest = old.clone();
        dest.id = Uuid::new_v4();
        let copy = duplicate_layout(&project, page.id, old.id, dest).unwrap();
        assert_eq!(serde_json::to_vec(old).unwrap(), old_bytes);
        assert_eq!(serde_json::to_vec(&page.sizes[0]).unwrap(), other_bytes);
        let mut old_ids = BTreeSet::new();
        let mut copy_ids = BTreeSet::new();
        collect_ids(&old.elements(), &mut old_ids);
        collect_ids(&copy.elements(), &mut copy_ids);
        assert_eq!(old_ids.len(), copy_ids.len());
        assert!(old_ids.is_disjoint(&copy_ids));
        assert!(code_ids(old.code().map(|source| source.as_ref())).is_disjoint(&code_ids(copy.code().map(|source| source.as_ref()))));
        assert!(copy.code().unwrap().html.contains("id=\"heading\""));
    }

    #[test]
    fn v15_rejects_duplicate_ids_and_wrong_layout_targets() {
        let project = migrate_v14_json(fixture()["project"].clone()).unwrap();
        let mut wrong = project.clone();
        wrong.pages[0].sizes[2].legacy_elements_mut()[0].id = wrong.pages[0].sizes[0].elements()[0].id;
        assert!(
            wrong
                .validate()
                .unwrap_err()
                .0
                .contains("Element identifiers must be unique")
        );
        let mut wrong = project;
        let desktop = wrong.pages[0].sizes[0].id;
        let RequestTarget::Element { size, .. } = &mut wrong.requests[0].targets[0] else {
            panic!("fixture needs a Mobile element request");
        };
        *size = Some(desktop);
        assert!(
            wrong
                .validate()
                .unwrap_err()
                .0
                .contains("A request targets a layer that no longer exists")
        );
    }

    #[test]
    fn leaves_ordinary_ids_text_links_and_unrelated_css_values_alone() {
        let old = Uuid::parse_str("9e17372b-84ab-4c37-85bb-9e0d2ce02cd5").unwrap();
        let new = Uuid::parse_str("ef20d247-be31-896f-9cd5-99326a3d8d13").unwrap();
        let code = PageCode {
            html: format!(
                r#"<div id="{old}" data-d='{old}' class="sample  d-{}" data-url="{old}">{old}</div>
<!-- data-d="{old}" -->
<style>[data-d="{old}"] {{ color: red }}</style>
<script>document.querySelector('[data-desegnos-id="{old}"]');</script>"#,
                old.simple()
            ),
            css: format!(
                r#"[data-d="{old}"] + [data-desegnos-id = '{old}'] {{ content: ".d-{}"; }}
.d-{}:hover::before {{ background-image: url(.d-{}); }}
#{} {{ color: red }}"#,
                old.simple(),
                old.simple(),
                old.simple(),
                old.simple()
            ),
            js: format!(
                r#"document.querySelector("[data-d=\"{old}\"][data-desegnos-id='{old}']");
document.getElementById("{old}");
node.setAttribute("data-d", "{old}");
node.setAttribute("data-value", "{old}");
if (node.dataset.desegnosId === "{old}") node.click();
if (node.getAttribute('data-d') !== "{old}") node.blur();
const debug = "{old}"; // [data-d="{old}"]"#
            ),
        };
        let replaced = rewrite_code(&code, &Ids::from([(old, new)]));
        assert!(replaced.html.contains(&format!(
            r#"id="{old}" data-d='{new}' class="sample  d-{}" data-url="{old}">{old}"#,
            new.simple()
        )));
        assert!(
            replaced
                .html
                .contains(&format!(r#"<!-- data-d="{old}" -->"#))
        );
        assert!(
            replaced
                .html
                .contains(&format!(r#"<style>[data-d="{new}"]"#))
        );
        assert!(replaced.html.contains(&format!(
            r#"<script>document.querySelector('[data-desegnos-id="{new}"]');"#
        )));
        assert!(replaced.css.contains(&format!(
            r#"[data-d="{new}"] + [data-desegnos-id = '{new}'] {{ content: ".d-{}"; }}"#,
            old.simple()
        )));
        assert!(replaced.css.contains(&format!(
            ".d-{}:hover::before {{ background-image: url(.d-{}); }}",
            new.simple(),
            old.simple()
        )));
        assert!(
            replaced
                .css
                .contains(&format!("#{} {{ color: red }}", old.simple()))
        );
        assert!(replaced.js.contains(&format!(
            r#"document.querySelector("[data-d=\"{new}\"][data-desegnos-id='{new}']");"#
        )));
        assert!(
            replaced
                .js
                .contains(&format!(r#"document.getElementById("{old}");"#))
        );
        for statement in [
            format!(r#"node.setAttribute("data-d", "{new}");"#),
            format!(r#"node.setAttribute("data-value", "{old}");"#),
            format!(r#"node.dataset.desegnosId === "{new}""#),
            format!(r#"node.getAttribute('data-d') !== "{new}""#),
        ] {
            assert!(replaced.js.contains(&statement), "{statement}");
        }
        assert!(
            replaced
                .js
                .contains(&format!(r#"const debug = "{old}"; // [data-d="{old}"]"#))
        );
    }
}
