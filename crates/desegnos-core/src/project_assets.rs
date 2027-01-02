use crate::{Result, attachments::AttachmentKind, model::Project, validation::ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

pub const PROJECT_ASSET_SCHEME: &str = "desegnos-asset:";

#[derive(Clone, Debug)]
pub struct PictureData {
    inner: Arc<PictureInner>,
}

#[derive(Debug)]
struct PictureInner {
    mime: Arc<str>,
    bytes: Arc<[u8]>,
    hash: [u8; 32],
    validated: AtomicBool,
}

impl PictureData {
    pub fn from_bytes(mime: impl Into<Arc<str>>, bytes: impl Into<Arc<[u8]>>) -> Result<Self> {
        let mime: Arc<str> = mime.into();
        let bytes: Arc<[u8]> = bytes.into();
        crate::limits::validate_image_bytes(&mime, &bytes)?;
        Ok(Self::from_inner(mime, bytes, None, true))
    }

    pub fn from_raw_parts(mime: impl Into<Arc<str>>, bytes: impl Into<Arc<[u8]>>) -> Self {
        Self::from_inner(mime.into(), bytes.into(), None, false)
    }

    pub fn validate(&self) -> Result<()> {
        if self.inner.validated.load(Ordering::Acquire) {
            return Ok(());
        }
        crate::limits::validate_image_bytes(&self.inner.mime, &self.inner.bytes)?;
        self.inner.validated.store(true, Ordering::Release);
        Ok(())
    }

    pub fn from_data_uri(uri: &str) -> Result<Self> {
        let (mime, bytes) = crate::limits::decode_image_data_uri(uri)?;
        Ok(Self::from_inner(
            Arc::from(mime),
            Arc::from(bytes),
            None,
            true,
        ))
    }

    fn from_inner(
        mime: Arc<str>,
        bytes: Arc<[u8]>,
        hash: Option<[u8; 32]>,
        validated: bool,
    ) -> Self {
        let hash = hash.unwrap_or_else(|| Sha256::digest(&bytes).into());
        Self {
            inner: Arc::new(PictureInner {
                mime,
                bytes,
                hash,
                validated: AtomicBool::new(validated),
            }),
        }
    }

    pub fn mime(&self) -> &str {
        &self.inner.mime
    }

    pub fn mime_arc(&self) -> Arc<str> {
        Arc::clone(&self.inner.mime)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.inner.bytes
    }

    pub fn bytes_arc(&self) -> Arc<[u8]> {
        Arc::clone(&self.inner.bytes)
    }

    pub fn byte_len(&self) -> usize {
        self.inner.bytes.len()
    }

    pub fn retained_data_uri_len(&self) -> usize {
        0
    }

    pub fn hash(&self) -> &[u8; 32] {
        &self.inner.hash
    }

    pub fn hash_hex(&self) -> String {
        let mut out = String::with_capacity(64);
        for byte in self.inner.hash {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        out
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    #[cfg(test)]
    pub(crate) fn has_cached_data_uri(&self) -> bool {
        false
    }

    #[cfg(test)]
    pub(crate) fn is_validated(&self) -> bool {
        self.inner.validated.load(Ordering::Acquire)
    }

    pub fn data_uri(&self) -> Arc<str> {
        Arc::from(crate::limits::image_data_uri(
            &self.inner.mime,
            &self.inner.bytes,
        ))
    }

    pub fn content_id(&self) -> Uuid {
        inline_image_id_from_parts(&self.inner.mime, &self.inner.bytes)
    }
}

impl PartialEq for PictureData {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
            || (self.inner.hash == other.inner.hash
                && self.inner.mime == other.inner.mime
                && self.inner.bytes == other.inner.bytes)
    }
}

impl Eq for PictureData {}

impl serde::Serialize for PictureData {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.data_uri())
    }
}

impl<'de> serde::Deserialize<'de> for PictureData {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let uri = String::deserialize(deserializer)?;
        Self::from_data_uri(&uri).map_err(serde::de::Error::custom)
    }
}

pub fn project_asset_reference(id: Uuid) -> String {
    format!("{PROJECT_ASSET_SCHEME}{id}")
}

