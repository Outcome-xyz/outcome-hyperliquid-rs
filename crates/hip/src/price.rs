//! Hyperliquid's accepted perp price format.
//!
//! A perp price has at most five significant figures and at most `6 - szDecimals`
//! decimals; an integer price is always accepted, whatever its length.

/// Why a price cannot be formatted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PriceError {
    /// The input is not a plain unsigned decimal such as `"123.45"`.
    #[error("{0:?} is not a plain unsigned decimal")]
    NotDecimal(String),
    /// Perp assets have at most six size decimals.
    #[error("szDecimals {0} exceeds 6")]
    SzDecimals(u8),
    /// The price is zero.
    #[error("price must be positive")]
    NotPositive,
    /// The price is positive but rounds to zero at the allowed precision.
    #[error("price rounds to zero")]
    RoundsToZero,
}

/// Round `exact` half-up to a price the exchange accepts for a perp with `sz_decimals`.
///
/// `exact` is a plain unsigned decimal of any length, and the arithmetic is exact. The
/// result depends on at most the first seven fractional digits, so a longer expansion (of
/// a rational TWAP, for example) may be truncated after the seventh without changing a
/// successful result. Trailing fractional zeros are dropped.
///
/// ```
/// use outcome_hip::price::perp_price;
/// assert_eq!(perp_price("77300.40685", 5).unwrap(), "77300");
/// assert_eq!(perp_price("0.0012345", 0).unwrap(), "0.001235");
/// assert_eq!(perp_price("123456.7", 0).unwrap(), "123457");
/// ```
///
/// # Errors
/// Returns [`PriceError`] for malformed input, `sz_decimals` above 6, zero, or a price that
/// rounds to zero.
pub fn perp_price(exact: &str, sz_decimals: u8) -> Result<String, PriceError> {
    let max_decimals = 6_usize
        .checked_sub(usize::from(sz_decimals))
        .ok_or(PriceError::SzDecimals(sz_decimals))?;
    let (whole, fraction) = parse(exact).ok_or_else(|| PriceError::NotDecimal(exact.into()))?;
    if whole == "0" && fraction.bytes().all(|b| b == b'0') {
        return Err(PriceError::NotPositive);
    }
    let decimals = if whole == "0" {
        5 + fraction.bytes().take_while(|&b| b == b'0').count()
    } else {
        5_usize.saturating_sub(whole.len())
    }
    .min(max_decimals);

    let kept: String = fraction
        .chars()
        .chain(std::iter::repeat('0'))
        .take(decimals)
        .collect();
    let mut digits: Vec<u8> = format!("{whole}{kept}").into_bytes();
    if fraction
        .as_bytes()
        .get(decimals)
        .is_some_and(|&b| b >= b'5')
    {
        increment(&mut digits);
    }
    if digits.iter().all(|&b| b == b'0') {
        return Err(PriceError::RoundsToZero);
    }
    Ok(render(&digits, decimals))
}

/// Splits a plain unsigned decimal into its integer part, without leading zeros, and its
/// fractional digits.
fn parse(value: &str) -> Option<(&str, &str)> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(fraction) || value.ends_with('.') {
        return None;
    }
    let whole = whole.trim_start_matches('0');
    Some((if whole.is_empty() { "0" } else { whole }, fraction))
}

fn increment(digits: &mut Vec<u8>) {
    for digit in digits.iter_mut().rev() {
        if *digit == b'9' {
            *digit = b'0';
        } else {
            *digit += 1;
            return;
        }
    }
    digits.insert(0, b'1');
}

fn render(digits: &[u8], decimals: usize) -> String {
    let split = digits.len() - decimals;
    let whole = std::str::from_utf8(&digits[..split]).unwrap_or_default();
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let fraction = std::str::from_utf8(&digits[split..])
        .unwrap_or_default()
        .trim_end_matches('0');
    if fraction.is_empty() {
        whole.to_owned()
    } else {
        format!("{whole}.{fraction}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_significant_figures_decimal_limits_and_integer_exception() {
        for (value, sz_decimals, expected) in [
            ("77300.40685", 5, "77300"),
            ("77300.499999999999999999999", 5, "77300"),
            ("1234.56", 0, "1234.6"),
            ("133.333333333333333333", 5, "133.3"),
            ("0.0012345", 0, "0.001235"),
            ("0.012345", 1, "0.01235"),
            ("0.999995", 0, "1"),
            ("9999.95", 0, "10000"),
            ("99999.5", 0, "100000"),
            ("123456", 0, "123456"),
            ("123456.7", 0, "123457"),
            ("0.0000005", 0, "0.000001"),
            ("00042.10", 2, "42.1"),
            ("7", 6, "7"),
        ] {
            assert_eq!(perp_price(value, sz_decimals).unwrap(), expected, "{value}");
        }
    }

    #[test]
    fn rejects_bad_input_and_unrepresentable_prices() {
        assert_eq!(perp_price("0.00000049", 0), Err(PriceError::RoundsToZero));
        assert_eq!(perp_price("0.4", 6), Err(PriceError::RoundsToZero));
        assert_eq!(perp_price("1", 7), Err(PriceError::SzDecimals(7)));
        assert_eq!(perp_price("0", 0), Err(PriceError::NotPositive));
        assert_eq!(perp_price("0.000", 0), Err(PriceError::NotPositive));
        for bad in ["", "-1", "+1", "1.", ".5", "1e3", "1.2.3", " 1"] {
            assert_eq!(
                perp_price(bad, 0),
                Err(PriceError::NotDecimal(bad.into())),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn truncation_after_seventh_fractional_digit_never_changes_a_result() {
        for (long, sz_decimals) in [
            ("0.1234564999999", 0),
            ("0.0000014999", 0),
            ("2.718281828459", 0),
            ("1.3333333333", 3),
            ("0.00999995000001", 0),
        ] {
            let (whole, fraction) = long.split_once('.').unwrap();
            let short = format!("{whole}.{}", &fraction[..7]);
            assert_eq!(
                perp_price(long, sz_decimals),
                perp_price(&short, sz_decimals),
                "{long}"
            );
        }
    }
}
