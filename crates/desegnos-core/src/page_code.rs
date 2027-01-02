use crate::{Project, Result};
use dom_query::{Document, Matcher, NodeRef};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use uuid::Uuid;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageCode {
    pub html: String,
    pub css: String,
    #[serde(default)]
    pub js: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DormantLayerSource {
    pub html: String,
    pub css: String,
    pub order: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Uuid>,
}

pub type DormantLayers = BTreeMap<Uuid, DormantLayerSource>;

#[derive(Debug, Default, PartialEq, Eq)]
struct DormantSourceStore {
    layers: DormantLayers,
    ids: BTreeSet<Uuid>,
    picture_ids: BTreeSet<Uuid>,
}

static NEXT_PAGE_CODE_VERSION: AtomicU64 = AtomicU64::new(1);

fn next_page_code_version() -> u64 {
    NEXT_PAGE_CODE_VERSION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub(crate) struct MeasuredLayerCascade {
    pub(crate) resolved: BTreeMap<String, String>,
    pub(crate) raw: BTreeMap<String, String>,
    pub(crate) priorities: BTreeMap<String, crate::authored_geometry::CascadePriority>,
    pub(crate) vars: BTreeMap<String, String>,
}

type MeasuredCascadeEntry = (
    (Uuid, u64, crate::authored_geometry::BrowserLayerContainers),
    Arc<MeasuredLayerCascade>,
);

#[derive(Debug)]
struct SharedPageCodeInner {
    code: PageCode,
    logical_groups: crate::LogicalGroups,
    private_layer_metadata: Arc<crate::PrivateLayerMetadata>,
    dormant: Arc<DormantSourceStore>,
    version: u64,
    css_ast: OnceLock<Arc<crate::css_ast::CssDocument>>,
    combined_ast: OnceLock<Arc<crate::css_ast::CssDocument>>,
    has_container_queries: OnceLock<bool>,
    layer_index: OnceLock<Result<Arc<crate::LayerIndex>>>,
    model_slots: OnceLock<bool>,
    picture_ids: OnceLock<BTreeSet<Uuid>>,
    width_declarations: RwLock<Vec<(u64, Arc<BTreeMap<Uuid, BTreeMap<String, String>>>)>>,
    base_cascade: RwLock<Vec<(u64, Arc<crate::authored_geometry::BaseCascadeCache>)>>,
    measured_cascade: RwLock<Vec<MeasuredCascadeEntry>>,
    stroke_geometry: RwLock<Vec<((Uuid, u64), Option<crate::DocumentStrokeGeometry>)>>,
    vector_paint_contexts: RwLock<Vec<(u64,Arc<crate::authored_geometry::VectorPaintContexts>)>>,
    scroll_source_targets: RwLock<Vec<(u64, Arc<crate::pointer_edit::ScrollSourceTargets>)>>,
}

impl SharedPageCodeInner {
    fn from_code(code: PageCode) -> Self {
        Self {
            code,
            logical_groups: Default::default(),
            private_layer_metadata: Default::default(),
            dormant: Default::default(),
            version: next_page_code_version(),
            css_ast: OnceLock::new(),
            combined_ast: OnceLock::new(),
            has_container_queries: OnceLock::new(),
            layer_index: OnceLock::new(),
            model_slots: OnceLock::new(),
            picture_ids: OnceLock::new(),
            width_declarations: RwLock::new(Vec::new()),
            base_cascade: RwLock::new(Vec::new()),
            measured_cascade: RwLock::new(Vec::new()),
            stroke_geometry: RwLock::new(Vec::new()),
            vector_paint_contexts: RwLock::new(Vec::new()),
            scroll_source_targets: RwLock::new(Vec::new()),
        }
    }

    fn invalidate(&mut self) {
        self.version = next_page_code_version();
        self.css_ast = OnceLock::new();
        self.combined_ast = OnceLock::new();
        self.has_container_queries = OnceLock::new();
        self.layer_index = OnceLock::new();
        self.model_slots = OnceLock::new();
        self.picture_ids = OnceLock::new();
        self.base_cascade = RwLock::new(Vec::new());
        self.measured_cascade = RwLock::new(Vec::new());
        self.stroke_geometry = RwLock::new(Vec::new());
        self.vector_paint_contexts=RwLock::new(Vec::new());
        self.scroll_source_targets=RwLock::new(Vec::new());
        if let Ok(widths) = self.width_declarations.get_mut() {
            widths.clear();
        } else {
            self.width_declarations = RwLock::new(Vec::new());
        }
    }
}

impl Default for SharedPageCodeInner {
    fn default() -> Self {
        Self::from_code(PageCode::default())
    }
}

impl Clone for SharedPageCodeInner {
    fn clone(&self) -> Self {
        let mut copy = Self::from_code(self.code.clone());
        copy.logical_groups = self.logical_groups.clone();
        copy.private_layer_metadata = self.private_layer_metadata.clone();
        copy.dormant = self.dormant.clone();
        copy
    }
}

impl PartialEq for SharedPageCodeInner {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code && self.logical_groups == other.logical_groups
            && self.dormant == other.dormant && self.private_layer_metadata == other.private_layer_metadata
    }
}

impl Eq for SharedPageCodeInner {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedPageCode(Arc<SharedPageCodeInner>);

impl Serialize for SharedPageCode {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeStruct;
        let groups = self.logical_groups();
        let dormant = self.dormant_layers();
        let labels = self.private_layer_metadata();
        let mut record = serializer.serialize_struct("SharedPageCode",
            3 + usize::from(!groups.is_empty()) + usize::from(!dormant.is_empty())
                + usize::from(!labels.is_empty()))?;
        record.serialize_field("html", &self.0.code.html)?;
        record.serialize_field("css", &self.0.code.css)?;
        record.serialize_field("js", &self.0.code.js)?;
        if !groups.is_empty() {
            record.serialize_field("logicalGroups", groups)?;
        }
        if !dormant.is_empty() {
            record.serialize_field("dormantLayers", dormant)?;
        }
        if !labels.is_empty() { record.serialize_field("privateLayerMetadata", labels)?; }
        record.end()
    }
}

impl<'de> Deserialize<'de> for SharedPageCode {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Envelope {
            html: String,
            css: String,
            #[serde(default)]
            js: String,
            #[serde(default)]
            logical_groups: crate::LogicalGroups,
            #[serde(default)]
            dormant_layers: DormantLayers,
            #[serde(default)]
            private_layer_metadata: crate::PrivateLayerMetadata,
        }
        let Envelope { html, css, js, logical_groups, dormant_layers, private_layer_metadata } = Envelope::deserialize(deserializer)?;
        Self::new(PageCode { html, css, js })
            .with_editor_metadata(logical_groups, private_layer_metadata)
            .and_then(|code| code.with_dormant_layers(dormant_layers))
            .map_err(serde::de::Error::custom)
    }
}

fn index_dormant_layers(active: &SharedPageCode, layers: &DormantLayers) -> Result<BTreeSet<Uuid>> {
    use crate::validation::ensure;
    let live = active.layer_index()?;
    let mut ids = BTreeSet::new();
    let mut slots = BTreeSet::new();
    let mut bytes = 0usize;
    for (&root, source) in layers {
        bytes = bytes.saturating_add(source.html.len()).saturating_add(source.css.len());
        ensure(bytes <= crate::limits::MAX_WEBSITE_FILE_BYTES,
            "Recovered artwork in this layout is too large.")?;
        let fragment = Document::from(source.html.as_str());
        ensure(!fragment.select("script,link,template,base,meta,object,embed,[data-d-component]").exists(),
            "A dormant layer may only hold standalone artwork.")?;
        let index = crate::LayerIndex::parse(&source.html)?;
        validate_dormant_parent(&live, source.parent)?;
        ensure(index.roots() == [root] && slots.insert((source.parent, source.order)),
            "Each dormant fragment must have one unique root and layer position.")?;
        ensure(index.document_order().iter().all(|&id| live.get(id).is_none() && ids.insert(id)),
            "A dormant layer shares an ID with another layer in the document.")?;
        ensure(ids.len() <= crate::limits::MAX_ELEMENTS, "Too many recovered layers.")?;
    }
    Ok(ids)
}

fn validate_private_layer_metadata(
    index: &crate::LayerIndex,
    labels: &crate::PrivateLayerMetadata,
) -> Result<()> {
    for (&id, properties) in labels {
        crate::validation::ensure(
            index.get(id).is_some()
                && (properties.label.is_some()
                    || properties.locked.is_some()
                    || properties.kind.is_some()
                    || properties.visible.is_some()
                    || properties.aspect_ratio_locked.is_some()),
            "Private metadata must belong to a live document layer and name at least one property.",
        )?;
        crate::validation::ensure(
            properties.logical_hidden.is_none() || properties.visible.is_some(),
            "Private logical visibility requires a private visibility value.",
        )?;
        if let Some(label) = properties.label.as_deref().filter(|label| !label.is_empty()) {
            crate::validation::validate_text(
                label,
                "Layer name",
                crate::limits::MAX_ELEMENT_NAME_CHARS,
                false,
            )?;
        }
        if let Some(kind) = properties.kind.as_deref() {
            crate::validation::ensure(
                matches!(
                    kind,
                    "box"
                        | "group"
                        | "ellipse"
                        | "line"
                        | "path"
                        | "text"
                        | "button"
                        | "link"
                        | "image"
                        | "checkbox"
                        | "radio"
                        | "input"
                        | "textarea"
                        | "audio"
                        | "video"
                        | "embed"
                        | "select"
                        | "code"
                ),
                "Invalid private layer kind.",
            )?;
        }
    }
    Ok(())
}

fn validate_dormant_parent(live: &crate::LayerIndex, parent: Option<Uuid>) -> Result<()> {
    crate::validation::ensure(parent.is_none_or(|id| {
        live.get(id).is_some_and(|entry| {
            live.logical_members(id).is_none()
                && matches!(entry.tag.as_str(), "div" | "section" | "main" | "article" | "aside" | "header" | "footer" | "nav")
        })
    }), "A recovered child needs its original document container. Restore the child before changing or removing that container.")
}

fn hash_html_str(html: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    html.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
thread_local! {
    static DOM_PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn dom_parse_count() -> usize {
    DOM_PARSE_COUNT.with(|c| c.get())
}

type SharedDomEntry = (u64, std::rc::Rc<dom_query::Document>);
type HtmlDomEntry = (u64, usize, String, std::rc::Rc<dom_query::Document>);

thread_local! {
    static SHARED_DOM_CACHE: std::cell::RefCell<Vec<SharedDomEntry>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static HTML_DOM_CACHE: std::cell::RefCell<Vec<HtmlDomEntry>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn cached_dom_for_html(html: &str) -> std::rc::Rc<dom_query::Document> {
    let hash = hash_html_str(html);
    let len = html.len();
    if let Some(cached) = HTML_DOM_CACHE.with(|cell| {
        if let Ok(mut cache) = cell.try_borrow_mut()
            && let Some(pos) = cache
                .iter()
                .position(|(h, l, text, _)| *h == hash && *l == len && text == html)
        {
            if pos > 0 {
                let entry = cache.remove(pos);
                cache.insert(0, entry);
            }
            return Some(std::rc::Rc::clone(&cache[0].3));
        }
        None
    }) {
        return cached;
    }
    #[cfg(test)]
    DOM_PARSE_COUNT.with(|c| c.set(c.get() + 1));
    let doc = std::rc::Rc::new(dom_query::Document::from(html));
    HTML_DOM_CACHE.with(|cell| {
        if let Ok(mut cache) = cell.try_borrow_mut() {
            cache.retain(|(h, l, text, _)| !(*h == hash && *l == len && text == html));
            cache.insert(0, (hash, len, html.to_owned(), std::rc::Rc::clone(&doc)));
            cache.truncate(8);
        }
    });
    doc
}

impl SharedPageCode {
    pub fn new(code: PageCode) -> Self {
        Self(Arc::new(SharedPageCodeInner::from_code(code)))
    }

    pub fn logical_groups(&self) -> &crate::LogicalGroups {
        &self.0.logical_groups
    }

    pub fn with_logical_groups(mut self, groups: crate::LogicalGroups) -> Result<Self> {
        if self.0.logical_groups != groups {
            let index = crate::LayerIndex::parse_with_editor(&self.html,&groups,self.private_layer_metadata())?;
            let inner = Arc::make_mut(&mut self.0);
            inner.invalidate();
            inner.logical_groups = groups;
            let _ = inner.layer_index.set(Ok(Arc::new(index)));
            self.validate_dormant_layers()?;
        }
        Ok(self)
    }

    pub fn private_layer_metadata(&self) -> &crate::PrivateLayerMetadata {
        &self.0.private_layer_metadata
    }

    pub fn with_editor_metadata(
        mut self,
        groups: crate::LogicalGroups,
        labels: crate::PrivateLayerMetadata,
    ) -> Result<Self> {
        if self.0.logical_groups == groups && *self.0.private_layer_metadata == labels {
            return Ok(self);
        }
        let index = crate::LayerIndex::parse_with_editor(&self.html, &groups, &labels)?;
        validate_private_layer_metadata(&index, &labels)?;
        let inner = Arc::make_mut(&mut self.0);
        inner.invalidate();
        inner.logical_groups = groups;
        inner.private_layer_metadata = Arc::new(labels);
        let _ = inner.layer_index.set(Ok(Arc::new(index)));
        self.validate_dormant_layers()?;
        Ok(self)
    }

    pub fn with_private_layer_metadata(mut self, labels: crate::PrivateLayerMetadata) -> Result<Self> {
        if *self.0.private_layer_metadata == labels { return Ok(self); }
        let index = crate::LayerIndex::parse_with_editor(&self.html,self.logical_groups(),&labels)?;
        validate_private_layer_metadata(&index, &labels)?;
        let inner = Arc::make_mut(&mut self.0);
        inner.invalidate();
        inner.private_layer_metadata = Arc::new(labels);
        let _ = inner.layer_index.set(Ok(Arc::new(index)));
        Ok(self)
    }

    pub(crate) fn prune_private_layer_metadata(self) -> Result<Self> {
        if self.private_layer_metadata().is_empty() { return Ok(self); }
        let index = self.layer_index()?;
        if self.private_layer_metadata().keys().all(|&id| index.get(id).is_some()) { return Ok(self); }
        let labels = self.private_layer_metadata().iter().filter(|(id,_)| index.get(**id).is_some())
            .map(|(&id,label)| (id,label.clone())).collect();
        self.with_private_layer_metadata(labels)
    }

    pub fn dormant_layers(&self) -> &DormantLayers {
        &self.0.dormant.layers
    }

    pub fn with_dormant_layers(mut self, layers: DormantLayers) -> Result<Self> {
        if self.0.dormant.layers != layers {
            let ids = index_dormant_layers(&self, &layers)?;
            let mut picture_ids = BTreeSet::new();
            for fragment in layers.values() {
                crate::project_assets::collect_document_picture_ids(&fragment.html, &mut picture_ids);
                crate::project_assets::collect_document_picture_ids(&fragment.css, &mut picture_ids);
            }
            let inner = Arc::make_mut(&mut self.0);
            inner.invalidate();
            inner.dormant = Arc::new(DormantSourceStore { layers, ids, picture_ids });
        }
        Ok(self)
    }

    pub(crate) fn validate_dormant_layers(&self) -> Result<()> {
        if self.dormant_layers().is_empty() { return Ok(()); }
        let index = self.layer_index()?;
        crate::validation::ensure(self.0.dormant.ids.iter().all(|&id| index.get(id).is_none()),
            "The document uses an ID reserved by a recovered layer. Show that layer before editing its artwork.")?;
        for source in self.dormant_layers().values() {
            validate_dormant_parent(&index, source.parent)?;
        }
        Ok(())
    }

    pub(crate) fn dormant_picture_ids(&self) -> &BTreeSet<Uuid> {
        &self.0.dormant.picture_ids
    }

    pub(crate) fn dormant_ids(&self) -> &BTreeSet<Uuid> {
        &self.0.dormant.ids
    }

    pub fn has_dormant_hook(&self, id: Uuid) -> bool {
        self.dormant_ids().contains(&id)
    }

    pub fn into_inner(self) -> PageCode {
        match Arc::try_unwrap(self.0) {
            Ok(inner) => inner.code,
            Err(shared) => shared.code.clone(),
        }
    }

    pub fn version(&self) -> u64 {
        self.0.version
    }

    pub(crate) fn with_dom<R>(&self, f: impl FnOnce(&dom_query::Document) -> R) -> R {
        let ver = self.0.version;
        let doc = if let Some(cached) = SHARED_DOM_CACHE.with(|cell| {
            if let Ok(mut cache) = cell.try_borrow_mut()
                && let Some(pos) = cache.iter().position(|(v, _)| *v == ver)
            {
                if pos > 0 {
                    let entry = cache.remove(pos);
                    cache.insert(0, entry);
                }
                return Some(std::rc::Rc::clone(&cache[0].1));
            }
            None
        }) {
            cached
        } else {
            let parsed = cached_dom_for_html(self.0.code.html.as_str());
            SHARED_DOM_CACHE.with(|cell| {
                if let Ok(mut cache) = cell.try_borrow_mut() {
                    cache.retain(|(v, _)| *v != ver);
                    cache.insert(0, (ver, std::rc::Rc::clone(&parsed)));
                    cache.truncate(8);
                }
            });
            parsed
        };
        f(&doc)
    }

    pub fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) && self.0.version == other.0.version
    }

    pub(crate) fn same_layer_structure(&self, other: &Self) -> bool {
        self.same_snapshot(other) || self.html == other.html && self.logical_groups() == other.logical_groups()
            && self.private_layer_metadata() == other.private_layer_metadata()
    }

    pub(crate) fn reuse_layer_index_from(&self, previous: &Self) {
        if self.same_layer_structure(previous)
            && let Some(cached) = previous.0.layer_index.get()
        {
            let _ = self.0.layer_index.set(cached.clone());
        }
    }

    pub fn layer_index(&self) -> Result<Arc<crate::LayerIndex>> {
        self.0
            .layer_index
            .get_or_init(|| {
                crate::LayerIndex::parse_with_editor(&self.html,self.logical_groups(),self.private_layer_metadata())
                    .map(Arc::new)
            })
            .clone()
    }

    pub(crate) fn has_model_slots(&self) -> bool {
        *self.0.model_slots.get_or_init(|| {
            crate::code_index::contains_model_slot_marker(&self.html)
                && dom_query::Document::from(self.html.as_str())
                    .select("template[data-desegnos-model][data-d],template[data-desegnos-model][data-desegnos-id]").exists()
        })
    }

    pub(crate) fn referenced_picture_ids(&self) -> &BTreeSet<Uuid> {
        self.0.picture_ids.get_or_init(|| {
            let mut ids = BTreeSet::new();
            for text in [&self.html, &self.css, &self.js] {
                crate::project_assets::collect_document_picture_ids(text, &mut ids);
            }
            ids
        })
    }

    pub fn css_ast(&self) -> Arc<crate::css_ast::CssDocument> {
        Arc::clone(self.0.css_ast.get_or_init(|| {
            Arc::new(crate::css_ast::CssDocument::parse(&self.0.code.css))
        }))
    }

    pub fn has_container_queries(&self) -> bool {
        *self.0.has_container_queries.get_or_init(|| {
            if !self.0.code.css.contains("@container")
                && !self.0.code.html.contains("@container")
                && !self.0.code.css.contains("@CONTAINER")
                && !self.0.code.html.contains("@CONTAINER")
            {
                return false;
            }
            self.combined_css_ast()
                .rules
                .iter()
                .any(|rule| rule.has_container_query())
        })
    }

    pub(crate) fn combined_css_ast(&self) -> Arc<crate::css_ast::CssDocument> {
        Arc::clone(self.0.combined_ast.get_or_init(|| {
            let base = self.css_ast();
            if !self.0.code.html.contains("<style") && !self.0.code.html.contains("<STYLE") {
                return base;
            }
            let Some(inline_doc) = crate::authored_geometry::inline_style_ast(&self.0.code.html)
            else { return base; };
            Arc::new(crate::css_ast::CssDocument::merge_ordered([&inline_doc, base.as_ref()]))
        }))
    }

    pub(crate) fn cached_base_cascade(
        &self,
        width: f64,
    ) -> Arc<crate::authored_geometry::BaseCascadeCache> {
        let width = crate::authored_geometry::normalized_viewport_width(width);
        let key = width.to_bits();
        if let Ok(cache) = self.0.base_cascade.read()
            && let Some((_, value)) = cache.iter().find(|(k, _)| *k == key)
        {
            return Arc::clone(value);
        }
        let value = Arc::new(crate::authored_geometry::compute_base_cascade(self, width));
        if let Ok(mut cache) = self.0.base_cascade.write() {
            cache.retain(|(k, _)| *k != key);
            cache.insert(0, (key, Arc::clone(&value)));
            cache.truncate(4);
        }
        value
    }

    pub(crate) fn cached_measured_cascade(
        &self,
        id: Uuid,
        width: f64,
        geometry: &crate::authored_geometry::BrowserLayerContainers,
    ) -> Arc<MeasuredLayerCascade> {
        let width = crate::authored_geometry::normalized_viewport_width(width);
        let key_w = width.to_bits();
        if let Ok(cache) = self.0.measured_cascade.read()
            && let Some((_, value)) = cache
                .iter()
                .find(|((cid, cw, cg), _)| *cid == id && *cw == key_w && cg == geometry)
        {
            return Arc::clone(value);
        }
        let (mut vals, mut prios, mut vars) =
            crate::authored_geometry::measured_layer_declarations(self, id, width, geometry);
        let mut raw_all =
            crate::authored_geometry::measured_raw_layer_declarations(self, id, width, geometry);
        let value = Arc::new(MeasuredLayerCascade {
            resolved: vals.remove(&id).unwrap_or_default(),
            raw: raw_all.remove(&id).unwrap_or_default(),
            priorities: prios.remove(&id).unwrap_or_default(),
            vars: vars.remove(&id).unwrap_or_default(),
        });
        if let Ok(mut cache) = self.0.measured_cascade.write() {
            cache.retain(|((cid, cw, cg), _)| !(*cid == id && *cw == key_w && cg == geometry));
            cache.insert(0, ((id, key_w, geometry.clone()), Arc::clone(&value)));
            cache.truncate(8);
        }
        value
    }

    pub(crate) fn cached_stroke_geometry(
        &self,
        id: Uuid,
        width: f64,
        compute: impl FnOnce() -> Option<crate::DocumentStrokeGeometry>,
    ) -> Option<crate::DocumentStrokeGeometry> {
        let width_key = crate::authored_geometry::normalized_viewport_width(width).to_bits();
        let key = (id, width_key);
        if let Ok(cache) = self.0.stroke_geometry.read()
            && let Some((_, value)) = cache.iter().find(|(k, _)| *k == key)
        {
            return value.clone();
        }
        let value = compute();
        if let Ok(mut cache) = self.0.stroke_geometry.write() {
            cache.retain(|(k, _)| *k != key);
            cache.insert(0, (key, value.clone()));
            cache.truncate(16);
        }
        value
    }

    pub(crate) fn cached_vector_paint_contexts(&self,width:f64)->Arc<crate::authored_geometry::VectorPaintContexts>{
        let width=crate::authored_geometry::normalized_viewport_width(width);let key=width.to_bits();
        if let Ok(cache)=self.0.vector_paint_contexts.read() && let Some((_,value))=cache.iter().find(|(k,_)|*k==key){return Arc::clone(value);}
        let value=Arc::new(crate::authored_geometry::vector_paint_contexts_for_width(self,width));
        if let Ok(mut cache)=self.0.vector_paint_contexts.write(){cache.retain(|(k,_)|*k!=key);cache.insert(0,(key,Arc::clone(&value)));cache.truncate(4);}
        value
    }

    pub(crate) fn cached_scroll_source_targets(&self, width: f64)
        -> Arc<crate::pointer_edit::ScrollSourceTargets> {
        let width=crate::authored_geometry::normalized_viewport_width(width);
        let key=width.to_bits();
        if let Ok(cache)=self.0.scroll_source_targets.read()
            && let Some((_,value))=cache.iter().find(|(bits,_)|*bits==key) {
            return Arc::clone(value);
        }
        let value=Arc::new(crate::pointer_edit::scroll_source_targets_for_width(self,width));
        if let Ok(mut cache)=self.0.scroll_source_targets.write(){
            cache.retain(|(bits,_)|*bits!=key);
            cache.insert(0,(key,Arc::clone(&value)));
            cache.truncate(4);
        }
        value
    }

    pub(crate) fn cached_declarations_for_width(
        &self,
        viewport_width_px: f64,
    ) -> Arc<BTreeMap<Uuid, BTreeMap<String, String>>> {
        let width = crate::authored_geometry::normalized_viewport_width(viewport_width_px);
        let key = width.to_bits();
        if let Ok(guard) = self.0.width_declarations.read()
            && let Some((_, map)) = guard.iter().find(|(bits, _)| *bits == key)
        {
            return Arc::clone(map);
        }
        let doc = self.combined_css_ast();
        let map = Arc::new(crate::authored_geometry::declarations_by_id_from_ast(
            &self.0.code.html,
            &doc,
            width,
        ));
        if let Ok(mut guard) = self.0.width_declarations.write() {
            guard.retain(|(bits, _)| *bits != key);
            guard.insert(0, (key, Arc::clone(&map)));
            guard.truncate(4);
        }
        map
    }
}

impl Deref for SharedPageCode {
    type Target = PageCode;

    fn deref(&self) -> &Self::Target {
        &self.0.code
    }
}

impl DerefMut for SharedPageCode {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let inner = Arc::make_mut(&mut self.0);
        inner.invalidate();
        &mut inner.code
    }
}

