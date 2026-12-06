//! The one error type of this crate, and how it echoes caller input.

/// The most characters of caller input an [`Error`] carries back, counted after escaping.
pub const MAX_ECHO_CHARS: usize = 200;

/// Caller text made safe to show or log: control characters (and the other characters
/// `char::escape_debug` escapes, such as U+2028) written as their Rust escapes (`\n`,
/// `\0`, `\u{7f}`), then cut to `max_chars` characters with the cut marked by `…` and the
/// text's full length in bytes. An escape is never split.
///
/// Backslashes and quotes are left as they are, so the result has nothing left to escape:
/// echoing a result that was not cut again, under the same or a larger limit, changes
/// nothing. The cost is that an echoed control character and the same escape typed as text
/// read the same: a newline and a typed `\n` both come back as `\n`.
///
/// ```
/// use outcome_hip4::actions::echo;
///
/// assert_eq!(echo("0.5\n[ERROR] forged\0", 50), r"0.5\n[ERROR] forged\0");
/// assert_eq!(echo(&"9".repeat(1000), 3), "999… (1000 bytes in all)");
/// ```
#[must_use]
pub fn echo(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut chars = 0usize;
    for c in text.chars() {
        let escape = c.escape_debug();
        let escaped = escape.len() > 1 && !matches!(c, '\\' | '"' | '\'');
        let width = if escaped { escape.len() } else { 1 };
        if chars.saturating_add(width) > max_chars {
            return format!("{out}… ({} bytes in all)", text.len());
        }
        chars += width;
        if escaped {
            out.extend(escape);
        } else {
            out.push(c);
        }
    }
    out
}

/// [`echo`] at the limit every [`Error`] uses.
pub(crate) fn echoed(text: &str) -> String {
    echo(text, MAX_ECHO_CHARS)
}

/// Everything that can go wrong while building or reading a trading action.
///
/// Values the caller passed in are carried back as text so the app can show what was
/// refused, passed through [`echo`] when the error is built: control characters escaped,
/// cut to [`MAX_ECHO_CHARS`] characters. No variant ever carries key material: this crate
/// never sees a key.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A decimal string is not in the form required where it was given: a plain unsigned
    /// decimal for price text and transfer amounts, the canonical wire form for wire prices
    /// and sizes.
    #[error("{what} is not a valid decimal: \"{value}\"")]
    Decimal {
        /// What the decimal was meant to be (`"price"`, `"size"`, `"outcome price"`,
        /// `"amount"`).
        what: &'static str,
        /// The text as given, through [`echo`].
        value: String,
    },
    /// A canonical decimal that cannot be an order price.
    #[error("price \"{value}\" refused: {reason}")]
    Price {
        /// The price as given, through [`echo`].
        value: String,
        /// Why it was refused.
        reason: &'static str,
    },
    /// An asset id outside the HIP-4 outcome range.
    #[error("asset id {0} is not a HIP-4 outcome asset")]
    AssetId(u64),
    /// An outcome side index other than 0 or 1.
    #[error("outcome side index {0} is not 0 or 1")]
    SideIndex(u8),
    /// A sub-builder list the exchange would refuse.
    #[error("invalid sub-builders: {0}")]
    SubBuilders(String),
    /// An address that is not `0x` followed by 40 hex digits, or not in the required case.
    #[error("invalid address: \"{0}\"")]
    Address(String),
    /// A client order id that is not `0x` followed by 32 lowercase hex digits.
    #[error("invalid client order id: \"{0}\"")]
    Cloid(String),
    /// A builder fee rate the exchange would refuse.
    #[error("invalid max fee rate: \"{0}\"")]
    MaxFeeRate(String),
    /// A list that must hold at least one entry was empty.
    #[error("{0} must not be empty")]
    EmptyList(&'static str),
    /// An empty referral code for `setReferrer`.
    #[error("referrer code must not be empty")]
    EmptyReferrerCode,
    /// A zero `HyperEVM` gas budget for `sendToEvmWithData`.
    #[error("gas limit must not be zero")]
    GasLimit,
    /// JSON that does not read as the wire form of a supported action.
    #[error("invalid action JSON: {0}")]
    Json(String),
    /// An action type this crate does not build or read.
    #[error("unsupported action: \"{0}\"")]
    UnsupportedAction(String),
    /// Encoding or hashing failed in the signing layer.
    #[error(transparent)]
    Signing(#[from] outcome_hip::signing::Error),
}

#[cfg(test)]
mod tests {
    use crate::actions::{
        AgentAction, MAX_ECHO_CHARS, WirePrice, WireSize, echo, format_outcome_price,
    };

    fn no_control(text: &str) -> bool {
        !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    }

    #[test]
    fn echo_escapes_control_characters_and_cuts() {
        assert_eq!(
            echo("a\nb\0c\u{7f}d\u{2028}", 50),
            r"a\nb\0c\u{7f}d\u{2028}"
        );
        // Backslashes and quotes are left as they are, so echoing twice changes nothing.
        assert_eq!(echo(r#"a\"b"#, 50), r#"a\"b"#);
        let once = echo("x\ny", 50);
        assert_eq!(echo(&once, 50), once);
        let long = "\n".repeat(10_000);
        let cut = echo(&long, 20);
        assert!(cut.starts_with(&r"\n".repeat(10)), "{cut}");
        assert!(cut.ends_with("… (10000 bytes in all)"), "{cut}");
        assert!(no_control(&cut));
        // An escape is never split by the cut.
        assert!(echo("ab\n", 3).starts_with("ab…"), "{}", echo("ab\n", 3));
    }

    #[test]
    fn errors_bound_the_echoed_input() {
        let big = format!("0.{}", "5".repeat(1 << 20));
        for error in [
            WirePrice::parse(&big).unwrap_err(),
            WireSize::parse(&format!("{big}0")).unwrap_err(),
            format_outcome_price(&format!("{big}x")).unwrap_err(),
        ] {
            let text = error.to_string();
            assert!(text.len() < 2 * MAX_ECHO_CHARS, "{} bytes", text.len());
        }
    }

    #[test]
    fn errors_escape_control_characters_in_the_echoed_input() {
        let errors = [
            WirePrice::parse("0.5\n[ERROR] forged\0").unwrap_err(),
            AgentAction::from_json(
                r#"{"type":"cancel","cancels":[{"a":100014800,"o":1}],"x\n[ERROR] forged\u0000":1}"#,
            )
            .unwrap_err(),
            AgentAction::from_json(r#"{"type":"a\nb\u0000","x":1}"#).unwrap_err(),
        ];
        for error in errors {
            let text = error.to_string();
            assert!(no_control(&text), "{text:?}");
            assert!(no_control(&format!("{error:?}")), "{error:?}");
        }
    }
}
