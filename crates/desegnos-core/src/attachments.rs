use crate::{Result, validation::ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentKind {
    Image,
    Text,
    Link,
    WebsiteReference,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestAttachment {
    pub id: String,
    pub name: String,
    pub kind: AttachmentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_uri: Option<std::sync::Arc<str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl RequestAttachment {
    pub(crate) fn picture_id(&self) -> Option<uuid::Uuid> {
        if self.kind != AttachmentKind::Image {
            return None;
        }
        self.data_uri
            .as_deref()
            .map(crate::project_assets::inline_image_id)
    }

    pub fn from_image_bytes(id: String, name: String, mime: &str, bytes: &[u8]) -> Result<Self> {
        validate_identity(&id, &name)?;
        ensure(
            crate::limits::IMAGE_MIME_TYPES.contains(&mime)
                && crate::limits::validate_image_bytes(mime, bytes).is_ok(),
            "Attach a PNG, JPEG, WebP or GIF picture.",
        )?;
        Ok(Self {
            id,
            name,
            kind: AttachmentKind::Image,
            data_uri: Some(crate::limits::image_data_uri(mime, bytes).into()),
            text: None,
            url: None,
        })
    }

    pub fn validate(&self) -> Result<()> {
        validate_identity(&self.id, &self.name)?;
        match self.kind {
            AttachmentKind::Image => ensure(
                self.text.is_none()
                    && self.url.is_none()
                    && self.data_uri.as_deref().is_some_and(|uri| {
                        crate::limits::decode_image_data_uri(uri)
                            .is_ok_and(|(mime, _)| crate::limits::IMAGE_MIME_TYPES.contains(&mime))
                    }),
                "Attach a PNG, JPEG, WebP or GIF picture.",
            ),
            AttachmentKind::Text => ensure(
                self.data_uri.is_none()
                    && self.url.is_none()
                    && self.text.as_ref().is_some_and(|text| {
                        !text.trim().is_empty()
                            && !text.contains('\0')
                            && text.chars().count() <= crate::limits::MAX_ATTACHMENT_TEXT_CHARS
                    }),
                "Attach a text file that is not empty.",
            ),
            AttachmentKind::WebsiteReference => ensure(
                self.data_uri.is_none()
                    && self.text.as_ref().is_some_and(|text| {
                        !text.trim().is_empty() && !text.contains('\0')
                            && text.chars().count() <= 3500
                    })
                    && self.url.as_ref().is_some_and(|url| {
                        url.starts_with("https://") && crate::limits::valid_http_url(url)
                    }),
                "Attach a short design summary from a public HTTPS website.",
            ),
            AttachmentKind::Link => ensure(
                self.data_uri.is_none()
                    && self.text.is_none()
                    && self
                        .url
                        .as_ref()
                        .is_some_and(|url| crate::limits::valid_http_url(url)),
                "Attach a web address that starts with https://.",
            ),
        }
    }
}

fn validate_identity(id: &str, name: &str) -> Result<()> {
    ensure(
        !id.is_empty()
            && id.len() <= 16
            && id.bytes().all(|b| b.is_ascii_alphanumeric()),
        "An attachment has an invalid identifier.",
    )?;
    ensure(
        !name.trim().is_empty()
            && name.chars().count() <= crate::limits::MAX_NAME_CHARS
            && !name.chars().any(char::is_control),
        "Give the attachment a short file name.",
    )
}

#[cfg(test)]
mod tests {
    use super::{AttachmentKind, RequestAttachment};

    #[test]
    fn raw_attachment_matches_the_validated_canonical_uri() {
        let bytes = b"\xff\xd8\xff\xff\xd9";
        let valid = RequestAttachment::from_image_bytes(
            "sample1".into(), "sample.jpg".into(), "image/jpeg", bytes,
        )
        .unwrap();
        assert_eq!(valid.kind, AttachmentKind::Image);
        assert_eq!(
            valid.data_uri.as_deref(),
            Some(crate::limits::image_data_uri("image/jpeg", bytes).as_str()),
        );
        assert!(valid.validate().is_ok());

        for (mime, bytes) in [
            ("image/jpeg", b"\xff\xd8\xff".as_slice()),
            ("image/png", bytes.as_slice()),
            ("image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg'/>".as_slice()),
            ("image/gif", b"".as_slice()),
        ] {
            let mut embedded = valid.clone();
            embedded.data_uri = Some(crate::limits::image_data_uri(mime, bytes).into());
            assert_eq!(
                RequestAttachment::from_image_bytes(
                    "sample1".into(), "sample.jpg".into(), mime, bytes,
                )
                .unwrap_err().to_string(),
                embedded.validate().unwrap_err().to_string(),
            );
        }
        assert_eq!(
            RequestAttachment::from_image_bytes(
                "bad-id".into(), "".into(), "image/jpeg", &[],
            )
            .unwrap_err().to_string(),
            "An attachment has an invalid identifier.",
        );
    }
}
