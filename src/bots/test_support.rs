//! For tests elsewhere in this crate that need bots.

use super::{Bot, BotPermission, BotSource, approval, effective, store};
use crate::db::Database;

pub(crate) fn add_app_bot(db: &Database, bot: Bot) {
    store::create(db, bot, &|_| false).unwrap();
}

/// Approve a repository's bot as it is now, as the owner would.
pub(crate) fn approve(db: &Database, repository_id: &str, handle: &str, access: BotPermission) {
    let list = effective::list(db, Some(repository_id)).unwrap();
    let is_it =
        |b: &&super::ListedBot| b.source == BotSource::Repository && b.entry.handle == handle;
    let bot = list.bots.iter().find(is_it).unwrap();
    let fingerprint = bot.fingerprint.clone().unwrap();
    approval::approve(db, repository_id, handle, &fingerprint, access).unwrap();
}
