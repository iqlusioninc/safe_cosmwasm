//! IEEE 754 arithmetic on bit patterns, using integers only.
//!
//! Compiled to Wasm by `scripts/build-softfloat.sh`, then translated and linked into any
//! module that uses floats. Functions must be leaves and must not use memory, which the
//! translator checks. Rounding is to nearest, ties to even.
//!
//! Every arithmetic NaN result is the canonical positive quiet NaN, as in cosmwasm-vm.
//! Conversions between the two formats keep the sign and payload of a NaN, because
//! cosmwasm-vm does not canonicalize there and contracts can observe the bits.
#![cfg_attr(target_arch = "wasm32", no_std)]

#[cfg(target_arch = "wasm32")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

trait Format {
    /// Precision in bits, including the implicit one.
    const P: u32;
    const BIAS: i32;
    const BITS: u32 = 64 - Self::UNUSED;
    const UNUSED: u32;
    const SIGN: u64 = 1 << (Self::BITS - 1);
    const FRAC: u64 = (1 << (Self::P - 1)) - 1;
    const INF: u64 = (Self::SIGN - 1) & !Self::FRAC;
    const NAN: u64 = Self::INF | (1 << (Self::P - 2));
}

struct S;
struct D;
impl Format for S {
    const P: u32 = 24;
    const BIAS: i32 = 127;
    const UNUSED: u32 = 32;
}
impl Format for D {
    const P: u32 = 53;
    const BIAS: i32 = 1023;
    const UNUSED: u32 = 0;
}

#[inline(always)]
fn is_nan<F: Format>(a: u64) -> bool {
    a & !F::SIGN > F::INF
}

/// Exponent and significand of a finite nonzero magnitude: value = m / 2^63 * 2^e, with bit 63 of m set.
#[inline(always)]
fn unpack<F: Format>(mag: u64) -> (i32, u64) {
    let e = (mag >> (F::P - 1)) as i32;
    let m = mag & F::FRAC;
    if e == 0 {
        let z = m.leading_zeros();
        // A subnormal has weight 2^(1 - BIAS - (P - 1)) in its lowest bit.
        (1 - F::BIAS - (F::P as i32 - 1) + 63 - z as i32, m << z)
    } else {
        (e - F::BIAS, (m | 1 << (F::P - 1)) << (64 - F::P))
    }
}

/// Rounds m / 2^63 * 2^e, where bit 63 of m is set and bit 0 is sticky.
#[inline(always)]
fn round<F: Format>(sign: u64, e: i32, m: u64) -> u64 {
    if e > F::BIAS {
        return sign | F::INF;
    }
    let min = 1 - F::BIAS;
    let base = 64 - F::P;
    let (shift, exp) = if e < min {
        let d = (min - e) as u32;
        if d > F::P {
            return sign; // below half of the smallest subnormal
        }
        (base + d, 0)
    } else {
        (base, ((e - min) as u64) << (F::P - 1))
    };
    let (q, rem) = if shift == 64 { (0, m) } else { (m >> shift, m << (64 - shift)) };
    const HALF: u64 = 1 << 63;
    let up = rem > HALF || (rem == HALF && q & 1 == 1);
    // The implicit bit and any rounding carry add into the exponent.
    sign | (exp + q + up as u64)
}

#[inline(always)]
fn shr_sticky(m: u64, n: u32) -> u64 {
    if n == 0 {
        m
    } else if n < 64 {
        m >> n | (m << (64 - n) != 0) as u64
    } else {
        (m != 0) as u64
    }
}

#[inline(always)]
fn add<F: Format>(a: u64, b: u64) -> u64 {
    if is_nan::<F>(a) || is_nan::<F>(b) {
        return F::NAN;
    }
    let (ma, mb) = (a & !F::SIGN, b & !F::SIGN);
    // Order by magnitude.
    let (a, b, ma, mb) = if ma >= mb { (a, b, ma, mb) } else { (b, a, mb, ma) };
    let subtract = (a ^ b) & F::SIGN != 0;
    if ma == F::INF {
        return if subtract && mb == F::INF { F::NAN } else { a };
    }
    if mb == 0 {
        // Covers zeros: -0 + -0 is -0, and 0 + -0 is 0.
        return if ma == 0 && subtract { 0 } else { a };
    }
    if subtract && ma == mb {
        return 0;
    }
    let sign = a & F::SIGN;
    let (ea, xa) = unpack::<F>(ma);
    let (eb, xb) = unpack::<F>(mb);
    let xa = xa >> 1;
    let xb = shr_sticky(xb >> 1, (ea - eb) as u32);
    let m = if subtract { xa - xb } else { xa + xb };
    let z = m.leading_zeros();
    round::<F>(sign, ea + 1 - z as i32, m << z)
}

