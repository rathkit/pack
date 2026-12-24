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

#[cfg(test)]
mod tests {
    use super::pow;

    /// How many numbers apart two results of the same sign are.
    fn apart(a: f64, b: f64) -> u64 {
        if a.is_nan() && b.is_nan() { 0 } else { a.to_bits().abs_diff(b.to_bits()) }
    }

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

    /// The C library's may be off by one in the last place, and this one is not to be further from it.
    #[test]
    fn it_is_the_library_function() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut differ = 0;
        for i in 0..60_000 {
            let unit = |n: u64| (n >> 11) as f64 / (1u64 << 53) as f64;
            let (a, b) = match i % 4 {
                0 => (unit(next()) * 100.0, unit(next()) * 40.0 - 20.0),
                1 => (f64::from_bits(next() & !(1 << 63)), unit(next()) * 4.0 - 2.0),
                2 => (1.0 + (unit(next()) - 0.5) * 1e-6, (unit(next()) - 0.5) * 1e9),
                _ => ((next() % 1000) as f64 / 10.0, (next() % 41) as f64 / 4.0 - 5.0),
            };
            let (ours, theirs) = (pow(a, b), a.powf(b));
            assert!(apart(ours, theirs) <= 1, "{a:?} ** {b:?}: {ours:?}, {theirs:?}");
            differ += u32::from(ours.to_bits() != theirs.to_bits() && !ours.is_nan());
        }
        assert!(differ < 60, "{differ} of 60,000 differ");
    }
}
