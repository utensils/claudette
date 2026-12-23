//! /loop and /schedule share the regular scheduler's validation and save
//! paths. Incomplete or unrepresentable input opens the editable form.
use super::{AppState, Command, Job, t};
use crate::backend::scheduler::Submit;
use crate::scheduler_state::{self, SchedAction};
use crate::views::scheduler::form::format_local;
use chrono::{DateTime, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use claudette::scheduling::{ScheduleTarget, ScheduledTaskKind};

fn interval(token: &str) -> Option<String> {
    let (unit, n) = (
        token.chars().last()?.to_ascii_lowercase(),
        token.get(..token.len() - 1)?,
    );
    if !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = n.parse::<u32>().ok()?;
    match (unit, n) {
        ('m', 1..=59) if 60 % n == 0 => Some(format!("*/{n} * * * *")),
        ('h', 1) => Some("0 * * * *".into()),
        ('h', 2..=23) if 24 % n == 0 => Some(format!("0 */{n} * * *")),
        ('d', 1) => Some("0 0 * * *".into()),
        _ => None,
    }
}

fn time(token: &str) -> Option<NaiveTime> {
    let fmt = match token.len() {
        5 => "%H:%M",
        8 => "%H:%M:%S",
        _ => return None,
    };
    NaiveTime::parse_from_str(token, fmt).ok()
}

/// Avoid silently scheduling at midnight when a time is malformed or
/// falls in a skipped hour. The dialog lets the user correct it.
fn leading_date(tokens: &[&str]) -> Option<(DateTime<Utc>, usize)> {
    let first = *tokens.first()?;
    let (date, inline) = first
        .split_once('T')
        .map_or((first, None), |(d, t)| (d, Some(t)));
    if date.len() != 10 {
        return None;
    }
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let (at, n) = if let Some(at) = inline {
        (time(at)?, 1)
    } else if let Some(t) = tokens
        .get(1)
        .filter(|t| t.starts_with(|c: char| c.is_ascii_digit()) && t.contains(':'))
    {
        (time(t)?, 2)
    } else {
        (NaiveTime::MIN, 1)
    };
    let local = Local.from_local_datetime(&date.and_time(at)).earliest()?;
    Some((local.with_timezone(&Utc), n))
}

fn form(
    s: &mut AppState,
    cs: &str,
    kind: ScheduledTaskKind,
    prompt: String,
    at: Option<DateTime<Utc>>,
) {
    use crate::views::scheduler::form::SessionChoice;
    scheduler_state::apply(s, SchedAction::Open);
    scheduler_state::apply(s, SchedAction::NewTask);
    if let Some(f) = s.scheduler.form.as_mut() {
        f.session = SessionChoice::Existing(cs.to_owned());
        f.kind = kind;
        f.prompt = prompt;
        if let Some(at) = at {
            f.fire_at = format_local(at);
        }
    }
}

pub(super) fn run(s: &mut AppState, cs: &str, name: &str, args: &str) -> Option<String> {
    if super::refuse_remote(s, cs, &format!("/{name}")) {
        return None;
    }
    use ScheduledTaskKind::{Cron, Wakeup};
    let tokens = args.split_whitespace().collect::<Vec<_>>();
    let (kind, prompt, cron_expr, fire_at) = if name == "loop" {
        let Some(&first) = tokens.first() else {
            return Some(t("chat", "slash_loop_usage").into());
        };
        let prompt = tokens[1..].join(" ");
        let Some(cron) = interval(first) else {
            form(s, cs, Cron, prompt, None);
            return Some(t("chat", "slash_loop_usage").into());
        };
        if prompt.is_empty() {
            return Some(t("chat", "slash_loop_usage").into());
        }
        (Cron, prompt, Some(cron), None)
    } else {
        let Some((date, n)) = leading_date(&tokens) else {
            form(s, cs, Wakeup, args.into(), None);
            return None;
        };
        let prompt = tokens[n..].join(" ");
        if prompt.is_empty() {
            form(s, cs, Wakeup, prompt, Some(date));
            return None;
        }
        (Wakeup, prompt, None, Some(date))
    };
    let options = &s.composer(cs).options;
    let input = Submit {
        target: ScheduleTarget::Session(cs.into()),
        kind,
        name: None,
        prompt,
        cron_expr,
        fire_at,
        recurring: kind == Cron,
        backend_id: Some(
            options
                .backend_id
                .clone()
                .unwrap_or_else(|| "anthropic".into()),
        ),
        model: options.model.clone(),
    };
    s.send(Command::Slash(Job::Schedule(Box::new(input))));
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intervals_must_tile_the_hour_or_day() {
        for (s, expr) in [
            ("5m", "*/5 * * * *"),
            ("1H", "0 * * * *"),
            ("4h", "0 */4 * * *"),
            ("1d", "0 0 * * *"),
        ] {
            assert_eq!(interval(s).as_deref(), Some(expr));
        }
        for s in ["", "0m", "60m", "7m", "5h", "24h", "2d", "30s", "-1m", "🍋"] {
            assert!(interval(s).is_none(), "{s}");
        }
    }

    #[test]
    fn schedules_take_local_time_and_refuse_invalid_dates_or_times() {
        for (s, expected, used) in [
            ("2032-02-29 prompt", "2032-02-29 00:00:00", 1),
            ("2032-02-29T10:30 hello", "2032-02-29 10:30:00", 1),
            ("2032-02-29 10:30:02 hi", "2032-02-29 10:30:02", 2),
        ] {
            let (dt, n) = leading_date(&s.split_whitespace().collect::<Vec<_>>()).unwrap();
            assert_eq!(
                dt.with_timezone(&Local).format("%F %T").to_string(),
                expected
            );
            assert_eq!(n, used);
        }
        for s in [
            "2031-02-29",
            "tomorrow",
            "2032-02-28T25:00",
            "2032-01-01 25:00",
        ] {
            assert!(leading_date(&s.split_whitespace().collect::<Vec<_>>()).is_none());
        }
    }
}