pub(crate) fn inline_image_id(uri: &str) -> Uuid {
    let digest = Sha256::digest(uri.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

pub(crate) fn inline_image_id_from_parts(mime: &str, raw_bytes: &[u8]) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"data:");
    hasher.update(mime.as_bytes());
    hasher.update(b";base64,");
    const RAW_CHUNK: usize = 3072;
    let mut encoded = [0u8; 4096];
    for chunk in raw_bytes.chunks(RAW_CHUNK) {
        let len = STANDARD
            .encode_slice(chunk, &mut encoded)
            .expect("4096-byte buffer fits 3072 base64-encoded bytes");
        hasher.update(&encoded[..len]);
    }
    let digest = hasher.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_custom_bytes(bytes).into_uuid()
}

impl Project {
    pub(crate) fn store_pasted_pictures(&mut self, pictures: BTreeMap<Uuid, String>) -> Result<()> {
        ensure(
            pictures.len() <= crate::limits::MAX_IMPORTED_PICTURES,
            "Too many pasted pictures.",
        )?;
        ensure(
            pictures.values().map(String::len).sum::<usize>()
                <= crate::limits::MAX_IMPORTED_PICTURE_TOTAL,
            "Pasted pictures are too large.",
        )?;
        for (id, uri) in pictures {
            let picture = PictureData::from_data_uri(&uri)?;
            ensure(
                inline_image_id(&uri) == id,
                "A pasted picture failed its integrity check.",
            )?;
            self.pictures.insert(id, picture);
        }
        Ok(())
    }

    pub fn picture_dimensions(uri: &str) -> Result<(u32, u32)> {
        let (mime, bytes) = crate::limits::decode_image_data_uri(uri)?;
        Self::picture_dimensions_from_bytes(mime, &bytes)
    }

    pub fn picture_dimensions_from_bytes(mime: &str, bytes: &[u8]) -> Result<(u32, u32)> {
        use image::ImageDecoder as _;
        let (width, height) = if mime == "image/svg+xml" {
            let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
                .map_err(|_| crate::Error("Cannot read SVG dimensions.".into()))?;
            if let Some(dims) = svg_intrinsic_dimensions(bytes) {
                dims
            } else {
                let size = tree.size();
                (
                    size.width().ceil().max(1.) as u32,
                    size.height().ceil().max(1.) as u32,
                )
            }
        } else if mime == "image/gif" {
            ensure(bytes.len() >= 10, "Cannot read GIF dimensions.")?;
            (
                u16::from_le_bytes([bytes[6], bytes[7]]) as u32,
                u16::from_le_bytes([bytes[8], bytes[9]]) as u32,
            )
        } else {
            let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
                .with_guessed_format()
                .map_err(|e| crate::Error(e.to_string()))?
                .into_decoder()
                .map_err(|e| crate::Error(e.to_string()))?;
            let (width, height) = decoder.dimensions();
            if matches!(
                decoder.orientation().ok(),
                Some(
                    image::metadata::Orientation::Rotate90
                        | image::metadata::Orientation::Rotate270
                        | image::metadata::Orientation::Rotate90FlipH
                        | image::metadata::Orientation::Rotate270FlipH
                )
            ) {
                (height, width)
            } else {
                (width, height)
            }
        };
        ensure(
            width > 0
                && height > 0
                && u64::from(width) * u64::from(height) <= crate::limits::MAX_IMAGE_PIXELS,
            "The picture exceeds the pixel limit.",
        )?;
        Ok((width, height))
    }

    pub fn has_picture(&self, id: Uuid) -> bool {
        if self.pictures.contains_key(&id) {
            return true;
        }
        let Some(identity) = self.imported_identity.as_ref() else {
            return false;
        };
        identity.assets.iter().any(|asset| asset.id == id)
            || identity.photos.iter().any(|photo| photo.id == id)
    }

    pub fn picture_data(&self, id: Uuid) -> Option<PictureData> {
        if let Some(picture) = self.pictures.get(&id) {
            return Some(picture.clone());
        }
        let identity = self.imported_identity.as_ref()?;
        identity
            .assets
            .iter()
            .find(|asset| asset.id == id)
            .and_then(|asset| PictureData::from_data_uri(&asset.data_uri).ok())
            .or_else(|| {
                identity
                    .photos
                    .iter()
                    .find(|photo| photo.id == id)
                    .and_then(|photo| PictureData::from_data_uri(&photo.data_uri).ok())
            })
    }

