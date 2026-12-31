// SPDX-License-Identifier: GPL-3.0-only
// Source-derived portions: Copyright 2026 Reion Wong <reionwong@gmail.com>
// Original BSD terms: LICENSES/Cutefish-BSD-3-Clause.txt.
//! LevelSlider arithmetic only; the shared Toolkit host owns input,
//! animation and settling. No optimistic service-state update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderKind {
    Brightness,
    Volume,
}
impl SliderKind {
    fn range(self) -> (f64, f64, f64) {
        match self {
            Self::Brightness => (1., 100., 1.),
            Self::Volume => (0., 1., 0.01),
        }
    }
    pub fn quantize(self, fraction: f64) -> Option<f64> {
        if !fraction.is_finite() {
            return None;
        }
        let (min, max, step) = self.range();
        Some((((min + fraction.clamp(0., 1.) * (max - min)) / step).round() * step).clamp(min, max))
    }
    pub fn pointer(self, x: f64, width: f64, height: f64, pill: bool) -> Option<f64> {
        if !x.is_finite()
            || !width.is_finite()
            || !height.is_finite()
            || width <= 0.
            || height < 0.
            || (pill && width <= height)
        {
            return None;
        }
        let fraction = if pill {
            (x - height / 2.) / (width - height)
        } else {
            x / width
        };
        self.quantize(fraction)
    }
    pub fn wheel(
        self,
        current: f64,
        value120_x: f64,
        value120_y: f64,
        delta_x: f64,
        delta_y: f64,
    ) -> Option<f64> {
        if [current, value120_x, value120_y, delta_x, delta_y]
            .iter()
            .any(|v| !v.is_finite())
        {
            return None;
        }
        let (min, max, step) = self.range();
        let y = if value120_y != 0. {
            -value120_y
        } else {
            -delta_y * 12.
        };
        let x = if value120_x != 0. {
            -value120_x
        } else {
            -delta_x * 12.
        };
        let notches = if y != 0. { y } else { -x };
        if notches == 0. {
            return None;
        }
        self.quantize(
            (current.clamp(min, max) - min) / (max - min)
                + notches / 120. * step * 5. / (max - min),
        )
    }
}