/// High 64 bits of the product, with a sticky lowest bit.
#[inline(always)]
fn mul_high_sticky(a: u64, b: u64) -> u64 {
    let (a1, a0) = (a >> 32, a & 0xffff_ffff);
    let (b1, b0) = (b >> 32, b & 0xffff_ffff);
    let low = a0 * b0;
    let mid = a1 * b0 + (low >> 32);
    let mid2 = a0 * b1 + (mid & 0xffff_ffff);
    let high = a1 * b1 + (mid >> 32) + (mid2 >> 32);
    let rest = mid2 << 32 | low & 0xffff_ffff;
    high | (rest != 0) as u64
}

#[inline(always)]
fn mul<F: Format>(a: u64, b: u64) -> u64 {
    if is_nan::<F>(a) || is_nan::<F>(b) {
        return F::NAN;
    }
    let sign = (a ^ b) & F::SIGN;
    let (ma, mb) = (a & !F::SIGN, b & !F::SIGN);
    if ma == F::INF || mb == F::INF {
        return if ma == 0 || mb == 0 { F::NAN } else { sign | F::INF };
    }
    if ma == 0 || mb == 0 {
        return sign;
    }
    let (ea, xa) = unpack::<F>(ma);
    let (eb, xb) = unpack::<F>(mb);
    let m = mul_high_sticky(xa, xb);
    let z = m.leading_zeros();
    round::<F>(sign, ea + eb + 1 - z as i32, m << z)
}

/// Divides n * 2^64 by d, for n < d and bit 63 of d set. Schoolbook division with 32-bit digits.
#[inline(always)]
fn div_wide(n: u64, d: u64) -> (u64, u64) {
    // The bit is always set already. Setting it lets the compiler drop the zero check.
    let (d1, d0) = (d >> 32 | 1 << 31, d & 0xffff_ffff);
    #[inline(always)]
    fn digit(n: u64, d: u64, d1: u64, d0: u64) -> (u64, u64) {
        let mut q = n / d1;
        let mut r = n % d1;
        // At most two corrections.
        if q >> 32 != 0 || q * d0 > r << 32 {
            q -= 1;
            r += d1;
            if r >> 32 == 0 && (q >> 32 != 0 || q * d0 > r << 32) {
                q -= 1;
            }
        }
        (q, (n << 32).wrapping_sub(q.wrapping_mul(d)))
    }
    let (q1, r) = digit(n, d, d1, d0);
    let (q0, r) = digit(r, d, d1, d0);
    (q1 << 32 | q0, r)
}

#[inline(always)]
fn div<F: Format>(a: u64, b: u64) -> u64 {
    if is_nan::<F>(a) || is_nan::<F>(b) {
        return F::NAN;
    }
    let sign = (a ^ b) & F::SIGN;
    let (ma, mb) = (a & !F::SIGN, b & !F::SIGN);
    if ma == F::INF {
        return if mb == F::INF { F::NAN } else { sign | F::INF };
    }
    if mb == 0 {
        return if ma == 0 { F::NAN } else { sign | F::INF };
    }
    if ma == 0 || mb == F::INF {
        return sign;
    }
    let (ea, xa) = unpack::<F>(ma);
    let (eb, xb) = unpack::<F>(mb);
    let (q, r) = div_wide(xa >> 1, xb);
    let m = q | (r != 0) as u64;
    let z = m.leading_zeros();
    round::<F>(sign, ea - eb - z as i32, m << z)
}

