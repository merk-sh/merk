//! Fixed-point arithmetic (spec §2).
//!
//! Every `a × b ÷ c` uses a 256-bit intermediate and truncates toward zero.

use ruint::aliases::U256;

/// `a × b ÷ c` with a 256-bit intermediate, truncated toward zero.
///
/// Returns `None` if `c == 0` or the result does not fit in `u128`.
pub fn mul_div(a: u128, b: u128, c: u128) -> Option<u128> {
    if c == 0 {
        return None;
    }
    let r = U256::from(a) * U256::from(b) / U256::from(c);
    u128::try_from(r).ok()
}

/// Signed `a × b ÷ c` (with `b, c` unsigned), truncated toward zero.
pub fn mul_div_signed(a: i128, b: u128, c: u128) -> Option<i128> {
    let mag = mul_div(a.unsigned_abs(), b, c)?;
    let mag = i128::try_from(mag).ok()?;
    Some(if a < 0 { -mag } else { mag })
}

/// USD value of `amount` (18 dp) at `price` (USD per whole token, 18 dp).
pub fn value(amount: u128, price: u128) -> Option<u128> {
    mul_div(amount, price, crate::SCALE)
}

/// Normalize a raw token amount with `decimals` to 18 decimal places.
///
/// Returns `None` on overflow.
pub fn normalize(raw: U256, decimals: u8) -> Option<u128> {
    let n = if decimals <= 18 {
        raw.checked_mul(U256::from(10u8).pow(U256::from(18 - decimals)))?
    } else {
        raw / U256::from(10u8).pow(U256::from(decimals - 18))
    };
    u128::try_from(n).ok()
}

/// Saturating conversion of a non-negative `i128` to `u128` (negatives → 0).
pub fn to_unsigned(x: i128) -> u128 {
    if x < 0 {
        0
    } else {
        x as u128
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mul_div_uses_wide_intermediate() {
        // 1e30 × 1e30 overflows u128, but the quotient fits.
        let big = 10u128.pow(30);
        assert_eq!(mul_div(big, big, big), Some(big));
    }

    #[test]
    fn mul_div_truncates() {
        assert_eq!(mul_div(10, 1, 3), Some(3));
        assert_eq!(mul_div_signed(-10, 1, 3), Some(-3));
        assert_eq!(mul_div(1, 1, 0), None);
    }

    #[test]
    fn normalize_decimals() {
        assert_eq!(normalize(U256::from(1_000_000u64), 6), Some(crate::SCALE));
        assert_eq!(normalize(U256::from(crate::SCALE), 18), Some(crate::SCALE));
        assert_eq!(
            normalize(U256::from(10u128.pow(24)), 24),
            Some(crate::SCALE)
        );
    }

    #[test]
    fn value_of_amount() {
        // 2 tokens at $3.50 = $7
        let two = 2 * crate::SCALE;
        let price = 3_500_000_000_000_000_000u128;
        assert_eq!(value(two, price), Some(7 * crate::SCALE));
    }
}
