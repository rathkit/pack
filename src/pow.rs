//! `a ** b` as JavaScript has it, for constants that are worked out at build time. `f64::powf` is the one thing `rkp` would load the C library's
//! `libm` for, which takes longer at every start than all the powers a build ever works out. So this one is made to be right, not to be fast.

/// A number as the sum of two, the second too small to change the first: about 106 bits.
#[derive(Clone, Copy)]
struct Two(f64, f64);

/// `a + b`, exactly.
fn sum(a: f64, b: f64) -> Two {
    let s = a + b;
    let t = s - a;
    Two(s, (a - (s - t)) + (b - t))
}

/// `a * b`, exactly (as long as nothing overflows: no caller comes near that).
fn product(a: f64, b: f64) -> Two {
    // Each in two halves of 26 bits, whose products are exact.
    let halves = |x: f64| {
        let c = 134_217_729.0 * x;
        let high = c - (c - x);
        (high, x - high)
    };
    let p = a * b;
    let ((ah, al), (bh, bl)) = (halves(a), halves(b));
    Two(p, ((ah * bh - p) + ah * bl + al * bh) + al * bl)
}

impl Two {
    fn plus(self, other: Two) -> Two {
        let (high, low) = (sum(self.0, other.0), sum(self.1, other.1));
        let once = sum(high.0, high.1 + low.0);
        sum(once.0, once.1 + low.1)
    }

    fn times(self, other: Two) -> Two {
        let p = product(self.0, other.0);
        sum(p.0, p.1 + (self.0 * other.1 + self.1 * other.0))
    }

    fn over(self, other: Two) -> Two {
        let first = self.0 / other.0;
        let rest = self.plus(other.times(Two(-first, 0.0)));
        let second = rest.0 / other.0;
        let rest = rest.plus(other.times(Two(-second, 0.0)));
        sum(first, second).plus(Two(rest.0 / other.0, 0.0))
    }
}

/// The natural logarithm of 2.
const LN_2: Two = Two(std::f64::consts::LN_2, 2.319_046_813_846_299_6e-17);

