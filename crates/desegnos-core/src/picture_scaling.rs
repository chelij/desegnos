use crate::limits::{AI_PREVIEW_BYTES, AI_PREVIEW_EDGE};
#[cfg(test)]
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, GenericImageView, ImageDecoder, ImageReader, Rgb, RgbImage, imageops::FilterType,
    metadata::Orientation,
};

const DISPLAY_DENSITY: u32 = 2;

fn decode(data_uri: &str) -> crate::Result<DynamicImage> {
    let (mime, bytes) = crate::limits::decode_image_data_uri(data_uri)?;
    decode_bytes(mime, &bytes)
}

fn decode_bytes(mime: &str, bytes: &[u8]) -> crate::Result<DynamicImage> {
    let (mut picture, orientation) = decode_raster(mime, bytes)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

fn decode_raster(mime: &str, bytes: &[u8]) -> crate::Result<(DynamicImage, Orientation)> {
    crate::validation::ensure(
        matches!(mime, "image/png" | "image/jpeg" | "image/webp"),
        "This image format cannot be scaled.",
    )?;
    let mut decoder = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| crate::Error(format!("Cannot read image format: {error}")))?
        .into_decoder()
        .map_err(|error| crate::Error(format!("Cannot decode image: {error}")))?;
    let (width, height) = decoder.dimensions();
    crate::validation::ensure(
        width > 0
            && height > 0
            && u64::from(width) * u64::from(height) <= crate::limits::MAX_IMAGE_PIXELS,
        "The image exceeds the pixel limit.",
    )?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let picture = DynamicImage::from_decoder(decoder)
        .map_err(|error| crate::Error(format!("Cannot decode image: {error}")))?;
    Ok((picture, orientation))
}

fn encode(picture: &DynamicImage, jpeg_quality: u8) -> Option<(Vec<u8>, &'static str)> {
    let mut bytes = Vec::new();
    if picture.color().has_alpha() {
        picture
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .ok()?;
        Some((bytes, "image/png"))
    } else {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, jpeg_quality)
            .encode_image(&picture.to_rgb8())
            .ok()?;
        Some((bytes, "image/jpeg"))
    }
}

fn flattened(picture: &DynamicImage) -> DynamicImage {
    if !picture.color().has_alpha() {
        return DynamicImage::ImageRgb8(picture.to_rgb8());
    }
    let mut flat = image::RgbaImage::from_pixel(
        picture.width(),
        picture.height(),
        image::Rgba([255, 255, 255, 255]),
    );
    image::imageops::overlay(&mut flat, &picture.to_rgba8(), 0, 0);
    DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(flat).to_rgb8())
}

fn transparent_share(picture: &DynamicImage) -> f64 {
    if !picture.color().has_alpha() {
        return 0.0;
    }
    let pixels = picture.to_rgba8();
    let count = pixels.pixels().filter(|pixel| pixel[3] < 250).count();
    count as f64 / (u64::from(picture.width()) * u64::from(picture.height())) as f64
}

#[derive(Debug, Clone, Default, serde::Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PictureFacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transparent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transparent_percent: Option<u8>,
}

impl PictureFacts {
    fn from_picture(mime: &str, picture: Option<&DynamicImage>) -> Self {
        let share = picture.map(transparent_share).unwrap_or(0.0);
        Self {
            stored_format: Some(mime.into()),
            transparent: (share > 0.005).then_some(true),
            transparent_percent: (share > 0.005).then(|| (share * 100.0).round() as u8),
        }
    }
}

pub(crate) fn image_metadata(data_uri: &str) -> PictureFacts {
    let Ok((mime, _)) = crate::limits::decode_image_data_uri(data_uri) else {
        return PictureFacts::default();
    };
    PictureFacts::from_picture(mime, decode(data_uri).ok().as_ref())
}

