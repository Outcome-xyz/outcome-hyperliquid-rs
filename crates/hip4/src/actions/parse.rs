//! Reading actions from JSON, strictly.
//!
//! The app hands the core an action as JSON text, and the core signs what it reads. Any
//! reading that would quietly change the action (drop a `null`, lowercase an address, trim
//! `"0.50"`, take a struct from an array) means the core signs something other than what
//! the app holds, so every such input is refused instead of normalised.
//!
//! The reading goes in three steps:
//!
//! 1. the `type` alone picks the action (an unknown type is [`Error::UnsupportedAction`]);
//! 2. the whole text is read into that action's raw form: duplicate keys, unknown fields,
//!    missing fields, numbers in the wrong JSON type and trailing data are refused by
//!    `serde_json` ([`Error::Json`]); the raw form then goes through the same checks as the
//!    constructors, which give their own named errors (prices, asset ids, addresses,
//!    client order ids, sub-builders, empty lists, the referrer code);
//! 3. a no-normalising guard: the action written back must be the same JSON value as the
//!    text read, and every string escape in the text must be the one the wire writes.
//!    Key order and whitespace are not compared; a different key order already shows as a
//!    hash mismatch on the app's side.
//!
//! [`AgentAction::from_json`] is the only way in: neither the action types nor the values
//! inside them (`Order`, `Builder`, `OrderType`, `AssetId`, `Cloid`, `Tif`, `WirePrice`,
//! `WireSize`, …) implement `Deserialize`, so no reader can skip step 3. serde's derive
//! would read a struct from a JSON array, and a `Deserialize` impl cannot see escapes; both
//! are only caught here. The raw forms below are private and exist only for `from_json`.
//! `NoActionDeserialize` (doctests only) pins this.

use alloy_primitives::Address;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::actions::account::{AgentSetAbstractionTag, SetReferrerTag};
use crate::actions::cancel::{CancelTag, ModifyTag};
use crate::actions::error::echoed;
use crate::actions::order::{GroupingNa, OrderTag};
use crate::actions::{
    Abstraction, AgentSetAbstraction, AssetId, Builder, Cancel, CancelAction, Cloid, Error,
    ModifyAction, Order, OrderAction, OrderType, SetReferrer, SubBuilder, Tif, WirePrice, WireSize,
};

/// One action an agent key signs, as read from or written to the app's JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AgentAction {
    /// `order`.
    Order(OrderAction),
    /// `cancel`.
    Cancel(CancelAction),
    /// `modify`.
    Modify(ModifyAction),
    /// `setReferrer`.
    SetReferrer(SetReferrer),
    /// `agentSetAbstraction`.
    AgentSetAbstraction(AgentSetAbstraction),
}

impl AgentAction {
    /// Reads an action from its wire JSON, refusing anything that is not exactly that form.
    ///
    /// See the module docs for the steps. Whitespace between tokens is accepted.
    ///
    /// # Errors
    ///
    /// [`Error::UnsupportedAction`] for a `type` this crate does not read; the constructor
    /// errors ([`Error::Decimal`], [`Error::Price`], [`Error::AssetId`], [`Error::Address`],
    /// [`Error::Cloid`], [`Error::SubBuilders`], [`Error::EmptyList`],
    /// [`Error::EmptyReferrerCode`]) for a value they refuse; [`Error::Json`] for anything
    /// else that is not the wire form: not an object, a duplicate, unknown or missing key,
    /// an explicit `null`, a number or boolean in the wrong JSON type, trailing data, a
    /// struct written as an array, or a string escape the wire would not write.
    pub fn from_json(json: &str) -> Result<Self, Error> {
        #[derive(Deserialize)]
        struct Kind {
            #[serde(rename = "type")]
            kind: String,
        }

        let Kind { kind } = read(json)?;
        let action = match kind.as_str() {
            "order" => Self::Order(read::<RawOrderAction>(json)?.try_into()?),
            "cancel" => Self::Cancel(read::<RawCancelAction>(json)?.try_into()?),
            "modify" => Self::Modify(read::<RawModifyAction>(json)?.try_into()?),
            "setReferrer" => Self::SetReferrer(read::<RawSetReferrer>(json)?.try_into()?),
            "agentSetAbstraction" => {
                Self::AgentSetAbstraction(read::<RawAgentSetAbstraction>(json)?.into())
            }
            _ => return Err(Error::UnsupportedAction(echoed(&kind))),
        };
        action.check_not_normalised(json)?;
        Ok(action)
    }