#[inline(always)]
fn sqrt<F: Format>(a: u64) -> u64 {
    if a & !F::SIGN == 0 {
        return a;
    }
    if is_nan::<F>(a) || a & F::SIGN != 0 {
        return F::NAN;
    }
    if a == F::INF {
        return a;
    }
    let (e, m) = unpack::<F>(a);
    // Two integer bits, so that the exponent is even.
    let mut x = if e & 1 == 0 { m >> 1 } else { m };
    let n = F::P + 3;
    let (mut q, mut rem) = (0u64, 0u64);
    let mut i = 0;
    while i < n {
        rem = rem << 2 | x >> 62;
        x <<= 2;
        let t = q << 2 | 1;
        q <<= 1;
        if rem >= t {
            rem -= t;
            q |= 1;
        }
        i += 1;
    }
    round::<F>(0, e >> 1, q << (64 - n) | (rem != 0) as u64)
}

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Ceil,
    Floor,
    Trunc,
    Nearest,
}

#[inline(always)]
fn to_integral<F: Format>(a: u64, mode: Mode) -> u64 {
    if is_nan::<F>(a) {
        return F::NAN;
    }
    let sign = a & F::SIGN;
    let mag = a & !F::SIGN;
    let e = (mag >> (F::P - 1)) as i32 - F::BIAS;
    if e >= F::P as i32 - 1 || mag == 0 {
        return a;
    }
    let one = (F::BIAS as u64) << (F::P - 1);
    if e < 0 {
        let up = match mode {
            Mode::Ceil => sign == 0,
            Mode::Floor => sign != 0,
            Mode::Trunc => false,
            // Above one half. One half itself is a tie and goes to zero.
            Mode::Nearest => e == -1 && mag & F::FRAC != 0,
        };
        return sign | if up { one } else { 0 };
    }
    let unit = 1u64 << (F::P as i32 - 1 - e);
    let frac = mag & (unit - 1);
    let base = mag - frac;
    let up = match mode {
        Mode::Ceil => sign == 0 && frac != 0,
        Mode::Floor => sign != 0 && frac != 0,
        Mode::Trunc => false,
        Mode::Nearest => {
            let half = unit >> 1;
            // For e == 0 the unit bit is the implicit one, which is odd.
            let odd = e == 0 || base & unit != 0;
            frac > half || (frac == half && odd)
        }
    };
    sign | (base + if up { unit } else { 0 })
}

#[inline(always)]
fn lt<F: Format>(a: u64, b: u64) -> bool {
    if is_nan::<F>(a) || is_nan::<F>(b) || (a | b) & !F::SIGN == 0 {
        return false;
    }
    let (sa, sb) = (a & F::SIGN != 0, b & F::SIGN != 0);
    match (sa, sb) {
        (false, false) => a < b,
        (true, true) => a > b,
        _ => sa,
    }
}

#[inline(always)]
fn eq<F: Format>(a: u64, b: u64) -> bool {
    !is_nan::<F>(a) && !is_nan::<F>(b) && (a == b || (a | b) & !F::SIGN == 0)
}

#[inline(always)]
fn min<F: Format>(a: u64, b: u64) -> u64 {
    if is_nan::<F>(a) || is_nan::<F>(b) {
        F::NAN
    } else if (a | b) & !F::SIGN == 0 {
        a | b
    } else if lt::<F>(a, b) {
        a
    } else {
        b
    }
}

#[inline(always)]
fn max<F: Format>(a: u64, b: u64) -> u64 {
    if is_nan::<F>(a) || is_nan::<F>(b) {
        F::NAN
    } else if (a | b) & !F::SIGN == 0 {
        a & b
    } else if lt::<F>(a, b) {
        b
    } else {
        a
    }
}

#[inline(always)]
fn from_u64<F: Format>(sign: u64, v: u64) -> u64 {
    if v == 0 {
        return 0;
    }
    let z = v.leading_zeros();
    round::<F>(sign, 63 - z as i32, v << z)
}

#[inline(always)]
fn from_i64<F: Format>(v: i64) -> u64 {
    from_u64::<F>(if v < 0 { F::SIGN } else { 0 }, v.unsigned_abs())
}