/// 2 to the power of `k`, a whole number from -1022 to 1023.
fn two_to(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// The natural logarithm of `x`, which is finite and more than 0.
fn ln(x: f64) -> Two {
    let (x, shift) = if x < f64::MIN_POSITIVE { (x * two_to(54), -54) } else { (x, 0) };
    // `x` is `m * 2 ** e` with `m` from 0.7 to 1.41.
    let mut e = ((x.to_bits() >> 52) as i32) - 1023;
    let mut m = f64::from_bits(x.to_bits() & ((1 << 52) - 1) | 1023 << 52);
    if m > std::f64::consts::SQRT_2 {
        m /= 2.0;
        e += 1;
    }
    // ln(m) = 2 * (s + s**3 / 3 + s**5 / 5 + ...) for s = (m - 1) / (m + 1), which is at most 0.172.
    let s = Two(m - 1.0, 0.0).over(sum(m, 1.0));
    let square = s.times(s);
    let mut series = Two(0.0, 0.0);
    for k in (0..24).rev() {
        series = series.times(square).plus(Two(1.0, 0.0).over(Two((2 * k + 1) as f64, 0.0)));
    }
    let series = series.times(s);
    LN_2.times(Two((e + shift) as f64, 0.0)).plus(Two(2.0 * series.0, 2.0 * series.1))
}

/// e to the power of `y`, which is from -746 to 710.
fn exp(y: Two) -> f64 {
    let k = (y.0 / LN_2.0).round();
    let r = y.plus(LN_2.times(Two(-k, 0.0)));
    let mut series = Two(1.0, 0.0);
    for n in (1..28).rev() {
        series = series.times(r).over(Two(n as f64, 0.0)).plus(Two(1.0, 0.0));
    }
    // In two steps, since 2 ** k alone can be too big or too small; only the second can round.
    let k = k as i32;
    let first = if k < -900 { k + 200 } else { k - 100 };
    series.0 * two_to(first) * two_to(k - first)
}

/// `x ** b` from whole numbers, where they are small enough. `7 ** 19` is exactly between two numbers, and which of them it is cannot be told from
/// a logarithm however long.
fn whole_power(x: f64, b: f64) -> Option<f64> {
    if !(1.0..=128.0).contains(&b) || x < f64::MIN_POSITIVE {
        return None;
    }
    // `x` is `odd * 2 ** shift`.
    let digits = x.to_bits() & ((1 << 52) - 1) | 1 << 52;
    let zeros = digits.trailing_zeros();
    let shift = (x.to_bits() >> 52) as i32 - 1075 + zeros as i32;
    let power = u128::from(digits >> zeros).checked_pow(b as u32)?;
    let shift = shift.checked_mul(b as i32).filter(|s| (-800..=800).contains(s))?;
    Some(power as f64 * two_to(shift))
}

/// `a ** b`.
pub fn pow(a: f64, b: f64) -> f64 {
    let whole = b % 1.0 == 0.0;
    let odd = whole && (b % 2.0).abs() == 1.0;
    let sign = if odd && a.is_sign_negative() { -1.0 } else { 1.0 };
    let x = a.abs();
    if b == 0.0 {
        return 1.0;
    }
    if a.is_nan() || b.is_nan() || (x == 1.0 && b.is_infinite()) || (a < 0.0 && x.is_finite() && b.is_finite() && !whole) {
        return f64::NAN;
    }
    if x == 1.0 {
        return sign;
    }
    if x == 0.0 || x.is_infinite() || b.is_infinite() {
        return if (x > 1.0) == (b > 0.0) { sign * f64::INFINITY } else { sign * 0.0 };
    }
    if let Some(exact) = whole.then(|| whole_power(x, b)).flatten() {
        return sign * exact;
    }
    let log = ln(x);
    let about = log.0 * b;
    if about > 710.0 {
        return sign * f64::INFINITY;
    }
    if about < -746.0 {
        return sign * 0.0;
    }
    sign * exp(log.times(Two(b, 0.0)))
}

/// The sine and the cosine of an angle, for the colors of style sheets: right to some fifteen digits.
pub fn sin_cos(angle: f64) -> (f64, f64) {
    use std::f64::consts::FRAC_PI_2;
    // (To an eighth of a turn at the most: there the series below are as good as a number can be.)
    let quarter = (angle / FRAC_PI_2).round();
    let x = angle - quarter * FRAC_PI_2;
    let (mut sin, mut cos) = (0.0, 0.0);
    for n in (0..10).rev() {
        let n = f64::from(2 * n);
        cos = 1.0 - x * x / ((n + 1.0) * (n + 2.0)) * cos;
        sin = 1.0 - x * x / ((n + 2.0) * (n + 3.0)) * sin;
    }
    let sin = x * sin;
    match quarter.rem_euclid(4.0) as u8 {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    }
}

/// The angle of the point `(x, y)`, from -π to π.
pub fn atan2(y: f64, x: f64) -> f64 {
    use std::f64::consts::{FRAC_PI_2, PI};
    if x == 0.0 && y == 0.0 {
        return 0.0;
    }
    // (Halved three times, which leaves less than a tenth, and then the series.)
    let (low, high) = if x.abs() > y.abs() { (y.abs(), x.abs()) } else { (x.abs(), y.abs()) };
    let mut t = low / high;
    for _ in 0..3 {
        t /= 1.0 + (1.0 + t * t).sqrt();
    }
    let mut series = 0.0;
    for n in (0..12).rev() {
        series = 1.0 / f64::from(2 * n + 1) - t * t * series;
    }
    let angle = 8.0 * t * series;
    let angle = if x.abs() > y.abs() { angle } else { FRAC_PI_2 - angle };
    let angle = if x < 0.0 { PI - angle } else { angle };
    if y < 0.0 { -angle } else { angle }
}

#[cfg(test)]
mod tests {
    use super::{atan2, pow, sin_cos};

    #[test]
    fn whole_powers_are_exact() {
        for a in 2u128..=40 {
            let mut exact = 1u128;
            for b in 0..25 {
                assert_eq!(pow(a as f64, b as f64), exact as f64, "{a} ** {b}");
                assert_eq!(pow(-(a as f64), b as f64), if b % 2 == 1 { -(exact as f64) } else { exact as f64 }, "-{a} ** {b}");
                let Some(next) = exact.checked_mul(a) else { break };
                exact = next;
            }
        }
        for b in -1074..1024 {
            assert_eq!(pow(2.0, b as f64), if b < -1022 { f64::from_bits(1 << (b + 1074)) } else { super::two_to(b) }, "2 ** {b}");
        }
    }

    #[test]
    fn special_cases_are_those_of_javascript() {
        let (inf, nan) = (f64::INFINITY, f64::NAN);
        for (a, b, is) in [
            (nan, 0.0, 1.0), (nan, -0.0, 1.0), (1.0, nan, nan), (nan, 1.0, nan), (1.0, inf, nan), (-1.0, inf, nan), (1.0, -inf, nan), (-1.0, -inf, nan),
            (2.0, inf, inf), (-2.0, inf, inf), (2.0, -inf, 0.0), (0.5, inf, 0.0), (0.5, -inf, inf), (0.0, inf, 0.0), (0.0, -inf, inf),
            (inf, 2.0, inf), (inf, -2.0, 0.0), (-inf, 3.0, -inf), (-inf, 2.0, inf), (-inf, 0.5, inf), (-inf, -3.0, -0.0), (-inf, -2.0, 0.0),
            (0.0, 3.0, 0.0), (-0.0, 3.0, -0.0), (-0.0, 2.0, 0.0), (0.0, -1.0, inf), (-0.0, -1.0, -inf), (-0.0, -2.0, inf), (-0.0, 0.5, 0.0),
            (-8.0, 1.0 / 3.0, nan), (-1.0, 3.0, -1.0), (-1.0, 4.0, 1.0), (1.0, 0.3, 1.0), (10.0, 309.0, inf), (-10.0, 309.0, -inf), (10.0, -400.0, 0.0),
            (4.0, 0.5, 2.0), (2.0, -1.0, 0.5), (10.0, 308.0, 1e308), (10.0, -5.0, 1e-5), (5e-324, 1.0, 5e-324), (f64::MAX, 1.0, f64::MAX),
        ] {
            // By their bits, which tell 0 from -0.
            let got = pow(a, b);
            assert!(got.is_nan() && is.is_nan() || got.to_bits() == is.to_bits(), "{a} ** {b}: {got}");
        }
    }

    /// Worked out with 80 digits and rounded once. The C libraries differ in the last place, and are not what is right.
    #[test]
    fn the_nearest_number_is_the_result() {
        for (a, b, is) in [
            (0.9999998474318889, 256241046.7230757, 1.0509884500484332e-17),
            (79.1, -3.75, 7.617951210636557e-08),
            (82.51109269582481, -12.95079909680824, 1.5122853228874698e-25),
            (1.0000001184393679, -286442085.76540273, 1.845515855554183e-15),
            (28.6, 2.0, 817.96),
            (20.50989297877449, 14.54037135237126, 1.192435652763573e+19),
            (4.884591784588161e-218, 1.2657318019388906, 8.756670953308557e-276),
            (1.0000002617195063, 29892299.822300903, 2498.377818321812),
            (63.7, 1.75, 1436.2961838621538),
            (37.35199294844921, 15.891380255123458, 9.688044866458184e+24),
            (7.74845623182964e-76, 1.4140161665526891, 6.196350672998813e-107),
            (6.8, -3.0, 0.0031803378790962755),
            (83.79840394669081, 6.3095593740031894, 1363861078616.508),
            (7.377858425953911e+226, -0.1048785832285537, 1.608469715404375e-24),
            (1.000000291003584, 185838415.06433597, 3.065405319232969e+23),
            (93.2, -2.0, 0.00011512461087881523),
            (27.689870490546742, 19.20214828596569, 4.962040082130376e+27),
            (4.330182818111195e-241, -0.7972700715872629, 4.311415542768935e+191),
            (1.0000003233211279, 7342052.69857402, 10.738553275026165),
            (13.5, -0.25, 0.5216948600244291),
            (91.15609103260937, 6.81317122054638, 22508962879143.18),
            (1.5112541756038985e-151, 1.141959815586286, 5.873055172369528e-173),
            (1.0000002425914702, -444493692.47858316, 1.4786567538970247e-47),
            (89.4, 4.0, 63877818.36960001),
            (23.28750310497464, -5.593462699524835, 2.254493091462547e-08),
            (1.122074131434271e-51, -0.8177358809522706, 4.6091995645513e+41),
            (0.9999996547544232, 60616877.24785225, 8.150983285188462e-10),
            (42.0, -1.75, 0.001443157536860448),
            (42.23221277309831, -6.929995226032766, 5.4237038782453775e-12),
            (1.4057470730770524e-65, 1.191505048870979, 5.350618472451065e-78),
            (1.0000000847430117, -426926802.88666415, 1.9392474019728057e-16),
            (15.7, -1.25, 0.03199819159476747),
        ] {
            let got: f64 = pow(a, b);
            assert_eq!(got.to_bits(), f64::to_bits(is), "{a:?} ** {b:?}: {got:?}, not {is:?}");
        }
    }

    /// Nothing is far from what the C library has, in every range.
    #[test]
    fn it_is_close_to_the_library_function() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let unit = |n: u64| (n >> 11) as f64 / (1u64 << 53) as f64;
        for i in 0..60_000 {
            let (a, b) = match i % 4 {
                0 => (unit(next()) * 100.0, unit(next()) * 40.0 - 20.0),
                1 => (f64::from_bits(next() & !(1 << 63)), unit(next()) * 4.0 - 2.0),
                2 => (1.0 + (unit(next()) - 0.5) * 1e-6, (unit(next()) - 0.5) * 1e9),
                _ => ((next() % 1000) as f64 / 10.0, (next() % 41) as f64 / 4.0 - 5.0),
            };
            let (ours, theirs) = (pow(a, b), a.powf(b));
            let close = ours == theirs || (ours - theirs).abs() <= theirs.abs() * 1e-12 + f64::MIN_POSITIVE || ours.is_nan() && theirs.is_nan();
            assert!(close, "{a:?} ** {b:?}: {ours:?}, {theirs:?}");
        }
    }

    #[test]
    fn angles_are_close_to_the_library_functions() {
        for i in -7200..7200 {
            let angle = f64::from(i) * 0.0123;
            let ((sin, cos), (s, c)) = (sin_cos(angle), angle.sin_cos());
            assert!((sin - s).abs() < 2e-14 && (cos - c).abs() < 2e-14, "{angle}: {sin} {cos}, {s} {c}");
            let (y, x) = (s * 0.3, c * 0.3);
            assert!((atan2(y, x) - y.atan2(x)).abs() < 2e-15 * 4.0, "{y} {x}: {}, {}", atan2(y, x), y.atan2(x));
        }
        for (y, x) in [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0), (1.0, 1.0), (-1.0, -1.0), (0.0, 0.0)] {
            assert!((atan2(y, x) - f64::atan2(y, x)).abs() < 1e-15, "{y} {x}");
        }
    }
}