pub(crate) fn picture_for_request(data_uri: &str) -> crate::Result<Option<(PictureFacts, String)>> {
    let (mime, _) = crate::limits::decode_image_data_uri(data_uri)?;
    if matches!(mime, "image/gif" | "image/svg+xml") {
        return Ok(None);
    }
    let picture = decode(data_uri)?;
    let facts = PictureFacts::from_picture(mime, Some(&picture));
    let preview = preview(picture)
        .ok_or_else(|| crate::Error("Cannot encode the request image preview.".into()))?;
    Ok(Some((facts, preview)))
}

#[cfg(test)]
fn ai_preview(data_uri: &str) -> Option<String> {
    picture_for_request(data_uri)
        .ok()
        .flatten()
        .map(|(_, preview)| preview)
}

fn preview(picture: DynamicImage) -> Option<String> {
    let mut picture = if transparent_share(&picture) > 0.005 {
        picture
    } else {
        flattened(&picture)
    };
    loop {
        let edge = picture.width().max(picture.height());
        if edge > AI_PREVIEW_EDGE {
            let next = (edge * 3 / 4).max(AI_PREVIEW_EDGE);
            picture = picture.resize(next, next, FilterType::Triangle);
            continue;
        }
        let (bytes, mime) = encode(&picture, 75)?;
        if bytes.len() <= AI_PREVIEW_BYTES {
            return Some(crate::limits::image_data_uri(mime, &bytes));
        }
        let next = (edge * 3 / 4).max(1);
        picture = picture.resize(next, next, FilterType::Triangle);
    }
}

pub fn scaled_for_display(data_uri: &str, display_width: u32) -> crate::Result<Option<String>> {
    scaled_with(
        data_uri,
        display_width.max(1).saturating_mul(DISPLAY_DENSITY),
        FilterType::CatmullRom,
    )
}

pub fn scaled_to_width(data_uri: &str, target: u32) -> crate::Result<Option<String>> {
    scaled_with(data_uri, target, FilterType::Triangle)
}

pub(crate) fn scaled_bytes_for_display(
    mime: &str,
    bytes: &[u8],
    display_width: u32,
) -> crate::Result<Option<(Vec<u8>, &'static str)>> {
    scaled_bytes(
        mime,
        bytes,
        display_width.max(1).saturating_mul(DISPLAY_DENSITY),
        FilterType::CatmullRom,
    )
}

fn scaled_with(
    data_uri: &str,
    target: u32,
    filter: FilterType,
) -> crate::Result<Option<String>> {
    let (mime, bytes) = crate::limits::decode_image_data_uri(data_uri)?;
    let Some((bytes, mime)) = scaled_bytes(mime, &bytes, target, filter)? else {
        return Ok(None);
    };
    let uri = crate::limits::image_data_uri(mime, &bytes);
    Ok((uri.len() < data_uri.len()).then_some(uri))
}

fn scaled_bytes(
    mime: &str,
    bytes: &[u8],
    target: u32,
    filter: FilterType,
) -> crate::Result<Option<(Vec<u8>, &'static str)>> {
    if matches!(mime, "image/gif" | "image/svg+xml") {
        return Ok(None);
    }
    let target = target.max(1);
    let picture = decode_bytes(mime, bytes)?;
    if picture.width() <= target {
        return Ok(None);
    }
    let height = (u64::from(picture.height()) * u64::from(target) / u64::from(picture.width()))
        .max(1) as u32;
    let scaled = picture.resize_exact(target, height, filter);
    encode(&scaled, 85)
        .map(Some)
        .ok_or_else(|| crate::Error("Cannot encode the resized image.".into()))
}

pub fn thumbnail_data_uri(data_uri: &str, edge: u32) -> crate::Result<Option<String>> {
    Ok(thumbnail_bytes(data_uri, edge)?
        .map(|(mime, bytes)| crate::limits::image_data_uri(mime, &bytes)))
}