#[inline(always)]
fn convert<A: Format, B: Format>(a: u64) -> u64 {
    let sign = if a & A::SIGN != 0 { B::SIGN } else { 0 };
    let mag = a & !A::SIGN;
    if is_nan::<A>(a) {
        // Align the payloads at the top. The result is always quiet.
        let payload = (mag & A::FRAC) << (64 - A::P) >> (64 - B::P);
        return sign | B::NAN | payload;
    }
    if mag == A::INF {
        return sign | B::INF;
    }
    if mag == 0 {
        return sign;
    }
    let (e, m) = unpack::<A>(mag);
    round::<B>(sign, e, m)
}

/// Truncates towards zero. Status: 0 exact range, 1 NaN, 2 out of range. The value saturates.
#[inline(always)]
fn to_int<F: Format>(a: u64, bits: u32, signed: bool) -> (u32, u64) {
    if is_nan::<F>(a) {
        return (1, 0);
    }
    let neg = a & F::SIGN != 0;
    let mag = a & !F::SIGN;
    let e = (mag >> (F::P - 1)) as i32 - F::BIAS;
    if e < 0 {
        return (0, 0);
    }
    let all = u64::MAX >> (64 - bits);
    let limit = match (signed, neg) {
        (true, true) => 1 << (bits - 1),
        (true, false) => all >> 1,
        (false, true) => 0,
        (false, false) => all,
    };
    // Above 2^64 the integer part does not fit, and infinity ends up here too.
    let int = if e > 63 { None } else { Some(((mag & F::FRAC | 1 << (F::P - 1)) << (64 - F::P)) >> (63 - e)) };
    let (status, v) = match int {
        Some(i) if i <= limit => (0, i),
        _ => (2, limit),
    };
    (status, if neg { v.wrapping_neg() & all } else { v })
}

macro_rules! export {
    ($($f:ident $t:ty { $($name:ident($($p:ident),*) = $e:expr;)* })*) => { $($(
        #[no_mangle]
        pub extern "C" fn $name($($p: $t),*) -> $t { $(let $p = $p as u64;)* $e as $t }
    )*)* };
}
macro_rules! export_as {
    ($($name:ident($p:ident: $t:ty) -> $r:ty = $e:expr;)*) => { $(
        #[no_mangle]
        pub extern "C" fn $name($p: $t) -> $r { $e as $r }
    )* };
}
macro_rules! export_cmp {
    ($($name:ident($t:ty) = $e:expr;)*) => { $(
        #[no_mangle]
        pub extern "C" fn $name(a: $t, b: $t) -> u32 { let f: fn(u64, u64) -> bool = $e; f(a as u64, b as u64) as u32 }
    )* };
}

export! {
    S u32 {
        f32_add(a, b) = add::<S>(a, b);
        f32_sub(a, b) = add::<S>(a, b ^ S::SIGN);
        f32_mul(a, b) = mul::<S>(a, b);
        f32_div(a, b) = div::<S>(a, b);
        f32_min(a, b) = min::<S>(a, b);
        f32_max(a, b) = max::<S>(a, b);
        f32_sqrt(a) = sqrt::<S>(a);
        f32_ceil(a) = to_integral::<S>(a, Mode::Ceil);
        f32_floor(a) = to_integral::<S>(a, Mode::Floor);
        f32_trunc(a) = to_integral::<S>(a, Mode::Trunc);
        f32_nearest(a) = to_integral::<S>(a, Mode::Nearest);
    }
    D u64 {
        f64_add(a, b) = add::<D>(a, b);
        f64_sub(a, b) = add::<D>(a, b ^ D::SIGN);
        f64_mul(a, b) = mul::<D>(a, b);
        f64_div(a, b) = div::<D>(a, b);
        f64_min(a, b) = min::<D>(a, b);
        f64_max(a, b) = max::<D>(a, b);
        f64_sqrt(a) = sqrt::<D>(a);
        f64_ceil(a) = to_integral::<D>(a, Mode::Ceil);
        f64_floor(a) = to_integral::<D>(a, Mode::Floor);
        f64_trunc(a) = to_integral::<D>(a, Mode::Trunc);
        f64_nearest(a) = to_integral::<D>(a, Mode::Nearest);
    }
}

