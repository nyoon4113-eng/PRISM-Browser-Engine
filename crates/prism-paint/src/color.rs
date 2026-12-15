// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Screen colors: CSS colors in other color spaces (`lab()`, `oklch()`,
//! `color(display-p3 ...)` and the rest) turned into sRGB, the formulas
//! and matrices of CSS Color 4, section 18.

use prism_css::{Color, Value};

/// A color ready to draw: red, green, blue and alpha, 0 to 255, not
/// premultiplied.
pub type Rgba = [u8; 4];

pub const TRANSPARENT: Rgba = [0, 0, 0, 0];

/// The screen color of a computed color value; transparent for anything
/// that is not a color.
pub fn rgba(value: &Value) -> Rgba {
    match value {
        Value::Color(Color::Rgba(c)) => *c,
        Value::Color(Color::Space(space, bits)) => convert(*space, bits.map(f32::from_bits)),
        _ => TRANSPARENT,
    }
}

/// A 3 by 3 matrix, by rows.
type M3 = [[f64; 3]; 3];

/// Linear display-p3, a98-rgb, rec2020 to XYZ (D65), and prophoto to XYZ
/// (D50).
#[rustfmt::skip]
const P3: M3 = [
    [0.4865709486482162, 0.26566769316909306, 0.1982172852343625],
    [0.2289745640697488, 0.6917385218365064, 0.079286914093745],
    [0.0, 0.04511338185890264, 1.043944368900976],
];
#[rustfmt::skip]
const A98: M3 = [
    [0.5766690429101305, 0.1855582379065463, 0.1882286462349947],
    [0.29734497525053605, 0.6273635662554661, 0.07529145849399788],
    [0.02703136138641234, 0.07068885253582723, 0.9913375368376388],
];
#[rustfmt::skip]
const REC2020: M3 = [
    [0.6369580483012914, 0.14461690358620832, 0.1688809751641721],
    [0.2627002120112671, 0.6779980715188708, 0.05930171646986196],
    [0.0, 0.028072693049087428, 1.060985057710791],
];
#[rustfmt::skip]
const PROPHOTO: M3 = [
    [0.7977604896723027, 0.13518583717574031, 0.0313493495815248],
    [0.2880711282292934, 0.7118432178101014, 0.00008565396060525902],
    [0.0, 0.0, 0.8251046025104601],
];
/// XYZ (D65) to linear sRGB.
#[rustfmt::skip]
const XYZ_SRGB: M3 = [
    [3.2409699419045226, -1.537383177570094, -0.4986107602930034],
    [-0.9692436362808796, 1.8759675015077202, 0.04155505740717559],
    [0.05563007969699366, -0.20397695888897652, 1.0569715142428786],
];
/// Bradford adaptation from the D50 white to D65.
#[rustfmt::skip]
const D50_D65: M3 = [
    [0.955473421488075, -0.02309845494876471, 0.06325924320057072],
    [-0.0283697093338637, 1.0099953980813041, 0.021041441191917323],
    [0.012314014864481998, -0.020507649298898964, 1.330365926242124],
];
/// OKLab to cube roots of LMS, and LMS to linear sRGB.
#[rustfmt::skip]
const OKLAB_LMS: M3 = [
    [1.0, 0.3963377773761749, 0.2158037573099136],
    [1.0, -0.1055613458156586, -0.0638541728258133],
    [1.0, -0.0894841775298119, -1.2914855480194092],
];
#[rustfmt::skip]
const LMS_SRGB: M3 = [
    [4.0767416621, -3.3077115913, 0.2309699292],
    [-1.2684380046, 2.6097574011, -0.3413193965],
    [-0.0041960863, -0.7034186147, 1.7076147010],
];

fn mul(m: &M3, v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// Applies `f` to each channel's size, keeping its sign, as CSS does for
/// values below 0.
fn signed(v: [f64; 3], f: impl Fn(f64) -> f64) -> [f64; 3] {
    v.map(|c| c.signum() * f(c.abs()))
}

/// The sRGB curve: gamma-encoded to linear light.
fn srgb_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// CIE Lab (D50) to XYZ (D50).
fn lab_xyz([l, a, b]: [f64; 3]) -> [f64; 3] {
    const K: f64 = 24389.0 / 27.0;
    const E: f64 = 216.0 / 24389.0;
    const WHITE: [f64; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];
    let f1 = (l + 16.0) / 116.0;
    let (f0, f2) = (a / 500.0 + f1, f1 - b / 200.0);
    let cube = |f: f64| {
        if f * f * f > E {
            f * f * f
        } else {
            (116.0 * f - 16.0) / K
        }
    };
    let y = if l > K * E { f1 * f1 * f1 } else { l / K };
    [cube(f0) * WHITE[0], y * WHITE[1], cube(f2) * WHITE[2]]
}

/// Lightness, chroma and hue (degrees) to lightness and the two axes.
fn polar([l, c, h]: [f64; 3]) -> [f64; 3] {
    let h = h.to_radians();
    [l, c * h.cos(), c * h.sin()]
}

/// A color in color space `space` (its place in prism-css's list) to sRGB.
/// Channels outside sRGB are clamped. `none` channels count as 0.
fn convert(space: u8, channels: [f32; 4]) -> Rgba {
    let [a, b, c, alpha] = channels.map(|n| if n.is_nan() { 0.0 } else { f64::from(n) });
    let v = [a, b, c];
    let from_d50 = |xyz| mul(&XYZ_SRGB, mul(&D50_D65, xyz));
    let linear = match space {
        0 => signed(v, srgb_linear),
        1 => v,
        2 => mul(&XYZ_SRGB, mul(&P3, signed(v, srgb_linear))),
        3 => mul(&XYZ_SRGB, mul(&P3, v)),
        4 => mul(&XYZ_SRGB, mul(&A98, signed(v, |c| c.powf(563.0 / 256.0)))),
        5 => from_d50(mul(
            &PROPHOTO,
            signed(v, |c| {
                if c < 16.0 / 512.0 {
                    c / 16.0
                } else {
                    c.powf(1.8)
                }
            }),
        )),
        6 => {
            const A: f64 = 1.09929682680944;
            const B: f64 = 0.018053968510807;
            let curve = |c: f64| match c < B * 4.5 {
                true => c / 4.5,
                false => ((c + A - 1.0) / A).powf(1.0 / 0.45),
            };
            mul(&XYZ_SRGB, mul(&REC2020, signed(v, curve)))
        }
        7 => from_d50(v),
        8 => mul(&XYZ_SRGB, v),
        9 => from_d50(lab_xyz(v)),
        10 => from_d50(lab_xyz(polar(v))),
        11 => mul(&LMS_SRGB, mul(&OKLAB_LMS, v).map(|x| x * x * x)),
        _ => mul(&LMS_SRGB, mul(&OKLAB_LMS, polar(v)).map(|x| x * x * x)),
    };
    let encode = |c: f64| {
        let c = c.clamp(0.0, 1.0);
        let c = if c <= 0.0031308 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (c * 255.0).round() as u8
    };
    let [r, g, b] = linear.map(encode);
    [r, g, b, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8]
}