pub fn thumbnail_bytes(
    data_uri: &str,
    edge: u32,
) -> crate::Result<Option<(&'static str, Vec<u8>)>> {
    let (mime, bytes) = crate::limits::decode_image_data_uri(data_uri)?;
    if matches!(mime, "image/gif" | "image/svg+xml") {
        return Ok(None);
    }
    let (mut picture, orientation) = decode_raster(mime, &bytes)?;
    let edge = edge.max(1);
    if picture.width() <= edge && picture.height() <= edge {
        return Ok(None);
    }
    let thumbnail = if mime == "image/jpeg"
        && let DynamicImage::ImageRgb8(pixels) = &picture
        && let Some(rotated) = rotated_jpeg_thumbnail(pixels, orientation, edge)
    {
        rotated.into()
    } else {
        picture.apply_orientation(orientation);
        picture.thumbnail(edge, edge)
    };
    encode(&thumbnail, 80)
        .map(|(bytes, mime)| Some((mime, bytes)))
        .ok_or_else(|| crate::Error("Cannot encode the thumbnail.".into()))
}

struct TransposedRgb<'a, const REVERSE_X: bool, const REVERSE_Y: bool>(&'a RgbImage);

impl<const REVERSE_X: bool, const REVERSE_Y: bool> GenericImageView
    for TransposedRgb<'_, REVERSE_X, REVERSE_Y>
{
    type Pixel = Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.0.height(), self.0.width())
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let source_x = if REVERSE_X { self.0.width() - 1 - y } else { y };
        let source_y = if REVERSE_Y {
            self.0.height() - 1 - x
        } else {
            x
        };
        *self.0.get_pixel(source_x, source_y)
    }

    fn buffer_with_dimensions(&self, width: u32, height: u32) -> RgbImage {
        self.0.buffer_with_dimensions(width, height)
    }
}

