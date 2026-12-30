//! The owner's app bots, a JSON array in the settings table.
//!
//! Every write keeps the stored values it does not change byte for byte, so
//! a bot this version cannot read (from a newer one, say) survives.

use serde::Serialize;
use serde_json::value::RawValue;

use super::entry::{self, BotEntry};
use super::model::{self, Bot, BotIssue, handle_key};
use super::{BotError, builtin, settings_error};
use crate::db::Database;
use crate::model::RecipeAgent;

/// App setting holding the app bots.
pub const APP_BOTS_SETTING_KEY: &str = "app_bots";

/// A saved bot and the warnings about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SavedBot {
    pub bot: Bot,
    pub warnings: Vec<BotIssue>,
}

fn load_raw(db: &Database) -> Result<Vec<Box<RawValue>>, BotError> {
    match db
        .get_app_setting(APP_BOTS_SETTING_KEY)
        .map_err(settings_error)?
    {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(&text)
            .map_err(|e| BotError::Settings(format!("stored value is not valid: {e}"))),
        _ => Ok(Vec::new()),
    }
}

fn save_raw(db: &Database, raws: &[Box<RawValue>]) -> Result<(), BotError> {
    let json = serde_json::to_string(raws).map_err(|e| BotError::Settings(e.to_string()))?;
    db.set_app_setting(APP_BOTS_SETTING_KEY, &json)
        .map_err(settings_error)
}

/// Read the list, let `change` edit it, and save it if that succeeds.
///
/// The transaction takes the database's write lock before the read, so nobody
/// can save in between: not another thread, and not another process that has
/// the database open. Dropped without a commit, it leaves the list as it was.
fn change(
    db: &Database,
    change: impl FnOnce(&mut Vec<Box<RawValue>>) -> Result<(), BotError>,
) -> Result<(), BotError> {
    let tx = db.immediate_tx().map_err(settings_error)?;
    change_in_tx(db, change)?;
    tx.commit().map_err(settings_error)
}

/// [`change`] inside a transaction the caller took with `immediate_tx`.
fn change_in_tx(
    db: &Database,
    change: impl FnOnce(&mut Vec<Box<RawValue>>) -> Result<(), BotError>,
) -> Result<(), BotError> {
    let mut raws = load_raw(db)?;
    change(&mut raws)?;
    save_raw(db, &raws)
}

/// Save an app bot, over the one with its handle if there is one. For a caller
/// that saves more in the same `immediate_tx`, which it must hold.
pub(crate) fn put_in_tx(db: &Database, bot: &Bot) -> Result<(), BotError> {
    let raw = checked(bot)?;
    change_in_tx(db, |raws| {
        match position(raws, &bot.handle) {
            Some(at) => raws[at] = raw,
            None => raws.push(raw),
        }
        Ok(())
    })
}

fn position(raws: &[Box<RawValue>], handle: &str) -> Option<usize> {
    let wanted = handle_key(handle);
    raws.iter()
        .position(|raw| entry::raw_handle(raw).is_some_and(|h| handle_key(&h) == wanted))
}

/// Why an app bot named `handle` cannot be changed: there is none.
fn missing(handle: &str) -> BotError {
    let wanted = handle_key(handle);
    if builtin::builtin_bots()
        .iter()
        .any(|b| handle_key(&b.handle) == wanted)
    {
        BotError::BuiltinReadOnly(handle.to_string())
    } else {
        BotError::NotFound(handle.to_string())
    }
}

fn checked(bot: &Bot) -> Result<Box<RawValue>, BotError> {
    let issues = model::validate(bot);
    if !issues.is_empty() {
        return Err(BotError::Invalid(issues));
    }
    serde_json::value::to_raw_value(bot).map_err(|e| BotError::Settings(e.to_string()))
}

/// Every app bot, including unusable ones. A stored value that is not a list
/// is an error, so a bad write is noticed instead of silently replaced.
pub fn load(db: &Database) -> Result<Vec<BotEntry>, BotError> {
    Ok(entry::parse_all(&load_raw(db)?))
}

/// Add an app bot. Its handle may be a built-in's, which it then replaces,
/// but not another app bot's.
pub fn create(
    db: &Database,
    bot: Bot,
    lacks_commands: &dyn Fn(&RecipeAgent) -> bool,
) -> Result<SavedBot, BotError> {
    let raw = checked(&bot)?;
    change(db, |raws| {
        if position(raws, &bot.handle).is_some() {
            return Err(BotError::HandleTaken(bot.handle.clone()));
        }
        raws.push(raw);
        Ok(())
    })?;
    let warnings = model::check_command_native(&bot, lacks_commands);
    Ok(SavedBot { bot, warnings })
}

/// Replace the app bot named `handle`. `bot` may carry a new handle.
pub fn update(
    db: &Database,
    handle: &str,
    bot: Bot,
    lacks_commands: &dyn Fn(&RecipeAgent) -> bool,
) -> Result<SavedBot, BotError> {
    let raw = checked(&bot)?;
    change(db, |raws| {
        let at = position(raws, handle).ok_or_else(|| missing(handle))?;
        if position(raws, &bot.handle).is_some_and(|other| other != at) {
            return Err(BotError::HandleTaken(bot.handle.clone()));
        }
        raws[at] = raw;
        Ok(())
    })?;
    let warnings = model::check_command_native(&bot, lacks_commands);
    Ok(SavedBot { bot, warnings })
}

/// Delete the app bot named `handle`, usable or not. A built-in it replaced
/// is back in effect.
pub fn delete(db: &Database, handle: &str) -> Result<(), BotError> {
    change(db, |raws| {
        let at = position(raws, handle).ok_or_else(|| missing(handle))?;
        raws.remove(at);
        Ok(())
    })
}
