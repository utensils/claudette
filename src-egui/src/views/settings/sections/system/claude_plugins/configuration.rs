//! Schema-driven plugin and channel editors. Sensitive fields are always
//! empty on load. Omitting an untouched one preserves the stored secret.
use super::*;
use claudette::plugin::{PluginConfigField, PluginConfigSection, PluginConfiguration};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Editor {
    sections: Vec<Section>,
}

impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("plugin editor (redacted)")
    }
}

struct Section {
    server: Option<String>,
    name: String,
    schema: PluginConfigSection,
    draft: BTreeMap<String, String>,
    feedback: Option<Result<String, String>>,
    refreshing: bool,
}

fn field_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Array(values) => values.iter().map(field_text).collect::<Vec<_>>().join("\n"),
        _ => value.to_string(),
    }
}

fn submitted(field: &PluginConfigField, text: &str) -> Option<Value> {
    if field.sensitive && text.trim().is_empty() {
        return None;
    }
    if field.field_type == "boolean" {
        return Some(Value::Bool(text == "true"));
    }
    if field.multiple {
        return Some(Value::Array(
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| Value::String(line.to_owned()))
                .collect(),
        ));
    }
    Some(Value::String(text.into()))
}

impl Editor {
    pub(super) fn new(config: PluginConfiguration, previous: Option<Self>) -> Self {
        let mut prev = previous.unwrap_or_default().sections;
        let mut sections = Vec::new();
        let mut add = |server: Option<String>, name: String, schema: PluginConfigSection| {
            if schema.schema.is_empty() {
                return;
            }
            // Saving one channel should never lose edits in another.
            let mut feedback = None;
            if let Some(i) = prev
                .iter()
                .position(|s| s.server == server && s.schema.schema == schema.schema)
            {
                let old = prev.swap_remove(i);
                if !old.refreshing {
                    sections.push(old);
                    return;
                }
                feedback = old.feedback;
            }
            let draft = schema
                .schema
                .iter()
                .map(|(key, field)| {
                    let text = if field.sensitive {
                        String::new()
                    } else {
                        schema
                            .state
                            .values
                            .get(key)
                            .map(field_text)
                            .unwrap_or_default()
                    };
                    (key.clone(), text)
                })
                .collect();
            sections.push(Section {
                server,
                name,
                schema,
                draft,
                feedback,
                refreshing: false,
            });
        };
        if let Some(section) = config.top_level {
            add(None, s_t("ccp_plugin_options").into(), section);
        }
        for channel in config.channels {
            let name = channel
                .display_name
                .unwrap_or_else(|| channel.server.clone());
            add(Some(channel.server), name, channel.section);
        }
        Self { sections }
    }

    pub(super) fn feedback(&mut self, server: Option<&str>, result: Result<String, String>) {
        if let Some(section) = self
            .sections
            .iter_mut()
            .find(|s| s.server.as_deref() == server)
        {
            section.refreshing = result.is_ok();
            section.feedback = Some(result);
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        theme: &ThemeTokens,
        id: &str,
        enabled: bool,
    ) -> Option<Task> {
        let mut save = None;
        if self.sections.is_empty() {
            kit::description(ui, theme, s_t("ccp_no_configurable_fields"));
        }
        for section in &mut self.sections {
            ui.add_space(16.);
            ui.separator();
            ui.add_space(12.);
            let mut clicked = false;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                ui.label(
                    egui::RichText::new(&section.name)
                        .font(sans(14., Weight::Medium))
                        .color(theme.c.text_primary),
                );
                clicked = kit::icon_btn(ui, theme, None, s_t("ccp_save"), enabled).clicked();
            });
            if let Some(result) = &section.feedback {
                match result {
                    Ok(message) => kit::notice(ui, theme, kit::Tone::Note, message),
                    Err(err) => kit::notice(ui, theme, kit::Tone::Error, err),
                }
            }
            kit::hint(ui, theme, s_t("ccp_config_sensitive_hint"));
            let base = ui
                .scope_id()
                .with(("claude-plugin-config", id, &section.server));
            for (key, field) in &section.schema.schema {
                let value = section.draft.entry(key.clone()).or_default();
                let saved = section.schema.state.saved_sensitive_keys.contains(key);
                ui.add_space(12.);
                kit::field_label(ui, theme, &field.title);
                kit::hint(ui, theme, &field.description);
                ui.add_space(4.);
                let widget = base.with(key);
                if field.field_type == "boolean" {
                    let on = value == "true";
                    if widgets::switch(ui, theme, on) {
                        *value = (!on).to_string();
                    }
                } else if field.sensitive {
                    let edit = if field.multiple {
                        egui::TextEdit::multiline(value).desired_rows(3)
                    } else {
                        egui::TextEdit::singleline(value)
                    };
                    ui.add(
                        edit.id(widget)
                            .password(true)
                            .desired_width(ui.available_width())
                            .font(sans(13., Weight::Regular))
                            .hint_text(if saved { s_t("ccp_field_saved") } else { "" }),
                    );
                } else if field.multiple {
                    widgets::text_area(ui, theme, widget, value, 3, false, "");
                } else {
                    widgets::text_field(ui, theme, widget, value, "", ui.available_width());
                }
                let mut labels = vec![s_t(if field.required {
                    "ccp_field_required"
                } else {
                    "ccp_field_optional"
                })];
                if field.sensitive {
                    labels.push(s_t("ccp_field_sensitive"));
                }
                if saved {
                    labels.push(s_t("ccp_field_secret_saved"));
                }
                kit::hint(ui, theme, &labels.join(" · "));
            }
            if clicked {
                let values = section
                    .schema
                    .schema
                    .iter()
                    .filter_map(|(key, field)| {
                        submitted(field, section.draft.get(key)?).map(|v| (key.clone(), v))
                    })
                    .collect();
                save = Some(Task::Save {
                    id: id.into(),
                    server: section.server.clone(),
                    values: backend::Values(values),
                });
            }
        }
        save
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_blank_secrets_and_split_lists_at_line_boundaries() {
        let mut field: PluginConfigField = serde_json::from_value(serde_json::json!({
            "type":"string","title":"token","description":"", "sensitive":true
        }))
        .unwrap();
        assert_eq!(submitted(&field, " "), None);
        assert_eq!(
            submitted(&field, " abc "),
            Some(Value::String(" abc ".into()))
        );
        field.multiple = true;
        assert_eq!(
            submitted(&field, " one\r\n two words \n\n"),
            Some(serde_json::json!(["one", "two words"]))
        );
        field.multiple = false;
        field.sensitive = false;
        field.field_type = "boolean".into();
        assert_eq!(submitted(&field, "false"), Some(Value::Bool(false)));
    }
}
