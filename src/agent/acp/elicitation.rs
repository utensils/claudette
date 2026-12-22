//! ACP `elicitation/create` form parsing and response encoding.
//!
//! Translates JSON Schema `requestedSchema` forms into Claudette's
//! `AskUserQuestion` card shape:
//! - Honors `requestedSchema.required` so optional fields can be skipped/submitted empty.
//! - Extracts multi-select choices from `items.oneOf` / `items.anyOf` / `items.enum`.
//! - Pairs a choice property with its sibling optional "Other" / free-text
//!   property (e.g. `q0` + `q0_other` or `answer` + `other`) into a single card
//!   question instead of forcing a two-step wizard where the user has to type
//!   filler text.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::agent::{AgentEvent, ControlRequestInner, StreamEvent};

/// Convert an ACP `elicitation/create` form request into an `AskUserQuestion`
/// control request. Returns `Ok(None)` for non-form modes or empty schemas.
pub(crate) fn elicitation_request_to_control_event(
    request_id: String,
    params: &Value,
) -> Result<Option<AgentEvent>, String> {
    if params.get("mode").and_then(Value::as_str) != Some("form") {
        return Ok(None);
    }
    let message = params
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let suppress_message = is_generic_question_form_message(message);
    let schema = params
        .get("requestedSchema")
        .ok_or_else(|| "ACP elicitation form missing requestedSchema.properties".to_string())?;
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Err("ACP elicitation form missing requestedSchema.properties".to_string());
    };

    let required_set: Option<HashSet<&str>> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect());

    let is_required = |key: &str| -> bool {
        match &required_set {
            Some(set) => set.contains(key),
            None => false,
        }
    };

    // Identify optional free-text properties that act as an "Other" companion
    // to a choice property so we collapse them into one question card instead
    // of making the user click through an extra mandatory-looking text step.
    let paired_others = find_paired_other_fields(properties, &is_required);
    let consumed_other_keys: HashSet<&str> = paired_others.values().map(String::as_str).collect();

    let mut questions = Vec::new();
    let mut field_meta = Vec::new();
    let mut visible_idx = 0usize;

    for (key, prop) in properties {
        if consumed_other_keys.contains(key.as_str()) {
            continue;
        }
        let prop_type = prop.get("type").and_then(Value::as_str).unwrap_or("string");
        let title = prop.get("title").and_then(Value::as_str).unwrap_or(key);
        let desc = prop.get("description").and_then(Value::as_str);
        let q_text = if !suppress_message && visible_idx == 0 && !message.is_empty() {
            format!("{message}\n\n{title}")
        } else if let Some(d) = desc {
            format!("{title}\n{d}")
        } else {
            title.to_string()
        };

        let raw_options = extract_schema_options(prop, prop_type);
        let other_key = paired_others.get(key.as_str()).cloned();
        let other_sentinel = other_key
            .as_ref()
            .and_then(|_| find_other_sentinel_value(&raw_options));

        // When paired with a sibling free-text field, strip a redundant
        // literal "Other" button if the card already renders a free-text box
        // directly below the options. Keep it only when no other options exist.
        let display_options: Vec<Value> = if other_sentinel.is_some() && raw_options.len() > 1 {
            raw_options
                .iter()
                .filter(|opt| !is_other_sentinel_option(opt))
                .cloned()
                .collect()
        } else {
            raw_options.clone()
        };

        let required = is_required(key);
        // Per JSON Schema, properties omitted from `required` are optional.
        // If `required` itself was absent on the schema, treat optionless
        // free-text fields as optional so users aren't blocked on blank notes.
        let optional = match &required_set {
            Some(_) => !required,
            None => display_options.is_empty() && prop_type == "string",
        };

        let mut q_obj = serde_json::Map::new();
        q_obj.insert("id".to_string(), Value::String(key.clone()));
        q_obj.insert("header".to_string(), Value::String(title.to_string()));
        q_obj.insert("question".to_string(), Value::String(q_text.clone()));
        q_obj.insert("multiSelect".to_string(), Value::Bool(prop_type == "array"));
        q_obj.insert("options".to_string(), Value::Array(display_options));
        if optional {
            q_obj.insert("optional".to_string(), Value::Bool(true));
        }
        questions.push(Value::Object(q_obj));

        let mut meta = serde_json::Map::new();
        meta.insert("key".to_string(), Value::String(key.clone()));
        meta.insert("question".to_string(), Value::String(q_text));
        meta.insert("type".to_string(), Value::String(prop_type.to_string()));
        meta.insert("required".to_string(), Value::Bool(required));
        meta.insert("optional".to_string(), Value::Bool(optional));
        meta.insert("options".to_string(), Value::Array(raw_options));
        if let Some(ok) = other_key {
            meta.insert("otherKey".to_string(), Value::String(ok));
        }
        if let Some(sentinel) = other_sentinel {
            meta.insert("otherSentinel".to_string(), Value::String(sentinel));
        }
        field_meta.push(Value::Object(meta));
        visible_idx += 1;
    }

    if questions.is_empty() {
        return Ok(None);
    }
    let tool_use_id = format!("acp-elicit-{request_id}");
    let input = json!({
        "acpMethod": "elicitation/create",
        "acpFieldMeta": field_meta,
        "questions": questions,
    });
    Ok(Some(AgentEvent::Stream(StreamEvent::ControlRequest {
        request_id,
        request: ControlRequestInner::CanUseTool {
            tool_name: "AskUserQuestion".to_string(),
            tool_use_id,
            input,
            agent_id: None,
        },
    })))
}

