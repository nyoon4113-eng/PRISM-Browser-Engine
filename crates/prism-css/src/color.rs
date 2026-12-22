// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Colors: names, `#hex`, `rgb()`, `hsl()`, `hwb()`, and colors in other
//! color spaces like `color(display-p3 1 0 0)` and `lab()`.

use crate::tokens::Tok;
use crate::values::{Input, degrees, num};

/// A color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    /// Red, green, blue and alpha (opacity), each from 0 to 255.
    Rgba([u8; 4]),
    /// A named color, by its place in [`NAMED`]. Kept as a name so a
    /// specified value is written back the way it was written.
    Named(u8),
    /// `currentcolor`: the element's `color`.
    Current,
    /// A color in another color space, by its place in [`SPACES`]: three
    /// channels and an alpha, kept as written (as the bits of `f32`s, so
    /// colors can be compared and hashed). NaN means `none`. Paint will
    /// turn these into screen colors.
    Space(u8, [u32; 4]),
}

/// Color spaces besides plain sRGB: the name, whether it is written
/// `color(name ...)` (or else `name(...)`), and what 100% means for each
/// channel. A 0 there marks a hue, which is an angle.
#[rustfmt::skip]
const SPACES: [(&str, bool, [f32; 3]); 13] = [
    ("srgb", true, [1.0; 3]), ("srgb-linear", true, [1.0; 3]),
    ("display-p3", true, [1.0; 3]), ("display-p3-linear", true, [1.0; 3]),
    ("a98-rgb", true, [1.0; 3]), ("prophoto-rgb", true, [1.0; 3]),
    ("rec2020", true, [1.0; 3]), ("xyz-d50", true, [1.0; 3]), ("xyz-d65", true, [1.0; 3]),
    ("lab", false, [100.0, 125.0, 125.0]), ("lch", false, [100.0, 150.0, 0.0]),
    ("oklab", false, [1.0, 0.4, 0.4]), ("oklch", false, [1.0, 0.4, 0.0]),
];

impl Color {
    pub const BLACK: Color = Color::Rgba([0, 0, 0, 255]);

    pub(crate) fn parse(input: &mut Input) -> Option<Color> {
        input.attempt(|input| match input.next()? {
            Tok::Ident(name) if name.eq_ignore_ascii_case("currentcolor") => Some(Color::Current),
            Tok::Ident(name) => {
                let place = NAMED.iter().position(|n| n.0.eq_ignore_ascii_case(name))?;
                Some(Color::Named(place as u8))
            }
            Tok::Hash { name, .. } => hex(name).map(Color::Rgba),
            Tok::Function(f) => {
                let mut args = input.block();
                let f = f.to_ascii_lowercase();
                let color = match f.as_str() {
                    "rgb" | "rgba" => Color::Rgba(rgb(&mut args)?),
                    "hsl" | "hsla" => Color::Rgba(hsl(&mut args)?),
                    "hwb" => Color::Rgba(hwb(&mut args)?),
                    "color-mix" => mix(&mut args)?,
                    // PRISM shows pages in light colors: the first of the two.
                    "light-dark" => {
                        let light = Color::parse(&mut args)?;
                        if !matches!(args.next(), Some(Tok::Comma)) {
                            return None;
                        }
                        Color::parse(&mut args)?;
                        light
                    }
                    "color" => {
                        let Tok::Ident(name) = args.next()? else {
                            return None;
                        };
                        let name = name.to_ascii_lowercase();
                        let name = if name == "xyz" { "xyz-d65" } else { &name };
                        space(&mut args, SPACES.iter().position(|s| s.1 && s.0 == name)?)?
                    }
                    _ => space(&mut args, SPACES.iter().position(|s| !s.1 && s.0 == f)?)?,
                };
                args.at_end().then_some(color)
            }
            _ => None,
        })
    }

    /// Reads a color written on its own, like an SVG `fill="#c00"`
    /// attribute, with `currentcolor` as `current`. `None` if it is not
    /// a color.
    pub fn read(text: &str, current: Color) -> Option<Color> {
        let toks = crate::tokens::tokenize(text.trim());
        let mut input = Input::new(&toks);
        let color = Color::parse(&mut input).filter(|_| input.at_end())?;
        Some(color.resolve(current))
    }

