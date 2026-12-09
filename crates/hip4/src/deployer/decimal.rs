//! Decimal strings in the form the exchange accepts.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::deployer::Error;

/// An unsigned decimal with no sign, no exponent and no trailing zeros.
///
/// The exchange is strict about the rendering, and the signature covers it, so a value that
/// merely parses to the right number is not necessarily accepted. This newtype has a
/// validating constructor and no other way in, which is the point: in the TypeScript SDK the
/// same rule is a function every caller has to remember to call.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimal(String);

impl Decimal {
    /// Zero.
    #[must_use]
    pub fn zero() -> Self {
        Self("0".to_owned())
    }

    /// One.
    #[must_use]
    pub fn one() -> Self {
        Self("1".to_owned())
    }

    /// Parses and canonicalises a decimal, rejecting anything outside `[low, high]`.
    ///
    /// `what` names the field in any error message.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Decimal`] if the input is not a plain unsigned decimal, and
    /// [`Error::DecimalRange`] if it is out of range.
    pub fn bounded(value: &str, low: f64, high: f64, what: &'static str) -> Result<Self, Error> {
        let canonical = canonicalise(value).ok_or(Error::Decimal {
            what,
            value: value.to_owned(),
        })?;
        // The canonical form has no exponent and no sign, so this parse cannot be surprising.
        let magnitude: f64 = canonical.parse().map_err(|_| Error::Decimal {
            what,
            value: value.to_owned(),
        })?;
        if magnitude < low || magnitude > high {
            return Err(Error::DecimalRange {
                what,
                value: value.to_owned(),
                low,
                high,
            });
        }
        Ok(Self(canonical))
    }

    /// The canonical string, exactly as it reaches the wire.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Display for Decimal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Decimal {
    /// Accepts only the canonical form, so a value read back re-serialises to the same
    /// bytes it was stored as.
    ///
    /// This is stricter than [`Decimal::bounded`] in one way and weaker in another. It
    /// refuses anything that would be rewritten on the way out — `"1.50"` canonicalises to
    /// `"1.5"`, and silently accepting it would change the hash of a signed action. But a
    /// bare `Decimal` carries no range, so it cannot check one: a settlement fraction of
    /// `"5"` parses here and is caught by [`OutcomeDeploy::revalidate`](crate::deployer::OutcomeDeploy::revalidate).
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        match canonicalise(&raw) {
            Some(canonical) if canonical == raw => Ok(Self(canonical)),
            Some(canonical) => Err(serde::de::Error::custom(format!(
                "decimal {raw:?} is not canonical; it would be written as {canonical:?}"
            ))),
            None => Err(serde::de::Error::custom(format!(
                "{raw:?} is not a plain unsigned decimal"
            ))),
        }
    }
}

/// Validates `^(?:0|[1-9]\d*)(?:\.\d+)?$` and strips trailing fractional zeros.
///
/// Hand-rolled rather than pulling in `regex`: this crate is small enough that the
/// dependency would outweigh the twenty lines, and the rules are worth reading literally.
fn canonicalise(value: &str) -> Option<String> {
    let (whole, fraction) = match value.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (value, None),
    };

    // No sign, no exponent, no empty integer part, no leading zeros beyond a bare "0".
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if whole.len() > 1 && whole.starts_with('0') {
        return None;
    }

    let Some(fraction) = fraction else {
        return Some(whole.to_owned());
    };
    // A trailing dot with no digits is not a decimal.
    if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    let trimmed = fraction.trim_end_matches('0');
    if trimmed.is_empty() {
        Some(whole.to_owned())
    } else {
        Some(format!("{whole}.{trimmed}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(value: &str) -> String {
        Decimal::bounded(value, 0.0, 10.0, "test").unwrap().0
    }

    #[test]
    fn trailing_zeros_are_stripped() {
        assert_eq!(ok("1.50"), "1.5");
        assert_eq!(ok("2.000"), "2");
        assert_eq!(ok("0.10"), "0.1");
        assert_eq!(ok("1"), "1");
        assert_eq!(ok("0"), "0");
        assert_eq!(ok("0.0001"), "0.0001");
    }

    #[test]
    fn settled_outcome_echoes_compare_equal_to_what_was_submitted() {
        let settle = |v| crate::deployer::settle_fraction(v).unwrap();
        assert_eq!(settle("1.0"), settle("1"));
        assert_eq!(settle("0.0"), settle("0"));
        assert_eq!(settle("0.250"), settle("0.25"));
        assert_ne!(settle("0.5"), settle("0.25"));
    }

    #[test]
    fn signs_exponents_and_junk_are_refused() {
        for bad in [
            "-1", "+1", "1e3", "1E3", "", ".", ".5", "1.", "01", "00", "1,5", " 1", "1 ", "abc",
            "1.2.3", "0x1", "Infinity", "NaN",
        ] {
            assert!(
                Decimal::bounded(bad, 0.0, 10.0, "test").is_err(),
                "{bad:?} should be refused"
            );
        }
    }

    #[test]
    fn bounds_are_inclusive() {
        assert!(Decimal::bounded("0", 0.0, 1.0, "test").is_ok());
        assert!(Decimal::bounded("1", 0.0, 1.0, "test").is_ok());
        assert!(Decimal::bounded("1.0000001", 0.0, 1.0, "test").is_err());
        assert!(Decimal::bounded("11", 0.0, 10.0, "test").is_err());
    }
}
