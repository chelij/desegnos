//! Project image bytes stay in Desegnos; elements and reference items reference them by id.
use crate::{Result, attachments::AttachmentKind, model::Project, validation::ensure};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const PROJECT_ASSET_SCHEME: &str = "desegnos-asset:";

pub fn project_asset_reference(id: Uuid) -> String {
    format!("{PROJECT_ASSET_SCHEME}{id}")
}

pub(crate) fn inline_image_id(uri: &str) -> Uuid {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(uri.as_bytes());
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
            pictures.values().map(String::len).sum::<usize>() <= crate::limits::MAX_IMPORTED_PICTURE_TOTAL,
            "Pasted pictures are too large.",
        )?;
        for (id, uri) in pictures {
            ensure(
                store_picture_uri(&uri)? == id,
                "A pasted picture failed its integrity check.",
            )?;
            self.pictures.insert(id, std::sync::Arc::from(uri));
        }
        Ok(())
    }
    /// Read the displayed dimensions of a validated embedded picture, without decoding pixels.
    pub fn picture_dimensions(uri:&str)->Result<(u32,u32)>{
        use image::ImageDecoder as _;
        let(mime,bytes)=crate::limits::decode_image_data_uri(uri)?;
        let(width,height)=if mime=="image/svg+xml"{
            let tree=resvg::usvg::Tree::from_data(&bytes,&resvg::usvg::Options::default()).map_err(|_|crate::Error("Cannot read SVG dimensions.".into()))?;
            let size=tree.size().to_int_size();(size.width(),size.height())
        }else if mime=="image/gif"{
            ensure(bytes.len()>=10,"Cannot read GIF dimensions.")?;
            (u16::from_le_bytes([bytes[6],bytes[7]])as u32,u16::from_le_bytes([bytes[8],bytes[9]])as u32)
        }else{
            let mut decoder=image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e|crate::Error(e.to_string()))?.into_decoder().map_err(|e|crate::Error(e.to_string()))?;
            let(width,height)=decoder.dimensions();
            if matches!(decoder.orientation().ok(),Some(image::metadata::Orientation::Rotate90|image::metadata::Orientation::Rotate270|image::metadata::Orientation::Rotate90FlipH|image::metadata::Orientation::Rotate270FlipH)){(height,width)}else{(width,height)}
        };
        ensure(width>0&&height>0&&u64::from(width)*u64::from(height)<=crate::limits::MAX_IMAGE_PIXELS,"The picture exceeds the pixel limit.")?;
        Ok((width,height))
    }
    /// A picture id resolves from the shared project store or an imported identity catalogue;
    /// its bytes stay in the project.
    pub(crate) fn picture_uri(&self, id: Uuid) -> Option<std::sync::Arc<str>> {
        self.pictures.get(&id).cloned().or_else(|| {
            let identity = self.imported_identity.as_ref()?;
            identity
                .assets
                .iter()
                .find(|asset| asset.id == id)
                .map(|asset| std::sync::Arc::from(asset.data_uri.as_str()))
                .or_else(|| {
                    identity
                        .photos
                        .iter()
                        .find(|photo| photo.id == id)
                        .map(|photo| photo.data_uri.clone())
                })
        })
    }

    fn referenced_picture_ids(&self) -> BTreeSet<Uuid> {
        let mut ids = referenced_ids(&self.pages, &self.reference);
        for definition in self.linked.values() {
            collect_element_pictures(std::slice::from_ref(&definition.master), &mut ids);
        }
        ids
    }

    pub fn prune_picture_store(&mut self) -> Result<()> {
        let mut pictures = self.pictures.clone();
        let used = self.referenced_picture_ids();
        pictures.retain(|id, _| used.contains(id));
        validate_pictures(&pictures)?;
        self.pictures = pictures;
        Ok(())
    }

    /// Runs on every edit, so it only checks that each reference is known. Picture bytes are
    /// verified when they enter the store and when a project is opened.
    pub(crate) fn validate_picture_store(&self) -> Result<()> {
        let referenced = self.referenced_picture_ids();
        for id in referenced {
            let known = self.picture_uri(id).is_some();
            ensure(
                known,
                "An image in the project refers to a picture that is not stored.",
            )?;
        }
        Ok(())
    }

    pub fn picture_bytes(&self, id: Uuid) -> Option<(String, Vec<u8>)> {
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
        if let crate::model::ReferenceKind::Image { picture, .. } = &item.kind {
            ids.insert(*picture);
        }
    }
    for page in pages {
        collect_element_pictures(&page.elements, &mut ids);
    }
    ids
}

pub(crate) fn collect_element_pictures(
    elements: &[crate::elements::Element],
    ids: &mut BTreeSet<Uuid>,
) {
    for element in elements {
        if let Some(picture) = element.image {
            ids.insert(picture);
        }
        collect_element_pictures(&element.children, ids);
    }
}

impl Project {
    /// Validate and optionally scale a picture before it enters the project store. Returns the
    /// id and the bytes that were actually stored, so the caller can build the picture map.
    pub fn prepare_picture(uri: &str, display_width: u32) -> Result<(Uuid, String)> {
        store_picture_uri(uri)?;
        let scaled = crate::picture_scaling::scaled_for_display(uri, display_width)?
            .unwrap_or_else(|| uri.to_owned());
        let id = store_picture_uri(&scaled)?;
        Ok((id, scaled))
    }
}

pub(crate) fn store_picture_uri(uri: &str) -> Result<Uuid> {
    ensure(
        crate::limits::decode_image_data_uri(uri).is_ok(),
        "Drop a PNG, JPEG, WebP or GIF picture.",
    )?;
    Ok(inline_image_id(uri))
}

fn validate_pictures(pictures: &BTreeMap<Uuid, std::sync::Arc<str>>) -> Result<()> {
    for (id, uri) in pictures {
        ensure(
            crate::limits::decode_image_data_uri(uri).is_ok() && *id == inline_image_id(uri),
            "A project picture failed its integrity check.",
        )?;
    }
    Ok(())
}

impl crate::model::Project {
    /// Promote the frozen requests' original pictures before validating or applying their
    /// generated elements. The live project is unchanged until the whole reply is accepted.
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
                    let id = crate::project_assets::store_picture_uri(uri)?;
                    self.pictures.insert(id, uri.clone());
                }
            }
        }
        Ok(())
    }
}
