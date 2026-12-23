//! Tool approval details and the provider's offered permission scopes.
use super::actions::{self, Decision, Style};
use super::*;
use crate::i18n::{t as tr, tf};
use std::borrow::Cow;

fn field<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn describe(tool: &str, input: &Value) -> (String, String) {
    let agent = field(input, "codexAgentLabel").unwrap_or("Codex");
    let (title, description) = match tool {
        "CodexCommandApproval" => (
            "agent_approval_commandExecution_title",
            "agent_approval_commandExecution_description",
        ),
        "CodexFileChangeApproval" => (
            "agent_approval_fileChange_title",
            "agent_approval_fileChange_description",
        ),
        "CodexPermissionsApproval" => (
            "agent_approval_permissions_title",
            "agent_approval_permissions_description",
        ),
        _ => {
            return (
                permission_title(tool),
                format!("The agent wants to use {}.", permission_tool_label(tool)),
            );
        }
    };
    (
        tf("chat", title, &[("agent", &agent)]),
        tf("chat", description, &[("agent", &agent)]),
    )
}

fn details<'a>(tool: &str, input: &'a Value) -> Vec<(&'static str, Cow<'a, str>)> {
    let mut out = Vec::new();
    for (label, keys) in [
        ("agent_approval_detail_command", &["command"][..]),
        ("agent_approval_detail_cwd", &["cwd"]),
        (
            "agent_approval_detail_path",
            &["path", "filePath", "grantRoot", "file_path"],
        ),
        ("agent_approval_detail_operation", &["operation"]),
        ("agent_approval_detail_oldText", &["oldText", "old_string"]),
        (
            "agent_approval_detail_newText",
            &["newText", "new_string", "content"],
        ),
        ("agent_approval_detail_permissions", &["permissions"]),
        ("agent_approval_detail_reason", &["reason", "description"]),
    ] {
        let Some(value) = keys
            .iter()
            .filter_map(|k| input.get(k))
            .find(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.is_empty()))
        else {
            continue;
        };
        let text = match value {
            Value::String(s) => Cow::Borrowed(s.as_str()),
            Value::Array(values) if values.iter().all(Value::is_string) => Cow::Owned(
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(if keys[0] == "command" { " " } else { ", " }),
            ),
            other => Cow::Owned(serde_json::to_string_pretty(other).unwrap_or_default()),
        };
        if !text.is_empty() {
            out.push((label, text));
        }
    }
    if out.is_empty()
        && let (_, Some(s)) = permission_preview(tool, input)
    {
        out.push(("agent_approval_details", Cow::Owned(s)));
    }
    out
}

/// Claude Code asks about a Bash call of a review session only to post on the
/// pull request: what is approved is the command, so it is shown alone.
fn has_command(input: &Value) -> bool {
    input
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| !c.is_empty())
}

fn content(ui: &mut Ui, t: &ThemeTokens, p: &PromptInfo, review: bool) {
    let command = review && has_command(&p.input);
    let tool = if command {
        "CodexCommandApproval"
    } else {
        &p.tool_name
    };
    let claude;
    let input = if command {
        claude = serde_json::json!({ "codexAgentLabel": "Claude", "command": p.input["command"] });
        &claude
    } else {
        &p.input
    };
    let (title, description) = describe(tool, input);
    card_label(ui, t, None, tr("chat", "agent_approval_label"));
    let line = 14. * 1.6;
    let font = sans(14., Weight::Bold);
    wrapped_job(ui, job(&title, font, t.c.text_primary, 0., line));
    let font = sans(14., Weight::Regular);
    wrapped_job(ui, job(&description, font, t.c.text_primary, 0., line));
    ui.add_space(14.);
    if let Some(warning) = field(&p.input, "securityWarning") {
        let frame = Frame::NONE
            .fill(t.c.accent_warning_bg)
            .stroke(Stroke::new(1., t.c.accent_warning_border))
            .corner_radius(radius(6.))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let font = sans(12., Weight::Regular);
                wrapped_job(ui, job(warning, font, t.c.accent_warning, 0., 18.));
            });
        let rect = frame.response.rect;
        let rule = Rect::from_min_size(rect.min, vec2(3., rect.height()));
        ui.painter()
            .rect_filled(rule, radius(2.), t.c.accent_warning);
        ui.add_space(12.);
    }
    let fields = details(tool, input);
    if !fields.is_empty() {
        item_list(
            ui,
            t,
            tr("chat", "agent_approval_details"),
            fields
                .iter()
                .map(|(name, value)| (tr("chat", name), value.as_ref())),
        );
    }
}