    pub fn picture_mime(&self, id: Uuid) -> Option<Arc<str>> {
        if let Some(picture) = self.pictures.get(&id) {
            return Some(picture.mime_arc());
        }
        let uri = self.picture_uri(id)?;
        let (mime, _) = crate::limits::split_image_data_uri(&uri).ok()?;
        Some(Arc::from(mime))
    }

    pub fn picture_uri(&self, id: Uuid) -> Option<Arc<str>> {
        self.pictures
            .get(&id)
            .map(PictureData::data_uri)
            .or_else(|| {
                let identity = self.imported_identity.as_ref()?;
                identity
                    .assets
                    .iter()
                    .find(|asset| asset.id == id)
                    .map(|asset| Arc::from(asset.data_uri.as_str()))
                    .or_else(|| {
                        identity
                            .photos
                            .iter()
                            .find(|photo| photo.id == id)
                            .map(|photo| photo.data_uri.clone())
                    })
            })
    }

    pub(crate) fn referenced_picture_ids(&self) -> BTreeSet<Uuid> {
        let mut ids = referenced_ids(&self.pages, &self.reference);
        for code in self.pages.iter()
            .flat_map(|page| &page.sizes)
            .filter_map(|layout| layout.code())
        {
            ids.extend(code.referenced_picture_ids().iter().chain(code.dormant_picture_ids())
                .copied().filter(|id| self.has_picture(*id)));
        }
        for definition in self.linked.values() {
            collect_element_pictures(std::slice::from_ref(&definition.master), &mut ids);
        }
        ids
    }

    pub(crate) fn prune_unreferenced_pictures(&mut self) {
        let used = self.referenced_picture_ids();
        self.staged_picture_ids
            .retain(|id| self.pictures.contains_key(id) && !used.contains(id));
        self.pictures
            .retain(|id, _| used.contains(id) || self.staged_picture_ids.contains(id));
        if let Some(identity) = self.imported_identity.as_mut() {
            identity.assets.retain(|asset| used.contains(&asset.id));
            identity.photos.retain(|photo| used.contains(&photo.id));
        }
    }

    pub fn prune_picture_store(&mut self) -> Result<()> {
        let mut pictures = self.pictures.clone();
        let used = self.referenced_picture_ids();
        let mut staged = self.staged_picture_ids.clone();
        staged.retain(|id| pictures.contains_key(id) && !used.contains(id));
        pictures.retain(|id, _| used.contains(id) || staged.contains(id));
        validate_pictures(&pictures)?;
        self.pictures = pictures;
        self.staged_picture_ids = staged;
        Ok(())
    }

    pub(crate) fn validate_picture_store(&self) -> Result<()> {
        for picture in self.pictures.values() {
            picture.validate()?;
        }
        for id in &self.staged_picture_ids {
            ensure(
                self.pictures.contains_key(id),
                "A staged asset refers to a picture that is not stored.",
            )?;
        }
        let referenced = self.referenced_picture_ids();
        for id in referenced {
            let known = self.has_picture(id);
            ensure(
                known,
                "An image in the project refers to a picture that is not stored.",
            )?;
        }
        Ok(())
    }

    pub fn picture_bytes(&self, id: Uuid) -> Option<(String, Vec<u8>)> {
        if let Some(picture) = self.pictures.get(&id) {
            return Some((picture.mime().to_owned(), picture.bytes().to_vec()));
        }
        let uri = self.picture_uri(id)?;
        let (mime, bytes) = crate::limits::decode_image_data_uri(&uri).ok()?;
        Some((mime.to_owned(), bytes))
    }
}

fn referenced_ids(
    pages: &[crate::model::Page],
    reference: &[crate::model::ReferenceItem],
) -> BTreeSet<Uuid> {
    let mut ids = BTreeSet::new();
    for item in reference {
        if let crate::model::ReferenceKind::Element { element, .. } = &item.kind {
            collect_element_pictures(std::slice::from_ref(element.as_ref()), &mut ids);
        }
        if let crate::model::ReferenceKind::Image { picture, artwork,.. } = &item.kind {
            ids.insert(*picture);
            if let Some(artwork)=artwork { ids.extend(artwork.pictures.iter().copied()); }
        }
    }
    for page in pages {
        for size in &page.sizes {
            collect_element_pictures(&size.elements(), &mut ids);
        }
    }
    ids
}