export_cmp! {
    f32_eq(u32) = eq::<S>;
    f32_ne(u32) = |a, b| !eq::<S>(a, b);
    f32_lt(u32) = lt::<S>;
    f32_gt(u32) = |a, b| lt::<S>(b, a);
    f32_le(u32) = |a, b| lt::<S>(a, b) || eq::<S>(a, b);
    f32_ge(u32) = |a, b| lt::<S>(b, a) || eq::<S>(a, b);
    f64_eq(u64) = eq::<D>;
    f64_ne(u64) = |a, b| !eq::<D>(a, b);
    f64_lt(u64) = lt::<D>;
    f64_gt(u64) = |a, b| lt::<D>(b, a);
    f64_le(u64) = |a, b| lt::<D>(a, b) || eq::<D>(a, b);
    f64_ge(u64) = |a, b| lt::<D>(b, a) || eq::<D>(a, b);
}

export_as! {
    f32_from_i32_s(v: i32) -> u32 = from_i64::<S>(v as i64);
    f32_from_i32_u(v: u32) -> u32 = from_u64::<S>(0, v as u64);
    f32_from_i64_s(v: i64) -> u32 = from_i64::<S>(v);
    f32_from_i64_u(v: u64) -> u32 = from_u64::<S>(0, v);
    f64_from_i32_s(v: i32) -> u64 = from_i64::<D>(v as i64);
    f64_from_i32_u(v: u32) -> u64 = from_u64::<D>(0, v as u64);
    f64_from_i64_s(v: i64) -> u64 = from_i64::<D>(v);
    f64_from_i64_u(v: u64) -> u64 = from_u64::<D>(0, v);
    f64_to_f32(a: u64) -> u32 = convert::<D, S>(a);
    f32_to_f64(a: u32) -> u64 = convert::<S, D>(a as u64);
    f32_chk_i32_s(a: u32) -> u32 = to_int::<S>(a as u64, 32, true).0;
    f32_chk_i32_u(a: u32) -> u32 = to_int::<S>(a as u64, 32, false).0;
    f32_chk_i64_s(a: u32) -> u32 = to_int::<S>(a as u64, 64, true).0;
    f32_chk_i64_u(a: u32) -> u32 = to_int::<S>(a as u64, 64, false).0;
    f64_chk_i32_s(a: u64) -> u32 = to_int::<D>(a, 32, true).0;
    f64_chk_i32_u(a: u64) -> u32 = to_int::<D>(a, 32, false).0;
    f64_chk_i64_s(a: u64) -> u32 = to_int::<D>(a, 64, true).0;
    f64_chk_i64_u(a: u64) -> u32 = to_int::<D>(a, 64, false).0;
    f32_sat_i32_s(a: u32) -> u32 = to_int::<S>(a as u64, 32, true).1;
    f32_sat_i32_u(a: u32) -> u32 = to_int::<S>(a as u64, 32, false).1;
    f32_sat_i64_s(a: u32) -> u64 = to_int::<S>(a as u64, 64, true).1;
    f32_sat_i64_u(a: u32) -> u64 = to_int::<S>(a as u64, 64, false).1;
    f64_sat_i32_s(a: u64) -> u32 = to_int::<D>(a, 32, true).1;
    f64_sat_i32_u(a: u64) -> u32 = to_int::<D>(a, 32, false).1;
    f64_sat_i64_s(a: u64) -> u64 = to_int::<D>(a, 64, true).1;
    f64_sat_i64_u(a: u64) -> u64 = to_int::<D>(a, 64, false).1;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bit patterns that hit special values, boundaries, halfway cases and random inputs.
    fn inputs<const N: usize>(bits: u32, frac: u32) -> Vec<u64> {
        let mask = u64::MAX >> (64 - bits);
        let mut v = vec![];
        let exp_max = mask >> 1 >> frac;
        for e in [0, 1, 2, exp_max / 2 - 1, exp_max / 2, exp_max / 2 + 1, exp_max / 2 + frac as u64, exp_max / 2 + 31, exp_max / 2 + 32, exp_max / 2 + 63, exp_max / 2 + 64, exp_max - 1, exp_max] {
            for f in [0, 1, 2, 3, (1 << frac) - 1, 1 << (frac - 1), (1 << (frac - 1)) + 1, (1 << (frac - 1)) - 1] {
                let x = e << frac | f;
                v.push(x);
                v.push(x | 1 << (bits - 1));
            }
        }
        let mut x = 0x2545_f491_4f6c_dd1du64;
        while v.len() < N {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v.push(x & mask);
            // Exponents near one, where operands interact.
            let e = exp_max / 2 + (x >> 58) % 40;
            v.push((x & ((1 << frac) - 1)) | e.wrapping_sub(20) << frac | (x >> 57 & 1) << (bits - 1));
        }
        v
    }

    fn c32(f: f32) -> u32 {
        // On the bits: the compiler may assume that the sign of a NaN does not matter.
        let b = std::hint::black_box(f.to_bits());
        if b & 0x7fff_ffff > 0x7f80_0000 { 0x7fc0_0000 } else { b }
    }
    fn c64(f: f64) -> u64 {
        let b = std::hint::black_box(f.to_bits());
        if b & !(1 << 63) > 0x7ff << 52 { 0x7ff8_0000_0000_0000 } else { b }
    }

    macro_rules! check {
        ($ty:ident $int:ident $c:ident $inputs:expr, $p:ident) => {{
            let v = $inputs;
            for (i, &a) in v.iter().enumerate() {
                let a = a as $int;
                let x = $ty::from_bits(a);
                macro_rules! un { ($f:ident, $e:expr) => { assert_eq!($p::$f(a), $c($e), "{} {a:x}", stringify!($f)) } }
                un!(sqrt, x.sqrt());
                un!(ceil, x.ceil());
                un!(floor, x.floor());
                un!(trunc, x.trunc());
                un!(nearest, x.round_ties_even());
                macro_rules! int { ($s:ident, $k:ident, $t:ident, $u:ident, $lo:expr, $hi:expr) => {
                    assert_eq!($p::$s(a), (x as $t) as $u, "{} {a:x}", stringify!($s));
                    let t = x.trunc() as f64;
                    let want = if x.is_nan() { 1 } else if t >= $lo && t < $hi { 0 } else { 2 };
                    assert_eq!($p::$k(a), want, "{} {a:x}", stringify!($k));
                } }
                int!(sat_i32_s, chk_i32_s, i32, u32, -2147483648.0, 2147483648.0);
                int!(sat_i32_u, chk_i32_u, u32, u32, 0.0, 4294967296.0);
                int!(sat_i64_s, chk_i64_s, i64, u64, -9223372036854775808.0, 9223372036854775808.0);
                int!(sat_i64_u, chk_i64_u, u64, u64, 0.0, 18446744073709551616.0);
                // Every special value against every other, then a sliding window.
                let others = if i < 208 { 0..208 } else { i - 40..i };
                for &b in &v[others] {
                    let b = b as $int;
                    let y = $ty::from_bits(b);
                    macro_rules! bi { ($f:ident, $e:expr) => { assert_eq!($p::$f(a, b), $c($e), "{} {a:x} {b:x}", stringify!($f)) } }
                    bi!(add, x + y);
                    bi!(sub, x - y);
                    bi!(mul, x * y);
                    bi!(div, x / y);
                    macro_rules! cmp { ($f:ident, $e:expr) => { assert_eq!($p::$f(a, b), $e as u32, "{} {a:x} {b:x}", stringify!($f)) } }
                    cmp!(eq, x == y);
                    cmp!(ne, x != y);
                    cmp!(lt, x < y);
                    cmp!(gt, x > y);
                    cmp!(le, x <= y);
                    cmp!(ge, x >= y);
                }
            }
        }};
    }

    mod s {
        pub use crate::{f32_add as add, f32_ceil as ceil, f32_div as div, f32_eq as eq, f32_floor as floor, f32_ge as ge, f32_gt as gt, f32_le as le, f32_lt as lt, f32_mul as mul, f32_ne as ne, f32_nearest as nearest, f32_sqrt as sqrt, f32_sub as sub, f32_trunc as trunc};
        pub use crate::{f32_chk_i32_s as chk_i32_s, f32_chk_i32_u as chk_i32_u, f32_chk_i64_s as chk_i64_s, f32_chk_i64_u as chk_i64_u, f32_sat_i32_s as sat_i32_s, f32_sat_i32_u as sat_i32_u, f32_sat_i64_s as sat_i64_s, f32_sat_i64_u as sat_i64_u};
    }
    mod d {
        pub use crate::{f64_add as add, f64_ceil as ceil, f64_div as div, f64_eq as eq, f64_floor as floor, f64_ge as ge, f64_gt as gt, f64_le as le, f64_lt as lt, f64_mul as mul, f64_ne as ne, f64_nearest as nearest, f64_sqrt as sqrt, f64_sub as sub, f64_trunc as trunc};
        pub use crate::{f64_chk_i32_s as chk_i32_s, f64_chk_i32_u as chk_i32_u, f64_chk_i64_s as chk_i64_s, f64_chk_i64_u as chk_i64_u, f64_sat_i32_s as sat_i32_s, f64_sat_i32_u as sat_i32_u, f64_sat_i64_s as sat_i64_s, f64_sat_i64_u as sat_i64_u};
    }

    #[test]
    fn f32_matches_hardware() {
        check!(f32 u32 c32 inputs::<200_000>(32, 23), s);
    }

    #[test]
    fn f64_matches_hardware() {
        check!(f64 u64 c64 inputs::<200_000>(64, 52), d);
    }

    // The hardware keeps NaN payloads, which is what cosmwasm-vm exposes.
    fn hw_demote(a: u64) -> u32 {
        std::hint::black_box(std::hint::black_box(f64::from_bits(a)) as f32).to_bits()
    }
    fn hw_promote(a: u32) -> u64 {
        std::hint::black_box(std::hint::black_box(f32::from_bits(a)) as f64).to_bits()
    }

    #[test]
    fn conversions_match_hardware() {
        for a in inputs::<500_000>(64, 52) {
            assert_eq!(f64_to_f32(a), hw_demote(a), "{a:x}");
            // Around the f32 range, including its subnormals.
            let near = a & !(0x7ff << 52) | (1023 - 160 + (a >> 52) % 320) << 52;
            assert_eq!(f64_to_f32(near), hw_demote(near), "{near:x}");
            for v in [a, a >> (a & 63)] {
                assert_eq!(f32_from_i64_s(v as i64), (v as i64 as f32).to_bits());
                assert_eq!(f32_from_i64_u(v), (v as f32).to_bits());
                assert_eq!(f64_from_i64_s(v as i64), (v as i64 as f64).to_bits());
                assert_eq!(f64_from_i64_u(v), (v as f64).to_bits());
                assert_eq!(f32_from_i32_s(v as i32), (v as i32 as f32).to_bits());
                assert_eq!(f32_from_i32_u(v as u32), (v as u32 as f32).to_bits());
                assert_eq!(f64_from_i32_s(v as i32), (v as i32 as f64).to_bits());
                assert_eq!(f64_from_i32_u(v as u32), (v as u32 as f64).to_bits());
            }
        }
        for a in inputs::<500_000>(32, 23) {
            assert_eq!(f32_to_f64(a as u32), hw_promote(a as u32), "{a:x}");
        }
    }

    #[test]
    fn min_max_follow_wasm() {
        let (nz, z) = (f64::to_bits(-0.0), 0);
        assert_eq!((f64_min(z, nz), f64_min(nz, z), f64_max(z, nz), f64_max(nz, z)), (nz, nz, z, z));
        for w in inputs::<200_000>(64, 52).windows(2) {
            let (x, y) = (f64::from_bits(w[0]), f64::from_bits(w[1]));
            if x.is_nan() || y.is_nan() {
                assert_eq!(f64_min(w[0], w[1]), D::NAN);
                assert_eq!(f64_max(w[0], w[1]), D::NAN);
            } else if x != y {
                assert_eq!(f64_min(w[0], w[1]), x.min(y).to_bits());
                assert_eq!(f64_max(w[0], w[1]), x.max(y).to_bits());
            }
        }
    }
}
