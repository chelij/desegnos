use crate::{Error, Result};
pub fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

pub fn stable_uuid(seed: &str) -> uuid::Uuid {
    let hash = digest(seed.as_bytes());
    let mut bytes = [0_u8; 16];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&hash[index * 2..index * 2 + 2], 16).expect("digest is hexadecimal");
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes)
}

pub(crate) fn required_nullable<'de, D, T>(
    deserializer: D,
) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    serde::Deserialize::deserialize(deserializer)
}

pub(crate) fn ensure(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error(message.into()))
    }
}

pub(crate) fn ensure_lazy(condition: bool, message: impl FnOnce() -> String) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error(message()))
    }
}

macro_rules! admit {
    ($items:expr, $item:expr, $capacity:expr, $limit:expr, $duplicate:expr $(, $check:block)?) => {{
        $crate::validation::ensure($items.len() < $capacity, $limit)?;
        $crate::validation::ensure(
            !$items.iter().any(|existing| existing.id == $item.id),
            $duplicate,
        )?;
        $( $check )?
        $items.push($item);
        Ok(())
    }};
}
pub(crate) use admit;

pub(crate) fn validate_text(
    value: &str,
    label: &str,
    maximum: usize,
    required: bool,
) -> Result<()> {
    ensure_lazy(!required || !value.trim().is_empty(), || {
        format!("{label} is required.")
    })?;
    ensure_lazy(value.chars().count() <= maximum, || {
        format!("{label} exceeds {maximum} characters.")
    })?;
    ensure_lazy(!value.contains('\0'), || {
        format!("{label} cannot contain null characters.")
    })
}

pub fn valid_link_url(url: &str) -> bool {
    let url = url.trim();
    if url.is_empty() || url.len() > crate::limits::MAX_HTTP_URL_BYTES {
        return false;
    }
    if url.chars().any(|c| c == '\0' || c.is_control()) {
        return false;
    }
    if let Some(fragment) = url.strip_prefix('#') {
        return !fragment.is_empty() && !fragment.chars().any(char::is_whitespace);
    }
    if url.len() > 7 && url[..7].eq_ignore_ascii_case("mailto:") {
        let rest = &url[7..];
        return !rest.is_empty() && !rest.chars().any(char::is_whitespace);
    }
    if url.len() > 4 && url[..4].eq_ignore_ascii_case("tel:") {
        let rest = &url[4..];
        return !rest.is_empty() && rest.chars().any(|c| c.is_ascii_digit());
    }
    if url.starts_with('/') {
        return crate::model::validate_path(url).is_ok();
    }
    crate::limits::valid_http_url(url)
}

pub(crate) fn validate_link_url(url: &str) -> Result<()> {
    ensure(
        valid_link_url(url),
        "Enter an http(s) address, /path, #anchor, mailto:, or tel: link.",
    )
}

#[cfg(test)]
mod tests {
    use super::valid_link_url;

    #[test]
    fn link_url_validation_accepts_anchors_mailto_tel_paths_and_http() {
        assert!(valid_link_url("https://example.com/a?b=1"));
        assert!(valid_link_url("http://example.com"));
        assert!(valid_link_url("/pricing"));
        assert!(valid_link_url("#features"));
        assert!(valid_link_url("mailto:hello@example.com"));
        assert!(valid_link_url("MAILTO:team@example.com?subject=Hi"));
        assert!(valid_link_url("tel:+1-555-0100"));

        assert!(!valid_link_url(""));
        assert!(!valid_link_url("#"));
        assert!(!valid_link_url("#bad anchor"));
        assert!(!valid_link_url("mailto:"));
        assert!(!valid_link_url("tel:"));
        assert!(!valid_link_url("tel:abc"));
        assert!(!valid_link_url("javascript:alert(1)"));
        assert!(!valid_link_url("//example.com"));
        assert!(!valid_link_url("https://user:secret@example.com"));
    }
}