pub fn collect_document_picture_ids(source: &str, ids: &mut BTreeSet<Uuid>) {
    use crate::export::PROJECT_PICTURE_PATH_PREFIX;
    fn delimiter(byte: u8) -> bool {
        byte.is_ascii_whitespace()
            || matches!(byte, b'\'' | b'"' | b'`' | b'(' | b')' | b',' | b'=' | b':' | b';' | b']' | b'<' | b'>')
    }
    for (index, _) in source.match_indices(PROJECT_PICTURE_PATH_PREFIX) {
        let mut prefix = &source[..index];
        if let Some(relative) = prefix.strip_suffix("./") {
            prefix = relative;
        } else if let Some(root) = prefix.strip_suffix('/') {
            prefix = root;
        }
        if prefix.as_bytes().last().is_some_and(|b| !delimiter(*b)) {
            continue;
        }
        let suffix = source[index + PROJECT_PICTURE_PATH_PREFIX.len()..].as_bytes();
        let Some(raw) = suffix.get(..32) else { continue };
        if !raw.iter().all(u8::is_ascii_hexdigit) || suffix.get(32) != Some(&b'.') {
            continue;
        }
        let extension = &suffix[33..];
        let end = extension
            .iter()
            .position(|b| delimiter(*b) || matches!(b, b'?' | b'#'))
            .unwrap_or(extension.len());
        if !matches!(&extension[..end], b"png" | b"jpg" | b"webp" | b"gif" | b"svg") {
            continue;
        }
        if let Ok(id) = Uuid::try_parse_ascii(raw) {
            ids.insert(id);
        }
    }
}

pub(crate) fn collect_element_pictures(
    elements: &[crate::elements::Element],
    ids: &mut BTreeSet<Uuid>,
) {
    for element in elements {
        if let Some(picture) = element.image {
            ids.insert(picture);
        }
        if let Some(picture) = element.meta.component_overrides.image {
            ids.insert(picture);
        }
        for slot in element.meta.component_overrides.children.values() {
            if let Some(picture) = slot.image {
                ids.insert(picture);
            }
        }
        collect_element_pictures(&element.children, ids);
    }
}

impl Project {
    pub fn prepare_picture_bytes(
        mime: &str,
        bytes: &[u8],
        display_width: u32,
    ) -> Result<(Uuid, String)> {
        use crate::limits::{base64_encoded_len, image_data_uri, validate_image_bytes};

        let invalid = |_| crate::Error("Drop a PNG, JPEG, WebP or GIF picture.".into());
        validate_image_bytes(mime, bytes).map_err(invalid)?;
        let scaled = crate::picture_scaling::scaled_bytes_for_display(mime, bytes, display_width)?;
        let (mime, bytes) = if let Some((scaled_bytes, scaled_mime)) = &scaled
            && scaled_mime.len() + base64_encoded_len(scaled_bytes.len())
                < mime.len() + base64_encoded_len(bytes.len())
        {
            validate_image_bytes(scaled_mime, scaled_bytes).map_err(invalid)?;
            (*scaled_mime, scaled_bytes.as_slice())
        } else {
            (mime, bytes)
        };
        let uri = image_data_uri(mime, bytes);
        Ok((inline_image_id(&uri), uri))
    }

    pub fn prepare_picture(uri: &str, display_width: u32) -> Result<(Uuid, String)> {
        store_picture_uri(uri)?;
        let scaled = crate::picture_scaling::scaled_for_display(uri, display_width)?
            .unwrap_or_else(|| uri.to_owned());
        let id = store_picture_uri(&scaled)?;
        Ok((id, scaled))
    }
}

fn parse_svg_length_px(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let split = trimmed
        .find(|c: char| !matches!(c, '0'..='9' | '.' | '+' | '-' | 'e' | 'E'))
        .unwrap_or(trimmed.len());
    let number: f64 = trimmed[..split].parse().ok()?;
    if !number.is_finite() || number <= 0.0 {
        return None;
    }
    let unit = trimmed[split..].trim();
    let scale = match unit.to_ascii_lowercase().as_str() {
        "" | "px" => 1.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        _ => return None,
    };
    let px = number * scale;
    (px.is_finite() && px > 0.0).then_some(px)
}