/// Encode user answers into an ACP `elicitation/create` JSON-RPC result payload.
pub(crate) fn build_elicitation_response_payload(
    original_input: &Value,
    answers: &HashMap<String, String>,
) -> Value {
    let mut content = serde_json::Map::new();
    if let Some(fields) = original_input.get("acpFieldMeta").and_then(Value::as_array) {
        for field in fields {
            let Some(key) = field.get("key").and_then(Value::as_str) else {
                continue;
            };
            let Some(q_text) = field.get("question").and_then(Value::as_str) else {
                continue;
            };
            let Some(answer) = answers.get(q_text).or_else(|| answers.get(key)) else {
                continue;
            };
            let optional = field
                .get("optional")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let required = field
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(!optional);
            let trimmed = answer.trim();
            if trimmed.is_empty() && !required {
                continue;
            }

            let prop_type = field
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("string");
            let other_key = field.get("otherKey").and_then(Value::as_str);
            let other_sentinel = field.get("otherSentinel").and_then(Value::as_str);
            let options = field.get("options").and_then(Value::as_array);

            match prop_type {
                "boolean" => {
                    let lower = trimmed.to_ascii_lowercase();
                    content.insert(
                        key.to_string(),
                        Value::Bool(matches!(lower.as_str(), "yes" | "true" | "1")),
                    );
                }
                "array" => {
                    let mut matched_values = Vec::new();
                    let mut custom_parts = Vec::new();
                    for part in answer.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if let Some(mapped) = find_option_value(options, part) {
                            matched_values.push(Value::String(mapped.to_string()));
                        } else if other_key.is_some() {
                            custom_parts.push(part);
                        } else {
                            matched_values.push(Value::String(part.to_string()));
                        }
                    }
                    if !custom_parts.is_empty() {
                        if let Some(sentinel) = other_sentinel {
                            let sentinel_val = Value::String(sentinel.to_string());
                            if !matched_values.contains(&sentinel_val) {
                                matched_values.push(sentinel_val);
                            }
                        }
                        if let Some(ok) = other_key {
                            content.insert(ok.to_string(), Value::String(custom_parts.join(", ")));
                        }
                    }
                    if !matched_values.is_empty() || required {
                        content.insert(key.to_string(), Value::Array(matched_values));
                    }
                }
                _ => {
                    if let Some(mapped) = find_option_value(options, answer) {
                        content.insert(key.to_string(), Value::String(mapped.to_string()));
                    } else if let Some(ok) = other_key {
                        // Custom freeform answer on a paired choice + "Other" field.
                        content.insert(ok.to_string(), Value::String(answer.to_string()));
                        if let Some(sentinel) = other_sentinel {
                            content.insert(key.to_string(), Value::String(sentinel.to_string()));
                        } else if required {
                            content.insert(key.to_string(), Value::String(answer.to_string()));
                        }
                    } else {
                        content.insert(key.to_string(), Value::String(answer.to_string()));
                    }
                }
            }
        }
    }
    json!({
        "acpMethod": "elicitation/create",
        "response": {
            "action": "accept",
            "content": Value::Object(content),
        },
    })
}

fn find_option_value<'a>(options: Option<&'a Vec<Value>>, answer: &str) -> Option<&'a str> {
    let opts = options?;
    opts.iter().find_map(|opt| {
        let label = opt.get("label").and_then(Value::as_str);
        let value = opt.get("value").and_then(Value::as_str);
        if label == Some(answer) {
            return value.or(label);
        }
        if value == Some(answer) {
            return value;
        }
        None
    })
}