fn rotated_jpeg_thumbnail(
    picture: &RgbImage,
    orientation: Orientation,
    edge: u32,
) -> Option<RgbImage> {
    let (width, height) = (f64::from(picture.height()), f64::from(picture.width()));
    let scale = (f64::from(edge) / width).min(f64::from(edge) / height);
    let width = ((width * scale).round() as u32).max(1);
    let height = ((height * scale).round() as u32).max(1);
    macro_rules! thumbnail {
        ($x:literal, $y:literal) => {
            image::imageops::thumbnail(&TransposedRgb::<$x, $y>(picture), width, height)
        };
    }
    Some(match orientation {
        Orientation::Rotate90FlipH => thumbnail!(false, false),
        Orientation::Rotate90 => thumbnail!(false, true),
        Orientation::Rotate270FlipH => thumbnail!(true, true),
        Orientation::Rotate270 => thumbnail!(true, false),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> String {
        let mut picture = image::RgbImage::new(width, height);
        let mut seed = 7_u32;
        for pixel in picture.pixels_mut() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *pixel = image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8]);
        }
        let mut bytes = Vec::new();
        DynamicImage::ImageRgb8(picture)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        format!("data:image/png;base64,{}", STANDARD.encode(bytes))
    }

    fn size(uri: &str) -> (u32, u32, usize) {
        let bytes = STANDARD.decode(uri.split_once(',').unwrap().1).unwrap();
        let picture = image::load_from_memory(&bytes).unwrap();
        (picture.width(), picture.height(), bytes.len())
    }

    #[test]
    fn byte_preparation_preserves_uri_output_and_rejections() {
        let mut picture = image::RgbaImage::new(128, 96);
        let mut seed = 5_u32;
        for pixel in picture.pixels_mut() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *pixel = image::Rgba(seed.to_le_bytes());
        }
        let image = DynamicImage::ImageRgba8(picture);
        let mut cases = vec![];
        for (format, mime) in [
            (image::ImageFormat::Png, "image/png"),
            (image::ImageFormat::WebP, "image/webp"),
            (image::ImageFormat::Jpeg, "image/jpeg"),
        ] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            if format == image::ImageFormat::Jpeg {
                image.to_rgb8().write_to(&mut bytes, format).unwrap();
            } else {
                image.write_to(&mut bytes, format).unwrap();
            }
            cases.push((mime, bytes.into_inner()));
        }
        cases.extend([
            ("image/gif", STANDARD.decode("R0lGODlhAQABAAAAACw=").unwrap()),
            (
                "image/svg+xml",
                br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32"/></svg>"#
                    .to_vec(),
            ),
            ("image/jpeg", cases[0].1.clone()),
            ("image/png", cases[0].1[..33].to_vec()),
            ("image/avif", cases[0].1.clone()),
            ("image/png", Vec::new()),
        ]);
        for (mime, bytes) in cases {
            for width in [0, 19, 64, u32::MAX] {
                let legacy = crate::Project::prepare_picture(
                    &crate::limits::image_data_uri(mime, &bytes),
                    width,
                );
                let prepared = crate::Project::prepare_picture_bytes(mime, &bytes, width);
                assert_eq!(
                    legacy.map_err(|err| err.to_string()),
                    prepared.map_err(|err| err.to_string()),
                    "{mime} at width {width}"
                );
            }
        }
    }

    #[test]
    fn thumbnail_exif_orientation_matches_full_size_transform() {
        let png_data_uri = png(427, 309);
        let (jpeg, mime) = encode(&decode(&png_data_uri).unwrap(), 81).unwrap();
        let raw = image::load_from_memory(&jpeg).unwrap();
        for (tag, orientation) in [
            (1, Orientation::NoTransforms),
            (2, Orientation::FlipHorizontal),
            (3, Orientation::Rotate180),
            (4, Orientation::FlipVertical),
            (5, Orientation::Rotate90FlipH),
            (6, Orientation::Rotate90),
            (7, Orientation::Rotate270FlipH),
            (8, Orientation::Rotate270),
        ] {
            let mut with_exif = jpeg[..2].to_vec();
            with_exif.extend_from_slice(&[
                0xff, 0xe1, 0, 34, b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 42, 0, 8, 0, 0, 0, 1,
                0, 0x12, 1, 3, 0, 1, 0, 0, 0, tag, 0, 0, 0, 0, 0, 0, 0,
            ]);
            with_exif.extend_from_slice(&jpeg[2..]);
            let uri = crate::limits::image_data_uri(mime, &with_exif);
            let mut oriented = raw.clone();
            oriented.apply_orientation(orientation);
            for edge in [0, 1, 67, 309, 320, 426, 427, u32::MAX] {
                let effective = edge.max(1);
                let expected = (oriented.width().max(oriented.height()) > effective)
                    .then(|| encode(&oriented.thumbnail(effective, effective), 80).unwrap())
                    .map(|(bytes, mime)| (mime, bytes));
                assert_eq!(
                    thumbnail_bytes(&uri, edge).unwrap(),
                    expected,
                    "EXIF {tag}, {edge}"
                );
            }
        }
    }

    #[test]
    fn thumbnail_fallback_preserves_alpha_and_rejections() {
        let mut pixels = image::RgbaImage::from_pixel(47, 39, image::Rgba([21, 45, 67, 122]));
        pixels.put_pixel(0, 0, image::Rgba([5, 7, 9, 0]));
        let original = DynamicImage::ImageRgba8(pixels);
        for (format, mime) in [
            (image::ImageFormat::Png, "image/png"),
            (image::ImageFormat::WebP, "image/webp"),
        ] {
            let mut data = std::io::Cursor::new(Vec::new());
            original.write_to(&mut data, format).unwrap();
            let uri = crate::limits::image_data_uri(mime, data.get_ref());
            let (expected, expected_mime) =
                encode(&decode(&uri).unwrap().thumbnail(21, 21), 80).unwrap();
            assert_eq!(expected_mime, "image/png");
            assert_eq!(
                thumbnail_bytes(&uri, 21).unwrap(),
                Some((expected_mime, expected))
            );
            assert!(thumbnail_bytes(&uri, 47).unwrap().is_none());
        }
        for uri in [
            "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7",
            &crate::limits::image_data_uri(
                "image/svg+xml",
                br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32"/></svg>"#,
            ),
        ] {
            assert!(thumbnail_bytes(uri, 21).unwrap().is_none());
        }
        assert!(thumbnail_bytes("data:image/jpeg;base64,abcd", 21).is_err());
        assert!(thumbnail_bytes("data:image/avif;base64,AAAA", 21).is_err());
    }

    #[test]
    fn request_previews_report_undecodable_raster_images() {
        let mut bytes = vec![0; 33];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes[12..16].copy_from_slice(b"IHDR");
        let uri = crate::limits::image_data_uri("image/png", &bytes);
        assert!(crate::limits::decode_image_data_uri(&uri).is_ok());
        assert!(picture_for_request(&uri).is_err());
    }

    #[test]
    fn previews_shrink_step_by_step_within_the_token_budget() {
        let preview = ai_preview(&png(3000, 1500)).unwrap();
        assert!(preview.starts_with("data:image/jpeg;base64,"));
        let (width, height, bytes) = size(&preview);
        assert!(width <= AI_PREVIEW_EDGE && height <= AI_PREVIEW_EDGE);
        assert!(bytes <= AI_PREVIEW_BYTES);
        assert_eq!(width, 2 * height);
        assert!(ai_preview("data:image/gif;base64,R0lGODlhAQABAAAAACw=").is_none());
    }

    #[test]
    fn transparent_png_and_webp_previews_preserve_alpha_within_budget() {
        let mut pixels = image::RgbaImage::new(1024, 512);
        let mut seed = 7_u32;
        for (x, _, pixel) in pixels.enumerate_pixels_mut() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *pixel = image::Rgba([
                seed as u8,
                (seed >> 8) as u8,
                (seed >> 16) as u8,
                if x < 512 { 0 } else { 128 },
            ]);
        }
        for (format, mime) in [
            (image::ImageFormat::Png, "image/png"),
            (image::ImageFormat::WebP, "image/webp"),
        ] {
            let mut bytes = Vec::new();
            DynamicImage::ImageRgba8(pixels.clone())
                .write_to(&mut std::io::Cursor::new(&mut bytes), format)
                .unwrap();
            let uri = crate::limits::image_data_uri(mime, &bytes);
            let preview = ai_preview(&uri).unwrap();
            assert!(preview.starts_with("data:image/png;base64,"));
            let (width, height, bytes) = size(&preview);
            assert!(width <= AI_PREVIEW_EDGE && height <= AI_PREVIEW_EDGE);
            assert!(
                width < AI_PREVIEW_EDGE,
                "noisy PNG must shrink further to fit"
            );
            assert!(bytes <= AI_PREVIEW_BYTES);
            let decoded = decode(&preview).unwrap().to_rgba8();
            assert_eq!(decoded.get_pixel(0, 0)[3], 0);
            assert_eq!(decoded.get_pixel(width - 1, 0)[3], 128);
            assert_eq!(
                image_metadata(&uri),
                PictureFacts {
                    stored_format: Some(mime.into()),
                    transparent: Some(true),
                    transparent_percent: Some(100)
                }
            );
        }
    }

    #[test]
    fn transparency_requires_more_than_half_a_percent_below_alpha_250() {
        let mut pixels = image::RgbaImage::from_pixel(100, 100, image::Rgba([10, 20, 30, 250]));
        for pixel in pixels.pixels_mut().take(50) {
            pixel[3] = 0;
        }
        let picture = DynamicImage::ImageRgba8(pixels.clone());
        assert_eq!(transparent_share(&picture), 0.005);
        assert!(
            preview(picture)
                .unwrap()
                .starts_with("data:image/jpeg;base64,")
        );
        pixels.get_pixel_mut(50, 0)[3] = 249;
        assert!(
            preview(DynamicImage::ImageRgba8(pixels))
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
    }

    #[test]
    fn display_copies_keep_twice_the_shown_width_and_never_grow() {
        let original = png(2400, 1200);
        let scaled = scaled_for_display(&original, 300).unwrap().unwrap();
        assert_eq!(size(&scaled).0, 600);
        assert_eq!(size(&scaled).1, 300);
        assert!(scaled_for_display(&original, 1600).unwrap().is_none());
    }
}