fn decisions<'a>(tool: &str, input: &'a Value) -> Vec<Decision<'a>> {
    let acp = claudette::agent::is_acp_control_input(input);
    let native = crate::backend::agent_runtime::is_approval_tool(tool);
    // A provider names the exact scope it grants; that is the button.
    let named = |choice: PermissionChoice| choice.acp_option(input).and_then(|v| field(v, "name"));
    let mut grants = Vec::new();
    if !acp || PermissionChoice::AllowOnce.acp_option(input).is_some() {
        let label = named(PermissionChoice::AllowOnce)
            .unwrap_or_else(|| tr("chat", "agent_approval_approve"));
        grants.push(Decision {
            key: "once",
            label,
            help: "Allow this request once",
            style: Style::Primary,
        });
    }
    if (acp && PermissionChoice::AlwaysAllow.acp_option(input).is_some()) || (!acp && !native) {
        grants.push(Decision {
            key: "always",
            label: named(PermissionChoice::AlwaysAllow).unwrap_or("Always allow"),
            help: if acp {
                "Always allow: future requests covered by this agent's permission rule"
            } else {
                "Always allow this tool in this repository"
            },
            style: Style::Secondary,
        });
    }
    let deny = if acp
        && PermissionChoice::Deny
            .acp_option(input)
            .is_some_and(|o| o["kind"] == "reject_always")
    {
        "Always deny"
    } else {
        tr("chat", "agent_approval_deny")
    };
    grants.push(Decision {
        key: "deny",
        label: deny,
        help: deny,
        style: Style::Secondary,
    });
    grants
}

pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    p: &PromptInfo,
    review: bool,
    form: &mut PromptForm,
) -> Option<Reply> {
    card_frame(ui, t, |ui| {
        content(ui, t, p, review);
        let mut grants = decisions(&p.tool_name, &p.input);
        // A post is approved once, never for good.
        if review && has_command(&p.input) {
            grants.retain(|g| g.key != "always");
        }
        let deny = grants.pop()?;
        let mut result = actions::row(ui, t, id, &grants, !form.submitted);
        actions::divider(ui, t, tr("chat", "agent_approval_or_deny"));
        result = result.or(if takes_reason(&p.tool_name, &p.input) {
            deny_with_reason(ui, t, id, deny, form)
        } else {
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), actions::HEIGHT), Sense::hover());
            actions::outline(ui, t, rect, id.with(deny.key), deny.label, !form.submitted)
                .then_some(deny.key)
        });
        let choice = match result? {
            "once" => PermissionChoice::AllowOnce,
            "always" => PermissionChoice::AlwaysAllow,
            _ => PermissionChoice::Deny,
        };
        Some(Reply::permission(choice, Some(&form.feedback)))
    })
}

/// Only a Claude tool prompt sends the words back (`supportsDenyReason`).
fn takes_reason(tool: &str, input: &Value) -> bool {
    !claudette::agent::is_acp_control_input(input)
        && !crate::backend::agent_runtime::is_approval_tool(tool)
}

/// `.freeformRow`: the reason and Deny side by side; Enter denies.
fn deny_with_reason(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    deny: Decision<'_>,
    form: &mut PromptForm,
) -> Option<&'static str> {
    let editor = id.with("deny-reason");
    let enter = ui.memory(|m| m.has_focus(editor))
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let clicked = freeform_row(
        ui,
        t,
        editor,
        &mut form.feedback,
        tr("chat", "agent_approval_feedback_placeholder"),
        id.with(deny.key),
        deny.label,
        !form.submitted,
    );
    (clicked || (enter && !form.submitted)).then_some(deny.key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn a_reason_goes_only_with_a_refused_claude_tool() {
        assert!(takes_reason("Bash", &Value::Null));
        assert!(!takes_reason("CodexCommandApproval", &Value::Null));
        let deny = PermissionChoice::Deny;
        assert_eq!(
            Reply::permission(deny, Some("  use rg ")),
            Reply::DenyWithReason("use rg".into())
        );
        assert_eq!(Reply::permission(deny, Some(" ")), Reply::Permission(deny));
        let once = PermissionChoice::AllowOnce;
        assert_eq!(Reply::permission(once, Some("x")), Reply::Permission(once));
    }

    #[test]
    fn permanent_only_is_never_presented_as_once_and_native_approvals_do_not_grant_tool_access() {
        let tool = "CodexCommandApproval";
        let input = json!({"acpMethod":"session/request_permission","acpOptions":[{"kind":"allow_always","optionId":"yes"}]});
        let keys = |value| {
            decisions(tool, value)
                .into_iter()
                .map(|b| b.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&input), ["always", "deny"]);
        assert_eq!(keys(&Value::Null), ["once", "deny"]);
        assert_eq!(
            keys(&json!({"acpMethod":"session/request_permission","acpOptions":[]})),
            ["deny"]
        );
    }
    #[test]
    fn a_grant_without_a_name_is_labelled_in_the_interface_language() {
        let input = json!({"acpMethod":"session/request_permission","acpOptions":[{"kind":"allow_once","optionId":"yes"}]});
        crate::i18n::set_language("de");
        let labels: Vec<_> = [("CodexCommandApproval", &input), ("Write", &Value::Null)]
            .into_iter()
            .map(|(tool, input)| decisions(tool, input)[0].label)
            .collect();
        crate::i18n::set_language("en");
        assert_eq!(labels, ["Freigeben", "Freigeben"]);
    }

    #[test]
    fn file_preview_preserves_the_actual_edit_and_command_keeps_directory_and_reason() {
        let input = json!({"filePath":"one","operation":"edit","oldText":" before\n","newText":" after\n","reason":"test"});
        let fields = details("CodexFileChangeApproval", &input);
        assert_eq!(
            fields.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
            ["one", "edit", " before\n", " after\n", "test"]
        );
        let input = json!({"command":["printf","value"],"cwd":"/tmp","reason":"sample"});
        let fields = details("CodexCommandApproval", &input);
        assert_eq!(
            fields.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
            ["printf value", "/tmp", "sample"]
        );
    }
}