    /// The computed color: names become numbers, and `currentcolor`
    /// becomes `current`.
    pub(crate) fn resolve(self, current: Color) -> Color {
        match self {
            Color::Named(i) => {
                let rgb = NAMED[i as usize].1;
                let alpha = if i == 0 { 0 } else { 255 };
                Color::Rgba([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, alpha])
            }
            Color::Current => current,
            other => other,
        }
    }

    pub fn to_css(self) -> String {
        match self {
            Color::Named(i) => NAMED[i as usize].0.to_owned(),
            Color::Current => "currentcolor".to_owned(),
            Color::Rgba([r, g, b, 255]) => format!("rgb({r}, {g}, {b})"),
            Color::Rgba([r, g, b, a]) => format!("rgba({r}, {g}, {b}, {})", alpha_text(a)),
            Color::Space(i, bits) => {
                let [a, b, c, alpha] = bits.map(|n| match f32::from_bits(n) {
                    n if n.is_nan() => "none".to_owned(),
                    n => num(n),
                });
                let (name, in_color, _) = SPACES[i as usize];
                let alpha = if alpha == "1" {
                    String::new()
                } else {
                    format!(" / {alpha}")
                };
                match in_color {
                    true => format!("color({name} {a} {b} {c}{alpha})"),
                    false => format!("{name}({a} {b} {c}{alpha})"),
                }
            }
        }
    }
}

