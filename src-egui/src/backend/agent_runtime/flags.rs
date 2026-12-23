//! Settings and agent turns must resolve the same CLI options. Resolve lazily,
//! serialize concurrent first loads and let Retry replace a failed probe.
use std::sync::Arc;

use claudette::claude_help::{ClaudeFlagDef, discover_claude_flags};

type Definitions = Result<Arc<[ClaudeFlagDef]>, String>;

#[derive(Debug, Default)]
pub struct FlagCatalog(tokio::sync::Mutex<Option<Definitions>>);

impl FlagCatalog {
    pub async fn load(&self, refresh: bool) -> Definitions {
        self.load_with(refresh, discover_claude_flags()).await
    }

    async fn load_with(
        &self,
        refresh: bool,
        probe: impl Future<Output = Result<Vec<ClaudeFlagDef>, String>>,
    ) -> Definitions {
        let mut current = self.0.lock().await;
        if !refresh && let Some(cached) = current.as_ref() {
            return cached.clone();
        }
        let result = probe.await.map(Arc::from);
        *current = Some(result.clone());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retry_replaces_the_failed_turn_lookup_and_shares_the_new_definitions() {
        let flags = FlagCatalog::default();
        let failed = flags
            .load_with(false, async { Err("CLI unavailable".into()) })
            .await;
        assert_eq!(failed.unwrap_err(), "CLI unavailable");
        let from_settings = flags
            .load_with(true, async {
                Ok(claudette::claude_help::parse_claude_help(
                    "Options:\n  --qa-flag  Temporary flag\n",
                ))
            })
            .await
            .unwrap();
        assert_eq!(from_settings[0].name, "--qa-flag");
        let (first, second) = tokio::join!(
            flags.load_with(false, async { panic!("unexpected new probe") }),
            flags.load_with(false, async { panic!("unexpected new probe") })
        );
        assert!(Arc::ptr_eq(&from_settings, &first.unwrap()));
        assert!(Arc::ptr_eq(&from_settings, &second.unwrap()));
    }
}
