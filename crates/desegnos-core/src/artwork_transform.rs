use crate::{LayerAffine, Rect};
use serde::{Deserialize, Serialize};

/// Center-relative planar transform. The six-value form retains existing project bytes.
/// Perspective matrices are row-major homogeneous 3×3 matrices.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArtworkTransform {
    Affine(LayerAffine),
    Perspective([f64; 9]),
}

type Point = (f64, f64);

impl From<LayerAffine> for ArtworkTransform {
    fn from(value: LayerAffine) -> Self {
        Self::Affine(value)
    }
}

impl ArtworkTransform {
    pub const IDENTITY: Self = Self::Affine(LayerAffine::IDENTITY);

    pub fn translate(x: f64, y: f64) -> Self {
        LayerAffine::translate(x, y).into()
    }

    pub fn scale(x: f64, y: f64) -> Self {
        LayerAffine::scale(x, y).into()
    }

    pub fn rotate(degrees: f64) -> Self {
        LayerAffine::rotate(degrees).into()
    }

    pub fn about(self, (x, y): Point) -> Self {
        Self::translate(x, y)
            .compose(self)
            .compose(Self::translate(-x, -y))
    }

    fn rows(self) -> [f64; 9] {
        match self {
            Self::Affine(LayerAffine([a, b, c, d, x, y])) => [a, c, x, b, d, y, 0., 0., 1.],
            Self::Perspective(m) => m,
        }
    }

    fn from_rows([a, c, x, b, d, y, p, q, w]: [f64; 9]) -> Self {
        if p == 0. && q == 0. && w != 0. {
            Self::Affine(LayerAffine([a / w, b / w, c / w, d / w, x / w, y / w]))
        } else {
            Self::Perspective([a, c, x, b, d, y, p, q, w])
        }
    }

    pub fn affine(self) -> Option<LayerAffine> {
        match self {
            Self::Affine(m) => Some(m),
            Self::Perspective(_) => None,
        }
    }

    pub fn compose(self, rhs: Self) -> Self {
        if let (Self::Affine(a), Self::Affine(b)) = (self, rhs) {
            return a.compose(b).into();
        }
        let a = self.rows();
        let b = rhs.rows();
        Self::from_rows(std::array::from_fn(|i| {
            let (row, col) = (i / 3 * 3, i % 3);
            a[row] * b[col] + a[row + 1] * b[col + 3] + a[row + 2] * b[col + 6]
        }))
    }

    pub fn point(self, (x, y): Point) -> Point {
        if let Self::Affine(m) = self {
            return m.point((x, y));
        }
        let [a, c, tx, b, d, ty, p, q, w] = self.rows();
        let w = p * x + q * y + w;
        ((a * x + c * y + tx) / w, (b * x + d * y + ty) / w)
    }

    pub fn inverse(self) -> Option<Self> {
        if let Self::Affine(m) = self {
            return m.inverse().map(Self::Affine);
        }
        let [a, b, c, d, e, f, g, h, i] = self.rows();
        let inv = [
            e * i - f * h,
            c * h - b * i,
            b * f - c * e,
            f * g - d * i,
            a * i - c * g,
            c * d - a * f,
            d * h - e * g,
            b * g - a * h,
            a * e - b * d,
        ];
        let det = a * inv[0] + b * inv[3] + c * inv[6];
        (det.is_finite() && det != 0.).then(|| Self::from_rows(inv.map(|n| n / det)))
    }

    /// Use a positive unit denominator at the layer center before storing or emitting CSS.
    pub fn centered(self) -> Option<Self> {
        match self {
            Self::Affine(_) => Some(self),
            Self::Perspective(m) => {
                let w = m[8];
                (w.is_finite() && w.abs() >= 1e-9).then(|| Self::from_rows(m.map(|v| v / w)))
            }
        }
    }

    pub fn is_identity(self) -> bool {
        self.affine().is_some_and(LayerAffine::is_identity)
    }