impl AsRef<PageCode> for SharedPageCode {
    fn as_ref(&self) -> &PageCode {
        &self.0.code
    }
}

impl From<PageCode> for SharedPageCode {
    fn from(code: PageCode) -> Self {
        Self::new(code)
    }
}

impl From<SharedPageCode> for PageCode {
    fn from(code: SharedPageCode) -> Self {
        code.into_inner()
    }
}

impl PartialEq<PageCode> for SharedPageCode {
    fn eq(&self, other: &PageCode) -> bool {
        &self.0.code == other
    }
}

impl PartialEq<SharedPageCode> for PageCode {
    fn eq(&self, other: &SharedPageCode) -> bool {
        self == &other.0.code
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CssBlock {
    pub(crate) header_start: usize,
    pub(crate) header_end: usize,
    pub(crate) body_start: usize,
    pub(crate) body_end: usize,
    pub(crate) block_end: usize,
}

fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_comment(bytes: &[u8], mut i: usize) -> usize {
    i += 2;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    bytes.len()
}

pub(crate) fn scan_blocks(css: &str) -> Vec<CssBlock> {
    let bytes = css.as_bytes();
    let mut blocks = Vec::new();
    let mut i = 0;
    let mut stmt_start = 0;
    let mut parens = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => i = skip_comment(bytes, i),
            b'(' => {
                parens += 1;
                i += 1;
            }
            b')' => {
                parens = parens.saturating_sub(1);
                i += 1;
            }
            b';' if parens == 0 => {
                i += 1;
                stmt_start = i;
            }
            b'{' if parens == 0 => {
                let header_end = i;
                let header = strip_leading_comments_and_ws(&css[stmt_start..header_end]);
                let body_start = i + 1;
                let mut depth = 1usize;
                i += 1;
                while i < bytes.len() && depth > 0 {
                    match bytes[i] {
                        b'\\' => i += 2,
                        b'"' | b'\'' => i = skip_string(bytes, i),
                        b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                            i = skip_comment(bytes, i);
                        }
                        b'(' => {
                            parens += 1;
                            i += 1;
                        }
                        b')' => {
                            parens = parens.saturating_sub(1);
                            i += 1;
                        }
                        b'{' if parens == 0 => {
                            depth += 1;
                            i += 1;
                        }
                        b'}' if parens == 0 => {
                            depth -= 1;
                            if depth == 0 {
                                let body_end = i;
                                let block_end = i + 1;
                                blocks.push(CssBlock {
                                    header_start: header_end - header.len(),
                                    header_end,
                                    body_start,
                                    body_end,
                                    block_end,
                                });
                                i += 1;
                                stmt_start = i;
                                break;
                            }
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
            }
            _ => i += 1,
        }
    }
    blocks
}

fn strip_leading_comments_and_ws(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("/*") {
            if let Some(end) = rest.find("*/") {
                s = &rest[end + 2..];
                continue;
            }
            return "";
        }
        return s;
    }
}

pub(crate) const INSPECTOR_MARKER: &str = "/* desegnos-properties */";

pub(crate) struct RemovedHooks<'a> {
    pub layers: &'a BTreeSet<Uuid>,
    pub html_ids: HashSet<String>,
    pub live_classes: HashSet<String>,
    pub removed_classes: HashSet<String>,
}

impl RemovedHooks<'_> {
    fn owns_selector(&self, selector: &lightningcss::selector::Selector<'_>) -> bool {
        use lightningcss::selector::Component;
        use parcel_selectors::attr::{AttrSelectorOperator, ParsedAttrSelectorOperation};
        let named = |name: &str, value: &str| match name {
            "data-d" | "data-desegnos-id" => {
                Uuid::parse_str(value).is_ok_and(|id| self.layers.contains(&id))
            }
            "id" => self.html_ids.contains(value),
            _ => false,
        };
        selector.iter_raw_match_order().any(|part| match part {
            Component::ID(id) => self.html_ids.contains(id.as_ref()),
            Component::Class(class) => {
                let lower = class.to_ascii_lowercase();
                !self.live_classes.contains(&lower)
                    && (self.removed_classes.contains(&lower)
                        || class.strip_prefix("d-").is_some_and(|id| {
                            id.len() == 32
                                && Uuid::parse_str(id).is_ok_and(|id| self.layers.contains(&id))
                        }))
            }
            Component::AttributeInNoNamespace { local_name, operator: AttrSelectorOperator::Equal, value, .. } => {
                named(local_name, value)
            }
            Component::AttributeOther(attr) if attr.namespace.is_none() => matches!(
                &attr.operation,
                ParsedAttrSelectorOperation::WithValue { operator: AttrSelectorOperator::Equal, expected_value, .. }
                    if named(&attr.local_name_lower, expected_value)
            ),
            _ => false,
        })
    }

    pub(crate) fn owns_query(&self, selector: &str) -> bool {
        self.selector_ownership(selector).is_some_and(|owned| !owned.is_empty() && owned.into_iter().all(|owned| owned))
    }

    fn selector_ownership(&self, header: &str) -> Option<Vec<bool>> {
        use lightningcss::{
            rules::CssRule,
            selector::{Component, PseudoClass, PseudoElement, Selector},
            stylesheet::StyleSheet,
        };
        fn supported(selector: &Selector<'_>) -> bool {
            selector.iter_raw_match_order().all(|part| match part {
                Component::NonTSPseudoClass(PseudoClass::Custom { .. } | PseudoClass::CustomFunction { .. })
                | Component::PseudoElement(PseudoElement::Custom { .. } | PseudoElement::CustomFunction { .. }) => false,
                Component::Is(items) | Component::Where(items) | Component::Negation(items) | Component::Has(items) => {
                    items.iter().all(supported)
                }
                _ => true,
            })
        }
        if header.len() > 16 * 1024 || header.bytes().filter(|&ch| ch == b'(').take(33).count() > 32 {
            return None;
        }
        let rule = format!("{header}{{}}");
        let sheet = StyleSheet::parse(&rule, Default::default()).ok()?;
        let [CssRule::Style(style)] = sheet.rules.0.as_slice() else { return None };
        style.selectors.0.iter().map(|selector| {
            supported(selector).then(|| self.owns_selector(selector))
        }).collect()
    }
}

