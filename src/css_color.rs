//! Colors of style sheets as numbers: what a color function says, in the colors every screen has (sRGB), for browsers that do not read the
//! function. From the definitions and the sample code of CSS Color 4 and 5.

use crate::pow::{atan2, pow, sin_cos};
use crate::css::{named_color, split_at_top};

/// A color, with its channels in linear-light sRGB (outside of 0 to 1 when sRGB does not have it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    linear: [f64; 3],
    alpha: f64,
}

type Triple = [f64; 3];

fn times(m: &[[f64; 3]; 3], v: Triple) -> Triple {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

const SRGB_TO_XYZ: [[f64; 3]; 3] = [[506752.0 / 1228815.0, 87881.0 / 245763.0, 12673.0 / 70218.0], [87098.0 / 409605.0, 175762.0 / 245763.0, 12673.0 / 175545.0], [7918.0 / 409605.0, 87881.0 / 737289.0, 1001167.0 / 1053270.0]];
const XYZ_TO_SRGB: [[f64; 3]; 3] = [[12831.0 / 3959.0, -329.0 / 214.0, -1974.0 / 3959.0], [-851781.0 / 878810.0, 1648619.0 / 878810.0, 36519.0 / 878810.0], [705.0 / 12673.0, -2585.0 / 12673.0, 705.0 / 667.0]];
const P3_TO_XYZ: [[f64; 3]; 3] = [[608311.0 / 1250200.0, 189793.0 / 714400.0, 198249.0 / 1000160.0], [35783.0 / 156275.0, 247089.0 / 357200.0, 198249.0 / 2500400.0], [0.0, 32229.0 / 714400.0, 5220557.0 / 5000800.0]];
const A98_TO_XYZ: [[f64; 3]; 3] = [[573536.0 / 994567.0, 263643.0 / 1420810.0, 187206.0 / 994567.0], [591459.0 / 1989134.0, 6239551.0 / 9945670.0, 374412.0 / 4972835.0], [53769.0 / 1989134.0, 351524.0 / 4972835.0, 4929758.0 / 4972835.0]];
const REC2020_TO_XYZ: [[f64; 3]; 3] = [[63426534.0 / 99577255.0, 20160776.0 / 139408157.0, 47086771.0 / 278816314.0], [26158966.0 / 99577255.0, 472592308.0 / 697040785.0, 8267143.0 / 139408157.0], [0.0, 19567812.0 / 697040785.0, 295819943.0 / 278816314.0]];
const PROPHOTO_TO_XYZ50: [[f64; 3]; 3] = [[0.79776664490064230, 0.13518129740053308, 0.03134773412839220], [0.28807482881940130, 0.71183523424187300, 0.00008993693872564], [0.0, 0.0, 0.82510460251046020]];
const D50_TO_D65: [[f64; 3]; 3] = [[0.955473421488075, -0.02309845494876471, 0.06325924320057072], [-0.0283697093338637, 1.0099953980813041, 0.021041441191917323], [0.012314014864481998, -0.020507649298898964, 1.330365926242124]];
const D65_TO_D50: [[f64; 3]; 3] = [[1.0479297925449969, 0.022946870601609652, -0.05019226628920524], [0.02962780877005599, 0.9904344267538799, -0.017073799063418826], [-0.009243040646204504, 0.015055191490298152, 0.7518742814281371]];
const XYZ_TO_LMS: [[f64; 3]; 3] = [[0.8190224379967030, 0.3619062600528904, -0.1288737815209879], [0.0329836539323885, 0.9292868615863434, 0.0361446663506424], [0.0481771893596242, 0.2642395317527308, 0.6335478284694309]];
const LMS_TO_XYZ: [[f64; 3]; 3] = [[1.2268798758459243, -0.5578149944602171, 0.2813910456659647], [-0.0405757452148008, 1.1122868032803170, -0.0717110580655164], [-0.0763729366746601, -0.4214933324022432, 1.5869240198367816]];
const LMS_TO_OKLAB: [[f64; 3]; 3] = [[0.2104542683093140, 0.7936177747023054, -0.0040720430116193], [1.9779985324311684, -2.4285922420485799, 0.4505937096174110], [0.0259040424655478, 0.7827717124575296, -0.8086757549230774]];
const OKLAB_TO_LMS: [[f64; 3]; 3] = [[1.0, 0.3963377773761749, 0.2158037573099136], [1.0, -0.1055613458156586, -0.0638541728258133], [1.0, -0.0894841775298119, -1.2914855480194092]];

fn encode(v: f64) -> f64 {
    let a = v.abs();
    if a <= 0.0031308 { 12.92 * v } else { v.signum() * (1.055 * pow(a, 1.0 / 2.4) - 0.055) }
}

fn decode(v: f64) -> f64 {
    let a = v.abs();
    if a <= 0.04045 { v / 12.92 } else { v.signum() * pow((a + 0.055) / 1.055, 2.4) }
}

fn lab_to_xyz50([l, a, b]: Triple) -> Triple {
    let (k, e) = (24389.0 / 27.0, 216.0 / 24389.0);
    let y = (l + 16.0) / 116.0;
    let (x, z) = (a / 500.0 + y, y - b / 200.0);
    let back = |f: f64| if f.powi(3) > e { f.powi(3) } else { (116.0 * f - 16.0) / k };
    [back(x) * 0.3457 / 0.3585, if l > k * e { y.powi(3) } else { l / k }, back(z) * (1.0 - 0.3457 - 0.3585) / 0.3585]
}

fn xyz50_to_lab(xyz: Triple) -> Triple {
    let (k, e) = (24389.0 / 27.0, 216.0 / 24389.0);
    let white = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];
    let f = [0, 1, 2].map(|i| {
        let v = xyz[i] / white[i];
        if v > e { pow(v, 1.0 / 3.0) } else { (k * v + 16.0) / 116.0 }
    });
    [116.0 * f[1] - 16.0, 500.0 * (f[0] - f[1]), 200.0 * (f[1] - f[2])]
}