fn extract_schema_options(prop: &Value, prop_type: &str) -> Vec<Value> {
    let mut options = Vec::new();
    if prop_type == "boolean" {
        options.push(json!({ "label": "Yes", "description": "true" }));
        options.push(json!({ "label": "No", "description": "false" }));
        return options;
    }

    // For array multi-select schemas, choices live under `items` (`items.oneOf`,
    // `items.anyOf`, `items.enum`), though we also accept top-level choices.
    let choice_source = if prop_type == "array" {
        prop.get("items").unwrap_or(prop)
    } else {
        prop
    };

    if let Some(one_of) = choice_source
        .get("oneOf")
        .or_else(|| choice_source.get("anyOf"))
        .and_then(Value::as_array)
    {
        for choice in one_of {
            if let Some(val) = choice.get("const").and_then(Value::as_str) {
                let label = choice.get("title").and_then(Value::as_str).unwrap_or(val);
                let cdesc = choice
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                options.push(json!({ "label": label, "description": cdesc, "value": val }));
            }
        }
    } else if let Some(enums) = choice_source.get("enum").and_then(Value::as_array) {
        for val in enums.iter().filter_map(Value::as_str) {
            options.push(json!({ "label": val, "description": "" }));
        }
    }

    options
}

fn is_optional_freetext_field(prop: &Value, required: bool) -> bool {
    if required {
        return false;
    }
    let prop_type = prop.get("type").and_then(Value::as_str).unwrap_or("string");
    if prop_type != "string" {
        return false;
    }
    extract_schema_options(prop, prop_type).is_empty()
}

fn is_choice_field(prop: &Value) -> bool {
    let prop_type = prop.get("type").and_then(Value::as_str).unwrap_or("string");
    !extract_schema_options(prop, prop_type).is_empty()
}

fn looks_like_other_suffix(suffix: &str) -> bool {
    matches!(
        suffix.to_ascii_lowercase().as_str(),
        "other"
            | "custom"
            | "text"
            | "freeform"
            | "free_text"
            | "freetext"
            | "note"
            | "notes"
            | "details"
            | "comment"
            | "comments"
            | "input"
            | "answer"
            | "explanation"
            | "elaboration"
    )
}

fn looks_like_other_key_or_title(key: &str, prop: &Value) -> bool {
    let lower_key = key.to_ascii_lowercase();
    if looks_like_other_suffix(&lower_key)
        || lower_key.starts_with("other_")
        || lower_key.starts_with("custom_")
        || lower_key.ends_with("_other")
        || lower_key.ends_with("_custom")
    {
        return true;
    }
    if let Some(title) = prop.get("title").and_then(Value::as_str) {
        let lower_title = title.trim().to_ascii_lowercase();
        if lower_title == "other"
            || lower_title.starts_with("other ")
            || lower_title.starts_with("other:")
            || lower_title.starts_with("other (")
            || lower_title.starts_with("custom ")
            || lower_title.starts_with("or type")
            || lower_title.starts_with("or enter")
            || lower_title.starts_with("if other")
        {
            return true;
        }
    }
    false
}

/// Pair choice fields with sibling optional free-text ("Other") fields.
/// Returns a map `choice_key -> other_key`.
fn find_paired_other_fields(
    properties: &serde_json::Map<String, Value>,
    is_required: &dyn Fn(&str) -> bool,
) -> HashMap<String, String> {
    let mut pairs = HashMap::new();
    let mut claimed_others = HashSet::new();

    // Pass 1: explicit prefix pairing (`<choice_key>_<other-like-suffix>`, e.g. `q0` + `q0_other`).
    for (choice_key, choice_prop) in properties {
        if !is_choice_field(choice_prop) {
            continue;
        }
        let prefix = format!("{choice_key}_");
        for (other_key, other_prop) in properties {
            if other_key == choice_key || claimed_others.contains(other_key.as_str()) {
                continue;
            }
            if let Some(suffix) = other_key.strip_prefix(&prefix)
                && looks_like_other_suffix(suffix)
                && is_optional_freetext_field(other_prop, is_required(other_key))
            {
                pairs.insert(choice_key.clone(), other_key.clone());
                claimed_others.insert(other_key.clone());
                break;
            }
        }
    }

    // Pass 2: if there is a single unpaired choice field and a single unclaimed
    // optional free-text field whose key or title indicates "Other / custom",
    // pair them (covers `{ answer: <enum>, other: <string> }`).
    let unpaired_choices: Vec<&String> = properties
        .iter()
        .filter(|(k, p)| !pairs.contains_key(*k) && is_choice_field(p))
        .map(|(k, _)| k)
        .collect();
    if unpaired_choices.len() == 1 {
        let choice_key = unpaired_choices[0];
        let candidates: Vec<&String> = properties
            .iter()
            .filter(|(k, p)| {
                *k != choice_key
                    && !claimed_others.contains(k.as_str())
                    && is_optional_freetext_field(p, is_required(k))
                    && looks_like_other_key_or_title(k, p)
            })
            .map(|(k, _)| k)
            .collect();
        if candidates.len() == 1 {
            pairs.insert(choice_key.clone(), candidates[0].clone());
        }
    }

    pairs
}