fn selector_arms(header: &str) -> Vec<&str> {
    let mut arms = Vec::new();
    let bytes = header.as_bytes();
    let (mut i, mut start, mut depth) = (0, 0, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_comment(bytes, i),
            b'(' | b'[' => { depth += 1; i += 1; }
            b')' | b']' => { depth = depth.saturating_sub(1); i += 1; }
            b',' if depth == 0 => {
                arms.push(&header[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    arms.push(&header[start..]);
    arms
}

fn conditional_rules(header: &str) -> bool {
    let name = header.split(|ch: char| ch.is_ascii_whitespace() || ch == '(' || ch == '/').next();
    ["@media", "@supports", "@container", "@layer", "@scope", "@starting-style"]
        .iter().any(|keyword| name.is_some_and(|name| name.eq_ignore_ascii_case(keyword)))
}

pub(crate) fn remove_layer_css(
    css: &str, hooks: &RemovedHooks<'_>, removed: &mut dyn FnMut(&str),
) -> Option<String> {
    fn walk(css: &str, hooks: &RemovedHooks<'_>, depth: usize, removed: &mut dyn FnMut(&str)) -> Option<String> {
        let mut edits = Vec::new();
        for block in scan_blocks(css) {
            let header = &css[block.header_start..block.header_end];
            if header.starts_with('@') {
                if depth < 16 && conditional_rules(header)
                    && let Some(body) = walk(&css[block.body_start..block.body_end], hooks, depth + 1, removed)
                {
                    edits.push((block.body_start..block.body_end, body));
                }
                continue;
            }
            if !header.contains(['#', '[', '\\', '.']) {
                continue;
            }
            let Some(owned) = hooks.selector_ownership(header) else { continue };
            if owned.iter().all(|owned| !owned) {
                continue;
            }
            let arms = selector_arms(header);
            if arms.len() != owned.len() {
                continue;
            }
            if owned.iter().all(|owned| *owned) {
                let before = css[..block.header_start].trim_end();
                let (start, end) = crate::authored_geometry::removed_placement_extent(
                    css, block.header_start, block.block_end, hooks.layers,
                ).unwrap_or_else(|| {
                    let start = before.strip_suffix(INSPECTOR_MARKER).map_or(block.header_start, str::len);
                    (start, block.block_end)
                });
                removed(&css[start..end]);
                edits.push((start..end, String::new()));
            } else {
                for (arm, owned) in arms.iter().zip(&owned) {
                    if *owned {
                        removed(arm.trim());
                        removed(&css[block.body_start..block.body_end]);
                    }
                }
                let retained = arms.into_iter().zip(owned)
                    .filter_map(|(arm, owned)| (!owned).then_some(arm))
                    .collect::<Vec<_>>().join(",");
                let suffix = &header[header.trim_end().len()..];
                edits.push((block.header_start..block.header_end, format!("{}{suffix}", retained.trim())));
            }
        }
        if edits.is_empty() {
            return None;
        }
        let mut output = css.to_owned();
        for (range, text) in edits.into_iter().rev() {
            output.replace_range(range, &text);
        }
        Some(output)
    }
    let mut prepared=css.to_owned();
    for &id in hooks.layers {
        for (property,value) in crate::css_ast::rest_priority_override_values(css,id) {
            removed(&value);
            prepared=crate::css_ast::remove_rest_priority_override(&prepared,id,&property);
        }
    }
    walk(&prepared, hooks, 0, removed).or_else(|| (prepared!=css).then_some(prepared))
}

fn selector_for_static_dom(selector: &str) -> String {
    let bytes = selector.as_bytes();
    let mut result = String::new();
    let (mut start, mut i, mut nested) = (0, 0, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_comment(bytes, i),
            b'[' | b'(' => {
                nested += 1;
                i += 1;
            }
            b']' | b')' => {
                nested = nested.saturating_sub(1);
                i += 1;
            }
            b':' if nested == 0 => {
                let colon = i;
                i += 1;
                let is_pseudo_element = bytes.get(i) == Some(&b':');
                i += usize::from(is_pseudo_element);
                let name = i;
                while bytes.get(i).is_some_and(|b| {
                    b.is_ascii_alphanumeric() || !b.is_ascii() || matches!(b, b'-' | b'_')
                }) {
                    i += 1;
                }
                if !matches!(bytes.get(i), Some(b'(' | b'\\'))
                    && (is_pseudo_element
                        || matches!(
                            selector[name..i].to_ascii_lowercase().as_str(),
                            "hover"
                                | "active"
                                | "focus"
                                | "focus-visible"
                                | "focus-within"
                                | "visited"
                                | "before"
                                | "after"
                                | "first-letter"
                                | "first-line"
                        ))
                {
                    result.push_str(&selector[start..colon]);
                    start = i;
                }
            }
            _ => i += 1,
        }
    }
    result.push_str(&selector[start..]);
    result
}

fn visit_matching_rules(
    css: &str,
    nodes: &[NodeRef<'_>],
    wrappers: &[&str],
    max_rule_bytes: usize,
    visit: &mut impl FnMut(String) -> bool,
) -> bool {
    let wrapper_bytes: usize = wrappers.iter().map(|header| header.len() + 5).sum();
    for block in scan_blocks(css) {
        let source = &css[block.header_start..block.block_end];
        let header = css[block.header_start..block.header_end].trim_end();
        if header.starts_with('@') {
            if wrappers.len() < 16
                && ["@media", "@supports", "@container", "@layer"]
                    .iter()
                    .any(|prefix| {
                        header
                            .get(..prefix.len())
                            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
                            && header[prefix.len()..]
                                .starts_with(|c: char| c.is_whitespace() || c == '(')
                    })
            {
                let mut nested = wrappers.to_vec();
                nested.push(header);
                if !visit_matching_rules(
                    &css[block.body_start..block.body_end],
                    nodes,
                    &nested,
                    max_rule_bytes,
                    visit,
                ) {
                    return false;
                }
            }
            continue;
        }
        if source.len().saturating_add(wrapper_bytes) > max_rule_bytes {
            continue;
        }
        let selector = selector_for_static_dom(header);
        if Matcher::new(&selector)
            .is_ok_and(|selector| nodes.iter().any(|node| node.is_match(&selector)))
        {
            let mut rule = String::with_capacity(source.len() + wrapper_bytes);
            for header in wrappers.iter() {
                rule.push_str(header);
                rule.push_str(" {\n");
            }
            rule.push_str(source);
            for _ in 0..wrappers.len() {
                rule.push_str("\n}");
            }
            if !visit(rule) {
                return false;
            }
        }
    }
    true
}

fn script_static_string(
    expr: &swc_ecma_ast::Expr, constants: &std::collections::BTreeMap<String, String>, depth: usize,
) -> Option<String> {
    use swc_ecma_ast::{BinaryOp, Expr, Lit};
    const MAX_TOKEN_EXPRESSION_BYTES: usize = 1024;
    if depth == 0 { return None; }
    match expr {
        Expr::Lit(Lit::Str(value)) => value.value.as_str()
            .filter(|value| value.len() <= MAX_TOKEN_EXPRESSION_BYTES).map(str::to_owned),
        Expr::Ident(ident) => constants.get(ident.sym.as_ref()).cloned(),
        Expr::Paren(inner) => script_static_string(&inner.expr, constants, depth - 1),
        Expr::Bin(binary) if binary.op == BinaryOp::Add => {
            let mut left = script_static_string(&binary.left, constants, depth - 1)?;
            let right = script_static_string(&binary.right, constants, depth - 1)?;
            if left.len() + right.len() > MAX_TOKEN_EXPRESSION_BYTES { return None; }
            left.push_str(&right);
            Some(left)
        }
        Expr::Tpl(template)=>{
            let mut value=String::new();
            for (i,q) in template.quasis.iter().enumerate(){
                value.push_str(q.cooked.as_ref()?.as_str()?);
                if let Some(expr)=template.exprs.get(i){value.push_str(&script_static_string(expr,constants,depth-1)?);}
                if value.len()>MAX_TOKEN_EXPRESSION_BYTES{return None;}
            }
            Some(value)
        }
        _ => None,
    }
}

fn script_style_dependencies(source: &str, used: &mut HashSet<String>) -> bool {
    use swc_common::{FileName, SourceMap};
    use swc_ecma_ast::{CallExpr, Callee, Expr, Lit, MemberProp, Pat, Stmt, VarDeclKind};
    use swc_ecma_visit::{Visit, VisitWith};

    if !["getPropertyValue", "setProperty", "getPropertyPriority", "removeProperty"]
        .iter().any(|name| source.contains(name))
    {
        return false;
    }

    #[derive(Default)]
    struct Bindings(std::collections::BTreeMap<String, usize>);
    impl Visit for Bindings {
        fn visit_binding_ident(&mut self, binding: &swc_ecma_ast::BindingIdent) {
            *self.0.entry(binding.id.sym.to_string()).or_default() += 1;
        }
    }
    struct Accesses<'a> {
        constants: &'a std::collections::BTreeMap<String, String>,
        used: &'a mut HashSet<String>,
        dynamic: bool,
    }
    impl Visit for Accesses<'_> {
        fn visit_call_expr(&mut self, call: &CallExpr) {
            if let Callee::Expr(callee) = &call.callee
                && let Expr::Member(member) = &**callee
            {
                let method = match &member.prop {
                    MemberProp::Ident(ident) => Some(ident.sym.as_ref()),
                    MemberProp::Computed(prop) => match &*prop.expr {
                        Expr::Lit(Lit::Str(value)) => value.value.as_str(),
                        _ => None,
                    },
                    _ => None,
                };
                if matches!(method, Some("getPropertyValue" | "setProperty" | "getPropertyPriority" | "removeProperty"))
                    && let Some(arg) = call.args.first()
                {
                    match script_static_string(&arg.expr, self.constants, 32) {
                        Some(name) if name.starts_with("--") => { self.used.insert(name); }
                        Some(_) => {}
                        None => self.dynamic = true,
                    }
                }
            }
            if !self.dynamic {
                call.visit_children_with(self);
            }
        }
    }
    let map = SourceMap::default();
    let source = map.new_source_file(FileName::Custom("style-dependencies.js".into()).into(), source.to_owned());
    let mut errors = Vec::new();
    let Ok(program) = swc_ecma_parser::parse_file_as_program(
        &source, swc_ecma_parser::Syntax::Es(Default::default()),
        swc_ecma_ast::EsVersion::latest(), None, &mut errors,
    ) else {
        return true;
    };
    if !errors.is_empty() { return true; }
    let mut bindings = Bindings::default();
    program.visit_with(&mut bindings);
    let mut constants = std::collections::BTreeMap::new();
    let statements: Vec<_> = match &program {
        swc_ecma_ast::Program::Script(script) => script.body.iter().collect(),
        swc_ecma_ast::Program::Module(module) => module.body.iter().filter_map(|item| item.as_stmt()).collect(),
    };
    for stmt in statements {
        if let Stmt::Decl(swc_ecma_ast::Decl::Var(declaration)) = stmt
            && declaration.kind == VarDeclKind::Const
        {
            for binding in &declaration.decls {
                if let Pat::Ident(name) = &binding.name
                    && bindings.0.get(name.id.sym.as_ref()) == Some(&1)
                    && let Some(value) = binding.init.as_deref().and_then(|expr| script_static_string(expr, &constants, 32))
                {
                    constants.insert(name.id.sym.to_string(), value);
                }
            }
        }
    }
    let mut accesses = Accesses { constants: &constants, used, dynamic: false };
    program.visit_with(&mut accesses);
    accesses.dynamic
}

pub(crate) fn document_uses_style_variables(
    code: &PageCode, ids: Option<&std::collections::BTreeSet<Uuid>>, changed: &[String],
) -> bool {
    use crate::css_ast::{css_animation_names, css_variable_references};

    fn script_references(source: &str) -> impl Iterator<Item = &str> {
        source.split(|ch: char| !(ch.is_alphanumeric() || ch == '-' || ch == '_'))
            .filter(|name| name.starts_with("--"))
    }

    let doc = Document::from(code.html.as_str());
    let mut script_tokens = HashSet::new();
    if script_style_dependencies(&code.js, &mut script_tokens)
        || doc.select("script:not([src])").nodes().iter().any(|script| script_style_dependencies(&script.text(), &mut script_tokens))
    {
        return true;
    }
    let mut selected = HashSet::new();
    for node in doc.select("[data-d], [data-desegnos-id]").nodes() {
        if node.attr("data-d").or_else(|| node.attr("data-desegnos-id"))
            .and_then(|id| Uuid::parse_str(&id).ok()).is_some_and(|id| ids.is_some_and(|ids| ids.contains(&id)))
        {
            selected.extend(node.descendants_it().map(|node| node.id));
            let mut ancestor = Some(*node);
            while let Some(node) = ancestor {
                selected.insert(node.id);
                ancestor = node.parent();
            }
        }
    }
    let nodes = if ids.is_some() {
        selected.into_iter().filter_map(|id| doc.tree.get(&id)).filter(NodeRef::is_element).collect()
    } else {
        doc.select("*").nodes().to_vec()
    };
    let mut aliases = std::collections::BTreeMap::<String, Vec<String>>::new();
    let mut used = HashSet::<String>::new();
    let mut animations = HashSet::new();
    let mut unresolved_animation = false;
    let mut stylesheet = crate::authored_geometry::inline_style_css(&code.html).unwrap_or_default();
    stylesheet.push('\n');
    stylesheet.push_str(&code.css);
    let stylesheet = crate::css_ast::CssDocument::parse(&stylesheet);
    let mut declarations = Vec::new();
    for node in &nodes {
        if let Some(inline) = node.attr("style") {
            for decl in crate::css_ast::parse_inline_style_declarations(&inline) {
                declarations.push((*node, decl));
            }
        }
    }
    for rule in &stylesheet.rules {
        for arm in &rule.selectors {
            let selector = Matcher::new(&selector_for_static_dom(&arm.full_selector)).ok();
            for &node in &nodes {
                if (arm.full_selector.trim() == ":root" && node.has_name("html"))
                    || selector.as_ref().is_some_and(|selector| node.is_match(selector))
                {
                    declarations.extend(rule.declarations.iter().cloned().map(|decl| (node, decl)));
                }
            }
        }
    }
    let mut values_by_node = std::collections::HashMap::<_, std::collections::BTreeMap<String, HashSet<String>>>::new();
    for (node, decl) in &declarations {
        if decl.property.starts_with("--") {
            values_by_node.entry(node.id).or_default().entry(decl.property.clone())
                .or_default().insert(decl.value.clone());
            aliases.entry(decl.property.clone()).or_default().extend(css_variable_references(&decl.value));
        }
    }
    for (node, decl) in declarations {
        if decl.property.starts_with("--") { continue; }
        let references = css_variable_references(&decl.value);
        if matches!(decl.property.trim_start_matches("-webkit-"), "animation" | "animation-name") {
            let value = if references.is_empty() {
                decl.value
            } else {
                let mut context = std::collections::BTreeMap::new();
                let mut seen = HashSet::new();
                let mut ancestor = Some(node);
                while let Some(node) = ancestor {
                    if let Some(values) = values_by_node.get(&node.id) {
                        for (name, choices) in values {
                            if seen.insert(name) && choices.len() == 1
                                && let Some(value) = choices.iter().next()
                            {
                                context.insert(name.clone(), value.clone());
                            }
                        }
                    }
                    ancestor = node.parent();
                }
                crate::authored_geometry::resolve_css_vars(&decl.value, &context)
            };
            if let Some(names) = css_animation_names(&decl.property, &value) {
                animations.extend(names);
            } else if !references.is_empty() {
                unresolved_animation = true;
            }
        }
        used.extend(references);
    }
    for (name, declarations) in stylesheet.keyframes {
        if unresolved_animation || animations.contains(&name) {
            for decl in declarations {
                let references = css_variable_references(&decl.value);
                if decl.property.starts_with("--") {
                    aliases.entry(decl.property).or_default().extend(references);
                } else {
                    used.extend(references);
                }
            }
        }
    }
    for node in nodes {
        if let Some((attributes, handlers, dynamic)) = node.query(|node| node.as_element().map(|el| {
            let mut attributes = Vec::new();
            let mut handlers = Vec::new();
            let mut dynamic = false;
            for attr in &el.attrs {
                if attr.name.local.starts_with("on") {
                    dynamic |= script_style_dependencies(attr.value.as_ref(), &mut script_tokens);
                    handlers.extend(script_references(attr.value.as_ref()).map(str::to_owned));
                } else if !attr.name.local.eq("style") && attr.value.contains('(') {
                    attributes.extend(css_variable_references(attr.value.as_ref()));
                }
            }
            (attributes, handlers, dynamic)
        })).flatten() {
            if dynamic { return true; }
            used.extend(attributes);
            used.extend(handlers);
        }
    }
    used.extend(script_tokens);
    used.extend(script_references(&code.js).map(str::to_owned));
    for script in doc.select("script:not([src])").nodes() {
        used.extend(script_references(&script.text()).map(str::to_owned));
    }

    let mut pending: Vec<_> = used.iter().cloned().collect();
    while let Some(name) = pending.pop() {
        if changed.contains(&name) { return true; }
        if let Some(dependencies) = aliases.get(&name) {
            pending.extend(dependencies.iter().filter(|dep| used.insert((*dep).clone())).cloned());
        }
    }
    false
}

#[cfg(test)]
#[test]
fn locked_layer_dependencies_follow_inherited_aliases_and_missing_fallback_tokens() {
    let id = Uuid::new_v4();
    let code = PageCode {
        html: format!(r#"<!doctype html><html><body><section class="scope"><div data-d="{id}"></div></section></body></html>"#),
        css: ":root { --alias: var(--colour-brand); --unused: var(--colour-unused); }
              .scope { color: var(--alias); }
              .scope > div { color: inherit; margin: var(--token-new, 3px); }".into(),
        js: String::new(),
    };
    let ids = std::collections::BTreeSet::from([id]);
    assert!(document_uses_style_variables(&code, Some(&ids), &["--colour-brand".into()]));
    assert!(document_uses_style_variables(&code, Some(&ids), &["--token-new".into()]));
    assert!(!document_uses_style_variables(&code, Some(&ids), &["--colour-unused".into()]));
}

#[cfg(test)]
#[test]
fn token_locks_match_animation_script_and_uppercase_var_dependencies_exactly() {
    let id = Uuid::new_v4();
    let code = PageCode {
        html: format!(r#"<div data-d="{id}" class="moving"></div><div class="outside"></div>"#),
        css: r#"
            :root { --Alias: VAR(--token-colour); }
            .moving { color: var(--Alias); padding: VAR(--token-current-gap);
                      animation: 2s slide, 1s glow; }
            .outside { animation-name: drift; }
            @keyframes slide { to { transform: translateX(var(--token-slide)); } }
            @keyframes glow { to { opacity: var(--token-glow); } }
            @keyframes drift { to { opacity: var(--token-drift); } }
        "#.into(),
        js: r#"getComputedStyle(document.documentElement).getPropertyValue("--token-script-gap");"#.into(),
    };
    let ids = std::collections::BTreeSet::from([id]);
    for selection in [None, Some(&ids)] {
        for token in ["--token-colour", "--token-current-gap", "--token-slide", "--token-glow", "--token-script-gap"] {
            assert!(document_uses_style_variables(&code, selection, &[token.into()]), "{token}");
        }
        for token in ["--token-current", "--token-script", "--token-Slide"] {
            assert!(!document_uses_style_variables(&code, selection, &[token.into()]), "{token}");
        }
    }
    assert!(!document_uses_style_variables(&code, Some(&ids), &["--token-drift".into()]));
    assert!(document_uses_style_variables(&code, None, &["--token-drift".into()]));
}

#[cfg(test)]
#[test]
fn static_animation_aliases_and_dynamic_script_names_are_distinguished() {
    let id = Uuid::new_v4();
    let other = Uuid::new_v4();
    let mut code = PageCode {
        html: format!(r#"<div data-d="{id}" class="moving"></div><div data-d="{other}" class="outside"></div>"#),
        css: r#"
            :root { --motion: slide; }
            .moving { animation-name: var(--motion); }
            .outside { --motion: drift; animation-name: var(--motion); }
            @keyframes slide { to { transform: translateX(var(--token-slide)); } }
            @keyframes drift { to { transform: translateY(var(--token-drift)); } }
        "#.into(),
        js: String::new(),
    };
    let ids = std::collections::BTreeSet::from([id]);
    assert!(document_uses_style_variables(&code, Some(&ids), &["--token-slide".into()]));
    assert!(!document_uses_style_variables(&code, Some(&ids), &["--token-drift".into()]));
    assert!(document_uses_style_variables(&code, None, &["--token-drift".into()]));
    code.js = r#"const name = "script-gap"; const key = "--token-" + name;
                 getComputedStyle(document.documentElement).getPropertyValue(key);"#.into();
    assert!(document_uses_style_variables(&code, Some(&ids), &["--token-script-gap".into()]));
    assert!(!document_uses_style_variables(&code, Some(&ids), &["--token-drift".into()]));
    code.js = r#"getComputedStyle(document.documentElement).getPropertyValue(dynamicName());"#.into();
    assert!(document_uses_style_variables(&code, Some(&ids), &["--token-script-gap".into()]));
}

pub fn visit_focused_css_rules(
    code: &PageCode,
    ids: &[Uuid],
    max_rule_bytes: usize,
    mut visit: impl FnMut(String) -> bool,
) {
    if ids.is_empty() || code.css.is_empty() {
        return;
    }
    let doc = Document::from(code.html.as_str());
    let ids: HashSet<_> = ids.iter().copied().collect();
    let elements = doc.select("[data-d], [data-desegnos-id]");
    let roots = elements
        .nodes()
        .iter()
        .filter(|node| {
            node.attr("data-d")
                .or_else(|| node.attr("data-desegnos-id"))
                .as_deref()
                .and_then(|value| Uuid::parse_str(value).ok())
                .is_some_and(|id| ids.contains(&id))
        })
        .copied()
        .collect::<Vec<_>>();
    if roots.is_empty() {
        return;
    }
    let mut seen = HashSet::new();
    let nodes = roots
        .iter()
        .copied()
        .chain(
            roots
                .iter()
                .flat_map(NodeRef::descendants_it)
                .filter(NodeRef::is_element)
                .take(256),
        )
        .filter(|node| seen.insert(node.id))
        .collect::<Vec<_>>();
    visit_matching_rules(&code.css, &nodes, &[], max_rule_bytes, &mut visit);
}

pub fn changed_layer_css(before: &str, after: &str) -> Vec<Uuid> {
    type Rules<'a> = BTreeMap<Uuid, Vec<(Vec<&'a str>, &'a str, Vec<(String, String)>)>>;

    fn id(selector: &str) -> Option<Uuid> {
        let rest = selector.trim().strip_prefix("[data-d=")
            .or_else(|| selector.trim().strip_prefix("[data-desegnos-id="))?;
        let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let (id, tail) = rest[1..].split_once(quote)?;
        let suffix = tail.strip_prefix(']')?.trim_end();
        if !suffix.is_empty()
            && !(suffix.starts_with(':') && suffix.bytes().all(|c|
                c.is_ascii_alphanumeric() || matches!(c, b':' | b'-' | b'_')))
        {
            return None;
        }
        Uuid::parse_str(id).ok()
    }

    fn walk<'a>(css: &'a str, wrappers: &mut Vec<&'a str>, rules: &mut Rules<'a>) {
        for block in scan_blocks(css) {
            let header = css[block.header_start..block.header_end].trim();
            let body = &css[block.body_start..block.body_end];
            if wrappers.len() < 16 && ["@media", "@supports", "@container", "@layer"]
                .iter().any(|prefix| header.strip_prefix(prefix)
                    .is_some_and(|text| text.starts_with(|c: char| c.is_whitespace() || c == '(')))
            {
                wrappers.push(header);
                walk(body, wrappers, rules);
                wrappers.pop();
            } else {
                for target in header.split(',').filter_map(id) {
                    rules.entry(target).or_default()
                        .push((wrappers.clone(), header, parse_declarations(body)));
                }
            }
        }
    }

    let mut old = Rules::new();
    let mut next = Rules::new();
    walk(before, &mut Vec::new(), &mut old);
    walk(after, &mut Vec::new(), &mut next);
    old.keys().chain(next.keys()).copied()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter().filter(|id| old.get(id) != next.get(id)).collect()
}

pub(crate) fn layer_css_rules_changed(before: &str, after: &str, id: Uuid) -> bool {
    let needle = id.to_string();
    if !before.contains(&needle) && !after.contains(&needle) {
        return false;
    }
    type LayerSignature = Vec<(Vec<String>, String, Vec<(String, String)>)>;
    fn walk(css: &str, needle: &str, wrappers: &mut Vec<String>, out: &mut LayerSignature) {
        for block in scan_blocks(css) {
            let header = normalized_header(css, &block);
            let body = &css[block.body_start..block.body_end];
            if wrappers.len() < 16
                && ["@media", "@supports", "@container", "@layer", "@scope"]
                    .iter()
                    .any(|prefix| {
                        header.strip_prefix(prefix).is_some_and(|text| {
                            text.is_empty() || text.starts_with(|c: char| c.is_whitespace() || c == '(')
                        })
                    })
            {
                let scope_hit = header.starts_with("@scope") && header.contains(needle);
                wrappers.push(header);
                if scope_hit {
                    out.push((wrappers.clone(), "@scope-body".into(), vec![("raw".into(), body.trim().to_owned())]));
                }
                walk(body, needle, wrappers, out);
                wrappers.pop();
            } else if header.contains(needle) {
                out.push((wrappers.clone(), header, parse_declarations(body)));
            }
        }
    }
    let mut old = Vec::new();
    let mut next = Vec::new();
    walk(before, &needle, &mut Vec::new(), &mut old);
    walk(after, &needle, &mut Vec::new(), &mut next);
    old != next || read_managed_css(before, &needle, None) != read_managed_css(after, &needle, None)
}

fn normalized_header(css: &str, block: &CssBlock) -> String {
    let raw = &css[block.header_start..block.header_end];
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn split_selector_state(selector_id: &str) -> (&str, &str) {
    if let Some(key) = selector_id.strip_suffix(HIGH_SPECIFICITY_SUFFIX)
        && !key.is_empty()
    {
        let (base, _) = split_selector_state(key);
        return selector_id.split_at(base.len());
    }
    if let Some((base, _)) = selector_id.split_once(WRAPPED_CONTROL_CHILD_SUFFIX)
        && Uuid::parse_str(base).is_ok()
    {
        return selector_id.split_at(base.len());
    }
    if selector_id.len() > 36
        && selector_id.is_char_boundary(36)
        && Uuid::parse_str(&selector_id[..36]).is_ok()
        && matches!(selector_id.as_bytes()[36], b':' | b'[' | b' ' | b'>')
    {
        return selector_id.split_at(36);
    }
    for suffix in [
        "::before",
        "::after",
        ":focus-visible",
        ":focus-within",
        "[aria-checked=\"true\"]",
        "[aria-disabled=\"true\"]",
        ":hover",
        ":focus",
        ":active",
        ":disabled",
        ":checked",
    ] {
        if let Some(base) = selector_id.strip_suffix(suffix)
            && !base.is_empty()
        {
            return (base, suffix);
        }
    }
    (selector_id, "")
}

pub(crate) fn selector_target_layer_id(selector_id: &str) -> Option<Uuid> {
    let (_, stripped) = split_managed_attr(selector_id.trim());
    let (base, _) = split_selector_state(stripped);
    if let Ok(id) = Uuid::parse_str(base) {
        return Some(id);
    }
    if stripped.len() >= 36
        && stripped.is_char_boundary(36)
        && stripped
            .as_bytes()
            .get(36)
            .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'-')
    {
        return Uuid::parse_str(&stripped[..36]).ok();
    }
    None
}

fn split_managed_attr(selector_id: &str) -> (&'static str, &str) {
    if let Some(rest) = selector_id.strip_prefix("desegnos:") {
        ("data-desegnos-id", rest)
    } else {
        ("data-d", selector_id)
    }
}

fn is_managed_selector(header: &str, selector_id: &str) -> bool {
    let (attr, stripped) = split_managed_attr(selector_id);
    let (base, suffix) = split_selector_state(stripped);
    let target_double = format!("[{attr}=\"{base}\"]{suffix}");
    let target_single = format!("[{attr}='{base}']{suffix}");
    header == target_double || header == target_single
}

fn is_breakpoint_media(header: &str, max_width: u32) -> bool {
    let compact: String = header
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    compact == format!("@media(max-width:{max_width}px)")
}

fn visit_declarations(body: &str, mut visit: impl FnMut(&str, std::ops::Range<usize>)) {
    visit_declaration_chunks(body, |prop, value, _| visit(prop, value));
}

pub(crate) fn visit_declaration_chunks(
    body: &str, mut visit: impl FnMut(&str, std::ops::Range<usize>, std::ops::Range<usize>),
) {
    let bytes = body.as_bytes();
    let mut i = 0;
    let mut start = 0;
    let mut nested = 0usize;
    while i <= bytes.len() {
        if i == bytes.len() || (bytes[i] == b';' && nested == 0) {
            let chunk = strip_leading_comments_and_ws(&body[start..i]);
            if let Some((prop, val)) = chunk.split_once(':') {
                let prop = prop.trim();
                let trimmed = val.trim_start();
                if !prop.is_empty() && !trimmed.is_empty() {
                    let from = i - trimmed.len();
                    let declaration = (i - chunk.len())..(i + 1).min(bytes.len());
                    visit(prop, from..from + trimmed.trim_end().len(), declaration);
                }
            }
            i += 1;
            start = i;
            continue;
        }
        match bytes[i] {
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => i = skip_comment(bytes, i),
            b'(' | b'[' => { nested += 1; i += 1; }
            b')' | b']' => { nested = nested.saturating_sub(1); i += 1; }
            _ => i += 1,
        }
    }
}

pub(crate) fn without_single_literal_inline_hide(style: &str) -> Option<String> {
    let mut display = Vec::new();
    visit_declaration_chunks(style, |name, value, declaration| {
        if name.eq_ignore_ascii_case("display") {
            display.push((value, declaration));
        }
    });
    let [(value, declaration)] = display.as_slice() else { return None };
    let value = style[value.clone()].trim();
    let literal_none = value.eq_ignore_ascii_case("none") || value.split_once('!').is_some_and(|(value, priority)|
        value.trim().eq_ignore_ascii_case("none") && priority.trim().eq_ignore_ascii_case("important"));
    if !literal_none { return None; }
    let mut remaining = style.to_owned();
    remaining.replace_range(declaration.clone(), "");
    Some(remaining)
}

pub(crate) fn parse_declarations(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    visit_declarations(body, |prop, value| out.push((prop.to_owned(), body[value].to_owned())));
    out
}

fn declaration_value(body: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let mut found = None;
    visit_declarations(body, |prop, range| {
        if prop.eq_ignore_ascii_case(name) {
            found = Some(range);
        }
    });
    found
}

fn generated_boundary(css: &str, blocks: &[CssBlock]) -> Option<usize> {
    blocks.iter().position(|b| {
        css[b.header_start..b.header_end].trim_end() == ".desegnos-page"
            && declaration_value(&css[b.body_start..b.body_end], "--desegnos-unit").is_some()
    })
}

pub(crate) fn has_generated_boundary(css: &str) -> bool {
    let blocks = scan_blocks(css);
    generated_boundary(css, &blocks).is_some()
}

fn generated_viewport(css: &str, blocks: &[CssBlock]) -> Option<usize> {
    blocks.iter().position(|b| {
        let body = &css[b.body_start..b.body_end];
        css[b.header_start..b.header_end].trim_end() == ".desegnos-viewport"
            && declaration_value(body, "container-type")
                .is_some_and(|range| &body[range] == "inline-size")
    })
}

fn generated_root(css: &str, blocks: &[CssBlock]) -> Option<usize> {
    let boundary = generated_boundary(css, blocks)?;
    let viewport = generated_viewport(css, &blocks[..boundary])?;
    (viewport + 1..boundary).find(|&index| {
        let b = &blocks[index];
        css[b.header_start..b.header_end].trim_end() == ":root"
            && declaration_value(&css[b.body_start..b.body_end], "color-scheme").is_some()
    })
}

fn shared_token_usage<'a>(
    css: &'a str,
    tokens: &BTreeMap<String, std::ops::Range<usize>>,
) -> (HashSet<&'a str>, HashSet<&'a str>) {
    let name = |s: &'a str| {
        let len = s.bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')).count();
        &s[..len]
    };
    let (mut defined, mut referenced) = (HashSet::new(), HashSet::new());
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_comment(bytes, i),
            b'\\' => i += 2,
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                let property = name(&css[i..]);
                i += property.len();
                if tokens.contains_key(property) && strip_leading_comments_and_ws(&css[i..]).starts_with(':') {
                    defined.insert(property);
                }
            }
            b'v' | b'V' if bytes.get(i..i + 4).is_some_and(|s| s.eq_ignore_ascii_case(b"var(")) => {
                let argument = strip_leading_comments_and_ws(&css[i + 4..]);
                let property = name(argument);
                if tokens.contains_key(property) {
                    referenced.insert(property);
                }
                i += 4;
            }
            _ => i += 1,
        }
    }
    (defined, referenced)
}

#[cfg(test)]
pub(crate) fn refresh_generated_style_tokens(css: &mut String, generated: &str, html: &str, editor_palette: bool) {
    refresh_generated_style_tokens_except(css,generated,html,editor_palette,&BTreeSet::new());
}

