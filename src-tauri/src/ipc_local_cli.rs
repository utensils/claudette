//! IPC methods only the `claudette` CLI on this machine may call
//! (`claudette::remote_access::methods::LOCAL_CLI_ONLY_METHODS`): the
//! relay's path counters (`relay.stats`, #1130), and documents, which
//! [`crate::ipc_documents`] gates too.
//!
//! The role table already refuses them to every remote caller (no row);
//! this is the second refusal inside `ipc::dispatch_method`, where paired
//! devices arrive through `remote_host`, plus hiding them from a remote
//! `capabilities` answer.

use claudette::remote_access::methods::LOCAL_CLI_ONLY_METHODS;
use serde_json::Value;
use tauri::AppHandle;

use crate::ipc_documents::Caller;

fn is_local_cli_only(method: &str) -> bool {
    LOCAL_CLI_ONLY_METHODS.contains(&method)
}

/// Refuse a local-CLI-only method to a paired remote device.
pub(crate) fn check_caller(caller: Caller, method: &str) -> Result<(), String> {
    if caller == Caller::PairedRemote && is_local_cli_only(method) {
        return Err(format!(
            "{method} is only available to the local CLI on this machine"
        ));
    }
    Ok(())
}

/// Take the local-CLI-only methods out of a remote `capabilities` answer.
pub(crate) fn hide_from_remote(capabilities: &mut Value) {
    if let Some(methods) = capabilities
        .get_mut("methods")
        .and_then(Value::as_array_mut)
    {
        methods.retain(|m| !m.as_str().is_some_and(is_local_cli_only));
    }
}

/// `relay.stats`: the path counters. The caller was already checked.
pub(crate) async fn relay_stats(app: &AppHandle) -> Result<Value, String> {
    let db_path = crate::ipc::app_state(app)?.db_path.clone();
    let stats = crate::commands::relay_stats::read(db_path).await?;
    serde_json::to_value(stats).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_paired_device_is_refused_and_the_local_cli_is_not() {
        let m = "relay.stats";
        assert!(check_caller(Caller::PairedRemote, m).is_err());
        assert!(check_caller(Caller::LocalCli, m).is_ok());
        assert!(check_caller(Caller::PairedRemote, "list_workspaces").is_ok());
    }

    #[test]
    fn remote_capabilities_do_not_list_it() {
        let mut caps = json!({"methods": ["list_workspaces", "relay.stats", "version"]});
        hide_from_remote(&mut caps);
        assert_eq!(caps["methods"], json!(["list_workspaces", "version"]));
    }

    #[test]
    fn it_is_an_ipc_method_with_no_remote_role() {
        let m = "relay.stats";
        assert!(crate::ipc::METHODS.contains(&m));
        assert!(LOCAL_CLI_ONLY_METHODS.contains(&m));
        assert!(claudette::remote_access::methods::required_role(m).is_none());
    }
}
