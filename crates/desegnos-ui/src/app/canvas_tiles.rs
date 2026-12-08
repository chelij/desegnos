use super::*;
use std::collections::BTreeSet;

impl AppView {
    // A valid boundary can be much larger than a GPU texture. Rasterize only visible,
    // bounded pieces of the production SVG, at the next resolution above the camera.
    pub(super) fn visible_tiles(
        &mut self,
        width: f64,
        height: f64,
        window: &mut Window,
        web_artwork: Option<(Uuid, Uuid)>,
    ) -> Vec<(Arc<RenderImage>, Rect)> {
        self.visible_tiles_in(
            Rect {
                x: LEFT,
                y: TOP,
                width: (width - LEFT - self.right_inset()).max(1.),
                height: (height - TOP - 24.).max(1.),
            },
            window,
            web_artwork,
        )
    }
    pub(super) fn visible_tiles_in(
        &mut self,
        viewport: Rect,
        window: &mut Window,
        web_artwork: Option<(Uuid, Uuid)>,
    ) -> Vec<(Arc<RenderImage>, Rect)> {
        let [x, y, zoom] = self.camera;
        let level = zoom.log2().ceil() as i32;
        let scale = 2f64.powi(level);
        let edge = 512. / scale;
        let generation = self.tile_generation;
        let mut visible = BTreeSet::new();
        let mut result = vec![];
        for surface in &self.surfaces {
            if web_artwork == Some((surface.page, surface.size)) {
                continue;
            }
            if self.presenting()
                && self
                    .play
                    .as_ref()
                    .is_some_and(|p| surface.page != p.boundary || surface.size != p.size)
            {
                continue;
            }
            let r = surface.rect;
            let left = ((viewport.x - x) / zoom - r.x).max(0.);
            let top = ((viewport.y - y) / zoom - r.y).max(0.);
            let right = ((viewport.x + viewport.width - x) / zoom - r.x).min(r.width);
            let bottom = ((viewport.y + viewport.height - y) / zoom - r.y).min(r.height);
            if left >= right || top >= bottom {
                continue;
            }
            let Some((_, body)) = surface.svg.split_once('>') else {
                continue;
            };
            for row in (top / edge).floor() as i32..(bottom / edge).ceil() as i32 {
                for col in (left / edge).floor() as i32..(right / edge).ceil() as i32 {
                    let key = (generation, surface.page, surface.size, level, col, row);
                    visible.insert(key);
                    let tx = col as f64 * edge;
                    let ty = row as f64 * edge;
                    let w = edge.min(r.width - tx);
                    let h = edge.min(r.height - ty);
                    let svg=format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"{tx} {ty} {w} {h}\">{body}",w*scale,h*scale);
                    let image = self
                        .tiles
                        .entry(key)
                        .or_insert_with(|| tile(&svg))
                        .clone();
                    result.push((
                        image,
                        Rect {
                            x: r.x + tx,
                            y: r.y + ty,
                            width: w,
                            height: h,
                        },
                    ));
                }
            }
        }
        let mut dropped = vec![];
        self.tiles.retain(|key, image| {
            let keep = visible.contains(key);
            if !keep {
                dropped.push(image.clone());
            }
            keep
        });
        // A tile's pixels live in a GPU texture from the frame it was painted in.
        for image in dropped {
            let _ = window.drop_image(image);
        }
        result
    }
}

/// One tile of a boundary, ready for the image brush.
///
/// `RenderImage` reads straight, un-premultiplied BGRA. GPUI's own `ImageFormat::Svg` path
/// hands it the rasteriser's premultiplied RGBA untouched, which paints a red fill blue, so
/// the tile is rasterised here in the order the brush reads.
fn tile(svg: &str) -> Arc<RenderImage> {
    let frame = rasterise(svg).unwrap_or_else(|| image::Frame::new(image::RgbaImage::new(1, 1)));
    Arc::new(RenderImage::new([frame]))
}

fn rasterise(svg: &str) -> Option<image::Frame> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size().to_int_size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    let mut data = pixmap.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        if pixel[3] > 0 && pixel[3] < 255 {
            let alpha = f32::from(pixel[3]) / 255.;
            for channel in &mut pixel[..3] {
                *channel = (f32::from(*channel) / alpha).round().min(255.) as u8;
            }
        }
    }
    let buffer = image::RgbaImage::from_raw(size.width(), size.height(), data)?;
    Some(image::Frame::new(buffer))
}