/// The inside of `color-mix(in <space>, <color> [<percentage>], <color>
/// [<percentage>])`. Colors in sRGB are mixed in sRGB whatever the space
/// named, which is close enough for layout; with `currentcolor` or a
/// color in another space, the color with more weight stands for the mix.
fn mix(args: &mut Input) -> Option<Color> {
    let in_space = args.try_keyword(&["in"]).is_some();
    let Some(Tok::Ident(_)) = args.next() else {
        return None;
    };
    // A hue interpolation method may follow a polar space.
    if args
        .try_keyword(&["shorter", "longer", "increasing", "decreasing"])
        .is_some()
        && args.try_keyword(&["hue"]).is_none()
    {
        return None;
    }
    if !in_space || args.next() != Some(&Tok::Comma) {
        return None;
    }
    let side = |args: &mut Input| -> Option<(Color, Option<f32>)> {
        let pct = |args: &mut Input| {
            args.attempt(|a| match a.next()? {
                Tok::Percent(p) if (0.0..=100.0).contains(p) => Some(*p),
                _ => None,
            })
        };
        let before = pct(args);
        let color = Color::parse(args)?;
        Some((color, before.or_else(|| pct(args))))
    };
    let (a, pa) = side(args)?;
    if args.next() != Some(&Tok::Comma) {
        return None;
    }
    let (b, pb) = side(args)?;
    let (pa, pb) = match (pa, pb) {
        (None, None) => (50.0, 50.0),
        (Some(p), None) => (p, 100.0 - p),
        (None, Some(p)) => (100.0 - p, p),
        (Some(p), Some(q)) => (p, q),
    };
    let total = pa + pb;
    if total <= 0.0 {
        return None;
    }
    let rgba = |c: Color| match c.resolve(Color::Current) {
        Color::Rgba(v) => Some(v.map(f32::from)),
        _ => None,
    };
    let (Some(x), Some(y)) = (rgba(a), rgba(b)) else {
        return Some(if pa >= pb { a } else { b });
    };
    // Mixed with alpha premultiplied, then scaled by the total when the
    // percentages add up to less than 100%.
    let (wa, wb) = (pa / total, pb / total);
    let alpha = x[3] * wa + y[3] * wb;
    let mut out = [0u8; 4];
    for i in 0..3 {
        let v = if alpha > 0.0 {
            (x[i] * x[3] * wa + y[i] * y[3] * wb) / alpha
        } else {
            0.0
        };
        out[i] = v.round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (alpha * total.min(100.0) / 100.0).round().clamp(0.0, 255.0) as u8;
    Some(Color::Rgba(out))
}

/// An alpha byte as a fraction: two decimals if they are enough to get the
/// same byte back, three if not, as browsers write it.
fn alpha_text(a: u8) -> String {
    let two = (f32::from(a) / 255.0 * 100.0).round() / 100.0;
    let fraction = if (two * 255.0).round() as u8 == a {
        two
    } else {
        (f32::from(a) / 255.0 * 1000.0).round() / 1000.0
    };
    num(fraction)
}

/// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`.
fn hex(digits: &str) -> Option<[u8; 4]> {
    let n = u32::from_str_radix(digits, 16).ok()?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let short = |shift: u32| ((n >> shift) & 0xf) as u8 * 17;
    let long = |shift: u32| (n >> shift) as u8;
    Some(match digits.len() {
        3 => [short(8), short(4), short(0), 255],
        4 => [short(12), short(8), short(4), short(0)],
        6 => [long(16), long(8), long(0), 255],
        8 => [long(24), long(16), long(8), long(0)],
        _ => return None,
    })
}

/// Reads the inside of `rgb()`: three channels and maybe an alpha, with
/// commas (`rgb(1, 2, 3)`) or without (`rgb(1 2 3 / 50%)`). With commas,
/// the channels must be all numbers or all percentages.
fn rgb(args: &mut Input) -> Option<[u8; 4]> {
    let mut channels = [0u8; 3];
    let mut percents = [false; 3];
    let mut commas = false;
    for (i, channel) in channels.iter_mut().enumerate() {
        if i > 0 && commas {
            expect_comma(args)?;
        }
        let (value, percent) = match args.next()? {
            Tok::Number { value, .. } => (*value, false),
            Tok::Percent(p) => (p * 2.55, true),
            Tok::Ident(none) if !commas && none.eq_ignore_ascii_case("none") => (0.0, false),
            _ => return None,
        };
        (*channel, percents[i]) = (byte(value), percent);
        commas = commas || (i == 0 && args.peek() == Some(&Tok::Comma));
    }
    if commas && percents.contains(&!percents[0]) {
        return None;
    }
    let [r, g, b] = channels;
    Some([r, g, b, alpha(args, commas)?])
}

/// Reads a hue: a number of degrees, an angle, or `none` (0).
fn hue(args: &mut Input, commas: bool) -> Option<f32> {
    match args.next()? {
        Tok::Number { value, .. } => Some(*value),
        Tok::Ident(none) if !commas && none.eq_ignore_ascii_case("none") => Some(0.0),
        tok => degrees(tok),
    }
}

/// Reads the inside of `hsl()`: hue, saturation, lightness and maybe alpha.
fn hsl(args: &mut Input) -> Option<[u8; 4]> {
    let hue = hue(args, false)?;
    let commas = args.peek() == Some(&Tok::Comma);
    let [s, l] = fractions(args, commas)?;
    let [r, g, b] = hsl_rgb(hue, s, l).map(|c| byte(c * 255.0));
    Some([r, g, b, alpha(args, commas)?])
}

/// Reads the inside of `hwb()`: hue, whiteness, blackness and maybe alpha.
fn hwb(args: &mut Input) -> Option<[u8; 4]> {
    let hue = hue(args, false)?;
    let [w, b] = fractions(args, false)?;
    let rgb = match w + b {
        sum if sum >= 1.0 => [w / sum; 3],
        _ => hsl_rgb(hue, 1.0, 0.5).map(|c| c * (1.0 - w - b) + w),
    };
    let [r, g, b] = rgb.map(|c| byte(c * 255.0));
    Some([r, g, b, alpha(args, false)?])
}

/// Reads two percentages (or plain numbers, or `none`, without commas) as
/// fractions from 0 to 1.
fn fractions(args: &mut Input, commas: bool) -> Option<[f32; 2]> {
    let mut out = [0.0f32; 2];
    for part in &mut out {
        if commas {
            expect_comma(args)?;
        }
        *part = match args.next()? {
            Tok::Percent(p) => p / 100.0,
            Tok::Number { value, .. } if !commas => value / 100.0,
            Tok::Ident(none) if !commas && none.eq_ignore_ascii_case("none") => 0.0,
            _ => return None,
        }
        .clamp(0.0, 1.0);
    }
    Some(out)
}

/// Hue, saturation and lightness to red, green and blue, each from 0 to 1.
fn hsl_rgb(hue: f32, s: f32, l: f32) -> [f32; 3] {
    let h = hue.rem_euclid(360.0) / 30.0;
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n: f32| {
        let k = (n + h) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}

/// Reads the channels of a color in one of the [`SPACES`], and maybe an
/// alpha after a `/`. Lightness cannot go below 0 or above 100%, and
/// chroma cannot go below 0; other channels keep any value.
fn space(args: &mut Input, place: usize) -> Option<Color> {
    let (_, in_color, scales) = SPACES[place];
    let mut out = [0u32; 4];
    for (i, scale) in scales.into_iter().enumerate() {
        let value = match args.next()? {
            Tok::Ident(none) if none.eq_ignore_ascii_case("none") => f32::NAN,
            Tok::Number { value, .. } if value.is_finite() => *value,
            Tok::Percent(p) if scale > 0.0 => p * scale / 100.0,
            tok if scale == 0.0 => degrees(tok)?,
            _ => return None,
        };
        let value = match (in_color, i) {
            _ if value.is_nan() => value,
            (false, 0) => value.clamp(0.0, scales[0]),
            (false, 1) if scales[2] == 0.0 => value.max(0.0),
            _ => value,
        };
        out[i] = value.to_bits();
    }
    out[3] = match args.peek() {
        Some(Tok::Delim('/')) => {
            args.next();
            match args.next()? {
                Tok::Ident(none) if none.eq_ignore_ascii_case("none") => f32::NAN,
                Tok::Number { value, .. } => value.clamp(0.0, 1.0),
                Tok::Percent(p) => (p / 100.0).clamp(0.0, 1.0),
                _ => return None,
            }
        }
        _ => 1.0,
    }
    .to_bits();
    Some(Color::Space(place as u8, out))
}

/// Reads an optional alpha after the channels: `, 0.5` or `/ 50%`.
fn alpha(args: &mut Input, commas: bool) -> Option<u8> {
    let sep = if commas { Tok::Comma } else { Tok::Delim('/') };
    if args.peek() != Some(&sep) {
        return Some(255);
    }
    args.next();
    let a = match args.next()? {
        Tok::Number { value, .. } => *value,
        Tok::Percent(p) => p / 100.0,
        Tok::Ident(none) if !commas && none.eq_ignore_ascii_case("none") => 0.0,
        _ => return None,
    };
    Some(byte(a.clamp(0.0, 1.0) * 255.0))
}

fn expect_comma(args: &mut Input) -> Option<()> {
    (args.next()? == &Tok::Comma).then_some(())
}

fn byte(value: f32) -> u8 {
    value.clamp(0.0, 255.0).round() as u8
}

/// The named colors of CSS, with their red, green and blue as one number.
/// `transparent` comes first: it is the only one that is see-through. The
/// system colors (the colors of the page and of form controls) come last.
#[rustfmt::skip]
pub(crate) const NAMED: [(&str, u32); 168] = [
    ("transparent", 0x000000), ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff), ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4), ("black", 0x000000), ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a), ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c), ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b), ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3), ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22), ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080),
    ("green", 0x008000), ("greenyellow", 0xadff2f), ("grey", 0x808080), ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082), ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3), ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00),
    ("limegreen", 0x32cd32), ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa), ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970), ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5), ("navajowhite", 0xffdead),
    ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000), ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f), ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6),
    ("purple", 0x800080), ("rebeccapurple", 0x663399), ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090),
    ("snow", 0xfffafa), ("springgreen", 0x00ff7f), ("steelblue", 0x4682b4), ("tan", 0xd2b48c),
    ("teal", 0x008080), ("thistle", 0xd8bfd8), ("tomato", 0xff6347), ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("white", 0xffffff), ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
    ("accentcolor", 0x0075ff), ("accentcolortext", 0xffffff), ("activetext", 0xff0000),
    ("buttonborder", 0x767676), ("buttonface", 0xefefef), ("buttontext", 0x000000),
    ("canvas", 0xffffff), ("canvastext", 0x000000), ("field", 0xffffff),
    ("fieldtext", 0x000000), ("graytext", 0x808080), ("highlight", 0x3399ff),
    ("highlighttext", 0xffffff), ("linktext", 0x0000ee), ("mark", 0xffff00),
    ("marktext", 0x000000), ("selecteditem", 0x3399ff), ("selecteditemtext", 0xffffff),
    ("visitedtext", 0x551a8b),
];
