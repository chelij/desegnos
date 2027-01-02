use crate::{Error, Result, validation::ensure};
use base64::{Engine, engine::general_purpose::{STANDARD, STANDARD_NO_PAD}};

pub const MAX_LAYER_LABEL_CHARS: usize = 80;
pub const MAX_NAME_CHARS: usize = 120;
pub const MAX_HTTP_URL_BYTES: usize = 2048;
pub const MAX_IMAGE_PIXELS: u64 = 256_000_000;
pub const GRID_PIXEL_MIN: f64 = 1.0;
pub const GRID_PIXEL_MAX: f64 = 512.0;
pub const GRID_PERCENT_MIN: f64 = 0.25;
pub const GRID_PERCENT_MAX: f64 = 100.0;
pub const MAX_FONT_WEIGHT: u16 = 1000;
pub const MAX_STROKE_WIDTH: f64 = 256.0;
pub const MAX_RADIUS: f64 = 40_000.0;
pub const MAX_SHADOW_OFFSET: f64 = 40_000.0;
pub const MAX_SHADOW_BLUR: f64 = 4096.0;
pub const MAX_LAYOUT_SPACING: f64 = 4096.0;
pub const MAX_GRID_COLUMNS: u32 = 64;
pub const TEXT_SIZE_RANGE: (f64, f64) = (1.0, 512.0);
pub const LINE_HEIGHT_MAX: f64 = 10.0;
pub const MAX_LETTER_SPACING: f64 = 100.0;
pub const MAX_FONT_FAMILY_CHARS: usize = 200;
pub const DEFAULT_PAGE_BACKGROUND: &str = "#ffffff";
pub const MAX_REQUEST_SHAPE_POINTS: usize = 4096;
pub const IMAGE_MIME_TYPES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif"];

pub const MAX_IDENTITY_LOGO_BYTES: usize = 128 * 1024;
pub const MAX_IDENTITY_LOGO_URI_BYTES: usize = 256 * 1024;
pub const MAX_IDENTITY_LOGO_URI_TOTAL_BYTES: usize = 512 * 1024;
pub const MAX_IDENTITY_PHOTO_URI_BYTES: usize = 96 * 1024;