    /// The action's wire JSON: keys in wire order, no whitespace, absent fields left out.
    ///
    /// # Errors
    ///
    /// [`Error::Json`] if `serde_json` fails to write it, which these types do not cause.
    pub fn to_json(&self) -> Result<String, Error> {
        serde_json::to_string(self).map_err(|e| json_error(&e))
    }

    /// Step 3 of [`Self::from_json`]: reading `json` changed nothing.
    fn check_not_normalised(&self, json: &str) -> Result<(), Error> {
        check_escapes(json)?;
        let given: serde_json::Value = read(json)?;
        let written = serde_json::to_value(self).map_err(|e| json_error(&e))?;
        if given == written {
            Ok(())
        } else {
            Err(Error::Json(
                "not in wire form: the action read would be written back differently".to_owned(),
            ))
        }
    }
}

/// The inner action's wire form; no extra tag.
impl Serialize for AgentAction {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Order(action) => action.serialize(serializer),
            Self::Cancel(action) => action.serialize(serializer),
            Self::Modify(action) => action.serialize(serializer),
            Self::SetReferrer(action) => action.serialize(serializer),
            Self::AgentSetAbstraction(action) => action.serialize(serializer),
        }
    }
}

fn json_error(error: &serde_json::Error) -> Error {
    Error::Json(echoed(&error.to_string()))
}

fn read<'a, T: Deserialize<'a>>(json: &'a str) -> Result<T, Error> {
    serde_json::from_str(json).map_err(|e| json_error(&e))
}

/// Every string escape in `json` must be the one the wire writes for that character
/// (`serde_json` and `JSON.stringify` agree): `\"`, `\\`, `\b`, `\f`, `\n`, `\r`, `\t`, and
/// `\u00xx` in lowercase hex only for the other control characters. Anything else, such as
/// a `.` written as a `\u` escape, or `\/`, reads as the same value but is not the wire text.
///
/// `json` has already been read as JSON, so a backslash only occurs inside a string and
/// starts a well-formed escape.
fn check_escapes(json: &str) -> Result<(), Error> {
    let bytes = json.as_bytes();
    let mut at = 0;
    while let Some(offset) = bytes[at..].iter().position(|&b| b == b'\\') {
        let start = at + offset;
        let len = match bytes.get(start + 1) {
            Some(b'"' | b'\\' | b'b' | b'f' | b'n' | b'r' | b't') => 2,
            Some(b'u')
                if json
                    .get(start + 2..start + 6)
                    .is_some_and(is_wire_unicode_escape) =>
            {
                6
            }
            next => {
                let len = if next == Some(&b'u') { 6 } else { 2 };
                let end = (start + len).min(json.len());
                let escape = json.get(start..end).unwrap_or("\\");
                return Err(Error::Json(format!(
                    "string escape {escape:?} is not how the wire writes that character"
                )));
            }
        };
        at = start + len;
    }
    Ok(())
}

/// Whether the four hex digits of a `\u` escape are how the wire writes a character: a
/// control character without a short escape, in lowercase hex.
fn is_wire_unicode_escape(hex: &str) -> bool {
    let Ok(code) = u8::from_str_radix(hex.get(2..).unwrap_or_default(), 16) else {
        return false;
    };
    code < 0x20 && !matches!(code, 0x08 | 0x09 | 0x0a | 0x0c | 0x0d) && hex == format!("{code:04x}")
}