fn parse_svg_viewbox(raw: &str) -> Option<(f64, f64)> {
    let mut parts = raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|part| !part.is_empty());
    let min_x: f64 = parts.next()?.parse().ok()?;
    let min_y: f64 = parts.next()?.parse().ok()?;
    let width: f64 = parts.next()?.parse().ok()?;
    let height: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some()
        || !min_x.is_finite()
        || !min_y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
    {
        return None;
    }
    Some((width, height))
}

fn svg_intrinsic_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let source = std::str::from_utf8(bytes).ok()?;
    let mut reader = quick_xml::Reader::from_str(source);
    loop {
        match reader.read_event().ok()? {
            quick_xml::events::Event::Start(element) | quick_xml::events::Event::Empty(element) => {
                let tag = element.name();
                let local = tag.as_ref().rsplit(':').next().unwrap_or(tag.as_ref());
                if !local.eq_ignore_ascii_case("svg") {
                    return None;
                }
                let mut width = None;
                let mut height = None;
                let mut view_box = None;
                for attr in element.attributes().flatten() {
                    let key = attr.key.as_ref();
                    let val = attr
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .ok()?;
                    if key.eq_ignore_ascii_case("width") {
                        width = parse_svg_length_px(&val);
                    } else if key.eq_ignore_ascii_case("height") {
                        height = parse_svg_length_px(&val);
                    } else if key.eq_ignore_ascii_case("viewbox") {
                        view_box = parse_svg_viewbox(&val);
                    }
                }
                let (w, h) = match (width, height, view_box) {
                    (Some(w), Some(h), _) => (w, h),
                    (Some(w), None, Some((vb_w, vb_h))) => (w, w * (vb_h / vb_w)),
                    (None, Some(h), Some((vb_w, vb_h))) => (h * (vb_w / vb_h), h),
                    (None, None, Some((vb_w, vb_h))) => (vb_w, vb_h),
                    _ => return None,
                };
                if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
                    return None;
                }
                let w = w.ceil().clamp(1.0, u32::MAX as f64) as u32;
                let h = h.ceil().clamp(1.0, u32::MAX as f64) as u32;
                return Some((w, h));
            }
            quick_xml::events::Event::Eof => return None,
            _ => {}
        }
    }
}

pub(crate) fn store_picture_uri(uri: &str) -> Result<Uuid> {
    ensure(
        crate::limits::decode_image_data_uri(uri).is_ok(),
        "Drop a PNG, JPEG, WebP or GIF picture.",
    )?;
    Ok(inline_image_id(uri))
}

pub(crate) fn store_picture_data(uri: &str) -> Result<(Uuid, PictureData)> {
    let data = PictureData::from_data_uri(uri)
        .map_err(|_| crate::Error("Drop a PNG, JPEG, WebP or GIF picture.".into()))?;
    Ok((inline_image_id(uri), data))
}

fn validate_pictures(pictures: &BTreeMap<Uuid, PictureData>) -> Result<()> {
    for (id, picture) in pictures {
        picture.validate()?;
        ensure(
            *id == picture.content_id(),
            "A project picture failed its integrity check.",
        )?;
    }
    Ok(())
}