fn is_other_sentinel_option(opt: &Value) -> bool {
    let value = opt
        .get("value")
        .or_else(|| opt.get("label"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let label = opt
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    matches!(
        value.as_str(),
        "other" | "__other__" | "custom" | "__custom__"
    ) || matches!(label.as_str(), "other" | "other…" | "other...")
}

fn find_other_sentinel_value(options: &[Value]) -> Option<String> {
    options.iter().find_map(|opt| {
        is_other_sentinel_option(opt).then(|| {
            opt.get("value")
                .or_else(|| opt.get("label"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })?
    })
}

fn is_generic_question_form_message(message: &str) -> bool {
    let trimmed = message.trim();
    if trimmed == "The agent has a question." {
        return true;
    }
    trimmed
        .strip_prefix("The agent has ")
        .and_then(|rest| rest.strip_suffix(" questions."))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_question_input(params: Value) -> Value {
        let ev = elicitation_request_to_control_event("1".to_string(), &params)
            .unwrap()
            .expect("should emit control event");
        match ev {
            AgentEvent::Stream(StreamEvent::ControlRequest {
                request: ControlRequestInner::CanUseTool { input, .. },
                ..
            }) => input,
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn pairs_choice_and_optional_other_into_single_question() {
        let input = extract_question_input(json!({
            "mode": "form",
            "message": "The agent has a question.",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "q0": {
                        "type": "string",
                        "title": "Pick a framework",
                        "oneOf": [
                            { "const": "react", "title": "React" },
                            { "const": "vue", "title": "Vue" },
                            { "const": "__other__", "title": "Other" }
                        ]
                    },
                    "q0_other": {
                        "type": "string",
                        "title": "Other (optional)"
                    }
                },
                "required": ["q0"]
            }
        }));

        let questions = input["questions"].as_array().unwrap();
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0]["question"], "Pick a framework");
        // Redundant "Other" option is stripped because card already provides freeform input.
        assert_eq!(questions[0]["options"].as_array().unwrap().len(), 2);

        // Selecting a built-in option routes to `q0` only.
        let mut option_answers = HashMap::new();
        option_answers.insert("Pick a framework".to_string(), "React".to_string());
        let resp = build_elicitation_response_payload(&input, &option_answers);
        assert_eq!(resp["response"]["content"], json!({ "q0": "react" }));

        // Typing custom text routes to `q0_other` and sets `q0` sentinel.
        let mut custom_answers = HashMap::new();
        custom_answers.insert("Pick a framework".to_string(), "Svelte".to_string());
        let resp_custom = build_elicitation_response_payload(&input, &custom_answers);
        assert_eq!(
            resp_custom["response"]["content"],
            json!({ "q0": "__other__", "q0_other": "Svelte" })
        );
    }

    #[test]
    fn marks_unrequired_standalone_fields_optional_and_omits_empty_answers() {
        let input = extract_question_input(json!({
            "mode": "form",
            "message": "The agent has 2 questions.",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "a_choice": {
                        "type": "string",
                        "title": "Deploy target?",
                        "enum": ["Staging", "Production"]
                    },
                    "b_notes": {
                        "type": "string",
                        "title": "Extra notes"
                    }
                },
                "required": ["a_choice"]
            }
        }));

        let questions = input["questions"].as_array().unwrap();
        assert_eq!(questions.len(), 2);
        assert!(questions[0].get("optional").is_none());
        assert_eq!(questions[1]["optional"], json!(true));

        let mut answers = HashMap::new();
        answers.insert("Deploy target?".to_string(), "Staging".to_string());
        answers.insert("Extra notes".to_string(), "   ".to_string());
        let resp = build_elicitation_response_payload(&input, &answers);
        assert_eq!(
            resp["response"]["content"],
            json!({ "a_choice": "Staging" })
        );
    }

    #[test]
    fn extracts_array_items_options_for_multiselect() {
        let input = extract_question_input(json!({
            "mode": "form",
            "message": "The agent has a question.",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "checks": {
                        "type": "array",
                        "title": "Which checks?",
                        "items": {
                            "type": "string",
                            "oneOf": [
                                { "const": "fmt", "title": "Format" },
                                { "const": "lint", "title": "Lint" }
                            ]
                        }
                    }
                },
                "required": ["checks"]
            }
        }));

        let questions = input["questions"].as_array().unwrap();
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0]["multiSelect"], json!(true));
        let opts = questions[0]["options"].as_array().unwrap();
        assert_eq!(opts.len(), 2);
        assert_eq!(opts[0]["label"], "Format");

        let mut answers = HashMap::new();
        answers.insert("Which checks?".to_string(), "Format, Lint".to_string());
        let resp = build_elicitation_response_payload(&input, &answers);
        assert_eq!(
            resp["response"]["content"],
            json!({ "checks": ["fmt", "lint"] })
        );
    }
}