fn from_polar([l, c, h]: Triple) -> Triple {
    let (sin, cos) = sin_cos(h.to_radians());
    [l, c * cos, c * sin]
}

fn to_polar([l, a, b]: Triple) -> Triple {
    [l, (a * a + b * b).sqrt(), atan2(b, a).to_degrees().rem_euclid(360.0)]
}

fn hsl_to_srgb([h, s, l]: Triple) -> Triple {
    let f = |n: f64| {
        let k = (n + h / 30.0).rem_euclid(12.0);
        l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}

fn srgb_to_hsl(rgb: Triple) -> Triple {
    let (max, min) = (rgb.iter().copied().fold(f64::MIN, f64::max), rgb.iter().copied().fold(f64::MAX, f64::min));
    let (l, d) = ((max + min) / 2.0, max - min);
    if d.abs() < 1e-9 {
        return [0.0, 0.0, l];
    }
    let s = if l <= 0.0 || l >= 1.0 { 0.0 } else { (max - l) / l.min(1.0 - l) };
    let [r, g, b] = rgb;
    let h = if max == r { (g - b) / d + if g < b { 6.0 } else { 0.0 } } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    [h * 60.0, s, l]
}

fn hwb_to_srgb([h, w, b]: Triple) -> Triple {
    if w + b >= 1.0 {
        return [w / (w + b); 3];
    }
    hsl_to_srgb([h, 1.0, 0.5]).map(|v| v * (1.0 - w - b) + w)
}

/// A space to mix colors in.
#[derive(Clone, Copy, PartialEq)]
enum Space {
    Srgb,
    Linear,
    Xyz,
    Xyz50,
    Lab,
    Oklab,
    Lch,
    Oklch,
    Hsl,
    Hwb,
}

impl Space {
    fn of(name: &str) -> Option<Space> {
        Some(match name {
            "srgb" => Space::Srgb,
            "srgb-linear" => Space::Linear,
            "xyz" | "xyz-d65" => Space::Xyz,
            "xyz-d50" => Space::Xyz50,
            "lab" => Space::Lab,
            "oklab" => Space::Oklab,
            "lch" => Space::Lch,
            "oklch" => Space::Oklch,
            "hsl" => Space::Hsl,
            "hwb" => Space::Hwb,
            _ => return None,
        })
    }

    /// Which channel is an angle.
    fn hue(self) -> Option<usize> {
        match self {
            Space::Lch | Space::Oklch => Some(2),
            Space::Hsl | Space::Hwb => Some(0),
            _ => None,
        }
    }

    /// Whether a color has no hue to speak of in this space.
    fn gray(self, v: Triple) -> bool {
        match self {
            Space::Lch => v[1] < 0.0015,
            Space::Oklch => v[1] < 0.000004,
            Space::Hsl => v[1] < 0.00001,
            Space::Hwb => v[1] + v[2] >= 0.99999,
            _ => false,
        }
    }
}

impl Color {
    fn of(space: Space, v: Triple, alpha: f64) -> Color {
        let from_xyz = |xyz| times(&XYZ_TO_SRGB, xyz);
        let oklab = |v| from_xyz(times(&LMS_TO_XYZ, times(&OKLAB_TO_LMS, v).map(|x| x.powi(3))));
        let linear = match space {
            Space::Srgb => v.map(decode),
            Space::Linear => v,
            Space::Xyz => from_xyz(v),
            Space::Xyz50 => from_xyz(times(&D50_TO_D65, v)),
            Space::Lab => from_xyz(times(&D50_TO_D65, lab_to_xyz50(v))),
            Space::Lch => from_xyz(times(&D50_TO_D65, lab_to_xyz50(from_polar(v)))),
            Space::Oklab => oklab(v),
            Space::Oklch => oklab(from_polar(v)),
            Space::Hsl => hsl_to_srgb(v).map(decode),
            Space::Hwb => hwb_to_srgb(v).map(decode),
        };
        Color { linear, alpha: alpha.clamp(0.0, 1.0) }
    }

    fn in_space(self, space: Space) -> Triple {
        let xyz = || times(&SRGB_TO_XYZ, self.linear);
        let oklab = || times(&LMS_TO_OKLAB, times(&XYZ_TO_LMS, xyz()).map(f64::cbrt));
        let lab = || xyz50_to_lab(times(&D65_TO_D50, xyz()));
        match space {
            Space::Srgb => self.linear.map(encode),
            Space::Linear => self.linear,
            Space::Xyz => xyz(),
            Space::Xyz50 => times(&D65_TO_D50, xyz()),
            Space::Lab => lab(),
            Space::Lch => to_polar(lab()),
            Space::Oklab => oklab(),
            Space::Oklch => to_polar(oklab()),
            Space::Hsl => srgb_to_hsl(self.linear.map(encode)),
            Space::Hwb => {
                let rgb = self.linear.map(encode);
                let [h, _, _] = srgb_to_hsl(rgb);
                [h, rgb[0].min(rgb[1]).min(rgb[2]), 1.0 - rgb[0].max(rgb[1]).max(rgb[2])]
            }
        }
    }

    /// Whether sRGB has the color (but for what rounding to a byte hides).
    pub fn in_srgb(self) -> bool {
        self.linear.map(encode).iter().all(|v| (-0.0005..=1.0005).contains(v))
    }

    /// The color as bytes, and its alpha: one that sRGB lacks with less chroma, and the same lightness and hue.
    pub fn bytes(self) -> ([u8; 3], f64) {
        let clip = |c: Color| Color { linear: c.linear.map(|v| v.clamp(0.0, 1.0)), alpha: c.alpha };
        let shown = if self.in_srgb() {
            clip(self)
        } else {
            let [l, c, h] = self.in_space(Space::Oklch);
            if l >= 1.0 {
                Color { linear: [1.0; 3], alpha: self.alpha }
            } else if l <= 0.0 {
                Color { linear: [0.0; 3], alpha: self.alpha }
            } else {
                // Less chroma, until cutting the channels off at their ends is a change that nobody sees.
                let differ = |a: Color, b: Color| {
                    let (a, b) = (a.in_space(Space::Oklab), b.in_space(Space::Oklab));
                    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
                };
                let (mut low, mut high, mut best) = (0.0, c, self);
                while high - low > 0.0001 {
                    let middle = (low + high) / 2.0;
                    best = Color::of(Space::Oklch, [l, middle, h], self.alpha);
                    if best.linear.iter().all(|v| (0.0..=1.0).contains(v)) {
                        low = middle;
                    } else if differ(clip(best), best) < 0.02 {
                        break;
                    } else {
                        high = middle;
                    }
                }
                clip(best)
            }
        };
        (shown.linear.map(|v| (encode(v) * 255.0 + 1e-7).round().clamp(0.0, 255.0) as u8), self.alpha)
    }

    /// The color in a spelling that the browsers read: `#rrggbb`, or with an alpha `#rrggbbaa` or `rgba(r,g,b,a)`.
    pub fn write(self, hex_alpha: bool) -> String {
        let ([r, g, b], alpha) = self.bytes();
        if alpha >= 1.0 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else if hex_alpha {
            format!("#{r:02x}{g:02x}{b:02x}{:02x}", (alpha * 255.0 + 1e-7).round() as u8)
        } else {
            format!("rgba({r},{g},{b},{})", number(alpha, 3))
        }
    }

    /// The color `text` names, when it is one that says all of itself: no `var()`, `currentColor`, `calc()` or color made from another.
    pub fn parse(text: &str) -> Option<Color> {
        let text = text.trim();
        if let Some(hex) = text.strip_prefix('#') {
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let digit = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|v| f64::from(v * 17) / 255.0);
            let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok().map(|v| f64::from(v) / 255.0);
            // (Two digits say a 255th when they round to it: `#…80` is `.5`, which is what a browser says of it too.)
            let short = |alpha: f64| { let two = (alpha * 100.0).round() / 100.0; if (two * 255.0 + 1e-7).round() == (alpha * 255.0).round() { two } else { alpha } };
            let (rgb, alpha) = match hex.len() {
                3 => ([digit(0)?, digit(1)?, digit(2)?], 1.0),
                4 => ([digit(0)?, digit(1)?, digit(2)?], short(digit(3)?)),
                6 => ([pair(0)?, pair(2)?, pair(4)?], 1.0),
                8 => ([pair(0)?, pair(2)?, pair(4)?], short(pair(6)?)),
                _ => return None,
            };
            return Some(Color::of(Space::Srgb, rgb, alpha));
        }
        let lower = text.to_ascii_lowercase();
        if lower == "transparent" {
            return Some(Color { linear: [0.0; 3], alpha: 0.0 });
        }
        let Some((name, rest)) = lower.split_once('(') else {
            let v = named_color(&lower)?;
            return Some(Color::of(Space::Srgb, [v >> 16, v >> 8 & 255, v & 255].map(|c| f64::from(c) / 255.0), 1.0));
        };
        let args = rest.strip_suffix(')')?;
        if args.contains('(') && name != "color-mix" {
            return None;
        }
        if name == "color-mix" {
            return mix(args);
        }
        let commas = args.contains(',');
        let (channels, alpha): (Vec<&str>, Option<&str>) = if commas {
            let parts: Vec<&str> = args.split(',').map(str::trim).collect();
            let alpha = parts.get(3).copied();
            (parts.into_iter().take(3).collect(), alpha)
        } else {
            let (left, right) = args.split_once('/').map_or((args, None), |(l, r)| (l, Some(r.trim())));
            (left.split_ascii_whitespace().collect(), right)
        };
        let alpha = match alpha {
            None => 1.0,
            Some("none") => 0.0,
            Some(a) => one(a, 1.0)?,
        };
        let (space_name, channels) = if name == "color" { (*channels.first()?, channels.get(1..)?) } else { (name, channels.as_slice()) };
        let &[a, b, c] = channels else { return None };
        if commas && !matches!(name, "rgb" | "rgba" | "hsl" | "hsla") {
            return None;
        }
        let (space, v) = match (name, space_name) {
            ("rgb" | "rgba", _) => (Space::Srgb, [one(a, 255.0)?, one(b, 255.0)?, one(c, 255.0)?].map(|v| (v / 255.0).clamp(0.0, 1.0))),
            ("hsl" | "hsla", _) => (Space::Hsl, [angle(a)?, (one(b, 100.0)? / 100.0).max(0.0), one(c, 100.0)? / 100.0]),
            ("hwb", _) => (Space::Hwb, [angle(a)?, one(b, 100.0)? / 100.0, one(c, 100.0)? / 100.0]),
            ("lab", _) => (Space::Lab, [one(a, 100.0)?.clamp(0.0, 100.0), one(b, 125.0)?, one(c, 125.0)?]),
            ("lch", _) => (Space::Lch, [one(a, 100.0)?.clamp(0.0, 100.0), one(b, 150.0)?.max(0.0), angle(c)?]),
            ("oklab", _) => (Space::Oklab, [one(a, 1.0)?.clamp(0.0, 1.0), one(b, 0.4)?, one(c, 0.4)?]),
            ("oklch", _) => (Space::Oklch, [one(a, 1.0)?.clamp(0.0, 1.0), one(b, 0.4)?.max(0.0), angle(c)?]),
            ("color", space) => {
                let v = [one(a, 1.0)?, one(b, 1.0)?, one(c, 1.0)?];
                match space {
                    "srgb" | "srgb-linear" | "xyz" | "xyz-d65" | "xyz-d50" => (Space::of(space)?, v),
                    "display-p3" => (Space::Xyz, times(&P3_TO_XYZ, v.map(decode))),
                    "a98-rgb" => (Space::Xyz, times(&A98_TO_XYZ, v.map(|x| x.signum() * pow(x.abs(), 563.0 / 256.0)))),
                    "prophoto-rgb" => (Space::Xyz50, times(&PROPHOTO_TO_XYZ50, v.map(|x| if x.abs() <= 16.0 / 512.0 { x / 16.0 } else { x.signum() * pow(x.abs(), 1.8) }))),
                    "rec2020" => (Space::Xyz, times(&REC2020_TO_XYZ, v.map(|x| x.signum() * pow(x.abs(), 2.4)))),
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(Color::of(space, v, alpha))
    }
}

/// A number, or a percentage of `whole`. `none` is 0.
fn one(text: &str, whole: f64) -> Option<f64> {
    let parse = |t: &str| if t.bytes().next_back().is_some_and(|b| b.is_ascii_digit()) { t.parse::<f64>().ok().filter(|v| v.is_finite()) } else { None };
    match text.strip_suffix('%') {
        _ if text == "none" => Some(0.0),
        Some(p) => Some(parse(p)? / 100.0 * whole),
        None => parse(text),
    }
}

fn angle(text: &str) -> Option<f64> {
    for (unit, by) in [("deg", 1.0), ("grad", 0.9), ("rad", 180.0 / std::f64::consts::PI), ("turn", 360.0)] {
        if let Some(n) = text.strip_suffix(unit) {
            return Some(one(n, 0.0)? * by);
        }
    }
    if text.ends_with('%') { None } else { one(text, 0.0) }
}

/// A number with at most `places` digits after the point.
pub fn number(v: f64, places: usize) -> String {
    let text = format!("{v:.places$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text }
}

/// The arguments of `color-mix()`: `in SPACE [WAY hue], COLOR [P%], COLOR [P%]`.
fn mix(args: &str) -> Option<Color> {
    let parts = split_at_top(args, b',');
    let &[how, first, second] = parts.as_slice() else { return None };
    let mut words = how.split_ascii_whitespace();
    if words.next()? != "in" {
        return None;
    }
    let space = Space::of(words.next()?)?;
    let way: Vec<&str> = words.collect();
    let way = match way.as_slice() {
        [] => "shorter",
        [way, "hue"] if space.hue().is_some() => way,
        _ => return None,
    };
    let part = |text: &str| -> Option<(Color, Option<f64>)> {
        let text = text.trim();
        let pieces: Vec<&str> = split_at_top(text, b' ').into_iter().filter(|p| !p.is_empty()).collect();
        match pieces.as_slice() {
            [c] => Some((Color::parse(c)?, None)),
            [c, p] | [p, c] if p.ends_with('%') && !p.contains('(') => Some((Color::parse(c)?, Some(one(p, 1.0).filter(|v| (0.0..=1.0).contains(v))?))),
            _ => None,
        }
    };
    // (A color that says `none` for a channel takes the other's, which a number no longer tells.)
    if args.split(|c: char| !c.is_ascii_alphabetic()).any(|w| w == "none") {
        return None;
    }
    let ((a, pa), (b, pb)) = (part(first)?, part(second)?);
    let (pa, pb) = match (pa, pb) {
        (None, None) => (0.5, 0.5),
        (Some(a), None) => (a, 1.0 - a),
        (None, Some(b)) => (1.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    };
    let sum = pa + pb;
    if sum <= 0.0 {
        return None;
    }
    let (wa, wb) = (pa / sum, pb / sum);
    let (mut va, mut vb) = (a.in_space(space), b.in_space(space));
    if let Some(h) = space.hue() {
        // A gray has no hue, and takes the other's. So does what is not there at all.
        if space.gray(va) || a.alpha == 0.0 {
            va[h] = vb[h];
        }
        if space.gray(vb) || b.alpha == 0.0 {
            vb[h] = va[h];
        }
        let d = vb[h] - va[h];
        match way {
            "shorter" if d > 180.0 => va[h] += 360.0,
            "shorter" if d < -180.0 => vb[h] += 360.0,
            "longer" if 0.0 < d && d < 180.0 => va[h] += 360.0,
            "longer" if -180.0 < d && d <= 0.0 => vb[h] += 360.0,
            "increasing" if d < 0.0 => vb[h] += 360.0,
            "decreasing" if d > 0.0 => va[h] += 360.0,
            "shorter" | "longer" | "increasing" | "decreasing" => {}
            _ => return None,
        }
    }
    let alpha = a.alpha * wa + b.alpha * wb;
    let mut mixed = [0.0; 3];
    for i in 0..3 {
        mixed[i] = if Some(i) == space.hue() {
            va[i] * wa + vb[i] * wb
        } else if alpha == 0.0 {
            va[i] * wa + vb[i] * wb
        } else {
            (va[i] * a.alpha * wa + vb[i] * b.alpha * wb) / alpha
        };
    }
    Some(Color::of(space, mixed, alpha * sum.min(1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> String {
        Color::parse(text).map_or("none".to_string(), |c| c.write(true))
    }

    #[test]
    fn the_alpha_of_a_hex_color_is_short() {
        for (text, want) in [("#ff000080", "rgba(255,0,0,0.5)"), ("#0001", "rgba(0,0,0,0.067)"), ("#00000033", "rgba(0,0,0,0.2)"), ("#000000fe", "rgba(0,0,0,0.996)")] {
            assert_eq!(Color::parse(text).unwrap().write(false), want, "{text}");
        }
        for byte in 0..=255u8 {
            let text = format!("#010203{byte:02x}");
            let want = if byte == 255 { "#010203".to_string() } else { text.clone() };
            assert_eq!(hex(&text), want);
        }
    }

    #[test]
    fn colors_in_srgb() {
        for (text, want) in [
            ("red", "#ff0000"), ("#1234", "#11223344"), ("rgb(1 2 3 / 50%)", "#01020380"), ("rgba(1, 2, 3, .5)", "#01020380"), ("hsl(120, 50%, 50%)", "#40bf40"), ("hwb(120 10% 20%)", "#1acc1a"),
            ("lab(50% 20 30)", "#a16945"), ("oklab(0.5 0.1 0.1 / 50%)", "#a1420380"), ("color(srgb 1 0 .5)", "#ff0080"), ("oklch(0.5 0.01 50)", "#68625e"), ("lab(50% 10 10)", "#8c7166"), ("transparent", "#00000000"),
            ("rgb(var(--a))", "none"), ("currentcolor", "none"), ("rgb(from red r g b)", "none"), ("oklch(1 0 0)", "#ffffff"), ("color(display-p3 1 1 1)", "#ffffff"),
        ] {
            assert_eq!(hex(text), want, "{text}");
        }
    }

    #[test]
    fn colors_that_srgb_has_not() {
        let mut wrong = Vec::new();
        for (text, want) in [
            ("oklch(0.7 0.2 50)", "#f67300"), ("color(display-p3 1 0 0)", "#ff0f0e"), ("lch(50% 130 20)", "#f20056"), ("oklch(0.9 0.3 150)", "#47ff88"), ("oklch(0.3 0.3 270)", "#170092"), ("color(display-p3 0 1 0)", "#00f942"),
            ("color(rec2020 0 0 1)", "#00528a"), ("oklch(0.637 0.237 25.331)", "#fb2c36"), ("oklch(0.546 0.245 262.881)", "#155dfc"), ("color(a98-rgb 0 1 0)", "#00ec68"), ("color(prophoto-rgb .2 .8 .3)", "#00cf7d"), ("lab(80% -90 70)", "#00e748"),
        ] {
            // (Two of them are so near that a byte does not tell.)
            if hex(text) != want || Color::parse(text).unwrap().in_srgb() != want.ends_with("36") && !want.ends_with("fc") {
                wrong.push(format!("{text} {want} {}", hex(text)));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn mixed_colors() {
        for (text, want) in [
            ("color-mix(in srgb, red, blue)", "#800080"), ("color-mix(in srgb, red 20%, transparent)", "#ff000033"), ("color-mix(in srgb, red 30%, blue 30%)", "#80008099"), ("color-mix(in hsl, #f00 50%, lime)", "#ffff00"),
            ("color-mix(in oklab, white, black)", "#636363"), ("color-mix(in lch, white 50%, black)", "#777777"), ("color-mix(in hsl longer hue, red, lime)", "#0000ff"), ("color-mix(in oklab, var(--a) 50%, transparent)", "none"),
        ] {
            assert_eq!(hex(text), want, "{text}");
        }
    }
}