/// A field that may be left out but, when present, may not be `null`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// An address as it must appear in wire JSON: `0x` and 40 lowercase hex digits.
fn wire_address(text: &str) -> Result<Address, Error> {
    let lower = text.strip_prefix("0x").is_some_and(|hex| {
        hex.len() == 40 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    if !lower {
        return Err(Error::Address(echoed(text)));
    }
    text.parse().map_err(|_| Error::Address(echoed(text)))
}

// Raw forms: the JSON shape with the values not yet checked. Each converts through the
// same checks as the constructors, so a value read from JSON obeys the same rules.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOrder {
    a: u64,
    b: bool,
    p: String,
    s: String,
    r: bool,
    t: RawOrderType,
    #[serde(default, deserialize_with = "present")]
    c: Option<String>,
}

impl TryFrom<RawOrder> for Order {
    type Error = Error;

    fn try_from(raw: RawOrder) -> Result<Self, Error> {
        let order = Self {
            a: AssetId::try_from(raw.a)?,
            b: raw.b,
            p: WirePrice::parse(&raw.p)?,
            s: WireSize::parse(&raw.s)?,
            r: raw.r,
            t: raw.t.into(),
            c: raw.c.as_deref().map(Cloid::parse).transpose()?,
        };
        order.check()?;
        Ok(order)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubBuilder {
    b: String,
    s: u32,
}

impl TryFrom<RawSubBuilder> for SubBuilder {
    type Error = Error;

    fn try_from(raw: RawSubBuilder) -> Result<Self, Error> {
        Self::new(wire_address(&raw.b)?, raw.s)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBuilder {
    b: String,
    f: u32,
    #[serde(default, deserialize_with = "present")]
    s: Option<Vec<RawSubBuilder>>,
}

impl TryFrom<RawBuilder> for Builder {
    type Error = Error;

    fn try_from(raw: RawBuilder) -> Result<Self, Error> {
        let address = wire_address(&raw.b)?;
        let subs = match raw.s {
            None => Vec::new(),
            Some(subs) if subs.is_empty() => {
                return Err(Error::SubBuilders(
                    "an empty sub-builder list is written by leaving `s` out".to_owned(),
                ));
            }
            Some(subs) => subs
                .into_iter()
                .map(SubBuilder::try_from)
                .collect::<Result<_, _>>()?,
        };
        Self::new(address, raw.f, subs)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOrderAction {
    #[serde(rename = "type")]
    _kind: OrderTag,
    orders: Vec<RawOrder>,
    #[serde(rename = "grouping")]
    _grouping: GroupingNa,
    #[serde(default, deserialize_with = "present")]
    builder: Option<RawBuilder>,
}

impl TryFrom<RawOrderAction> for OrderAction {
    type Error = Error;

    fn try_from(raw: RawOrderAction) -> Result<Self, Error> {
        let orders = raw
            .orders
            .into_iter()
            .map(Order::try_from)
            .collect::<Result<_, _>>()?;
        let builder = raw.builder.map(Builder::try_from).transpose()?;
        Self::new(orders, builder)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCancel {
    a: u64,
    o: u64,
}

impl TryFrom<RawCancel> for Cancel {
    type Error = Error;

    fn try_from(raw: RawCancel) -> Result<Self, Error> {
        Ok(Self {
            a: AssetId::try_from(raw.a)?,
            o: raw.o,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCancelAction {
    #[serde(rename = "type")]
    _kind: CancelTag,
    cancels: Vec<RawCancel>,
}

impl TryFrom<RawCancelAction> for CancelAction {
    type Error = Error;

    fn try_from(raw: RawCancelAction) -> Result<Self, Error> {
        let cancels = raw
            .cancels
            .into_iter()
            .map(Cancel::try_from)
            .collect::<Result<_, _>>()?;
        Self::new(cancels)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModifyAction {
    #[serde(rename = "type")]
    _kind: ModifyTag,
    oid: u64,
    order: RawOrder,
    #[serde(default, deserialize_with = "present")]
    a: Option<bool>,
}

impl TryFrom<RawModifyAction> for ModifyAction {
    type Error = Error;

    fn try_from(raw: RawModifyAction) -> Result<Self, Error> {
        let action = Self::new(raw.oid, raw.order.try_into()?)?;
        match raw.a {
            None => Ok(action),
            Some(true) => Ok(action.always_place()),
            Some(false) => Err(Error::Json(
                "not in wire form: `a` is left out when false, never sent as false".to_owned(),
            )),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSetReferrer {
    #[serde(rename = "type")]
    _kind: SetReferrerTag,
    code: String,
}

impl TryFrom<RawSetReferrer> for SetReferrer {
    type Error = Error;

    fn try_from(raw: RawSetReferrer) -> Result<Self, Error> {
        Self::new(&raw.code)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgentSetAbstraction {
    #[serde(rename = "type")]
    _kind: AgentSetAbstractionTag,
    #[serde(deserialize_with = "abstraction")]
    abstraction: Abstraction,
}

impl From<RawAgentSetAbstraction> for AgentSetAbstraction {
    fn from(raw: RawAgentSetAbstraction) -> Self {
        Self::new(raw.abstraction)
    }
}

/// Reads the exact wire text of an enum-like value, nothing else.
fn exact<'de, D: Deserializer<'de>, T: Copy>(
    deserializer: D,
    choices: &[(&'static str, T)],
    expected: &'static str,
) -> Result<T, D::Error> {
    let text = String::deserialize(deserializer)?;
    choices
        .iter()
        .find(|(wire, _)| *wire == text)
        .map(|&(_, value)| value)
        .ok_or_else(|| {
            serde::de::Error::invalid_value(serde::de::Unexpected::Str(&text), &expected)
        })
}

/// Only `"Gtc"`, `"Alo"`, `"Ioc"` or `"FrontendMarket"`, in that case.
fn tif<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Tif, D::Error> {
    exact(
        deserializer,
        &[
            ("Gtc", Tif::Gtc),
            ("Alo", Tif::Alo),
            ("Ioc", Tif::Ioc),
            ("FrontendMarket", Tif::FrontendMarket),
        ],
        "\"Gtc\", \"Alo\", \"Ioc\" or \"FrontendMarket\"",
    )
}

/// Only `"i"`, `"u"` or `"p"`.
fn abstraction<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Abstraction, D::Error> {
    exact(
        deserializer,
        &[
            ("i", Abstraction::Disabled),
            ("u", Abstraction::UnifiedAccount),
            ("p", Abstraction::PortfolioMargin),
        ],
        "\"i\", \"u\" or \"p\"",
    )
}

/// The order's `t`: only `{"limit":{"tif":…}}`, no trigger orders, no other key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOrderType {
    limit: RawLimit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLimit {
    #[serde(deserialize_with = "tif")]
    tif: Tif,
}

impl From<RawOrderType> for OrderType {
    fn from(raw: RawOrderType) -> Self {
        Self::Limit { tif: raw.limit.tif }
    }
}

/// Pins that no action type, nor any value inside one, implements `Deserialize`: the only
/// way to read an action from JSON is [`AgentAction::from_json`], which adds the
/// no-normalising guard. Each block below must fail to compile.
///
/// The control block shows the pattern and every path are sound, so each failure is the
/// missing `Deserialize`:
///
/// ```
/// use outcome_hip4::actions::{
///     Abstraction, AgentAction, AgentSetAbstraction, AssetId, Builder, Cancel, CancelAction,
///     Cloid, ModifyAction, Order, OrderAction, OrderType, SetReferrer, SubBuilder, Tif,
///     WirePrice, WireSize,
/// };
/// let _ = serde_json::from_str::<String>("\"0.5\"").unwrap();
/// assert!(AgentAction::from_json(r#"{"type":"cancel","cancels":[[100014800,1]]}"#).is_err());
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::Order>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::SubBuilder>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::Builder>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::OrderAction>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::Cancel>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::CancelAction>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::ModifyAction>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::SetReferrer>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::AgentSetAbstraction>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::AgentAction>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::OrderType>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::AssetId>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::Cloid>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::Tif>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::Abstraction>("{}");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::WirePrice>("\"0.5\"");
/// ```
///
/// ```compile_fail
/// let _ = serde_json::from_str::<outcome_hip4::actions::WireSize>("\"25\"");
/// ```
#[cfg(doctest)]
pub struct NoActionDeserialize;
