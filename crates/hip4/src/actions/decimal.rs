//! Decimal strings in the exact form the exchange hashes.
//!
//! The exchange refuses an order whose price or size is not a canonical decimal, such as
//! `"0.50"` or `"010"`. The types here only ever hold the canonical form and refuse
//! anything else, so a non-canonical string never reaches a signature.

use std::fmt;

use serde::{Serialize, Serializer};

use crate::actions::Error;
use crate::actions::error::echoed;

/// The most decimals an outcome price may carry on the wire.
pub(crate) const PRICE_DECIMALS: usize = 5;

/// Whether `s` is a canonical wire decimal: `0` or a digit string without a leading
/// zero, then optionally `.` and digits that do not end in `0`. No sign, no exponent,
/// no leading `.`, no surrounding space.
pub(crate) fn is_canonical(s: &str) -> bool {
    let (int, frac) = match s.split_once('.') {
        Some((int, frac)) => (int, Some(frac)),
        None => (s, None),
    };
    let int_ok = int == "0"
        || (int.bytes().all(|b| b.is_ascii_digit())
            && int.bytes().next().is_some_and(|b| b != b'0'));
    let frac_ok = frac.is_none_or(|frac| {
        frac.bytes().all(|b| b.is_ascii_digit()) && frac.bytes().last().is_some_and(|b| b != b'0')
    });
    int_ok && frac_ok
}

/// Whether a canonical decimal is zero. A canonical zero has no fraction, so only `"0"`.
fn is_zero(canonical: &str) -> bool {
    canonical == "0"
}

/// The number of decimals of a canonical decimal.
fn decimals(canonical: &str) -> usize {
    canonical.split_once('.').map_or(0, |(_, frac)| frac.len())
}

/// An order price as it goes on the wire: canonical, above zero, at most five decimals.
///
/// Build one from free-form price text with [`crate::actions::format_outcome_price`] first; this
/// type only accepts what is already in wire form and never rounds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WirePrice(String);

impl WirePrice {
    /// Accepts `s` if it is a canonical wire decimal above zero with at most five decimals.
    ///
    /// # Errors
    ///
    /// [`Error::Decimal`] if `s` is not canonical (a trailing or leading zero, a sign, an
    /// exponent, a leading or trailing `.`, any other character); [`Error::Price`] if it is
    /// zero or has more than five decimals.
    pub fn parse(s: &str) -> Result<Self, Error> {
        if !is_canonical(s) {
            return Err(Error::Decimal {
                what: "price",
                value: echoed(s),
            });
        }
        if is_zero(s) {
            return Err(Error::Price {
                value: echoed(s),
                reason: "a price must be above zero",
            });
        }
        if decimals(s) > PRICE_DECIMALS {
            return Err(Error::Price {
                value: echoed(s),
                reason: "more than 5 decimals",
            });
        }
        Ok(Self(s.to_owned()))
    }

    /// The price text, exactly as it goes on the wire.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An order size as it goes on the wire: canonical and above zero.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WireSize(String);

impl WireSize {
    /// Accepts `s` if it is a canonical wire decimal above zero.
    ///
    /// # Errors
    ///
    /// [`Error::Decimal`] if `s` is not canonical or is zero.
    pub fn parse(s: &str) -> Result<Self, Error> {
        if !is_canonical(s) || is_zero(s) {
            return Err(Error::Decimal {
                what: "size",
                value: echoed(s),
            });
        }
        Ok(Self(s.to_owned()))
    }

    /// The size text, exactly as it goes on the wire.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

macro_rules! string_serde {
    ($ty:ident) => {
        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }
    };
}

string_serde!(WirePrice);
string_serde!(WireSize);

#[cfg(test)]
mod tests {
    use super::{WirePrice, WireSize};
    use crate::actions::Error;

    #[test]
    fn wire_price_rules() {
        for ok in ["0.5", "0.00001", "1", "0.99999", "12345"] {
            assert_eq!(WirePrice::parse(ok).unwrap().as_str(), ok);
        }
        for bad in ["0", "0.123456", "0.000001"] {
            assert!(
                matches!(WirePrice::parse(bad), Err(Error::Price { .. })),
                "{bad}"
            );
        }
        for bad in [
            "0.50", "00.5", ".5", "1e-5", "-0.1", "", "1.", " 1", "+1", "01",
        ] {
            assert!(
                matches!(WirePrice::parse(bad), Err(Error::Decimal { .. })),
                "{bad}"
            );
        }
    }

    #[test]
    fn wire_size_rules() {
        for ok in ["25", "0.5", "0.123456789", "100"] {
            assert_eq!(WireSize::parse(ok).unwrap().as_str(), ok);
        }
        for bad in ["0", "25.0", "", "-1", "0.0", "1e3", ".5", "025", "1."] {
            assert!(
                matches!(WireSize::parse(bad), Err(Error::Decimal { .. })),
                "{bad}"
            );
        }
    }

    /// Written as the JSON string. Not readable on its own: only `AgentAction::from_json`
    /// reads these, behind its no-normalising guard (pinned by doctests in `parse`).
    #[test]
    fn serialize_is_the_string() {
        let price = WirePrice::parse("0.5").unwrap();
        assert_eq!(serde_json::to_string(&price).unwrap(), r#""0.5""#);
        let size = WireSize::parse("25").unwrap();
        assert_eq!(serde_json::to_string(&size).unwrap(), r#""25""#);
    }
}