pub(crate) fn refresh_generated_style_tokens_except(css:&mut String,generated:&str,html:&str,editor_palette:bool,except:&BTreeSet<String>){
    let generated_blocks = scan_blocks(generated);
    let Some(fresh) = generated_root(generated, &generated_blocks)
        .map(|index| &generated_blocks[index])
    else {
        return;
    };
    let fresh_body = &generated[fresh.body_start..fresh.body_end];
    let mut tokens = BTreeMap::new();
    visit_declarations(fresh_body, |property, range| {
        if !except.contains(property) && (property.starts_with("--colour-")
            || property.starts_with("--text-")
            || property.starts_with("--token-"))
        {
            tokens.insert(property.to_owned(), range);
        }
    });

    let blocks = scan_blocks(css);
    let root = generated_root(css, &blocks).map(|index| &blocks[index]);
    let mut edits = Vec::new();
    let mut changed_text = HashSet::new();
    let text_id = |property: &str, ids: &mut HashSet<String>| {
        if let Some(id) = property.strip_prefix("--text-").and_then(|tail| tail.get(..36)) {
            ids.insert(id.to_owned());
        }
    };
    if let Some(root) = root {
        let body = &css[root.body_start..root.body_end];
        let mut seen = HashSet::new();
        visit_declarations(body, |property, range| {
            if let Some(token) = tokens.get(property)
                && seen.insert(token.start)
                && body[range.clone()] != fresh_body[token.clone()]
            {
                let fresh_value = &fresh_body[token.clone()];
                text_id(property, &mut changed_text);
                edits.push((root.body_start + range.start..root.body_start + range.end, fresh_value));
            }
        });
    }
    let (defined, referenced) = shared_token_usage(css, &tokens);
    let mut inline_references=HashSet::new();
    if html.as_bytes().windows(4).any(|w|w.eq_ignore_ascii_case(b"var(")){
        let document=dom_query::Document::from(html);
        for node in document.select("[style],style").nodes(){
            if let Some(style)=node.attr("style"){
                inline_references.extend(shared_token_usage(&style,&tokens).1.into_iter().map(str::to_owned));
            }
            if node.has_name("style"){
                inline_references.extend(shared_token_usage(&node.text(),&tokens).1.into_iter().map(str::to_owned));
            }
        }
    }
    let mut defaults = String::new();
    let mut token_defaults = String::new();
    for (property, span) in &tokens {
        if property.starts_with("--token-") {
            if !defined.contains(property.as_str()) {
                token_defaults.push_str(property);
                token_defaults.push(':');
                token_defaults.push_str(&fresh_body[span.clone()]);
                token_defaults.push(';');
            }
        } else if (referenced.contains(property.as_str()) || inline_references.contains(property.as_str()) || (editor_palette && property.starts_with("--colour-"))) && !defined.contains(property.as_str()) {
            text_id(property, &mut changed_text);
            defaults.push_str(property);
            defaults.push(':');
            defaults.push_str(&fresh_body[span.clone()]);
            defaults.push(';');
        }
    }
    let font_face = |css: &str, b: &CssBlock| css[b.header_start..b.header_end].trim_end() == "@font-face";
    let face_values = |body: &str| {
        ["font-family", "font-weight", "font-style"]
            .map(|prop| declaration_value(body, prop))
    };
    let existing_faces: Vec<_> = if changed_text.is_empty() {
        Vec::new()
    } else {
        blocks.iter().filter(|b| font_face(css, b)).map(|b| {
            let body = &css[b.body_start..b.body_end];
            face_values(body).map(|value| value.map(|span| &body[span]))
        }).collect()
    };
    let mut faces = String::new();
    if !changed_text.is_empty() {
        for block in generated_blocks.iter().filter(|b| font_face(generated, b)) {
            let body = &generated[block.body_start..block.body_end];
            let values = face_values(body).map(|value| value.map(|span| &body[span]));
            let [Some(family), Some(weight), Some(style)] = values else { continue };
            if existing_faces.contains(&values) {
                continue;
            }
            let matches = changed_text.iter().any(|id| {
                let token = |prop| tokens.get(&format!("--text-{id}-{prop}"))
                    .map(|span| &fresh_body[span.clone()]);
                token("font-family").is_some_and(|list| {
                    list.strip_prefix(family).is_some_and(|rest| rest.starts_with(','))
                }) && token("font-weight") == Some(weight) && token("font-style") == Some(style)
            });
            if matches {
                faces.push_str(&generated[block.header_start..block.block_end]);
                faces.push('\n');
            }
        }
    }
    for (span, value) in edits.into_iter().rev() {
        css.replace_range(span, value);
    }
    if !faces.is_empty() {
        if let Some(root) = root {
            css.insert_str(root.header_start, &faces);
        } else {
            css.push('\n');
            css.push_str(&faces);
        }
    }
    if !defaults.is_empty() {
        css.push_str("\n:where(:root){");
        css.push_str(&defaults);
        css.push_str("}\n");
    }
    if !token_defaults.is_empty() {
        css.push_str("\n:where(:root){");
        css.push_str(&token_defaults);
        css.push_str("}\n");
    }
} 

fn strip_legacy_generated_dark_tokens(css:&mut String){
    let blocks=scan_blocks(css);
    let Some(root)=generated_root(css,&blocks)else{return};
    let Some(block)=blocks.get(root+1)else{return};
    let Some(next)=blocks.get(root+2)else{return};
    let prefix="@media (prefers-color-scheme: dark){:root{";
    let header=&css[next.header_start..next.header_end];
    if !header.starts_with(":where(.desegnos-page [data-desegnos-id])"){return}
    let raw=&css[block.header_start..block.block_end];
    if let Some(body)=raw.strip_prefix(prefix).and_then(|s|s.strip_suffix("}}")){
        let entries=parse_declarations(body);
        if !entries.is_empty()&&entries.iter().all(|(k,v)|
            (k.starts_with("--colour-")||k.starts_with("--token-"))&&!v.contains(['!','{','}']))
            &&entries.iter().map(|(k,v)|format!("{k}:{v};")).collect::<String>()==body{
            css.replace_range(block.header_start..block.block_end,"");
        }
    }
}

pub(crate) fn materialize_colour_modes(css:&mut String,html:&str,styles:&crate::ProjectStyles,fixed:Option<bool>,include_all:bool){
    strip_legacy_generated_dark_tokens(css);
    let keys=colour_mode_keys(styles);
    if keys.is_empty(){return}
    let declarations=keys.iter().map(|key|(key.clone(),0..0)).collect::<BTreeMap<_,_>>();
    let mut used=shared_token_usage(css,&declarations).1.into_iter().map(str::to_owned).collect::<BTreeSet<_>>();
    if html.as_bytes().windows(4).any(|w|w.eq_ignore_ascii_case(b"var(")){
        let doc=Document::from(html);
        for node in doc.select("style,[style],[fill],[stroke],[color],[stop-color],[flood-color],[lighting-color]").nodes(){
            if node.has_name("style"){used.extend(shared_token_usage(&node.text(),&declarations).1.into_iter().map(str::to_owned));}
            for attr in ["style","fill","stroke","color","stop-color","flood-color","lighting-color"]{
                if let Some(v)=node.attr(attr){used.extend(shared_token_usage(&v,&declarations).1.into_iter().map(str::to_owned));}
            }
        }
    }
    let (maps,_)=colour_mode_declarations(styles,Some((&used,include_all)));
    let blocks=scan_blocks(css);
    if let Some(root)=generated_root(css,&blocks).map(|i|&blocks[i]){
        let mut spans=Vec::new();
        visit_declaration_chunks(&css[root.body_start..root.body_end],|prop,value,span|{
            if keys.contains(prop)&&!css[root.body_start+value.start..root.body_start+value.end].to_ascii_lowercase().contains("!important"){spans.push(root.body_start+span.start..root.body_start+span.end)}
        });
        for span in spans.into_iter().rev(){css.replace_range(span,"");}
    }
    let offset=if css.as_bytes().starts_with(&[0xef,0xbb,0xbf]){3}else{0};
    let at=if css[offset..].starts_with("@charset "){css[offset..].find(';').map_or(offset,|n|offset+n+1)}else{offset};
    css.insert_str(at,"@layer desegnos-project-colour-defaults;\n");
    let (light,dark,ordinary)=maps;
    css.push_str("\n@layer desegnos-project-colour-defaults{:root{");
    css.push_str(&ordinary);css.push('}');
    if !light.is_empty()||!dark.is_empty(){
        match fixed{
            Some(dark_mode)=>{css.push_str(":root{");css.push_str(if dark_mode{&dark}else{&light});css.push('}');}
            None=>{css.push_str(":root{");css.push_str(&light);css.push_str("}@media (prefers-color-scheme: dark){:root{");css.push_str(&dark);css.push_str("}}");}
        }
        css.push_str("[data-theme=\"dark\"]{");css.push_str(&dark);
        css.push_str("}[data-theme=\"light\"]{");css.push_str(&light);css.push('}');
    }
    css.push_str("}\n");
}

fn colour_mode_declarations(styles:&crate::ProjectStyles,usage:Option<(&BTreeSet<String>,bool)>)->((String,String,String),BTreeSet<String>){
    let mut light=String::new();let mut dark=String::new();let mut ordinary=String::new();let mut keys=BTreeSet::new();
    for base in &styles.colours{
        let variant=styles.dark_colour_style(base.id);
        for key in [format!("--colour-{}",base.id),format!("--token-{}",crate::web_codegen::token_slug(&base.name))]{
            keys.insert(key.clone());
            if let Some(variant)=variant{
                light.push_str(&format!("{key}:{};",base.value));
                dark.push_str(&format!("{key}:{};",variant.value));
            }else if key.starts_with("--token-")||usage.is_none_or(|(used,include_all)|include_all||used.contains(&key)){
                ordinary.push_str(&format!("{key}:{};",base.value));
            }
        }
    }
    for variant in &styles.tokens.dark_colours{
        if styles.colours.iter().any(|c|styles.dark_colour_style(c.id).is_some_and(|d|d.id==variant.id)){continue}
        let key=format!("--token-{}",crate::web_codegen::token_slug(&variant.name));
        dark.push_str(&format!("{key}:{};",variant.value));
        keys.insert(key);
    }
    ((light,dark,ordinary),keys)
}

fn script_token_context_unsafe(source:&str,property:&str)->bool{
    use swc_common::{FileName,SourceMap};
    use swc_ecma_ast::{AssignOp,AssignTarget,Expr,Lit,MemberProp,Pat,SimpleAssignTarget,Stmt};
    use swc_ecma_visit::{Visit,VisitWith};
    let mentions=|source:&str|source.split(|c:char|!(c.is_alphanumeric()||c=='-'||c=='_')).any(|word|word==property);
    if source.trim().is_empty(){return false;}
    let map=SourceMap::default();
    let file=map.new_source_file(FileName::Custom("colour-detach.js".into()).into(),source.to_owned());
    let mut errors=Vec::new();
    let Ok(program)=swc_ecma_parser::parse_file_as_program(&file,swc_ecma_parser::Syntax::Es(Default::default()),swc_ecma_ast::EsVersion::latest(),None,&mut errors)else{return mentions(source)};
    if !errors.is_empty(){return mentions(source);}
    #[derive(Default)]
    struct Bindings{counts:BTreeMap<String,usize>,lexical:HashSet<String>}
    impl Visit for Bindings{
        fn visit_binding_ident(&mut self,b:&swc_ecma_ast::BindingIdent){*self.counts.entry(b.id.sym.to_string()).or_default()+=1;}
        fn visit_var_decl(&mut self,d:&swc_ecma_ast::VarDecl){
            if matches!(d.kind,swc_ecma_ast::VarDeclKind::Const|swc_ecma_ast::VarDeclKind::Let){
                for var in &d.decls{if let Pat::Ident(id)=&var.name{self.lexical.insert(id.id.sym.to_string());}}
            }
            d.visit_children_with(self);
        }
    }
    struct Constants<'a>{bindings:&'a BTreeMap<String,usize>,values:BTreeMap<String,String>}
    impl Visit for Constants<'_>{
        fn visit_var_decl(&mut self,decl:&swc_ecma_ast::VarDecl){
            if decl.kind==swc_ecma_ast::VarDeclKind::Const{for d in &decl.decls{
                if let Pat::Ident(id)=&d.name&&self.bindings.get(id.id.sym.as_ref())==Some(&1)
                    &&let Some(value)=d.init.as_deref().and_then(|e|script_static_string(e,&self.values,32)){
                    self.values.insert(id.id.sym.to_string(),value);
                }
            }}
            decl.visit_children_with(self);
        }
    }
    let mut bindings=Bindings::default();program.visit_with(&mut bindings);
    let mut constants=Constants{bindings:&bindings.counts,values:BTreeMap::new()};program.visit_with(&mut constants);
    fn member_key(member:&swc_ecma_ast::MemberExpr)->Option<&str>{
        match &member.prop{
            MemberProp::Ident(name)=>Some(name.sym.as_ref()),
            MemberProp::Computed(c)=>c.expr.as_lit()?.as_str()?.value.as_str(),
            _=>None,
        }
    }
    fn global_member(member:&swc_ecma_ast::MemberExpr)->bool{
        member.obj.as_ident().is_some_and(|i|matches!(i.sym.as_ref(),"window"|"globalThis"|"self"))
    }
    #[derive(Default)]
    struct Reads{
        identifiers:BTreeMap<String,usize>,members:BTreeMap<String,usize>,strings:BTreeMap<String,usize>,
        global_names:usize,direct_globals:usize,timer_refs:usize,safe_timer_calls:usize,
        uncertain_global:bool,dynamic_execution:bool,
    }
    impl Visit for Reads{
        fn visit_ident(&mut self,i:&swc_ecma_ast::Ident){
            let name=i.sym.as_ref();
            *self.identifiers.entry(name.to_owned()).or_default()+=1;
            if matches!(name,"window"|"globalThis"|"self"|"top"|"parent"|"frames"){self.global_names+=1;}
            if matches!(name,"eval"|"Function"){self.dynamic_execution=true;}
            if matches!(name,"setTimeout"|"setInterval"){self.timer_refs+=1;}
        }
        fn visit_str(&mut self,s:&swc_ecma_ast::Str){
            if let Some(value)=s.value.as_str(){*self.strings.entry(value.to_owned()).or_default()+=1;}
        }
        fn visit_member_expr(&mut self,m:&swc_ecma_ast::MemberExpr){
            if global_member(m){self.direct_globals+=1;}
            if let Some(name)=member_key(m){
                *self.members.entry(name.to_owned()).or_default()+=1;
                if matches!(name,"defaultView"|"parentWindow"){self.uncertain_global=true;}
                if matches!(name,"eval"|"Function"|"constructor"){self.dynamic_execution=true;}
                if matches!(name,"setTimeout"|"setInterval"){self.timer_refs+=1;}
            }else if matches!(m.prop,MemberProp::Computed(_)){self.uncertain_global=true;}
            m.visit_children_with(self);
        }
        fn visit_call_expr(&mut self,c:&swc_ecma_ast::CallExpr){
            use swc_ecma_ast::Callee;
            if matches!(&c.callee,Callee::Import(_)){self.dynamic_execution=true;}
            if let Callee::Expr(e)=&c.callee{
                let name=match &**e{
                    Expr::Ident(i)=>Some(i.sym.as_ref()),
                    Expr::Member(m)=>{
                        let name=member_key(m);
                        if name.is_none()&&matches!(m.prop,MemberProp::Computed(_)){self.dynamic_execution=true;}
                        name
                    },
                    _=>None,
                };
                if name.is_some_and(|n|matches!(n,"setTimeout"|"setInterval")){
                    if c.args.first().is_some_and(|arg|matches!(&*arg.expr,Expr::Arrow(_)|Expr::Fn(_))){
                        self.safe_timer_calls+=1;
                    }else{self.dynamic_execution=true;}
                }
            }
            c.visit_children_with(self);
        }
        fn visit_module_decl(&mut self,d:&swc_ecma_ast::ModuleDecl){
            self.dynamic_execution=true;
            d.visit_children_with(self);
        }
    }
    impl Reads{
        fn can_prove_global_storage(&self)->bool{!self.dynamic_execution&&!self.uncertain_global&&self.global_names==self.direct_globals}
        fn count(&self,name:&str)->usize{self.identifiers.get(name).copied().unwrap_or(0)}
        fn member_count(&self,name:&str)->usize{self.members.get(name).copied().unwrap_or(0)}
        fn string_count(&self,name:&str)->usize{self.strings.get(name).copied().unwrap_or(0)}
    }
    let mut reads=Reads::default();program.visit_with(&mut reads);
    reads.dynamic_execution|=reads.timer_refs>reads.safe_timer_calls;
    struct Mentions<'a>{
        property:&'a str,found:bool,constants:&'a BTreeMap<String,String>,
        bindings:&'a Bindings,reads:&'a Reads,
    }
    impl Mentions<'_>{fn check(&mut self,text:&str){self.found|=text.split(|c:char|!(c.is_alphanumeric()||c=='-'||c=='_')).any(|w|w==self.property);}}
    impl Visit for Mentions<'_>{
        fn visit_var_declarator(&mut self,d:&swc_ecma_ast::VarDeclarator){
            if let Pat::Ident(id)=&d.name{
                let name=id.id.sym.as_ref();
                let storage=self.bindings.lexical.contains(name)&&!self.reads.dynamic_execution
                    ||self.reads.can_prove_global_storage()&&self.reads.member_count(name)==0&&self.reads.string_count(name)==0;
                if storage&&self.bindings.counts.get(name)==Some(&1)
                    &&self.reads.count(name)==1
                    &&d.init.as_deref().and_then(|e|script_static_string(e,self.constants,32)).is_some(){
                    return;
                }
            }
            d.visit_children_with(self);
        }
        fn visit_assign_expr(&mut self,a:&swc_ecma_ast::AssignExpr){
            if a.op==AssignOp::Assign&&self.reads.can_prove_global_storage()
                &&let AssignTarget::Simple(SimpleAssignTarget::Member(member))=&a.left
                &&global_member(member)&&let Some(name)=member_key(member)
                &&self.reads.member_count(name)==1&&self.reads.count(name)==0
                &&self.reads.string_count(name)==usize::from(matches!(member.prop,MemberProp::Computed(_)))
                &&script_static_string(&a.right,self.constants,32).is_some(){
                return;
            }
            a.visit_children_with(self);
        }
        fn visit_expr(&mut self,e:&Expr){
            if !self.found&&let Some(value)=script_static_string(e,self.constants,32){self.check(&value);}
            if !self.found{e.visit_children_with(self);}
        }
        fn visit_str(&mut self,s:&swc_ecma_ast::Str){if let Some(v)=s.value.as_str(){self.check(v);}}
        fn visit_tpl_element(&mut self,e:&swc_ecma_ast::TplElement){self.check(e.raw.as_ref());}
        fn visit_regex(&mut self,r:&swc_ecma_ast::Regex){self.check(r.exp.as_ref());}
    }
    let mut m=Mentions{property,found:false,constants:&constants.values,bindings:&bindings,reads:&reads};program.visit_with(&mut m);
    if !m.found{return false;}
    let primitive=|e:&Expr|matches!(e,Expr::Lit(Lit::Str(_)|Lit::Num(_)|Lit::Bool(_)|Lit::Null(_)));
    let inert=|s:&Stmt|match s{
        Stmt::Empty(_)=>true,
        Stmt::Decl(swc_ecma_ast::Decl::Var(v))=>v.decls.iter().all(|d|matches!(&d.name,Pat::Ident(_))&&d.init.as_deref().is_none_or(&primitive)),
        Stmt::Expr(s)=>match &*s.expr{
            Expr::Lit(Lit::Str(_))=>true,
            Expr::Assign(a) if a.op==AssignOp::Assign&&primitive(&a.right)=>{
                let AssignTarget::Simple(SimpleAssignTarget::Member(member))=&a.left else{return false};
                member.obj.as_ident().is_some_and(|id|matches!(id.sym.as_ref(),"window"|"globalThis"))
                    &&match &member.prop{MemberProp::Ident(_)=>true,MemberProp::Computed(c)=>matches!(&*c.expr,Expr::Lit(Lit::Str(_))),_=>false}
            }
            _=>false,
        },
        _=>false,
    };
    !match &program{
        swc_ecma_ast::Program::Script(s)=>s.body.iter().all(&inert),
        swc_ecma_ast::Program::Module(m)=>m.body.iter().all(|i|i.as_stmt().is_some_and(&inert)),
    }
}


