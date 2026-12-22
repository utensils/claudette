//! Shared serde helpers for MCP tool argument deserialization.
//!
//! Models and lazy MCP tool bridges vary in how they serialize optional fields
//! and arrays of structured objects:
//! - Models frequently emit explicit JSON `null` for optional string/array
//!   fields (`#[serde(default)]` alone handles omitted keys, not `null`).
//! - Some lazy MCP bridges coerce objects inside arrays to `null` when
//!   forwarding untyped `Arguments` maps, while flat string arguments pass
//!   through cleanly. Accepting a JSON-encoded array string alongside a native
//!   JSON array gives those callers a reliable recovery path without changing
//!   strict JSON Schemas.

use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer};
use serde_json::Value;

/// Deserialize `null` as `T::default()`. Pair with `#[serde(default)]` so both
/// omitted keys and explicit `null` values resolve to the default.
pub(crate) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Deserialize either a JSON array of `T` or a JSON-encoded string containing
/// that array.
pub(crate) fn vec_or_json_string<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    parse_vec_value(value).map_err(serde::de::Error::custom)
}

/// Like [`vec_or_json_string`], also treating explicit `null` as an empty
/// vector. Pair with `#[serde(default)]` for optional array-of-objects fields.
pub(crate) fn null_or_vec_or_json_string<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(Vec::new());
    }
    parse_vec_value(value).map_err(serde::de::Error::custom)
}

/// Like [`vec_or_json_string`] for `Option<Vec<T>>`: `null` yields `None`,
/// while an array or JSON-encoded array string yields `Some(vec)`.
pub(crate) fn option_vec_or_json_string<'de, D, T>(
    deserializer: D,
) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    parse_vec_value(value)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

fn parse_vec_value<T: DeserializeOwned>(value: Value) -> Result<Vec<T>, String> {
    match value {
        Value::Array(_) => serde_json::from_value(value).map_err(|e| e.to_string()),
        Value::String(text) => serde_json::from_str::<Vec<T>>(&text)
            .map_err(|e| format!("invalid JSON array string: {e}")),
        other => Err(format!(
            "invalid type: {}, expected a sequence or JSON-encoded array string",
            json_type_name(&other)
        )),
    }
}

fn json_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "sequence",
        Value::Object(_) => "map",
    }
}

/// Whether `args[field]` is a JSON array containing at least one `null`
/// element — the signature of a lazy MCP bridge coercing objects in an array
/// to `null`.
pub(crate) fn has_null_array_element(args: &Value, field: &str) -> bool {
    args.get(field)
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(Value::is_null))
}

/// Actionable hint appended to an argument parse error when `args[field]`
/// arrived with `null` array elements.
pub(crate) fn null_array_element_hint(field: &str) -> String {
    format!(
        " (hint: if your MCP tool bridge dropped objects inside `{field}`, \
         retry with `{field}` serialized as a JSON string)"
    )
}