    pub fn is_valid(self) -> bool {
        match self {
            Self::Affine(m) => m.is_valid(),
            Self::Perspective(m) => {
                m[8] == 1.
                    && m.iter().all(|v| v.is_finite())
                    && [m[0], m[1], m[3], m[4]].iter().all(|v| v.abs() <= 64.)
                    && m[2].abs() <= 1_000_000.
                    && m[5].abs() <= 1_000_000.
                    && m[6].abs() <= 2.
                    && m[7].abs() <= 2.
                    && self.inverse().is_some()
            }
        }
    }

    pub fn fits(self, width: f64, height: f64) -> bool {
        match self {
            Self::Affine(_) => true,
            Self::Perspective(m) => m[8] - (m[6].abs() * width + m[7].abs() * height) / 2. >= 0.15,
        }
    }

    pub fn css(self) -> String {
        match self {
            Self::Affine(LayerAffine([a, b, c, d, x, y])) => {
                format!("matrix({a:.8},{b:.8},{c:.8},{d:.8},{x:.5},{y:.5})")
            }
            Self::Perspective([a, c, x, b, d, y, p, q, w]) => {
                format!("matrix3d({a},{b},0,{p},{c},{d},0,{q},0,0,1,0,{x},{y},0,{w})")
            }
        }
    }

    /// Map a rectangle to a convex quad in TL, TR, BR, BL order.
    pub fn for_quad(rect: Rect, [tl, tr, br, bl]: [Point; 4]) -> Option<Self> {
        let (x0, y0) = tl;
        let (x1, y1) = tr;
        let (x2, y2) = br;
        let (x3, y3) = bl;
        let cross =
            |a: Point, b: Point, c: Point| (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0);
        if rect.width < 1e-6
            || rect.height < 1e-6
            || [
                cross(tl, tr, br),
                cross(tr, br, bl),
                cross(br, bl, tl),
                cross(bl, tl, tr),
            ]
            .into_iter()
            .any(|v| !v.is_finite() || v < 1e-6)
        {
            return None;
        }
        let (dx1, dx2, dx3) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
        let (dy1, dy2, dy3) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
        let det = dx1 * dy2 - dx2 * dy1;
        let (p, q) = ((dx3 * dy2 - dx2 * dy3) / det, (dx1 * dy3 - dx3 * dy1) / det);
        Some(
            Self::from_rows([
                x1 - x0 + p * x1,
                x3 - x0 + q * x3,
                x0,
                y1 - y0 + p * y1,
                y3 - y0 + q * y3,
                y0,
                p,
                q,
                1.,
            ])
            .compose(Self::scale(1. / rect.width, 1. / rect.height))
            .compose(Self::translate(-rect.x, -rect.y)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trapezoid_has_perspective_and_maps_all_corners_both_ways() {
        let rect = Rect {
            x: 10.,
            y: 20.,
            width: 100.,
            height: 80.,
        };
        let source = [(10., 20.), (110., 20.), (110., 100.), (10., 100.)];
        let quad = [(28., 20.), (92., 20.), (110., 100.), (10., 100.)];
        let project = ArtworkTransform::for_quad(rect, quad).unwrap();
        assert!(project.css().starts_with("matrix3d("));
        let inverse = project.inverse().unwrap();
        for (from, to) in source.into_iter().zip(quad) {
            for (a, b) in [(project.point(from), to), (inverse.point(to), from)] {
                assert!((a.0 - b.0).abs() + (a.1 - b.1).abs() < 1e-8);
            }
        }
        assert!(
            project.point((60., 60.)).1 < 60.,
            "An affine transform would preserve the midpoint"
        );
        assert!(ArtworkTransform::for_quad(rect, [quad[1], quad[0], quad[2], quad[3]]).is_none());
    }

    #[test]
    fn existing_affine_json_round_trips_without_schema_changes() {
        let input = "[1.0,0.0,0.25,1.0,7.0,4.0]";
        let value: ArtworkTransform = serde_json::from_str(input).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), input);
    }
}