fn script_execution_is_closed(source:&str)->bool{
    script_execution_is_closed_for(source,false)
}
fn script_execution_is_closed_for(source:&str,cleanup:bool)->bool{
    use swc_common::{FileName,SourceMap};
    use swc_ecma_ast::{AssignOp,AssignTarget,Callee,Expr,Lit,MemberProp,SimpleAssignTarget};
    use swc_ecma_visit::{Visit,VisitWith};
    if source.trim().is_empty(){return true;}
    let map=SourceMap::default();
    let file=map.new_source_file(FileName::Custom("colour-source-proof.js".into()).into(),source.to_owned());
    let mut errors=Vec::new();
    let Ok(program)=swc_ecma_parser::parse_file_as_program(&file,swc_ecma_parser::Syntax::Es(Default::default()),swc_ecma_ast::EsVersion::latest(),None,&mut errors)else{return false};
    if !errors.is_empty(){return false;}
    fn key(m:&swc_ecma_ast::MemberExpr)->Option<&str>{
        match &m.prop{
            MemberProp::Ident(i)=>Some(i.sym.as_ref()),
            MemberProp::Computed(c)=>c.expr.as_lit()?.as_str()?.value.as_str(),
            _=>None,
        }
    }
    fn name(e:&Expr)->Option<&str>{e.as_ident().map(|i|i.sym.as_ref())}
    fn literal(e:&Expr)->bool{
        matches!(e,Expr::Lit(Lit::Str(_)|Lit::Num(_)|Lit::Bool(_)|Lit::Null(_)))
            ||script_static_string(e,&BTreeMap::new(),32).is_some()
    }
    fn document_element(e:&Expr)->bool{
        match e{
            Expr::This(_)=>true,
            Expr::Member(m)=>name(&m.obj)==Some("document")&&matches!(key(m),Some("body"|"documentElement"|"activeElement")),
            Expr::Call(c)=>matches!(&c.callee,Callee::Expr(e) if matches!(&**e,Expr::Member(m)
                if name(&m.obj)==Some("document")&&matches!(key(m),Some("querySelector"|"getElementById")))),
            _=>false,
        }
    }
    fn callback(e:&Expr)->bool{matches!(e,Expr::Fn(_)|Expr::Arrow(_))}
    fn style_read(e:&Expr)->bool{
        matches!(e,Expr::Call(c) if style_read_call(c))
    }
    fn style_read_call(c:&swc_ecma_ast::CallExpr)->bool{
        if let Callee::Expr(f)=&c.callee&&let Expr::Member(m)=&**f{
            if key(m)==Some("trim")&&c.args.is_empty(){return style_read(&m.obj);}
            return matches!(key(m),Some("getPropertyValue"|"getPropertyPriority"))
                &&matches!(&*m.obj,Expr::Call(rec) if matches!(&rec.callee,Callee::Expr(f) if name(f)==Some("getComputedStyle")))
                &&matches!(c.args.as_slice(),[arg] if arg.spread.is_none()&&literal(&arg.expr));
        }
        false
    }
    fn static_event_dataset_callback(e:&Expr)->bool{
        use swc_ecma_ast::{ArrowFunctionBody,Pat,Stmt};
        let Expr::Arrow(arrow)=e else{return false};
        let [Pat::Ident(param)]=arrow.params.as_slice() else{return false};
        let expr=match &*arrow.body{
            ArrowFunctionBody::Expr(expr)=>&**expr,
            ArrowFunctionBody::FunctionBody(block)=>match block.stmts.as_slice(){
                [Stmt::Expr(expr)]=>&*expr.expr,_=>return false,
            }
        };
        let Expr::Assign(assign)=expr else{return false};
        let AssignTarget::Simple(SimpleAssignTarget::Member(target))=&assign.left else{return false};
        let Expr::Member(dataset)=&*target.obj else{return false};
        let Expr::Member(current)=&*dataset.obj else{return false};
        assign.op==AssignOp::Assign && literal(&assign.right) && key(target).is_some()
            && key(dataset)==Some("dataset") && key(current)==Some("currentTarget")
            && name(&current.obj)==Some(param.id.sym.as_ref())
    }
    #[derive(Default)]
    struct Locals{lexical:BTreeSet<String>}
    impl Visit for Locals{
        fn visit_var_decl(&mut self,d:&swc_ecma_ast::VarDecl){
            if matches!(d.kind,swc_ecma_ast::VarDeclKind::Const|swc_ecma_ast::VarDeclKind::Let){
                for var in &d.decls{if let swc_ecma_ast::Pat::Ident(id)=&var.name{self.lexical.insert(id.id.sym.to_string());}}
            }
            d.visit_children_with(self);
        }
    }
    struct Proof<'a>{opaque:bool,locals:&'a Locals,cleanup:bool}
    impl Visit for Proof<'_>{
        fn visit_module_decl(&mut self,_:&swc_ecma_ast::ModuleDecl){self.opaque=true;}
        fn visit_with_stmt(&mut self,_:&swc_ecma_ast::WithStmt){self.opaque=true;}
        fn visit_class(&mut self,_:&swc_ecma_ast::Class){self.opaque=true;}
        fn visit_getter_prop(&mut self,_:&swc_ecma_ast::GetterProp){self.opaque=true;}
        fn visit_setter_prop(&mut self,_:&swc_ecma_ast::SetterProp){self.opaque=true;}
        fn visit_new_expr(&mut self,_:&swc_ecma_ast::NewExpr){self.opaque=true;}
        fn visit_tagged_tpl(&mut self,_:&swc_ecma_ast::TaggedTpl){self.opaque=true;}
        fn visit_opt_chain_expr(&mut self,chain:&swc_ecma_ast::OptChainExpr){
            fn event_member(expr:&Expr)->Option<&swc_ecma_ast::MemberExpr>{
                match expr{
                    Expr::Member(m)=>Some(m),
                    Expr::OptChain(chain)=>match &*chain.base{
                        swc_ecma_ast::OptChainBase::Member(m)=>Some(m),_=>None,
                    },
                    _=>None,
                }
            }
            if self.cleanup && let swc_ecma_ast::OptChainBase::Call(call)=&*chain.base
                && let Some(m)=event_member(&call.callee)
                && document_element(&m.obj) && key(m)==Some("addEventListener")
                && call.args.len()==2 && call.args.iter().all(|arg|arg.spread.is_none())
                && literal(&call.args[0].expr) && static_event_dataset_callback(&call.args[1].expr) {
                m.obj.visit_with(self); return;
            }
            self.opaque=true;
        }
        fn visit_call_expr(&mut self,c:&swc_ecma_ast::CallExpr){
            if c.args.iter().any(|a|a.spread.is_some()){self.opaque=true;return;}
            let args=c.args.iter().map(|a|&*a.expr).collect::<Vec<_>>();
            let allowed=match &c.callee{
                Callee::Expr(e)=>match &**e{
                    Expr::Ident(i) if matches!(i.sym.as_ref(),"setTimeout"|"setInterval")=>
                        matches!(args.as_slice(),[f] if callback(f))||matches!(args.as_slice(),[f,t] if callback(f)&&literal(t)),
                    Expr::Ident(i) if i.sym.as_ref()=="getComputedStyle"=>
                        matches!(args.as_slice(),[e] if document_element(e)),
                    Expr::Member(m)=>{
                        let receiver=name(&m.obj);
                        match key(m){
                            Some("querySelector"|"getElementById") if receiver==Some("document")=>
                                matches!(args.as_slice(),[a] if literal(a)),
                            Some("add"|"remove"|"toggle"|"replace") if self.cleanup && matches!(&*m.obj,Expr::Member(owner) if key(owner)==Some("classList")&&document_element(&owner.obj))=>
                                !args.is_empty()&&args.iter().all(|a|literal(a)),
                            Some("addEventListener") if receiver==Some("document")||receiver==Some("window")||document_element(&m.obj)=>
                                matches!(args.as_slice(),[a,b] if literal(a)&&callback(b)),
                            Some("setTimeout"|"setInterval") if matches!(receiver,Some("window"|"globalThis"|"self"))=>
                                matches!(args.as_slice(),[f] if callback(f))||matches!(args.as_slice(),[f,t] if callback(f)&&literal(t)),
                            Some("log"|"info"|"warn"|"error"|"debug") if receiver==Some("console")=>args.iter().all(|a|literal(a)),
                            Some("getPropertyValue"|"getPropertyPriority"|"trim")=>style_read_call(c),
                            Some("toggleAttribute"|"removeAttribute") if document_element(&m.obj)=>
                                matches!(args.as_slice(),[a] if matches!(a.as_lit().and_then(Lit::as_str).and_then(|s|s.value.as_str()),Some("hidden"|"disabled"|"open"))),
                            Some("setAttribute") if document_element(&m.obj)=>
                                matches!(args.as_slice(),[a,b] if matches!(a.as_lit().and_then(Lit::as_str).and_then(|s|s.value.as_str()),Some("hidden"|"disabled"|"open"|"class"|"title"|"style"))&&literal(b)),
                            _=>false,
                        }
                    }
                    _=>false,
                },
                _=>false,
            };
            self.opaque|=!allowed;
            if allowed{c.visit_children_with(self);}
        }
        fn visit_assign_expr(&mut self,a:&swc_ecma_ast::AssignExpr){
            let allowed=a.op==AssignOp::Assign&&match &a.left{
                AssignTarget::Simple(SimpleAssignTarget::Ident(id))=>self.locals.lexical.contains(id.id.sym.as_ref())&&literal(&a.right),
                AssignTarget::Simple(SimpleAssignTarget::Member(m))=>{
                    if matches!(name(&m.obj),Some("window"|"globalThis"|"self")){
                        key(m).is_some_and(|k|!matches!(k,"location"|"document"|"window"|"self"|"globalThis"|"top"|"parent"|"frames"|"eval"|"Function"|"setTimeout"|"setInterval"|"getComputedStyle"))&&literal(&a.right)
                    }else if document_element(&m.obj){
                        key(m).is_some_and(|k|matches!(k,"textContent"|"innerText"|"className"|"id"|"title"|"hidden"|"disabled"|"value"|"checked")&&literal(&a.right)
                            ||k.starts_with("on")&&callback(&a.right))
                    }else if let Expr::Member(owner)=&*m.obj{
                        document_element(&owner.obj)&&matches!(key(owner),Some("style"|"dataset"))&&key(m).is_some()&&(literal(&a.right)||style_read(&a.right))
                    }else{false}
                }
                _=>false,
            };
            self.opaque|=!allowed;
            if allowed{a.visit_children_with(self);}
        }
        fn visit_member_expr(&mut self,m:&swc_ecma_ast::MemberExpr){
            if key(m).is_none(){self.opaque=true;}
            m.visit_children_with(self);
        }
    }
    let mut locals=Locals::default();program.visit_with(&mut locals);
    let mut proof=Proof{opaque:false,locals:&locals,cleanup};
    program.visit_with(&mut proof);!proof.opaque
}

#[derive(Default)]
struct PaletteScripts {
    scripts: Vec<String>,
    handlers: Vec<String>,
    opaque: bool,
}
impl PaletteScripts {
    fn present(&self) -> bool {
        self.opaque || !self.scripts.is_empty() || !self.handlers.is_empty()
    }
}

fn normalized_script_url(raw: &str) -> String {
    raw.trim_matches(|c:char|c.is_ascii_control()||c==' ')
        .chars().filter(|c|!matches!(c,'\r'|'\n'|'\t')).collect()
}
fn percent_decode_script(raw:&str)->Option<Vec<u8>> {
    let mut out=Vec::with_capacity(raw.len());
    let bytes=raw.as_bytes();let mut i=0;
    while i<bytes.len(){
        if bytes[i]==b'%'{
            let h=bytes.get(i+1).copied().map(char::from)?.to_digit(16)?;
            let l=bytes.get(i+2).copied().map(char::from)?.to_digit(16)?;
            out.push((h*16+l) as u8);i+=3;
        }else{out.push(bytes[i]);i+=1;}
    }
    Some(out)
}
fn data_script_source(url:&str)->Option<String>{
    use base64::Engine;
    let (scheme,body)=url.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("data"){return None;}
    let (header,payload)=body.split('#').next()?.split_once(',')?;
    if header.split(';').filter_map(|v|v.split_once('=')).any(|(k,v)|
        k.trim().eq_ignore_ascii_case("charset")&&!matches!(v.trim().trim_matches('"').to_ascii_lowercase().as_str(),"utf-8"|"utf8"|"us-ascii"|"ascii")){
        return None;
    }
    let mut bytes=percent_decode_script(payload)?;
    if header.rsplit(';').next().is_some_and(|p|p.trim().eq_ignore_ascii_case("base64")){
        bytes.retain(|b|!b.is_ascii_whitespace());
        bytes=base64::engine::general_purpose::STANDARD.decode(&bytes)
            .or_else(|_|base64::engine::general_purpose::STANDARD_NO_PAD.decode(&bytes)).ok()?;
    }
    String::from_utf8(bytes).ok()
}
fn javascript_url_source(url:&str)->Option<Option<String>>{
    let (scheme,script)=url.split_once(':')?;
    scheme.eq_ignore_ascii_case("javascript").then(||percent_decode_script(script).and_then(|b|String::from_utf8(b).ok()))
}
fn javascript_url_non_document_result(source:&str)->bool{
    use swc_common::{FileName,SourceMap};
    use swc_ecma_ast::{Expr,Stmt,UnaryOp};
    if source.trim().is_empty(){return true;}
    let map=SourceMap::default();
    let file=map.new_source_file(FileName::Custom("palette-navigation.js".into()).into(),source.to_owned());
    let mut errors=Vec::new();
    let Ok(script)=swc_ecma_parser::parse_file_as_script(&file,swc_ecma_parser::Syntax::Es(Default::default()),swc_ecma_ast::EsVersion::latest(),None,&mut errors)else{return false};
    if !errors.is_empty(){return false;}
    let last=script.body.iter().rev().find(|s|!matches!(s,Stmt::Empty(_)));
    matches!(last,Some(Stmt::Expr(s)) if matches!(&*s.expr,Expr::Unary(u) if u.op==UnaryOp::Void))
}
fn executable_js_script(node:&NodeRef<'_>)->bool{
    let Some(raw)=node.attr("type")else{return true};
    let essence=raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    matches!(essence.as_str(),""|"module"|"text/javascript"|"application/javascript"
        |"application/ecmascript"|"text/ecmascript"|"application/x-ecmascript"
        |"application/x-javascript"|"text/javascript1.0"|"text/javascript1.1"
        |"text/javascript1.2"|"text/javascript1.3"|"text/javascript1.4"|"text/javascript1.5"
        |"text/jscript"|"text/livescript"|"text/x-ecmascript"|"text/x-javascript")
}
impl PaletteScripts {
    fn add_source_url(&mut self,raw:&str) {
        let url=normalized_script_url(raw);
        match data_script_source(&url){
            Some(source)=>self.scripts.push(source),
            None=>self.opaque=true,
        }
    }
    fn inspect(&mut self,doc:&Document,depth:u8) {
        if depth==0{self.opaque=true;return;}
        let mut pending=vec![doc.root()];
        while let Some(node)=pending.pop(){
            pending.extend(node.children_it(false));
            if let Some(Some(template))=node.query(|n|n.as_element().and_then(|el|el.template_contents)){
                pending.push(NodeRef::new(template,node.tree));
            }
            let name=node.node_name();
            let name=name.as_deref().unwrap_or("");
            let attrs=node.attrs();
            if name=="script"&&executable_js_script(&node){
                let sources=attrs.iter().filter(|a|matches!(a.name.local.as_ref(),"src"|"href"|"xlink:href")).collect::<Vec<_>>();
                if sources.is_empty(){self.scripts.push(node.text().to_string());}
                else{for source in sources{self.add_source_url(&source.value);}}
            }
            for attr in &attrs{
                let key=attr.name.local.as_ref();
                if key.starts_with("on")&&!attr.value.trim().is_empty(){
                    self.handlers.push(attr.value.to_string());
                }else if matches!((name,key),
                    ("a"|"area","href"|"xlink:href")|("form","action")|("button"|"input","formaction")
                    |("iframe"|"frame","src")|("object","data")|("embed","src")){

                    let url=normalized_script_url(&attr.value);
                    if let Some(decoded)=javascript_url_source(&url){
                        if let Some(source)=decoded{
                            self.opaque|=!javascript_url_non_document_result(&source);
                            self.handlers.push(source);
                        }else{self.opaque=true;}
                    }
                }
            }
            if matches!(name,"iframe"|"frame"){
                let scripts_allowed=node.attr("sandbox").is_none_or(|s|s.split_ascii_whitespace().any(|p|p.eq_ignore_ascii_case("allow-scripts")));
                if scripts_allowed{
                    if let Some(html)=node.attr("srcdoc"){
                        let mut child=PaletteScripts::default();
                        child.inspect(&Document::from(html.as_ref()),depth-1);
                        self.opaque|=child.present();
                    }else if node.attr("src").is_some_and(|s|!s.trim().is_empty()&&!s.trim().eq_ignore_ascii_case("about:blank")) {
                        self.opaque=true;
                    }else if node.has_attr("data-desegnos-embed-src")&&!node.has_attr("data-desegnos-embed-page"){
                        self.opaque=true;
                    }
                }
            }
            if name=="object"&&node.has_attr("data")||name=="embed"&&node.has_attr("src"){
                self.opaque=true;
            }
            if matches!(name,"animate"|"set")&&node.attr("attributeName").is_some_and(|a|
                matches!(a.to_ascii_lowercase().as_str(),"href"|"xlink:href"|"src"|"action"|"formaction")){
                self.opaque=true;
            }
        }
    }
}

pub(crate) fn html_has_palette_script(html:&str)->bool{
    let mut scripts=PaletteScripts::default();
    scripts.inspect(&Document::from(html),16);
    scripts.present()
}

pub(crate) fn cleanup_script_references(html:&str,js:&str)->Option<String>{
    use swc_common::{SourceMap,FileName};
    use swc_ecma_visit::{Visit,VisitWith};
    struct References(String);
    impl Visit for References {
        fn visit_expr(&mut self,expr:&swc_ecma_ast::Expr){
            if let Some(value)=script_static_string(expr,&BTreeMap::new(),32){
                self.0.push(' ');self.0.push_str(&value);
            }
            expr.visit_children_with(self);
        }
        fn visit_ident(&mut self,ident:&swc_ecma_ast::Ident){
            self.0.push(' '); self.0.push_str(ident.sym.as_ref());
        }
        fn visit_ident_name(&mut self,ident:&swc_ecma_ast::IdentName){
            self.0.push(' '); self.0.push_str(ident.sym.as_ref());
        }
    }
    let mut inventory=PaletteScripts::default();
    inventory.inspect(&Document::from(html),16);
    if inventory.opaque{return None;}
    inventory.scripts.push(js.to_owned());
    inventory.scripts.extend(inventory.handlers.into_iter().map(|s|format!("function __cleanup_handler(event){{{s}\n}}")));
    let mut references=References(String::new());
    let map=SourceMap::default();
    for source in inventory.scripts{
        if !script_execution_is_closed_for(&source,true){return None;}
        let file=map.new_source_file(FileName::Custom("cleanup.js".into()).into(),source.clone());
        let mut errors=Vec::new();
        let program=swc_ecma_parser::parse_file_as_program(&file,swc_ecma_parser::Syntax::Es(Default::default()),swc_ecma_ast::EsVersion::latest(),None,&mut errors).ok()?;
        if !errors.is_empty(){return None;}
        references.0.push(' ');references.0.push_str(&source);
        program.visit_with(&mut references);
    }
    Some(references.0)
}

#[derive(Default)]
pub(crate) struct ColourDeleteUsage{
    pub alias:bool,
    pub paint:bool,
    pub pinned_tint:bool,
    pub script:bool,
    pub unverified_script:bool,
    pub contextual:bool,
}
impl ColourDeleteUsage{
    pub fn used(&self)->bool{self.paint||self.pinned_tint||self.script}
}

pub(crate) fn document_colour_delete_usage(code:&PageCode,id:Uuid,alias:&str,themed:bool)->ColourDeleteUsage{
    use crate::css_ast::{CssDocument,css_variable_references,parse_inline_style_declarations};
    let property=format!("--colour-{id}");
    let doc=Document::from(code.html.as_str());
    let mut usage=ColourDeleteUsage::default();
    let mut css=code.css.clone();
    strip_legacy_generated_dark_tokens(&mut css);
    let blocks=scan_blocks(&css);
    if let Some(root)=generated_root(&css,&blocks).map(|i|&blocks[i]){
        let mut spans=Vec::new();
        visit_declaration_chunks(&css[root.body_start..root.body_end],|prop,value,span|{
            if prop==property&&!css[root.body_start+value.start..root.body_start+value.end].to_ascii_lowercase().contains("!important"){spans.push(root.body_start+span.start..root.body_start+span.end)}
        });
        for span in spans.into_iter().rev(){css.replace_range(span,"");}
    }
    {
        let mut references=HashSet::new();
        let mut context=false;
        let keys=BTreeMap::from([(property.clone(),0..0),(alias.to_owned(),0..0)]);
        let mut inspect_css_tokens=|s:&str|{
            let (defined,used)=shared_token_usage(s,&keys);
            context|=defined.contains(property.as_str());
            references.extend(used.into_iter().map(str::to_owned));
        };
        inspect_css_tokens(&css);
        for node in doc.select("style").nodes(){inspect_css_tokens(&node.text());}
        for node in doc.select("[style]").nodes(){if let Some(value)=node.attr("style"){inspect_css_tokens(&value);}}
        let mut inspect=|d:&crate::css_ast::CssDeclaration|{
            context|=d.property==property;
            references.extend(css_variable_references(&d.value));
        };
        let mut sheet=|s:&str|{
            let parsed=CssDocument::parse(s);
            for r in &parsed.rules{for d in &r.declarations{inspect(d);}}
            for ds in parsed.keyframes.values(){for d in ds{inspect(d);}}
        };
        sheet(&css);
        for node in doc.select("style").nodes(){sheet(&node.text());}
        for node in doc.select("[style]").nodes(){if let Some(value)=node.attr("style"){
            for d in parse_inline_style_declarations(&value){inspect(&d);}
        }}
        for attr in ["fill","stroke","color","stop-color","flood-color","lighting-color","data-d-inactive-tint"]{
            for node in doc.select(&format!("[{attr}]")).nodes(){if let Some(value)=node.attr(attr){
                let raw=if attr=="data-d-inactive-tint"{value.split('|').next().unwrap_or("")}else{value.as_ref()};
                references.extend(css_variable_references(raw));
            }}
        }
        usage.alias=references.contains(alias);
        usage.paint=references.contains(&property);
        usage.contextual=context||(themed&&!doc.select("[data-theme]").nodes().is_empty());
    }
    usage.pinned_tint=doc.select("svg[data-desegnos-tint-defs] filter[data-desegnos-pinned-tint]").nodes().iter().any(|n|
        n.attr("id").and_then(|raw|raw.strip_prefix("desegnos-tint-pin-").and_then(|tail|tail.rsplit_once('-'))
            .map(|(owner,bits)|(owner.to_owned(),bits.to_owned())))
            .is_some_and(|(owner,bits)|Uuid::parse_str(&owner).ok()==Some(id)&&u64::from_str_radix(&bits,16).is_ok()));
    let mut used=HashSet::new();
    let mut inventory=PaletteScripts::default();
    inventory.inspect(&doc,16);
    inventory.scripts.insert(0,code.js.clone());
    let executable=inventory.handlers.iter().enumerate().map(|(i,s)|format!("function __desegnos_handler_{i}(event){{{s}\n}}")).collect::<Vec<_>>().join(";\n");
    let source=format!("{};\n{executable}",inventory.scripts.join(";\n"));
    let dynamic=script_style_dependencies(&source,&mut used);
    usage.script=dynamic||used.contains(&property)||script_token_context_unsafe(&source,&property);
    usage.alias|=dynamic||used.contains(alias)||script_token_context_unsafe(&source,alias);
    usage.unverified_script=inventory.opaque||(!usage.script&&!usage.alias&&!script_execution_is_closed(&source));
    usage
}

pub(crate) fn colour_mode_keys(styles:&crate::ProjectStyles)->BTreeSet<String>{colour_mode_declarations(styles,None).1}

fn set_declaration(css: &mut String, block: &mut CssBlock, name: &str, value: &str) {
    let body = &css[block.body_start..block.body_end];
    let old_end = block.body_end;
    let old_len = css.len();
    if let Some(range) = declaration_value(body, name) {
        css.replace_range(block.body_start + range.start..block.body_start + range.end, value);
    } else {
        let separator = if body.trim_end().ends_with(';') { "" } else { ";" };
        css.insert_str(block.body_end, &format!("{separator}{name}:{value};"));
    }
    block.body_end = css.len() - (old_len - old_end);
}

pub(crate) fn resize_generated_boundary(
    code: &mut PageCode,
    width: Option<u32>,
    height: Option<f64>,
    kind: Option<crate::BoundaryKind>,
) {
    let css = &mut code.css;
    let mut blocks = scan_blocks(css);
    let Some(boundary) = generated_boundary(css, &blocks) else {
        return;
    };
    let viewport = width.and_then(|_| generated_viewport(css, &blocks[..boundary]));
    let rule = &mut blocks[boundary];
    if let Some(width) = width {
        set_declaration(css, rule, "--desegnos-unit", &crate::web_codegen::boundary_unit(width));
    }
    if let Some(height) = height {
        set_declaration(css, rule, "height", &crate::web_codegen::length(height));
    }
    if let Some(kind) = kind {
        let overflow = if kind == crate::BoundaryKind::Screen { "auto" } else { "visible" };
        set_declaration(css, rule, "overflow", overflow);
    }
    if let (Some(viewport), Some(width)) = (viewport, width) {
        set_declaration(css, &mut blocks[viewport], "max-width", &format!("{width}px"));
    }
}

pub(crate) fn set_generated_appearance(code: &mut PageCode, scheme: &str) {
    let css = &mut code.css;
    let mut blocks = scan_blocks(css);
    let Some(boundary) = generated_boundary(css, &blocks) else {
        return;
    };
    let Some(root) = generated_root(css, &blocks) else {
        return;
    };
    let body = &css[blocks[root].body_start..blocks[root].body_end];
    let scheme_range = declaration_value(body, "color-scheme").expect("generator root has scheme");
    let was_dark = match &body[scheme_range] {
        "dark" => true,
        "light" => false,
        _ => return,
    };
    let foreground = |dark| if dark { "#ffffff" } else { "#111111" };
    let rule = &mut blocks[boundary];
    let body = &css[rule.body_start..rule.body_end];
    if declaration_value(body, "color").is_some_and(|range| &body[range] == foreground(was_dark)) {
        set_declaration(css, rule, "color", foreground(scheme == "dark"));
    }
    set_declaration(css, &mut blocks[root], "color-scheme", scheme);
    crate::code_index::set_generated_scheme_meta(&mut code.html, scheme);
}

