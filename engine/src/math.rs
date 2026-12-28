//! exp, ln and sqrt from plain f64 arithmetic: `core` has none of them, and the chain must get the same bits as the
//! tests. Every operation used is IEEE exact in rounding, so the results are the same on SBF and on a PC.

const LN2_HI: f64 = 0.693_147_180_369_123_816_490;
const LN2_LO: f64 = 1.908_214_929_270_587_700_02e-10;
const INV_LN2: f64 = 1.442_695_040_888_963_387_00;

/// e^x. Below -700 it is 0, above 700 it is held at e^700.
pub fn exp(x: f64) -> f64 {
    if x != x || x < -700.0 {
        return 0.0;
    }
    let x = if x > 700.0 { 700.0 } else { x };
    let n = (x * INV_LN2 + if x < 0.0 { -0.5 } else { 0.5 }) as i64;
    let r = (x - n as f64 * LN2_HI) - n as f64 * LN2_LO; // |r| <= ln2 / 2
    // Horner on the Taylor series; 13 terms leave less than 1e-16 at |r| = 0.35
    let mut s = 1.0;
    let mut k = 13.0;
    while k >= 1.0 {
        s = 1.0 + r * s / k;
        k -= 1.0;
    }
    s * f64::from_bits(((1023 + n) as u64) << 52)
}

/// ln x for a normal positive x. Anything else gives -700 (as low as `exp` goes).
pub fn ln(x: f64) -> f64 {
    if !(x > f64::MIN_POSITIVE) || x > f64::MAX {
        return -700.0;
    }
    let bits = x.to_bits();
    let mut e = ((bits >> 52) & 0x7ff) as i64 - 1023;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | (1023u64 << 52)); // 1 <= m < 2
    if m > core::f64::consts::SQRT_2 {
        m *= 0.5;
        e += 1;
    }
    // ln m = 2 atanh((m - 1) / (m + 1)), |z| <= 0.1716
    let z = (m - 1.0) / (m + 1.0);
    let z2 = z * z;
    let mut s = 0.0;
    let mut k = 21.0;
    while k >= 1.0 {
        s = s * z2 + 1.0 / k;
        k -= 2.0;
    }
    e as f64 * LN2_HI + (2.0 * z * s + e as f64 * LN2_LO)
}

/// The square root by Newton from a halved exponent. 0 for anything not positive.
pub fn sqrt(x: f64) -> f64 {
    if !(x > f64::MIN_POSITIVE) {
        return 0.0;
    }
    let mut y = f64::from_bits((x.to_bits() >> 1) + (1023u64 << 51));
    for _ in 0..5 {
        y = 0.5 * (y + x / y);
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn close_to_std() {
        let mut x = -40.0;
        while x < 40.0 {
            let (a, b) = (exp(x), x.exp());
            assert!((a - b).abs() <= b * 2e-15, "exp {x}: {a} {b}");
            let y = b * 1.37;
            assert!((ln(y) - y.ln()).abs() <= 4e-15 * y.ln().abs().max(1.0), "ln {y}");
            assert!((sqrt(y) - y.sqrt()).abs() <= y.sqrt() * 5e-16, "sqrt {y}");
            x += 0.0137;
        }
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(ln(1.0), 0.0);
        assert_eq!(sqrt(0.0), 0.0);
    }
}
