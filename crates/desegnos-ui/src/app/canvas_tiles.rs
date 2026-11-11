use super::*;
use std::collections::BTreeSet;

impl AppView {
    // A valid boundary can be much larger than a GPU texture. Rasterize only visible,
    // bounded pieces of the production SVG, at the next resolution above the camera.
    pub(super) fn visible_tiles(&mut self, width: f64, height: f64) -> Vec<(Arc<Image>, Rect)> {
        self.visible_tiles_in(Rect {
            x: LEFT,
            y: TOP,
            width: (width - LEFT - self.right_inset()).max(1.),
            height: (height - TOP - 24.).max(1.),
        })
    }
    pub(super) fn visible_tiles_in(&mut self, viewport: Rect) -> Vec<(Arc<Image>, Rect)> {
        let [x, y, zoom] = self.camera;
        let level = zoom.log2().ceil() as i32;
        let scale = 2f64.powi(level);
        let edge = 512. / scale;
        let mut visible = BTreeSet::new();
        let mut result = vec![];
        for surface in &self.surfaces {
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
                    let key = (surface.page, surface.size, level, col, row);
                    visible.insert(key);
                    let tx = col as f64 * edge;
                    let ty = row as f64 * edge;
                    let w = edge.min(r.width - tx);
                    let h = edge.min(r.height - ty);
                    let image=self.tiles.entry(key).or_insert_with(||{
                        let svg=format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"{tx} {ty} {w} {h}\">{body}",w*scale,h*scale);
                        Arc::new(Image::from_bytes(ImageFormat::Svg,svg.into_bytes()))
                    }).clone();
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
        self.tiles.retain(|key, _| visible.contains(key));
        result
    }
}