pub(crate) fn set_generated_background(code: &mut PageCode, colour: &str) {
    let css = &mut code.css;
    let mut blocks = scan_blocks(css);
    let Some(index) = generated_boundary(css, &blocks) else {
        return;
    };
    let block = &mut blocks[index];
    let body = &css[block.body_start..block.body_end];
    let mut background = None;
    visit_declarations(body, |property, value| {
        if property.eq_ignore_ascii_case("background-color") {
            background = Some(value);
        } else if property.eq_ignore_ascii_case("background") {
            background = crate::limits::is_page_background(&body[value.clone()]).then_some(value);
        }
    });
    if let Some(value) = background {
        css.replace_range(block.body_start + value.start..block.body_start + value.end, colour);
    } else {
        set_declaration(css, block, "background-color", colour);
    }
}

fn apply_declaration_patch(
    existing: Vec<(String, String)>,
    patch: &BTreeMap<String, Option<String>>,
) -> Vec<(String, String)> {
    let mut result = Vec::with_capacity(existing.len() + patch.len());
    let mut seen = BTreeMap::new();
    for (prop, val) in existing {
        let key = prop.to_ascii_lowercase();
        if let Some(replacement) = patch.get(&key).or_else(|| patch.get(&prop)) {
            seen.insert(key, ());
            if let Some(new_val) = replacement {
                let trimmed = new_val.trim();
                if !trimmed.is_empty() {
                    result.push((prop, trimmed.to_owned()));
                }
            }
        } else {
            result.push((prop, val));
        }
    }
    for (prop, val) in patch {
        let key = prop.to_ascii_lowercase();
        if seen.contains_key(&key) {
            continue;
        }
        if let Some(new_val) = val {
            let trimmed = new_val.trim();
            if !trimmed.is_empty() {
                result.push((prop.clone(), trimmed.to_owned()));
            }
        }
    }
    result
}

fn format_rule(selector_id: &str, decls: &[(String, String)], indent: &str) -> String {
    let (attr, stripped) = split_managed_attr(selector_id);
    let (base, suffix) = split_selector_state(stripped);
    let mut out = format!("{indent}[{attr}=\"{base}\"]{suffix} {{\n");
    for (prop, val) in decls {
        out.push_str(&format!("{indent}  {prop}: {val};\n"));
    }
    out.push_str(&format!("{indent}}}"));
    out
}

pub(crate) fn is_wrapped_control_visual_property(property: &str) -> bool {
    matches!(
        property,
        "background"
            | "background-color"
            | "background-image"
            | "background-position"
            | "background-position-x"
            | "background-position-y"
            | "background-size"
            | "background-repeat"
            | "background-attachment"
            | "background-origin"
            | "background-clip"
            | "background-blend-mode"
            | "color"
            | "border"
            | "border-color"
            | "border-width"
            | "border-style"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "border-top-style"
            | "border-right-style"
            | "border-bottom-style"
            | "border-left-style"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "border-radius"
            | "border-top-left-radius"
            | "border-top-right-radius"
            | "border-bottom-right-radius"
            | "border-bottom-left-radius"
            | "box-shadow"
            | "filter"
            | "backdrop-filter"
            | "-webkit-backdrop-filter"
            | "opacity"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "font"
            | "font-family"
            | "font-size"
            | "font-weight"
            | "font-style"
            | "line-height"
            | "letter-spacing"
            | "text-align"
            | "text-decoration"
            | "text-decoration-line"
            | "text-transform"
            | "text-shadow"
            | "white-space"
            | "text-wrap"
            | "text-wrap-mode"
            | "object-fit"
            | "object-position"
    )
}

pub(crate) const WRAPPED_CONTROL_CHILD_SUFFIX: &str =
    " > :is(button, a, input, select, textarea):only-child";
pub(crate) const SVG_PAINT_LEAF_SUFFIX: &str =
    " :is(path,circle,ellipse,rect,polygon,polyline,line,text)";
const WRAPPED_CONTROL_CHILD: &str = "> :is(button, a, input, select, textarea):only-child";

fn inspector_outer_selector(id: Uuid) -> String {
    format!("[data-desegnos-id=\"{id}\"], [data-d=\"{id}\"]")
}

fn inspector_visual_selector(id: Uuid) -> String {
    format!(
        "[data-desegnos-id=\"{id}\"]:not(:has({WRAPPED_CONTROL_CHILD})), \
         [data-d=\"{id}\"]:not(:has({WRAPPED_CONTROL_CHILD})), \
         [data-desegnos-id=\"{id}\"] {WRAPPED_CONTROL_CHILD}, \
         [data-d=\"{id}\"] {WRAPPED_CONTROL_CHILD}"
    )
}

pub(crate) fn inspector_visual_selector_id(header: &str) -> Option<Uuid> {
    let trimmed = header.trim();
    let rest = trimmed.strip_prefix("[data-desegnos-id=\"")?;
    let (id_str, _) = rest.split_once("\"]:not(:has(")?;
    let id = Uuid::parse_str(id_str).ok()?;
    (trimmed == inspector_visual_selector(id)).then_some(id)
}

fn format_inspector_block(selector: &str, declarations: &[(String, String)]) -> String {
    let mut rule = format!("{selector} {{\n");
    for (property, value) in declarations {
        if property != "border-color" {
            rule.push_str(&format!("  {property}: {value};\n"));
        }
    }
    if let Some((property, value)) = declarations
        .iter()
        .find(|(property, _)| property == "border-color")
    {
        rule.push_str(&format!("  {property}: {value};\n"));
    }
    rule.push('}');
    rule
}

pub fn patch_inspector_code(
    code: &mut PageCode,
    id: Uuid,
    changes: BTreeMap<String, Option<String>>,
) {
    if changes.is_empty() {
        return;
    }
    patch_inspector_css(&mut code.css, id, changes);
    if !code.html.trim().is_empty() {
        let (folded, count) = crate::web_codegen::consolidate_generated_blocks(&code.html, &code.css);
        if count > 0 {
            code.css = folded;
        }
    }
}

pub(crate) fn remove_inspector_css_property(css: &mut String, id: Uuid, property: &str) {
    let mut changes = BTreeMap::new();
    changes.insert(property.to_ascii_lowercase(), None);
    patch_inspector_css(css, id, changes);
    *css = crate::css_ast::remove_rest_priority_override(css, id, property);
}

pub(crate) fn is_picture_wrapper_html(html: &str, id: Uuid) -> bool {
    if html.trim().is_empty() {
        return false;
    }
    let doc = dom_query::Document::from(html);
    let sel = format!(
        r#"picture[data-d="{id}"] > img:not([data-d]):not([data-desegnos-id]), picture[data-desegnos-id="{id}"] > img:not([data-d]):not([data-desegnos-id])"#
    );
    doc.select(&sel).length() > 0
}

pub(crate) fn is_wrapped_control_html(html: &str, id: Uuid) -> bool {
    if html.trim().is_empty() {
        return false;
    }
    let doc = dom_query::Document::from(html);
    let sel = format!(
        r#"[data-d="{id}"] > button:only-child, [data-d="{id}"] > a:only-child, [data-d="{id}"] > input:only-child, [data-d="{id}"] > select:only-child, [data-d="{id}"] > textarea:only-child, [data-desegnos-id="{id}"] > button:only-child, [data-desegnos-id="{id}"] > a:only-child, [data-desegnos-id="{id}"] > input:only-child, [data-desegnos-id="{id}"] > select:only-child, [data-desegnos-id="{id}"] > textarea:only-child"#
    );
    doc.select(&sel).length() > 0
}

pub(crate) fn patch_inspector_css(css: &mut String, id: Uuid, changes: BTreeMap<String, Option<String>>) {
    if changes.is_empty() {
        return;
    }
    const MARKER: &str = INSPECTOR_MARKER;
    let outer_selector = inspector_outer_selector(id);
    let visual_selector = inspector_visual_selector(id);
    let blocks = scan_blocks(css);
    let first_idx = blocks.iter().position(|block| {
        let header = css[block.header_start..block.header_end].trim();
        (header == outer_selector || header == visual_selector)
            && css[..block.header_start].trim_end().ends_with(MARKER)
    });
    let (existing_span, declarations) = if let Some(idx) = first_idx {
        let first = &blocks[idx];
        let mut decls = parse_declarations(&css[first.body_start..first.body_end]);
        let mut end = first.block_end;
        if let Some(next) = blocks.get(idx + 1) {
            let between = &css[first.block_end..next.header_start];
            let next_header = css[next.header_start..next.header_end].trim();
            if between.trim().is_empty()
                && (next_header == outer_selector || next_header == visual_selector)
            {
                decls.extend(parse_declarations(&css[next.body_start..next.body_end]));
                end = next.block_end;
            }
        }
        (Some((first.header_start, end)), decls)
    } else {
        (None, Vec::new())
    };
    let changes = changes
        .into_iter()
        .map(|(name, value)| (name, value.map(|value| format!("{value}!important"))))
        .collect();
    let declarations = apply_declaration_patch(declarations, &changes);
    if declarations.is_empty() {
        if let Some((start, end)) = existing_span {
            let marker = css[..start].trim_end().len() - MARKER.len();
            css.replace_range(marker..end, "");
        }
        return;
    }
    let (visual_decls, outer_decls): (Vec<_>, Vec<_>) = declarations
        .into_iter()
        .partition(|(property, _)| is_wrapped_control_visual_property(property));
    let mut rules = Vec::new();
    if !outer_decls.is_empty() {
        rules.push(format_inspector_block(&outer_selector, &outer_decls));
    }
    if !visual_decls.is_empty() {
        rules.push(format_inspector_block(&visual_selector, &visual_decls));
    }
    let rendered = rules.join("\n");
    if let Some((start, end)) = existing_span {
        css.replace_range(start..end, &rendered);
    } else {
        css.push_str(&format!("\n{MARKER}\n{rendered}\n"));
    }
}

fn remove_rule(css: &str, block: &CssBlock) -> String {
    let prefix = css[..block.header_start].trim_end_matches([' ', '\t']);
    let suffix = &css[block.block_end..];
    let rest = suffix.strip_prefix("\r\n").or_else(|| suffix.strip_prefix('\n')).unwrap_or(suffix);
    format!("{prefix}{rest}")
}

fn patch_selector_in_scope(
    scope_css: &str,
    selector_id: &str,
    declarations: &BTreeMap<String, Option<String>>,
    indent: &str,
) -> String {
    let blocks = scan_blocks(scope_css);
    if let Some(block) = blocks
        .iter()
        .find(|b| is_managed_selector(&normalized_header(scope_css, b), selector_id))
    {
        let existing = parse_declarations(&scope_css[block.body_start..block.body_end]);
        let next = apply_declaration_patch(existing, declarations);
        let prefix = &scope_css[..block.header_start];
        let suffix = &scope_css[block.block_end..];
        if next.is_empty() {
            return remove_rule(scope_css, block);
        }
        let formatted = format_rule(selector_id, &next, indent);
        return format!("{prefix}{}{suffix}", formatted.trim_start());
    }

    let next = apply_declaration_patch(Vec::new(), declarations);
    if next.is_empty() {
        return scope_css.to_owned();
    }
    let formatted = format_rule(selector_id, &next, indent);
    let (base, suffix) = split_selector_state(selector_id);
    let simple = suffix.strip_suffix(HIGH_SPECIFICITY_SUFFIX).unwrap_or(suffix);
    if matches!(simple, ":hover" | ":focus" | ":focus-visible") {
        let active_key = format!("{base}:active{}", &suffix[simple.len()..]);
        if let Some(active_block) = blocks
            .iter()
            .find(|b| is_managed_selector(&normalized_header(scope_css, b), &active_key))
        {
            let before = &scope_css[..active_block.header_start];
            let after = &scope_css[active_block.header_start..];
            let sep = if before.is_empty() || before.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            return format!("{before}{sep}{formatted}\n{after}");
        }
    }
    if scope_css.trim().is_empty() {
        format!("{formatted}\n")
    } else if scope_css.ends_with('\n') {
        format!("{scope_css}{formatted}\n")
    } else {
        format!("{scope_css}\n{formatted}\n")
    }
}

pub fn patch_pseudo_decoration_enabled(
    css: &str,
    id: Uuid,
    pseudo: &str,
    enabled: bool,
) -> String {
    let suffix = match pseudo.trim().trim_start_matches(':').to_ascii_lowercase().as_str() {
        "before" => "::before",
        "after" => "::after",
        _ => return css.to_owned(),
    };
    let mut patch = BTreeMap::new();
    if enabled {
        patch.insert("display".into(), None);
        patch.insert("content".into(), None);
    } else {
        patch.insert("display".into(), Some("none !important".into()));
        patch.insert("content".into(), Some("none !important".into()));
    }
    patch_managed_css(css, &format!("{id}{suffix}"), None, &patch)
}

const HIGH_SPECIFICITY_SUFFIX: &str = ":not(#_):not(#_):not(#_)";
const OVERRIDE_LAYER_DECL: &str = "@layer desegnos-override;";

fn is_override_layer_header(header: &str) -> bool {
    let compact: String = header
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    compact == "@layer desegnos-override"
}

fn ensure_override_layer_statement(css: &str) -> String {
    if css.contains(OVERRIDE_LAYER_DECL) {
        return css.to_owned();
    }
    prepend_layer_declaration(css, OVERRIDE_LAYER_DECL)
}

pub(crate) fn prepend_layer_declaration(css: &str, declaration: &str) -> String {
    let trimmed = css.trim_start();
    if trimmed.to_ascii_lowercase().starts_with("@charset")
        && let Some(semi) = trimmed.find(';')
    {
        let offset = css.len() - trimmed.len() + semi + 1;
        let after = &css[offset..];
        let sep = if after.starts_with('\n') { "" } else { "\n" };
        return format!("{}\n{declaration}{sep}{after}", &css[..offset]);
    }
    format!("{declaration}\n{css}")
}

pub(crate) fn strip_override_layer_statement_if_unused(css: &str) -> String {
    let has_override_block = scan_blocks(css)
        .iter()
        .any(|b| is_override_layer_header(&normalized_header(css, b)));
    if has_override_block {
        return css.to_owned();
    }
    if let Some(pos) = css.find(OVERRIDE_LAYER_DECL) {
        let mut end = pos + OVERRIDE_LAYER_DECL.len();
        if css[end..].starts_with("\r\n") {
            end += 2;
        } else if css[end..].starts_with('\n') {
            end += 1;
        }
        return format!("{}{}", &css[..pos], &css[end..]);
    }
    css.to_owned()
}

pub(crate) fn is_single_simple_class_selector(selector: &str) -> Option<&str> {
    let trimmed = selector.trim();
    let cls = trimmed.strip_prefix('.')?;
    if cls.is_empty() || cls.starts_with("desegnos-") {
        return None;
    }
    let first = cls.as_bytes()[0];
    if !(first.is_ascii_alphabetic() || first == b'_' || first == b'-') {
        return None;
    }
    if !cls
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(cls)
}

pub(crate) fn block_has_declaration(css: &str, block: &CssBlock, prop: &str) -> bool {
    let body = &css[block.body_start..block.body_end];
    let is_custom = prop.starts_with("--");
    let mut found = false;
    visit_declarations(body, |name, _| {
        let matched = if is_custom {
            name == prop
        } else {
            name.eq_ignore_ascii_case(prop)
        };
        if matched {
            found = true;
        }
    });
    found
}

pub(crate) fn find_single_owner_class_block(
    html: &str,
    css: &str,
    id: Uuid,
    preferred_prop: Option<&str>,
) -> Option<(CssBlock, String)> {
    if html.trim().is_empty() || css.trim().is_empty() {
        return None;
    }
    let doc = dom_query::Document::from(html);
    let target_sel = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
    let matched = doc.select(&target_sel);
    let [target] = matched.nodes() else {
        return None;
    };
    let class_attr = target.attr("class")?.to_string();
    let target_classes: HashSet<&str> = class_attr.split_whitespace().collect();
    if target_classes.is_empty() {
        return None;
    }
    let mut unique_cache: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    let mut last_any: Option<(CssBlock, String)> = None;
    let mut last_with_prop: Option<(CssBlock, String)> = None;
    for block in scan_blocks(css) {
        let header = css[block.header_start..block.header_end].trim();
        let Some(cls) = is_single_simple_class_selector(header) else {
            continue;
        };
        if !target_classes.contains(cls) {
            continue;
        }
        let is_unique = *unique_cache.entry(cls.to_owned()).or_insert_with(|| {
            let sel = format!(".{cls}");
            let nodes = doc.select(&sel);
            let list = nodes.nodes();
            list.len() == 1 && list[0].id == target.id
        });
        if !is_unique {
            continue;
        }
        let selector = format!(".{cls}");
        if let Some(prop) = preferred_prop
            && block_has_declaration(css, &block, prop)
        {
            last_with_prop = Some((block.clone(), selector.clone()));
        }
        last_any = Some((block, selector));
    }
    last_with_prop.or(last_any)
}

pub(crate) fn patch_block_declaration(
    css: &str,
    block: &CssBlock,
    prop: &str,
    value: Option<&str>,
    move_to_end: bool,
) -> String {
    let body = &css[block.body_start..block.body_end];
    let is_custom = prop.starts_with("--");
    let mut matches: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> = Vec::new();
    visit_declaration_chunks(body, |name, val_range, decl_range| {
        let matched = if is_custom {
            name == prop
        } else {
            name.eq_ignore_ascii_case(prop)
        };
        if matched {
            matches.push((val_range, decl_range));
        }
    });
    let mut new_body = body.to_owned();
    let delete_decl_span = |buf: &mut String, range: std::ops::Range<usize>| {
        let mut start = range.start;
        let mut end = range.end;
        let bytes = buf.as_bytes();
        while start > 0 && matches!(bytes[start - 1], b' ' | b'\t') {
            start -= 1;
        }
        let line_start = start == 0 || bytes[start - 1] == b'\n';
        if line_start {
            while end < bytes.len() && matches!(bytes[end], b' ' | b'\t') {
                end += 1;
            }
            if end < bytes.len() && bytes[end] == b'\r' {
                end += 1;
            }
            if end < bytes.len() && bytes[end] == b'\n' {
                end += 1;
            }
        }
        buf.replace_range(start..end, "");
    };
    match (value, move_to_end, matches.is_empty()) {
        (Some(val), false, false) => {
            let (last_val, _) = matches.pop().unwrap();
            new_body.replace_range(last_val, val);
            for (_, decl_range) in matches.into_iter().rev() {
                delete_decl_span(&mut new_body, decl_range);
            }
        }
        (val_opt, _, _) => {
            for (_, decl_range) in matches.into_iter().rev() {
                delete_decl_span(&mut new_body, decl_range);
            }
            if let Some(val) = val_opt {
                let multiline = new_body.contains('\n');
                if multiline {
                    let indent = new_body
                        .lines()
                        .find_map(|line| {
                            let trimmed = line.trim_start();
                            if trimmed.is_empty() || trimmed.starts_with("/*") {
                                None
                            } else {
                                Some(&line[..line.len() - trimmed.len()])
                            }
                        })
                        .filter(|s| !s.is_empty())
                        .unwrap_or("  ")
                        .to_owned();
                    let trimmed_end = new_body.trim_end();
                    let insert_at = trimmed_end.len();
                    let need_semi = !trimmed_end.is_empty() && !trimmed_end.ends_with(';');
                    let semi = if need_semi { ";" } else { "" };
                    let suffix_nl = if new_body[insert_at..].contains('\n') {
                        ""
                    } else {
                        "\n"
                    };
                    new_body.insert_str(
                        insert_at,
                        &format!("{semi}\n{indent}{prop}: {val};{suffix_nl}"),
                    );
                } else {
                    let trimmed_end = new_body.trim_end();
                    let insert_at = trimmed_end.len();
                    let need_semi = !trimmed_end.is_empty() && !trimmed_end.ends_with(';');
                    let semi = if need_semi { ";" } else { "" };
                    let space = if trimmed_end.is_empty() { " " } else { " " };
                    new_body.insert_str(insert_at, &format!("{semi}{space}{prop}: {val};"));
                }
            }
        }
    }
    if new_body.trim().is_empty() {
        return remove_rule(css, block);
    }
    format!(
        "{}{}{}",
        &css[..block.body_start],
        new_body,
        &css[block.body_end..]
    )
}

pub fn patch_managed_css(
    css: &str,
    selector_id: &str,
    breakpoint_max_width: Option<u32>,
    declarations: &BTreeMap<String, Option<String>>,
) -> String {
    let Some(max_width) = breakpoint_max_width else {
        if selector_id.ends_with(HIGH_SPECIFICITY_SUFFIX) {
            let blocks = scan_blocks(css);
            if let Some(layer_block) = blocks
                .iter()
                .find(|b| is_override_layer_header(&normalized_header(css, b)))
            {
                let inner = &css[layer_block.body_start..layer_block.body_end];
                let patched_inner = patch_selector_in_scope(inner, selector_id, declarations, "  ");
                let prefix = &css[..layer_block.header_start];
                let suffix = &css[layer_block.block_end..];
                if patched_inner.trim().is_empty() {
                    let removed = remove_rule(css, layer_block);
                    return strip_override_layer_statement_if_unused(&removed);
                }
                let layer_header = &css[layer_block.header_start..layer_block.body_start];
                let body = if patched_inner.starts_with('\n') {
                    patched_inner
                } else {
                    format!("\n{patched_inner}")
                };
                return ensure_override_layer_statement(&format!(
                    "{prefix}{layer_header}{body}}}{suffix}"
                ));
            }
            let next = apply_declaration_patch(Vec::new(), declarations);
            if next.is_empty() {
                return css.to_owned();
            }
            let rule = format_rule(selector_id, &next, "  ");
            let block = format!("@layer desegnos-override {{\n{rule}\n}}\n");
            let appended = if css.trim().is_empty() {
                block
            } else if css.ends_with('\n') {
                format!("{css}{block}")
            } else {
                format!("{css}\n{block}")
            };
            return ensure_override_layer_statement(&appended);
        }
        return patch_selector_in_scope(css, selector_id, declarations, "");
    };

    let blocks = scan_blocks(css);
    if let Some(media) = blocks
        .iter()
        .find(|b| is_breakpoint_media(&normalized_header(css, b), max_width))
    {
        let inner = &css[media.body_start..media.body_end];
        let patched_inner = patch_selector_in_scope(inner, selector_id, declarations, "  ");
        let prefix = &css[..media.header_start];
        let suffix = &css[media.block_end..];
        if patched_inner.trim().is_empty() {
            return remove_rule(css, media);
        }
        let media_header = &css[media.header_start..media.body_start];
        let body = if patched_inner.starts_with('\n') {
            patched_inner
        } else {
            format!("\n{patched_inner}")
        };
        return format!("{prefix}{media_header}{body}}}{suffix}");
    }

    let next = apply_declaration_patch(Vec::new(), declarations);
    if next.is_empty() {
        return css.to_owned();
    }
    let rule = format_rule(selector_id, &next, "  ");
    let block = format!("@media (max-width: {max_width}px) {{\n{rule}\n}}\n");
    if css.trim().is_empty() {
        block
    } else if css.ends_with('\n') {
        format!("{css}{block}")
    } else {
        format!("{css}\n{block}")
    }
}

