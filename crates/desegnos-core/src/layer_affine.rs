use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LayerAffine(pub [f64; 6]);

impl LayerAffine {
    pub const IDENTITY: Self = Self([1., 0., 0., 1., 0., 0.]);

    pub fn translate(x: f64, y: f64) -> Self {
        Self([1., 0., 0., 1., x, y])
    }

    pub fn scale(x: f64, y: f64) -> Self {
        Self([x, 0., 0., y, 0., 0.])
    }

    pub fn rotate(degrees: f64) -> Self {
        let (sin, cos) = (degrees % 360.).to_radians().sin_cos();
        Self([cos, sin, -sin, cos, 0., 0.])
    }

    pub fn about(self, (x, y): (f64, f64)) -> Self {
        Self::translate(x, y)
            .compose(self)
            .compose(Self::translate(-x, -y))
    }

    pub fn compose(self, rhs: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = rhs.0;
        Self([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }

    pub fn point(self, (x, y): (f64, f64)) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        (det.is_finite() && det.abs() >= 1e-9).then(|| {
            Self([
                d / det,
                -b / det,
                -c / det,
                a / det,
                (c * f - d * e) / det,
                (b * e - a * f) / det,
            ])
        })
    }

    pub fn is_identity(self) -> bool {
        self.0
            .iter()
            .zip(Self::IDENTITY.0)
            .all(|(a, b)| (a - b).abs() < 1e-9)
    }

    pub fn is_valid(self) -> bool {
        self.0[..4].iter().all(|n| n.is_finite() && n.abs() <= 64.)
            && self.0[4..]
                .iter()
                .all(|n| n.is_finite() && n.abs() <= 1_000_000.)
            && (self.0[0] * self.0[3] - self.0[1] * self.0[2]).abs() >= 1e-6
    }
}

#[cfg(test)]
mod tests {
    use super::LayerAffine as M;

    #[test]
    fn inverse_and_composition_agree_with_document_coordinates() {
        let base = M::translate(200., 150.)
            .compose(M::rotate(24.))
            .compose(M::scale(-1., 1.));
        let extra = M([1., 0.25, 0.4, 1., -34., 26.]);
        let world = M::rotate(36.).about((180., 115.));
        let p = (50., 20.);
        let expected = world.point(base.point(extra.point(p)));
        let actual = base
            .compose(base.inverse().unwrap())
            .compose(world)
            .compose(base)
            .compose(extra)
            .point(p);
        assert!((expected.0 - actual.0).abs() + (expected.1 - actual.1).abs() < 1e-9);
        assert!(base.compose(base.inverse().unwrap()).is_identity());
        assert!(!M::scale(0., 1.).is_valid());
        assert!(!M::scale(f64::INFINITY, 1.).is_valid());
    }
}