impl crate::model::Project {
    pub(crate) fn store_request_pictures(&mut self, request_ids: &[uuid::Uuid]) -> Result<()> {
        for request in self
            .requests
            .iter()
            .filter(|request| request_ids.contains(&request.id))
        {
            for attachment in &request.attachments {
                if attachment.kind == AttachmentKind::Image
                    && let Some(uri) = &attachment.data_uri
                {
                    let (id, data) = crate::project_assets::store_picture_data(uri)?;
                    self.pictures.insert(id, data);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn store_snapshot_pictures(
        &mut self,
        snapshot: &crate::requirements::RequirementsSnapshot,
    ) -> Result<()> {
        self.store_request_pictures(&snapshot.request_ids()?)?;
        for candidate in &snapshot.licensed_images {
            let (id, data) = crate::project_assets::store_picture_data(&candidate.data_uri)?;
            ensure(
                id == candidate.id,
                "A licensed image candidate failed its integrity check.",
            )?;
            self.pictures.insert(id, data);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_data_content_id_matches_uri_across_chunk_boundaries_and_round_trips_json() {
        for payload_len in [14usize, 15, 16, 3071, 3072, 3073, 6200] {
            let mut gif = b"GIF89a\x01\x00\x01\x00".to_vec();
            gif.resize(payload_len - 1, (payload_len % 251) as u8);
            gif.push(b';');

            let pic = PictureData::from_bytes("image/gif", gif.clone()).unwrap();
            let id_without_uri = pic.content_id();
            assert_eq!(
                pic.retained_data_uri_len(),
                0,
                "content_id must not eagerly base64-encode the picture"
            );

            let expected_uri = crate::limits::image_data_uri("image/gif", &gif);
            assert_eq!(id_without_uri, inline_image_id(&expected_uri));
            assert_eq!(pic.bytes(), gif.as_slice());
            assert_eq!(pic.mime(), "image/gif");

            let json = serde_json::to_string(&pic).unwrap();
            let decoded: PictureData = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, pic);
            assert_eq!(decoded.content_id(), id_without_uri);
            assert_eq!(
                decoded.retained_data_uri_len(),
                0,
                "deserializing should not retain base64 text in memory"
            );
        }
    }

    #[test]
    fn picture_data_caches_validation_state_after_first_pass() {
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><rect width=\"10\" height=\"10\" fill=\"red\"/></svg>";
        let from_bytes = PictureData::from_bytes("image/svg+xml", svg.to_vec()).unwrap();
        assert!(from_bytes.is_validated());
        assert!(from_bytes.validate().is_ok());

        let uri = crate::limits::image_data_uri("image/svg+xml", svg);
        let from_uri = PictureData::from_data_uri(&uri).unwrap();
        assert!(from_uri.is_validated());

        let raw_valid = PictureData::from_raw_parts("image/svg+xml", svg.to_vec());
        assert!(!raw_valid.is_validated());
        assert!(raw_valid.validate().is_ok());
        assert!(raw_valid.is_validated());
        assert!(raw_valid.validate().is_ok());

        let raw_invalid = PictureData::from_raw_parts("image/png", Vec::new());
        assert!(!raw_invalid.is_validated());
        assert!(raw_invalid.validate().is_err());
        assert!(!raw_invalid.is_validated());
        assert!(raw_invalid.validate().is_err());
    }

    #[test]
    fn des356_svg_percentage_and_partial_dimensions_use_viewbox_aspect_ratio() {
        let pct_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100%" height="100%" viewBox="0 0 360 60"><rect width="360" height="60" fill="#111"/></svg>"##;
        assert_eq!(
            Project::picture_dimensions_from_bytes("image/svg+xml", pct_svg).unwrap(),
            (360, 60)
        );

        let viewbox_only = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0, 0, 240, 48"><rect width="240" height="48" fill="#111"/></svg>"##;
        assert_eq!(
            Project::picture_dimensions_from_bytes("image/svg+xml", viewbox_only).unwrap(),
            (240, 48)
        );

        let width_only = br##"<svg xmlns="http://www.w3.org/2000/svg" width="180px" height="100%" viewBox="0 0 360 60"><rect width="360" height="60" fill="#111"/></svg>"##;
        assert_eq!(
            Project::picture_dimensions_from_bytes("image/svg+xml", width_only).unwrap(),
            (180, 30)
        );

        let height_only = br##"<svg xmlns="http://www.w3.org/2000/svg" height="30" viewBox="0 0 360 60"><rect width="360" height="60" fill="#111"/></svg>"##;
        assert_eq!(
            Project::picture_dimensions_from_bytes("image/svg+xml", height_only).unwrap(),
            (180, 30)
        );

        let pt_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="180pt" height="30pt" viewBox="0 0 180 30"><rect width="180" height="30" fill="#111"/></svg>"##;
        assert_eq!(
            Project::picture_dimensions_from_bytes("image/svg+xml", pt_svg).unwrap(),
            (240, 40)
        );
    }
}