fn extract_managed_selector_id(header: &str) -> Option<&str> {
    header
        .strip_prefix("[data-d=\"")
        .and_then(|rest| rest.strip_suffix("\"]"))
        .or_else(|| {
            header
                .strip_prefix("[data-d='")
                .and_then(|rest| rest.strip_suffix("']"))
        })
        .filter(|id| !id.is_empty() && !id.contains(['"', '\'', ']', '[']))
}

fn extract_breakpoint_max_width(header: &str) -> Option<u32> {
    let compact: String = header
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let inner = compact
        .strip_prefix("@media(max-width:")
        .and_then(|rest| rest.strip_suffix("px)"))?;
    inner.parse::<u32>().ok()
}

pub(crate) type ManagedCssIndex = (
    BTreeMap<String, BTreeMap<String, String>>,
    BTreeMap<String, BTreeMap<u32, BTreeMap<String, String>>>,
    Vec<u32>,
);

pub(crate) fn index_managed_css_all(css: &str) -> ManagedCssIndex {
    let mut base: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut breakpoints: BTreeMap<String, BTreeMap<u32, BTreeMap<String, String>>> = BTreeMap::new();
    let mut bp_set = std::collections::BTreeSet::new();

    for block in scan_blocks(css) {
        let header = normalized_header(css, &block);
        if let Some(id) = extract_managed_selector_id(&header) {
            let entry = base.entry(id.to_owned()).or_default();
            for (k, v) in parse_declarations(&css[block.body_start..block.body_end]) {
                entry.insert(k, v);
            }
        } else if let Some(max_width) = extract_breakpoint_max_width(&header) {
            bp_set.insert(max_width);
            let inner = &css[block.body_start..block.body_end];
            for inner_block in scan_blocks(inner) {
                let inner_header = normalized_header(inner, &inner_block);
                if let Some(id) = extract_managed_selector_id(&inner_header) {
                    let entry = breakpoints
                        .entry(id.to_owned())
                        .or_default()
                        .entry(max_width)
                        .or_default();
                    for (k, v) in
                        parse_declarations(&inner[inner_block.body_start..inner_block.body_end])
                    {
                        entry.insert(k, v);
                    }
                }
            }
        }
    }

    (base, breakpoints, bp_set.into_iter().collect())
}

fn is_dual_id_selector(header: &str, base: &str) -> bool {
    header == format!("[data-d=\"{base}\"], [data-desegnos-id=\"{base}\"]")
        || header == format!("[data-d=\"{base}\"],[data-desegnos-id=\"{base}\"]")
        || header == format!("[data-desegnos-id=\"{base}\"], [data-d=\"{base}\"]")
        || header == format!("[data-desegnos-id=\"{base}\"],[data-d=\"{base}\"]")
}

pub fn read_managed_css(
    css: &str,
    selector_id: &str,
    breakpoint_max_width: Option<u32>,
) -> BTreeMap<String, String> {
    let (base, suffix) = split_selector_state(selector_id);
    if !css.contains(base) {
        return BTreeMap::new();
    }
    let scope = if let Some(max_width) = breakpoint_max_width {
        let blocks = scan_blocks(css);
        let Some(media) = blocks
            .iter()
            .find(|b| is_breakpoint_media(&normalized_header(css, b), max_width))
        else {
            return BTreeMap::new();
        };
        &css[media.body_start..media.body_end]
    } else {
        css
    };

    let blocks = scan_blocks(scope);
    let mut out = BTreeMap::new();
    for block in &blocks {
        let header = normalized_header(scope, block);
        if breakpoint_max_width.is_none()
            && selector_id.ends_with(HIGH_SPECIFICITY_SUFFIX)
            && is_override_layer_header(&header)
        {
            let inner = &scope[block.body_start..block.body_end];
            for inner_block in scan_blocks(inner) {
                let inner_header = normalized_header(inner, &inner_block);
                if is_managed_selector(&inner_header, selector_id) {
                    for (k, v) in
                        parse_declarations(&inner[inner_block.body_start..inner_block.body_end])
                    {
                        out.insert(k, v);
                    }
                }
            }
            continue;
        }
        if is_managed_selector(&header, selector_id)
            || (suffix.is_empty() && is_dual_id_selector(&header, base))
        {
            for (k, v) in parse_declarations(&scope[block.body_start..block.body_end]) {
                out.insert(k, v);
            }
        }
    }
    out
}

fn add_data_d_attributes(html: &str) -> String {
    let needle = "data-desegnos-id=\"";
    let mut out = String::with_capacity(html.len() + 256);
    let mut rest = html;
    while let Some(pos) = rest.find(needle) {
        let after_needle = pos + needle.len();
        out.push_str(&rest[..after_needle]);
        let tail = &rest[after_needle..];
        if let Some(end_quote) = tail.find('"') {
            let id = &tail[..end_quote];
            out.push_str(id);
            out.push('"');
            let after_attr = &tail[end_quote + 1..];
            if !after_attr.starts_with(&format!(" data-d=\"{id}\"")) {
                out.push_str(&format!(" data-d=\"{id}\""));
            }
            rest = after_attr;
        } else {
            out.push_str(tail);
            return out;
        }
    }
    out.push_str(rest);
    out
}

pub fn generate_layout_code(project: &Project, page_id: Uuid, size_id: Uuid) -> Result<PageCode> {
    let page = project.page(page_id)?;
    let size = page.size(size_id)
        .ok_or_else(|| crate::Error("The selected layout no longer exists.".into()))?;
    if let Some(code) = size.code() {
        return Ok(code.as_ref().clone());
    }
    let document = crate::CanvasDocument::single_layout(project, page_id, size_id)?;
    let js = document.patch_script(page_id);
    let html = crate::web_codegen::attach_linked_slot_ids_for_layout(
        project,
        page_id,
        size_id,
        &add_data_d_attributes(&document.html),
    );
    Ok(PageCode {
        html,
        css: document.css,
        js,
    })
}

pub fn generate_page_code(project: &Project, page_id: Uuid) -> Result<PageCode> {
    let document = crate::CanvasDocument::single_page(project, page_id)?;
    let js = document.patch_script(page_id);
    Ok(PageCode {
        html: add_data_d_attributes(&document.html),
        css: document.css,
        js,
    })
}

pub fn animation_keyframes_block(preset: &str) -> Option<&'static str> {
    match preset {
        "bounce" => Some(
            "@keyframes desegnos-bounce {\n  0%, 100% { transform: translateY(0); }\n  50% { transform: translateY(-10px); }\n}",
        ),
        "float" => Some(
            "@keyframes desegnos-float {\n  0%, 100% { transform: translateY(0); }\n  50% { transform: translateY(-6px); }\n}",
        ),
        "pulse" => Some(
            "@keyframes desegnos-pulse {\n  0%, 100% { transform: scale(1); opacity: 1; }\n  50% { transform: scale(1.04); opacity: 0.85; }\n}",
        ),
        "spin" => Some(
            "@keyframes desegnos-spin {\n  from { transform: rotate(0deg); }\n  to { transform: rotate(360deg); }\n}",
        ),
        "fade-in" => Some(
            "@keyframes desegnos-fade-in {\n  from { opacity: 0; }\n  to { opacity: 1; }\n}",
        ),
        "slide-up" => Some(
            "@keyframes desegnos-slide-up {\n  from { transform: translateY(18px); opacity: 0; }\n  to { transform: translateY(0); opacity: 1; }\n}",
        ),
        _ => None,
    }
}

pub fn ensure_animation_keyframes(css: &str, preset: &str) -> String {
    let Some(block) = animation_keyframes_block(preset) else {
        return css.to_owned();
    };
    let name = format!("@keyframes desegnos-{preset}");
    if css.contains(&name) {
        return css.to_owned();
    }
    if css.trim().is_empty() {
        format!("{block}\n")
    } else if css.ends_with('\n') {
        format!("{css}\n{block}\n")
    } else {
        format!("{css}\n\n{block}\n")
    }
}

pub fn animation_declaration(preset: &str, duration_s: f64) -> Option<String> {
    let default_loop = !matches!(preset, "fade-in" | "slide-up");
    animation_declaration_full(preset, duration_s, 0.0, default_loop)
}

pub fn animation_declaration_full(
    preset: &str,
    duration_s: f64,
    delay_s: f64,
    loop_forever: bool,
) -> Option<String> {
    let dur = (duration_s.clamp(0.1, 20.0) * 100.0).round() / 100.0;
    let delay = (delay_s.clamp(0.0, 20.0) * 100.0).round() / 100.0;
    let timing = match preset {
        "bounce" | "float" | "pulse" => "ease-in-out",
        "spin" => "linear",
        "fade-in" | "slide-up" => "ease-out",
        _ => return None,
    };
    let iter = if loop_forever { "infinite" } else { "1 both" };
    if delay > 0.0 {
        Some(format!("desegnos-{preset} {dur}s {timing} {delay}s {iter}"))
    } else {
        Some(format!("desegnos-{preset} {dur}s {timing} {iter}"))
    }
}

pub fn read_animation_preset(css: &str, selector_id: &str) -> (&'static str, f64) {
    let (preset, dur, _, _) = read_animation_spec(css, selector_id);
    (preset, dur)
}

pub fn read_animation_spec(css: &str, selector_id: &str) -> (&'static str, f64, f64, bool) {
    let decls = read_managed_css(css, selector_id, None);
    let Some(val) = decls.get("animation") else {
        return ("none", 1.2, 0.0, true);
    };
    let preset = ["bounce", "float", "pulse", "spin", "fade-in", "slide-up"]
        .into_iter()
        .find(|name| val.contains(&format!("desegnos-{name}")))
        .unwrap_or("none");
    let mut times = val
        .split_whitespace()
        .filter_map(|tok| tok.strip_suffix('s')?.parse::<f64>().ok());
    let dur = times.next().unwrap_or(1.2);
    let delay = times.next().unwrap_or(0.0);
    let loop_forever = val.split_whitespace().any(|tok| tok == "infinite");
    (preset, dur, delay, loop_forever)
}

pub fn animation_preview_css(
    selector_ids: &[String],
    preset: &str,
    duration_s: f64,
    delay_s: f64,
    loop_forever: bool,
) -> Option<String> {
    if selector_ids.is_empty() {
        return None;
    }
    let keyframes = animation_keyframes_block(preset)?;
    let decl = animation_declaration_full(preset, duration_s, delay_s, loop_forever)?;
    let selectors = selector_ids
        .iter()
        .map(|id| format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]"))
        .collect::<Vec<_>>()
        .join(",");
    Some(format!("{keyframes}\n{selectors} {{ animation: {decl} !important; }}\n"))
}

fn hover_effect_marker(selector_id: &str) -> String {
    format!("[data-d=\"{selector_id}\"]:hover")
}

pub fn read_hover_effect(css: &str, selector_id: &str) -> &'static str {
    let needle = hover_effect_marker(selector_id);
    let blocks = scan_blocks(css);
    let Some(block) = blocks
        .iter()
        .find(|b| normalized_header(css, b) == needle)
    else {
        return "none";
    };
    let body = &css[block.body_start..block.body_end];
    if body.contains("translateY(-4px)") {
        "lift"
    } else if body.contains("scale(1.04)") {
        "scale"
    } else if body.contains("opacity: 0.78") || body.contains("opacity:0.78") {
        "fade"
    } else {
        "none"
    }
}

pub fn patch_hover_effect(css: &str, selector_id: &str, effect: &str) -> String {
    if effect == "custom" {
        return css.to_owned();
    }
    let needle = hover_effect_marker(selector_id);
    let blocks = scan_blocks(css);
    let mut base = if let Some(block) = blocks
        .iter()
        .find(|b| normalized_header(css, b) == needle)
    {
        remove_rule(css, block)
    } else {
        css.to_owned()
    };

    let rule_body = match effect {
        "lift" => Some("transform: translateY(-4px);"),
        "scale" => Some("transform: scale(1.04);"),
        "fade" => Some("opacity: 0.78;"),
        _ => None,
    };

    let mut decls = BTreeMap::new();
    if let Some(body) = rule_body {
        decls.insert(
            "transition".into(),
            Some("transform 0.2s ease, opacity 0.2s ease".into()),
        );
        base = patch_managed_css(&base, selector_id, None, &decls);
        let rule = format!("{needle} {{\n  {body}\n}}");
        format!("{}\n\n{rule}\n", base.trim_end_matches(['\r', '\n']))
    } else {
        decls.insert("transition".into(), None);
        patch_managed_css(&base, selector_id, None, &decls)
    }
}

fn state_selector_key(selector_id: &str, state: &str) -> String {
    match state.trim().to_ascii_lowercase().as_str() {
        "hover" | ":hover" => format!("{selector_id}:hover"),
        "focus" | ":focus" => format!("{selector_id}:focus"),
        "active" | ":active" => format!("{selector_id}:active"),
        _ => selector_id.to_owned(),
    }
}

pub fn patch_state_css(
    css: &str,
    selector_id: &str,
    state: &str,
    breakpoint_max_width: Option<u32>,
    declarations: &BTreeMap<String, Option<String>>,
) -> String {
    let key = state_selector_key(selector_id, state);
    patch_managed_css(css, &key, breakpoint_max_width, declarations)
}

pub fn replace_state_css_declarations(
    css: &str,
    selector_id: &str,
    state: &str,
    raw_declarations: &str,
) -> String {
    let key = state_selector_key(selector_id, state);
    let existing = read_managed_css(css, &key, None);
    let mut patch: BTreeMap<String, Option<String>> = existing
        .into_keys()
        .map(|prop| (prop, None))
        .collect();
    for (prop, val) in parse_declarations(raw_declarations) {
        let prop = prop.trim().to_ascii_lowercase();
        let val = val.trim();
        if !prop.is_empty() && !val.is_empty() {
            patch.insert(prop, Some(val.to_owned()));
        }
    }
    patch_managed_css(css, &key, None, &patch)
}

pub fn read_state_css(
    css: &str,
    selector_id: &str,
    state: &str,
    breakpoint_max_width: Option<u32>,
) -> BTreeMap<String, String> {
    let key = state_selector_key(selector_id, state);
    read_managed_css(css, &key, breakpoint_max_width)
}

pub fn state_preview_css(selector_ids: &[String], css: &str, state: &str) -> Option<String> {
    if selector_ids.is_empty() {
        return None;
    }
    let state = match state.trim().to_ascii_lowercase().as_str() {
        "hover" | ":hover" => "hover",
        "focus" | ":focus" => "focus",
        "active" | ":active" => "active",
        _ => return None,
    };
    let mut out = String::new();
    for id in selector_ids {
        let decls = read_state_css(css, id, state, None);
        if decls.is_empty() {
            continue;
        }
        out.push_str(&format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"] {{\n"));
        for (prop, val) in decls {
            let clean = val
                .strip_suffix("!important")
                .unwrap_or(&val)
                .trim();
            if !clean.is_empty() {
                out.push_str(&format!("  {prop}: {clean} !important;\n"));
            }
        }
        out.push_str("}\n");
    }
    (!out.is_empty()).then_some(out)
}

pub fn patch_position_css(
    css: &str,
    selector_id: &str,
    mode: &str,
    top: Option<&str>,
    bottom: Option<&str>,
    z_index: Option<i32>,
) -> String {
    let mut decls = BTreeMap::new();
    match mode.trim().to_ascii_lowercase().as_str() {
        "sticky" | "fixed" => {
            let mode = mode.trim().to_ascii_lowercase();
            decls.insert("position".into(), Some(mode));
            decls.insert(
                "top".into(),
                top.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
            );
            decls.insert(
                "bottom".into(),
                bottom.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
            );
            decls.insert("z-index".into(), z_index.map(|z| z.to_string()));
        }
        _ => {
            decls.insert("position".into(), None);
            decls.insert("top".into(), None);
            decls.insert("bottom".into(), None);
            decls.insert("z-index".into(), None);
        }
    }
    patch_managed_css(css, selector_id, None, &decls)
}

pub fn read_position_css(
    css: &str,
    selector_id: &str,
) -> (String, Option<String>, Option<String>, Option<i32>) {
    let decls = read_managed_css(css, selector_id, None);
    let mode = decls
        .get("position")
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| v == "sticky" || v == "fixed")
        .unwrap_or_else(|| "auto".into());
    let top = decls.get("top").cloned();
    let bottom = decls.get("bottom").cloned();
    let z_index = decls
        .get("z-index")
        .and_then(|v| v.trim().parse::<i32>().ok());
    (mode, top, bottom, z_index)
}

pub fn patch_image_framing_css(
    css: &str,
    selector_id: &str,
    object_fit: Option<&str>,
    object_position: Option<&str>,
    clip_path: Option<&str>,
) -> String {
    let mut decls = BTreeMap::new();
    if let Some(fit) = object_fit {
        let fit = fit.trim().to_ascii_lowercase();
        let val = matches!(fit.as_str(), "cover" | "contain" | "fill" | "none" | "scale-down")
            .then_some(fit);
        decls.insert("object-fit".into(), val);
    }
    if let Some(pos) = object_position {
        let pos = pos.trim();
        decls.insert("object-position".into(), (!pos.is_empty()).then(|| pos.to_owned()));
    }
    if let Some(mask) = clip_path {
        let mask = mask.trim();
        let val = (!mask.is_empty() && !mask.eq_ignore_ascii_case("none")).then(|| mask.to_owned());
        decls.insert("clip-path".into(), val);
    }
    patch_managed_css(css, selector_id, None, &decls)
}

pub fn read_image_framing_css(
    css: &str,
    selector_id: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let decls = read_managed_css(css, selector_id, None);
    (
        decls.get("object-fit").cloned(),
        decls.get("object-position").cloned(),
        decls.get("clip-path").cloned(),
    )
}

pub fn patch_text_format_css(
    css: &str,
    selector_id: &str,
    text_transform: Option<&str>,
    text_shadow: Option<&str>,
    list_style: Option<&str>,
) -> String {
    let mut decls = BTreeMap::new();
    if let Some(transform) = text_transform {
        let t = transform.trim().to_ascii_lowercase();
        let val = matches!(t.as_str(), "uppercase" | "lowercase" | "capitalize").then_some(t);
        decls.insert("text-transform".into(), val);
    }
    if let Some(shadow) = text_shadow {
        let s = shadow.trim();
        let val = (!s.is_empty() && !s.eq_ignore_ascii_case("none")).then(|| s.to_owned());
        decls.insert("text-shadow".into(), val);
    }
    if let Some(list) = list_style {
        match list.trim().to_ascii_lowercase().as_str() {
            "disc" | "ul" => {
                decls.insert("list-style-type".into(), Some("disc".into()));
                decls.insert("padding-left".into(), Some("1.25em".into()));
            }
            "decimal" | "ol" => {
                decls.insert("list-style-type".into(), Some("decimal".into()));
                decls.insert("padding-left".into(), Some("1.25em".into()));
            }
            _ => {
                decls.insert("list-style-type".into(), None);
                decls.insert("padding-left".into(), None);
            }
        }
    }
    patch_managed_css(css, selector_id, None, &decls)
}

pub fn read_text_format_css(
    css: &str,
    selector_id: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let decls = read_managed_css(css, selector_id, None);
    (
        decls.get("text-transform").cloned(),
        decls.get("text-shadow").cloned(),
        decls.get("list-style-type").cloned(),
    )
}

