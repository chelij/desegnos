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