pub fn image_mime_for_extension(extension: &str) -> Option<&'static str> {
    match extension {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

pub const fn base64_encoded_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

pub fn valid_http_url(value: &str) -> bool {
    value.len() <= MAX_HTTP_URL_BYTES
        && url::Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

pub fn validate_http_url(value: &str) -> Result<()> {
    ensure(
        valid_http_url(value),
        "A web address must start with http:// or https:// and have a host and no credentials.",
    )
}

pub fn is_hex_colour(value: &str) -> bool {
    value.strip_prefix('#').is_some_and(|hex| {
        matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

pub(crate) fn is_page_background(value: &str) -> bool {
    value == "transparent" || is_hex_colour(value)
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn split_image_data_uri(value: &str) -> Result<(&str, &str)> {
    let (mime, encoded) = value
        .strip_prefix("data:")
        .and_then(|value| value.split_once(";base64,"))
        .ok_or_else(|| Error("An image must use an embedded base64 data URI.".into()))?;
    ensure(
        IMAGE_MIME_TYPES.contains(&mime) || mime == "image/svg+xml",
        "Use a PNG, JPEG, WebP, GIF or SVG image.",
    )?;
    Ok((mime, encoded))
}

pub fn decode_image_data_uri(value: &str) -> Result<(&str, Vec<u8>)> {
    let (mime, encoded) = split_image_data_uri(value)?;
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| Error("An image contains invalid base64 data.".into()))?;
    ensure(!bytes.is_empty(), "An image must use canonical base64 data.")?;
    validate_image_bytes(mime, &bytes)?;
    Ok((mime, bytes))
}

fn percent_decode_bounded(input: &str, max_bytes: usize) -> Result<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().min(max_bytes));
    let mut i = 0usize;
    let hex = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    while i < bytes.len() {
        if out.len() >= max_bytes {
            return Err(Error("An embedded image exceeds the import size limit.".into()));
        }
        if bytes[i] == b'%' {
            let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex),
                bytes.get(i + 2).copied().and_then(hex),
            ) else {
                return Err(Error(
                    "An embedded SVG data URI contains invalid percent-encoding.".into(),
                ));
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

pub fn is_valid_avif_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let box_len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if box_len < 16 || box_len > bytes.len() {
        return false;
    }
    let major = &bytes[8..12];
    if matches!(major, b"avif" | b"avis") {
        return true;
    }
    let mut offset = 16usize;
    while offset + 4 <= box_len {
        if matches!(&bytes[offset..offset + 4], b"avif" | b"avis") {
            return true;
        }
        offset += 4;
    }
    false
}

fn decode_forgiving_base64(payload: &str, max_decoded_bytes: usize) -> Result<Vec<u8>> {
    let raw_bytes = if payload.contains('%') {
        let decoded = percent_decode_bounded(payload, max_decoded_bytes.saturating_mul(2))?;
        String::from_utf8(decoded)
            .map_err(|_| Error("An image contains invalid base64 data.".into()))?
    } else {
        payload.to_owned()
    };
    let mut cleaned = String::with_capacity(raw_bytes.len());
    for b in raw_bytes.bytes() {
        if !b.is_ascii_whitespace() {
            cleaned.push(char::from(b));
        }
    }
    let mut pad_count = 0usize;
    while cleaned.ends_with('=') {
        cleaned.pop();
        pad_count += 1;
    }
    ensure(
        pad_count <= 2 && cleaned.len() % 4 != 1,
        "An image contains invalid base64 data.",
    )?;
    ensure(
        cleaned.len() <= max_decoded_bytes.saturating_mul(2),
        "An embedded image exceeds the import size limit.",
    )?;
    STANDARD_NO_PAD
        .decode(cleaned.as_bytes())
        .map_err(|_| Error("An image contains invalid base64 data.".into()))
}

pub fn decode_imported_image_data_uri(value: &str) -> Result<(&'static str, Vec<u8>)> {
    let trimmed = value.trim();
    let rest = if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("data:") {
        &trimmed[5..]
    } else {
        return Err(Error("An image must use an embedded data URI.".into()));
    };
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| Error("An image data URI is missing its payload separator.".into()))?;
    let mut parts = meta.split(';');
    let raw_mime = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
    let mime: &'static str = match raw_mime.as_str() {
        "image/png" => "image/png",
        "image/jpeg" => "image/jpeg",
        "image/webp" => "image/webp",
        "image/gif" => "image/gif",
        "image/svg+xml" => "image/svg+xml",
        "image/avif" => "image/avif",
        _ => return Err(Error("Use a PNG, JPEG, WebP, GIF, AVIF or SVG image.".into())),
    };
    let mut is_base64 = false;
    for param in parts {
        let p = param.trim();
        if p.eq_ignore_ascii_case("base64") {
            is_base64 = true;
        }
    }
    let bytes = if is_base64 {
        decode_forgiving_base64(payload, MAX_WEBSITE_FILE_BYTES)?
    } else if mime == "image/svg+xml" {
        percent_decode_bounded(payload, MAX_WEBSITE_FILE_BYTES)?
    } else {
        return Err(Error("An image must use an embedded base64 data URI.".into()));
    };
    ensure(
        !bytes.is_empty() && bytes.len() <= MAX_WEBSITE_FILE_BYTES,
        "An image must use non-empty data within the size limit.",
    )?;
    if mime == "image/avif" {
        ensure(
            is_valid_avif_bytes(&bytes),
            "An image's contents do not match its media type.",
        )?;
    } else {
        validate_image_bytes(mime, &bytes)?;
    }
    Ok((mime, bytes))
}

pub(crate) fn validate_image_bytes(mime: &str, bytes: &[u8]) -> Result<()> {
    let matches = match mime {
        "image/png" => {
            bytes.len() >= 33
                && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                && &bytes[12..16] == b"IHDR"
        }
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff") && bytes.ends_with(b"\xff\xd9"),
        "image/webp" => {
            bytes.len() >= 20
                && &bytes[..4] == b"RIFF"
                && &bytes[8..12] == b"WEBP"
                && matches!(&bytes[12..16], b"VP8 " | b"VP8L" | b"VP8X")
                && u32::from_le_bytes(bytes[4..8].try_into().expect("four bytes")) as usize
                    == bytes.len() - 8
        }
        "image/gif" => {
            bytes.len() >= 14
                && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"))
                && bytes.ends_with(b";")
        }
        "image/svg+xml" => {
            crate::svg_validation::validate_svg(bytes)?;
            true
        }
        _ => false,
    };
    ensure(matches, "An image's contents do not match its media type.")
}

pub const MAX_EXPORT_DESTINATION: usize = 4_096;

pub const MAX_PAGES: usize = 100;

pub const MAX_PAGE_SIZES: usize = 8;

pub const MAX_PROMPT_CHARS: usize = 16_384;

pub const MAX_REFERENCE_ITEMS: usize = 1000;

pub const MAX_POINTERS: usize = 1000;

pub const MAX_REQUESTS: usize = 256;

pub const MAX_REQUEST_TARGETS: usize = 64;

pub const MAX_RULER_GUIDES: usize = 512;

pub const MAX_NAMED_VIEWS: usize = 50;

pub const MAX_NAMED_VIEW_NAME_CHARS: usize = 80;

pub const MAX_VIEWPORT_SIDE: u32 = 100_000;

pub const MAX_ELEMENTS: usize = 10_000;

pub const MAX_ELEMENT_DEPTH: usize = 32;

pub const MAX_ELEMENT_CODE_CHARS: usize = 200_000;

pub const MAX_ELEMENT_REQUESTS: usize = 100;

pub const MAX_ELEMENT_CONTEXT: usize = 32;

pub const AUTOSAVE_INTERVAL_MS: u64 = 3000;

pub const MAX_ELEMENT_OPTIONS: usize = 100;

pub const MAX_ELEMENT_CHILDREN: usize = 512;

pub const MAX_REQUEST_OPERATIONS: usize = 2048;

pub const MAX_EXPORT_COMMENT_CHARS: usize = 2048;

pub const MAX_ELEMENT_NAME_CHARS: usize = MAX_NAME_CHARS;

pub const MAX_LINKED_DEFINITIONS: usize = 1_000;

pub const MAX_IDENTITY_ASSETS: usize = 4;

pub const MAX_IDENTITY_ASSET_BYTES: usize = 512 * 1024;

pub const MAX_PROJECT_PHOTO_BYTES: usize = 200 * 1024;

pub const MAX_PHOTO_DESCRIPTION_CHARS: usize = 200;

pub const MAX_IMPORTED_ITEMS: usize = 64;

pub const AI_PREVIEW_BYTES: usize = 48 * 1024;
pub const AI_PREVIEW_TOKEN_RESERVE: u64 = 512;
pub const AI_PREVIEW_EDGE: u32 = 512;
pub const MAX_REQUEST_IMAGES: usize = 8;

pub const MAX_REQUIREMENTS_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_RENDER_EDGE: u32 = 16_384;
pub const MAX_RENDER_PIXELS: u64 = 64_000_000;

pub const MAX_IMPORT_PAGES: usize = 30;
pub const MAX_IMPORT_CAPTURES: usize = MAX_IMPORT_PAGES * 2;
pub const MAX_WEBSITE_FILE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IDENTITY_SOURCE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_REQUEST_FILE_BYTES: usize = 32 * 1024 * 1024;
pub const DEFAULT_PICTURE_WIDTH: u32 = 1440;
pub const MAX_LOCAL_PREVIEW_BYTES: u64 = 64 * 1024 * 1024;

pub const MAX_IDENTITY_RECORD_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_CLIPBOARD_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_EXPORT_CHECK_BYTES: usize = 8 * 1024 * 1024;

pub const MAX_EMBED_DEPTH: usize = 3;

pub const MAX_EXPORT_FILE_BYTES: usize = 4 * 1024 * 1024;

pub const MAX_EXPORT_BYTES: usize = 64 * 1024 * 1024;

pub const MAX_EXPORT_FILES: usize = 2_000;

pub const MAX_GENERATION_BYTES: usize = 8 * 1024 * 1024;

pub const MAX_GENERATION_REQUESTS: usize = 512;

pub const MAX_GENERATED_IMAGES: usize = 8;

pub const MAX_POINTER_CLASSIFICATIONS: usize = 1000;

pub const MAX_DECISION_PROPOSALS: usize = 128;

pub const MAX_DESIGN_CRITICISMS: usize = 512;

pub const MAX_APPLIED_JOBS: usize = 10_000;

pub const MAX_EXPLANATION_CHARS: usize = 4096;

pub const MAX_DOWNLOADED_IMAGE_BYTES: usize = 256 * 1024;

pub const REQUEST_HISTORY_CHARS: usize = 3000;

pub const MAX_RECORDS_PER_LAYER: usize = 5;

pub const MAX_UNDO_STEPS: usize = 200;

pub const MAX_STYLESHEETS: usize = 4;

pub const MAX_LOGOS: usize = 6;

pub const MAX_PHOTOS: usize = 32;

pub const MAX_WEBSITE_LINKS: usize = 128;

pub const MAX_WEBSITE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_SNAPSHOT_PAGE_BYTES: usize = 1024 * 1024;
pub const MAX_DISCOVERED_PAGES: usize = 256;
pub const MAX_SNAPSHOT_ASSETS: usize = 240;
pub const MAX_SNAPSHOT_TOTAL_BYTES: usize = 96 * 1024 * 1024;
pub const MAX_IMPORTED_PICTURES: usize = 160;
pub const MAX_IMPORTED_PICTURE_TOTAL: usize = 64 * 1024 * 1024;

pub const MAX_REQUEST_ATTACHMENTS: usize = 32;
pub const MAX_IMPORTED_PAGE_CONTEXTS: usize = 10_000;

pub fn image_data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", STANDARD.encode(bytes))
}

pub const IMAGE_GENERATION_SIZE: &str = "1024x1024";

pub const MAX_PROJECT_STYLES: usize = 1000;

pub const MAX_PDF_SHADOW_PIXELS: u32 = 4_000_000;

pub const MAX_ATTACHMENT_TEXT_CHARS: usize = 65_536;
pub const MAX_EDITOR_COORDINATE: f64 = 1_000_000.0;
pub const MAX_PASTED_IMAGE_WIDTH: u32 = 480;
pub const PASTED_NOTE_WIDTH: u32 = 240;
pub const PASTED_NOTE_HEIGHT: u32 = 140;
pub const SWATCH_SIZE: u32 = 120;
pub const RESERVED_ROUTE_NAMES: &[&str] = &[
    "assets",
    "src",
    "node_modules",
    "con",
    "prn",
    "aux",
    "nul",
    "com1",
    "com2",
    "com3",
    "com4",
    "com5",
    "com6",
    "com7",
    "com8",
    "com9",
    "lpt1",
    "lpt2",
    "lpt3",
    "lpt4",
    "lpt5",
    "lpt6",
    "lpt7",
    "lpt8",
    "lpt9",
];