fn escape_html_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn toggle_html_list(html: &str, selector_id: &str, list_kind: Option<&str>) -> String {
    if html.trim().is_empty() {
        return html.to_owned();
    }
    let doc = Document::from(html);
    let sel = doc.select(&format!(
        "[data-d=\"{selector_id}\"], [data-desegnos-id=\"{selector_id}\"]"
    ));
    let Some(node) = sel.nodes().first() else {
        return html.to_owned();
    };
    let existing_items: Vec<String> = {
        let items = sel.select("li");
        if items.length() > 0 {
            items
                .nodes()
                .iter()
                .map(|li| li.text().trim().to_owned())
                .filter(|line| !line.is_empty())
                .collect()
        } else {
            node.text()
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        }
    };
    match list_kind.map(|k| k.trim().to_ascii_lowercase()).as_deref() {
        Some("ul" | "disc") => {
            let body: String = existing_items
                .iter()
                .map(|item| format!("<li>{}</li>", escape_html_text(item)))
                .collect();
            node.set_html(format!("<ul style=\"margin:0;padding-left:1.25em;list-style-type:disc\">{body}</ul>"));
        }
        Some("ol" | "decimal") => {
            let body: String = existing_items
                .iter()
                .map(|item| format!("<li>{}</li>", escape_html_text(item)))
                .collect();
            node.set_html(format!("<ol style=\"margin:0;padding-left:1.25em;list-style-type:decimal\">{body}</ol>"));
        }
        _ => {
            let joined = existing_items.join("\n");
            node.set_text(joined);
        }
    }
    doc.html().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, ElementKind, Rect, Viewport, empty_element};

    #[test]
    fn editing_a_rule_keeps_the_notes_before_it_and_its_breakpoint() {
        let notes = "/* layout */\n/* édition mobile */\n";
        let css = format!("{notes}@media (max-width: 390px) {{\n  /* card */\n  [data-d='card'] {{ left: 1px; }}\n}}\n");
        let patch = BTreeMap::from([("left".into(), Some("2px".into()))]);
        let edited = patch_managed_css(&css, "card", Some(390), &patch);
        assert!(edited.contains("  /* card */\n  [data-d=\"card\"]"), "{edited}");
        let clear = BTreeMap::from([("left".into(), None)]);
        let cleared = patch_managed_css(&edited, "card", Some(390), &clear);
        assert!(cleared.starts_with(notes) && cleared.contains("/* card */"), "{cleared}");
        assert!(read_managed_css(&cleared, "card", Some(390)).is_empty());
    }

    #[test]
    fn managed_css_patch_preserves_custom_keyframes_hover_and_comments() {
        let base = "/* custom header */\n@keyframes bounce {\n  0%, 100% { transform: translateY(0); }\n  50% { transform: translateY(-8px); }\n}\n\n[data-d=\"arrow\"]:hover {\n  opacity: 0.8;\n}\n\n.hero {\n  display: flex;\n}\n";
        let mut patch = BTreeMap::new();
        patch.insert("left".into(), Some("690px".into()));
        patch.insert("top".into(), Some("975px".into()));
        let after = patch_managed_css(base, "arrow", None, &patch);

        assert!(after.contains("/* custom header */"));
        assert!(after.contains("@keyframes bounce {\n  0%, 100% { transform: translateY(0); }\n  50% { transform: translateY(-8px); }\n}"));
        assert!(after.contains("[data-d=\"arrow\"]:hover {\n  opacity: 0.8;\n}"));
        assert!(after.contains(".hero {\n  display: flex;\n}"));
        assert_eq!(read_managed_css(&after, "arrow", None).get("left").map(String::as_str), Some("690px"));

        let mut update = BTreeMap::new();
        update.insert("top".into(), Some("980px".into()));
        update.insert("left".into(), None);
        let after2 = patch_managed_css(&after, "arrow", None, &update);
        let read = read_managed_css(&after2, "arrow", None);
        assert_eq!(read.get("left"), None);
        assert_eq!(read.get("top").map(String::as_str), Some("980px"));
        assert!(after2.contains("@keyframes bounce"));
    }

    #[test]
    fn managed_css_patch_handles_responsive_media_breakpoints_independently() {
        let base = "[data-d=\"title\"] {\n  font-size: 48px;\n}\n";
        let mut mobile = BTreeMap::new();
        mobile.insert("font-size".into(), Some("24px".into()));
        let with_mobile = patch_managed_css(base, "title", Some(768), &mobile);

        assert_eq!(
            read_managed_css(&with_mobile, "title", None).get("font-size").map(String::as_str),
            Some("48px")
        );
        assert_eq!(
            read_managed_css(&with_mobile, "title", Some(768)).get("font-size").map(String::as_str),
            Some("24px")
        );

        let mut clear = BTreeMap::new();
        clear.insert("font-size".into(), None);
        let cleared = patch_managed_css(&with_mobile, "title", Some(768), &clear);
        assert!(read_managed_css(&cleared, "title", Some(768)).is_empty());
        assert!(!cleared.contains("@media"));
        assert_eq!(
            read_managed_css(&cleared, "title", None).get("font-size").map(String::as_str),
            Some("48px")
        );
    }

    #[test]
    fn document_migration_generates_source_hooks_without_retaining_native_artwork() {
        let mut project = Project::new(
            "Code Migration".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let mut text = empty_element(
            ElementKind::Text,
            Rect {
                x: 40.,
                y: 80.,
                width: 300.,
                height: 48.,
            },
        );
        text.text = "Hello Dreamweaver".into();
        let elem_id = text.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(text);
        let mut alternate = project.pages[0].base_size().clone();
        alternate.id = Uuid::new_v4();
        alternate.width = 390;
        alternate.legacy_elements_mut().clear();
        alternate.replace_file_code(Some((PageCode { html: "<p>Already authored</p>".into(), ..PageCode::default() }).into()));
        project.pages[0].sizes.push(alternate);

        let migrated = crate::prepare_document_projects(&project).unwrap();
        assert!(migrated.has_only_document_layouts());
        assert_eq!(crate::prepare_document_projects(&migrated).unwrap(), migrated);
        assert_eq!(project.pages[0].sizes[0].elements()[0].id, elem_id);
        assert!(project.pages[0].sizes[0].code().is_none());

        let page = migrated.page(page_id).unwrap();
        assert_eq!(page.sizes[1].code().unwrap().html, "<p>Already authored</p>");
        let code = page.base_size().code().unwrap();
        assert!(code.html.contains("Hello Dreamweaver"));
        assert!(code.layer_index().unwrap().get(elem_id).is_some());
        assert!(!code.css.is_empty());
    }

    #[test]
    fn animation_spec_delay_loop_and_preview_css_round_trip() {
        let mut css = String::new();
        css = ensure_animation_keyframes(&css, "bounce");
        let decl = animation_declaration_full("bounce", 1.5, 0.25, false);
        let mut patch = BTreeMap::new();
        patch.insert("animation".into(), decl);
        css = patch_managed_css(&css, "cta", None, &patch);

        assert_eq!(read_animation_spec(&css, "cta"), ("bounce", 1.5, 0.25, false));

        let preview =
            animation_preview_css(&["cta".into()], "float", 2.0, 0.0, true).expect("preview css");
        assert!(preview.contains("@keyframes desegnos-float"));
        assert!(preview.contains("[data-d=\"cta\"],[data-desegnos-id=\"cta\"]"));
        assert!(preview.contains("desegnos-float 2s ease-in-out infinite !important"));
    }

    #[test]
    fn hover_effect_patches_and_clears_without_disturbing_custom_css() {
        let base = ".hero { color: #111; }\n";
        let lifted = patch_hover_effect(base, "btn", "lift");
        assert_eq!(read_hover_effect(&lifted, "btn"), "lift");
        assert!(lifted.contains(".hero { color: #111; }"));
        assert!(lifted.contains("[data-d=\"btn\"]:hover"));
        assert!(read_managed_css(&lifted, "btn", None).contains_key("transition"));

        assert_eq!(patch_hover_effect(&lifted, "btn", "lift"), lifted);
        let scaled = patch_hover_effect(&lifted, "btn", "scale");
        assert_eq!(read_hover_effect(&scaled, "btn"), "scale");
        assert!(!scaled.contains("translateY(-4px)"));

        let cleared = patch_hover_effect(&scaled, "btn", "none");
        assert_eq!(read_hover_effect(&cleared, "btn"), "none");
        assert!(!cleared.contains(":hover"));
        assert!(cleared.contains(".hero { color: #111; }"));
    }
    #[test]
    fn page_color_changes_do_not_remove_generated_background_images_or_touch_custom_rules() {
        let mut code = PageCode {
            css: ".desegnos-page{position:relative;}\n.desegnos-page{--desegnos-unit:1px;background:url(data:image/svg+xml;base64,ABC) #fff;}\n.card{background:#010203;}".into(),
            ..PageCode::default()
        };
        let original = code.css.clone();
        set_generated_background(&mut code, "#556677");
        set_generated_background(&mut code, "#443322");
        assert_eq!(code.css, original.replace("#fff;}", "#fff;background-color:#443322;}"));

        let mut custom = PageCode { css: "html,body{background:#123456;}.desegnos-page{background:#abc;}".into(), ..PageCode::default() };
        let original = custom.clone();
        set_generated_background(&mut custom, "#556677");
        assert_eq!(custom, original);
    }

    #[test]
    fn patch_inspector_css_targets_wrapped_single_child_control_and_keeps_single_marker() {
        let id = Uuid::new_v4();
        let mut css = ".cta { background: #111111; border-radius: 4px; }\n".to_owned();
        let mut first = BTreeMap::new();
        first.insert("background-color".into(), Some("#2563eb".into()));
        first.insert("min-width".into(), Some("160px".into()));
        patch_inspector_css(&mut css, id, first);

        assert_eq!(css.matches(INSPECTOR_MARKER).count(), 1);
        assert!(css.contains(&format!("[data-desegnos-id=\"{id}\"], [data-d=\"{id}\"]")));
        assert!(css.contains(&format!(
            "[data-d=\"{id}\"] > :is(button, a, input, select, textarea):only-child"
        )));
        assert!(css.contains("background-color: #2563eb!important"));
        assert!(css.contains("min-width: 160px!important"));

        let mut second = BTreeMap::new();
        second.insert("background-color".into(), Some("#16a34a".into()));
        patch_inspector_css(&mut css, id, second);
        assert_eq!(css.matches(INSPECTOR_MARKER).count(), 1);
        assert!(css.contains("background-color: #16a34a!important"));
        assert!(!css.contains("#2563eb"));

        let mut clear = BTreeMap::new();
        clear.insert("background-color".into(), None);
        clear.insert("min-width".into(), None);
        patch_inspector_css(&mut css, id, clear);
        assert_eq!(css.matches(INSPECTOR_MARKER).count(), 0);
        assert_eq!(css.trim(), ".cta { background: #111111; border-radius: 4px; }");
    }

    #[test]
    fn patch_inspector_code_keeps_important_shadow_none_over_multiple_class_rules() {
        let id = Uuid::new_v4();
        let mut code = PageCode {
            html: format!(r#"<button class="download" data-d="{id}" data-desegnos-id="{id}">Download</button>"#),
            css: ".download {\n  left: calc(596 * var(--desegnos-unit));\n}\n.download {\n  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.45);\n}\n".into(),
            js: String::new(),
        };
        let mut changes = BTreeMap::new();
        changes.insert("box-shadow".into(), Some("none".into()));
        patch_inspector_code(&mut code, id, changes);
        assert!(
            code.css.contains("box-shadow: none!important;"),
            "must keep !important override when a later .download rule declares box-shadow:\n{}",
            code.css
        );
    }

    #[test]
    fn state_css_patches_reads_clears_and_previews_hover_focus_active() {
        let base = "[data-d=\"cta\"] {\n  background-color: #111111;\n}\n";
        let hover_patch = BTreeMap::from([
            ("background-color".into(), Some("#2563eb".into())),
            ("opacity".into(), Some("0.9".into())),
        ]);
        let with_hover = patch_state_css(base, "cta", "hover", None, &hover_patch);
        assert!(with_hover.contains("[data-d=\"cta\"]:hover"));
        assert_eq!(
            read_state_css(&with_hover, "cta", "hover", None)
                .get("background-color")
                .map(String::as_str),
            Some("#2563eb")
        );
        assert_eq!(
            read_managed_css(&with_hover, "cta", None)
                .get("background-color")
                .map(String::as_str),
            Some("#111111")
        );

        let focus_patch = BTreeMap::from([("border-color".into(), Some("#3b82f6".into()))]);
        let with_focus = patch_state_css(&with_hover, "cta", "focus", None, &focus_patch);
        let active_patch = BTreeMap::from([("box-shadow".into(), Some("none".into()))]);
        let with_all = patch_state_css(&with_focus, "cta", "active", None, &active_patch);

        assert_eq!(
            read_state_css(&with_all, "cta", "focus", None)
                .get("border-color")
                .map(String::as_str),
            Some("#3b82f6")
        );
        assert_eq!(
            read_state_css(&with_all, "cta", "active", None)
                .get("box-shadow")
                .map(String::as_str),
            Some("none")
        );

        let preview = state_preview_css(&["cta".into()], &with_all, "hover").expect("preview css");
        assert!(preview.contains("[data-d=\"cta\"],[data-desegnos-id=\"cta\"]"));
        assert!(preview.contains("background-color: #2563eb !important;"));

        let clear = BTreeMap::from([
            ("background-color".into(), None),
            ("opacity".into(), None),
        ]);
        let cleared = patch_state_css(&with_all, "cta", "hover", None, &clear);
        assert!(read_state_css(&cleared, "cta", "hover", None).is_empty());
        assert!(!cleared.contains(":hover"));
        assert!(cleared.contains(":focus"));
        assert!(cleared.contains(":active"));
    }

    #[test]
    fn position_css_patches_and_reads_sticky_fixed_offsets_and_z_index() {
        let base = ".hero { color: #111; }\n";
        let sticky = patch_position_css(base, "nav", "sticky", Some("0px"), None, Some(20));
        assert_eq!(
            read_position_css(&sticky, "nav"),
            ("sticky".into(), Some("0px".into()), None, Some(20))
        );

        let fixed = patch_position_css(&sticky, "nav", "fixed", None, Some("24px"), Some(50));
        assert_eq!(
            read_position_css(&fixed, "nav"),
            ("fixed".into(), None, Some("24px".into()), Some(50))
        );

        let reset = patch_position_css(&fixed, "nav", "auto", None, None, None);
        assert_eq!(
            read_position_css(&reset, "nav"),
            ("auto".into(), None, None, None)
        );
        assert!(!reset.contains("position:"));
        assert!(reset.contains(".hero { color: #111; }"));
    }

    #[test]
    fn image_framing_css_patches_and_reads_fit_position_and_clip_path() {
        let css = patch_image_framing_css(
            "",
            "photo",
            Some("contain"),
            Some("100% 0%"),
            Some("circle(50% at 50% 50%)"),
        );
        assert_eq!(
            read_image_framing_css(&css, "photo"),
            (
                Some("contain".into()),
                Some("100% 0%".into()),
                Some("circle(50% at 50% 50%)".into()),
            )
        );

        let cleared_mask = patch_image_framing_css(&css, "photo", None, None, Some("none"));
        assert_eq!(
            read_image_framing_css(&cleared_mask, "photo"),
            (Some("contain".into()), Some("100% 0%".into()), None)
        );
    }

    #[test]
    fn text_format_css_and_html_list_toggle_round_trip() {
        let css = patch_text_format_css(
            "",
            "heading",
            Some("uppercase"),
            Some("0 2px 6px rgba(0, 0, 0, 0.3)"),
            Some("disc"),
        );
        assert_eq!(
            read_text_format_css(&css, "heading"),
            (
                Some("uppercase".into()),
                Some("0 2px 6px rgba(0, 0, 0, 0.3)".into()),
                Some("disc".into()),
            )
        );

        let html = r#"<div data-d="heading">First item
Second item</div>"#;
        let bulleted = toggle_html_list(html, "heading", Some("ul"));
        assert!(bulleted.contains("<ul"));
        assert!(bulleted.contains("<li>First item</li><li>Second item</li>"));
        let numbered = toggle_html_list(&bulleted, "heading", Some("ol"));
        assert!(numbered.contains("<ol"));
        assert!(numbered.contains("<li>First item</li><li>Second item</li>"));
        let plain = toggle_html_list(&numbered, "heading", None);
        assert!(!plain.contains("<ol"));
        assert!(plain.contains("First item\nSecond item"));
    }

    #[test]
    fn referenced_inline_style_tokens_are_materialized_without_touching_source(){
        let generated=".desegnos-viewport{container-type:inline-size;} :root{color-scheme:light;--colour-pin:#ac27da;--colour-text-only:#fff;--colour-script-only:#123456;--colour-inline:#006699;} .desegnos-page{--desegnos-unit:1px;}";
        let html=r#"<p>var(--colour-text-only)</p><script>console.log('var(--colour-script-only)')</script><p><span style="font-weight:bold; color:VAR(--colour-pin);">Purple</span></p><style>p{background:VAR(--colour-inline)}</style>"#;
        let mut css="p{font-size:20px}".to_owned();
        refresh_generated_style_tokens(&mut css,generated,html,false);
        assert!(css.contains("--colour-pin:#ac27da;"));
        assert!(css.contains("--colour-inline:#006699;"));
        assert!(!css.contains("--colour-text-only"));
        assert!(!css.contains("--colour-script-only"));
        assert!(css.starts_with("p{font-size:20px}"));
        let mut canvas="p{font-size:20px}".to_owned();
        refresh_generated_style_tokens(&mut canvas,generated,"",true);
        assert!(canvas.contains("--colour-pin:#ac27da;"));
        assert!(canvas.contains("--colour-text-only:#fff;"));
    }

    #[test]
    fn live_design_tokens_inject_and_refresh_on_code_backed_boundaries_without_mutating_author_css() {
        let generated = concat!(
            ".desegnos-viewport{container-type:inline-size;}\n",
            ":root{color-scheme:light;--token-brand:#2563eb;--token-space-md:24px;--token-card-radius:12px;}\n",
            "@media (prefers-color-scheme: dark){:root{--token-brand:#93c5fd;}}\n",
            ".desegnos-page{--desegnos-unit:1px;}\n",
        );
        let mut generated_css = String::from(concat!(
            ".desegnos-viewport{container-type:inline-size;}\n",
            ":root{color-scheme:light;--token-brand:#111111;}\n",
            ".desegnos-page{--desegnos-unit:1px;}\n",
            ".hero{padding:var(--token-space-md);color:var(--token-brand);}",
        ));
        refresh_generated_style_tokens(&mut generated_css, generated, "", false);
        assert!(generated_css.contains("--token-brand:#2563eb;"));
        assert!(generated_css.contains(":where(:root){"));
        assert!(generated_css.contains("--token-space-md:24px;"));
        assert!(generated_css.contains("--token-card-radius:12px;"));
        assert!(!generated_css.contains("@media (prefers-color-scheme: dark)"));
        assert!(generated_css.contains(".hero{padding:var(--token-space-md);color:var(--token-brand);}"));

        let mut authored = String::from(":root{--token-brand:#111111;}\n.hero{padding:var(--token-space-md);}");
        refresh_generated_style_tokens(&mut authored, generated, "", false);
        assert!(authored.contains(":root{--token-brand:#111111;}"));
        assert!(authored.contains("--token-space-md:24px;"));
        assert!(authored.contains("--token-card-radius:12px;"));

        let mut styles = crate::ProjectStyles::default();
        styles.colours.push(crate::ColourStyle {
            id: Uuid::new_v4(),
            name: "Brand Primary".into(),
            value: "#2563eb".into(),
        });
        styles.tokens.spacing.push(crate::TokenEntry {
            id: Uuid::new_v4(),
            name: "Space MD".into(),
            value: "24px".into(),
        });
        let prompt = crate::format_design_tokens_for_prompt(&styles).expect("tokens prompt");
        assert!(prompt.contains("--token-brand-primary: #2563eb"));
        assert!(prompt.contains("--token-space-md: 24px"));
    }

    #[test]
    fn replace_state_css_declarations_edits_and_clears_hover_and_custom_preserves_css() {
        let base = "[data-d=\"cta\"] { color: #111; }\n[data-d=\"cta\"]:hover { transform: scale(1.04); opacity: 0.9; }\n";
        assert_eq!(patch_hover_effect(base, "cta", "custom"), base);

        let edited = replace_state_css_declarations(
            base,
            "cta",
            "hover",
            "transform: translateY(-3px);\nbackground-color: #2563eb;",
        );
        let decls = read_state_css(&edited, "cta", "hover", None);
        assert_eq!(
            decls.get("transform").map(String::as_str),
            Some("translateY(-3px)")
        );
        assert_eq!(
            decls.get("background-color").map(String::as_str),
            Some("#2563eb")
        );
        assert!(!decls.contains_key("opacity"));

        let cleared = replace_state_css_declarations(&edited, "cta", "hover", "   ");
        assert!(read_state_css(&cleared, "cta", "hover", None).is_empty());
    }

    #[test]
    fn managed_hover_rule_inserts_before_existing_active_rule() {
        let id = Uuid::new_v4();
        let mut active_patch = BTreeMap::new();
        active_patch.insert("transform".into(), Some("scale(2) !important".into()));
        let with_active = patch_managed_css("", &format!("{id}:active"), None, &active_patch);

        let mut hover_patch = BTreeMap::new();
        hover_patch.insert("transform".into(), Some("translateY(-2px) !important".into()));
        let with_both = patch_managed_css(&with_active, &format!("{id}:hover"), None, &hover_patch);

        let hover_pos = with_both.find(&format!("[data-d=\"{id}\"]:hover")).expect("hover rule");
        let active_pos = with_both.find(&format!("[data-d=\"{id}\"]:active")).expect("active rule");
        assert!(hover_pos < active_pos, ":active must come after :hover so press wins");
    }

    #[test]
    fn shared_page_code_inspector_reads_perform_zero_dom_reparses_after_warmup() {
        let mut html = String::from(
            r#"<div class="desegnos-viewport"><main class="desegnos-page">"#,
        );
        let mut css = String::from(
            ".desegnos-viewport { container-type: inline-size; }\n.desegnos-page { --desegnos-unit: 1px; }\n",
        );
        let target = Uuid::new_v4();
        html.push_str(&format!(
            r#"<div class="dot-card" data-d="{target}" data-desegnos-id="{target}"><span>Target</span></div>"#
        ));
        css.push_str(
            ".dot-card { background-color: #112233; background-image: radial-gradient(circle, rgba(255,255,255,1) calc(1.5 * var(--desegnos-unit)), transparent calc(1.5 * var(--desegnos-unit))); border: 1px solid #445566; }\n.dot-card:hover { opacity: 0.85; }\n",
        );
        for i in 0..200 {
            let id = Uuid::new_v4();
            html.push_str(&format!(
                r#"<div class="item-{i}" data-d="{id}" data-desegnos-id="{id}"><span>Item {i}</span></div>"#
            ));
            css.push_str(&format!(".item-{i} {{ padding: 8px; color: #222; }}\n"));
        }
        html.push_str("</main></div>");
        let code = SharedPageCode::new(PageCode {
            html,
            css,
            js: String::new(),
        });
        let styles = crate::ProjectStyles::default();
        let containers = crate::BrowserLayerContainers {
            outer: vec![crate::BrowserContainer {
                names: Vec::new(),
                width: 1440.0,
            }],
            child: None,
        };
        let run_once = || {
            let lens = crate::CascadeLens::from_shared(&code, 1440.0)
                .with_project_styles(&styles)
                .with_container_geometry(&containers);
            let bg = lens
                .get(target, crate::CascadeState::Default, "background-image")
                .expect("bg-img");
            let _ = crate::extract_css_dot_pattern_color_for_background(
                &bg.raw_value,
                &bg.resolved_value,
            );
            let _ = crate::plan_css_dot_pattern_edit_for_element(
                &code,
                target,
                &bg.raw_value,
                &bg.resolved_value,
                "#ff0000",
            );
            let _ = crate::document_icon_ownership(&code, target);
            let _ = crate::document_stroke_geometry_for_width(&code, target, 1440.0);
            let _ = crate::read_appear_on_scroll(&code, target);
            let _ = crate::element_html_control_capabilities(&code.html, target);
            let _ = crate::read_pseudo_decorations(&code.html, &code.css, target);
        };
        run_once();
        let before_parses = dom_parse_count();
        let started = std::time::Instant::now();
        for _ in 0..100 {
            run_once();
        }
        let after_parses = dom_parse_count();
        assert_eq!(
            after_parses, before_parses,
            "100 inspector read cycles must perform 0 DOM reparses after warmup"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "100 inspector read cycles took {:?}",
            started.elapsed()
        );
    }
}
