//! Typed block specs, built from JSON the core schema
//! ([`claudette::documents::blocks::validate`]) has already accepted. The
//! builders are lenient: every check lives in the validator, so here a
//! missing optional field is simply absent.

use claudette::documents::blocks::BlockKind;
use serde_json::{Map, Value};

use super::format::js_number;
use crate::i18n::word;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Better,
    Worse,
    Neutral,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricTile {
    pub label: String,
    pub value: String,
    pub delta: Option<String>,
    pub tone: Tone,
    pub series: Option<Vec<f64>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricsSpec {
    pub caption: Option<String>,
    pub items: Vec<MetricTile>,
    pub source: Option<String>,
    pub as_of: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartType {
    Bar,
    Line,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartSeries {
    pub name: String,
    pub values: Vec<f64>,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartSpec {
    pub ty: ChartType,
    pub caption: Option<String>,
    pub title: Option<String>,
    pub x: Vec<String>,
    pub series: Vec<ChartSeries>,
    /// Index into `x` of the one coral mark (on series 0), and its label.
    pub highlight: Option<(usize, Option<String>)>,
    pub source: Option<String>,
    pub as_of: Option<String>,
}

/// One table cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Null,
    Str(String),
    Num(f64),
    Bool(bool),
}

impl Cell {
    pub fn from_json(v: Option<&Value>) -> Self {
        match v {
            Some(Value::String(s)) => Self::Str(s.clone()),
            Some(Value::Bool(b)) => Self::Bool(*b),
            Some(Value::Number(n)) => n.as_f64().map_or(Self::Null, Self::Num),
            _ => Self::Null,
        }
    }

    /// Null or empty text: sorts last whatever the direction.
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Null) || matches!(self, Self::Str(s) if s.is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnTone {
    HigherIsBetter,
    LowerIsBetter,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableColumn {
    pub key: String,
    pub label: String,
    pub unit: Option<String>,
    pub mono: bool,
    pub align: Option<Align>,
    pub tone: Option<ColumnTone>,
}

impl TableColumn {
    pub fn plain(key: &str, label: &str) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            unit: None,
            mono: false,
            align: None,
            tone: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSort {
    pub key: String,
    pub dir: SortDir,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableSpec {
    pub caption: Option<String>,
    pub columns: Vec<TableColumn>,
    /// Inline rows, one cell per column; `None` when they come from `source`.
    pub rows: Option<Vec<Vec<Cell>>>,
    /// Workspace-relative CSV or JSON file holding the rows.
    pub source: Option<String>,
    /// A citation for inline rows; never read.
    pub source_label: Option<String>,
    pub as_of: Option<String>,
    pub sort: Option<TableSort>,
    pub limit: Option<usize>,
}

/// Canonical status-row states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusCanon {
    Done,
    Failed,
    Running,
    Queued,
    NeedsYou,
    Skipped,
}

impl StatusCanon {
    pub fn of(state: &str) -> Option<Self> {
        Some(match state {
            "done" | "passed" | "pass" | "success" | "succeeded" | "complete" | "completed"
            | "ok" => Self::Done,
            "failed" | "failure" | "fail" | "error" | "errored" => Self::Failed,
            "running" | "in-progress" | "in_progress" | "progress" | "started" => Self::Running,
            "queued" | "pending" | "waiting" => Self::Queued,
            "needs-you" | "needs_you" | "needs-input" | "blocked" => Self::NeedsYou,
            "skipped" | "cancelled" | "canceled" | "stopped" => Self::Skipped,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Done => word!("chat", "rich_status_done"),
            Self::Failed => word!("chat", "rich_status_failed"),
            Self::Running => word!("chat", "rich_status_running"),
            Self::Queued => word!("chat", "rich_status_queued"),
            Self::NeedsYou => word!("chat", "rich_status_needs_you"),
            Self::Skipped => word!("chat", "rich_status_skipped"),
        }
    }

    /// The glyph TaskStateIcon draws for the state.
    pub fn glyph(self) -> crate::ui::agent_status::AgentState {
        use crate::ui::agent_status::AgentState as G;
        match self {
            Self::Done => G::Done,
            Self::Failed => G::Stopped,
            Self::Running => G::Running,
            Self::Queued => G::Idle,
            Self::NeedsYou => G::NeedsYou,
            Self::Skipped => G::Sleeping,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatusItem {
    pub name: String,
    /// As the agent wrote it, trimmed and lower-cased.
    pub state: String,
    pub meta: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatusSpec {
    pub caption: Option<String>,
    pub items: Vec<StatusItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Ask,
    Risk,
    Note,
    Caveat,
}

impl CalloutKind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Ask => word!("chat", "rich_block_callout_ask"),
            Self::Risk => word!("chat", "rich_block_callout_risk"),
            Self::Note => word!("chat", "rich_block_callout_note"),
            Self::Caveat => word!("chat", "rich_block_callout_caveat"),
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Ask => "flag",
            Self::Risk => "warning",
            Self::Note => "file-text",
            Self::Caveat => "lines",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CalloutSpec {
    pub level: CalloutKind,
    pub text: String,
    pub by: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceOption {
    pub id: String,
    pub name: String,
    pub cells: Vec<String>,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceSpec {
    pub caption: String,
    pub criteria: Vec<String>,
    pub options: Vec<ChoiceOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecisionSpec {
    pub decided: String,
    pub because: String,
    pub rejected: Vec<String>,
    pub revisit_if: Option<String>,
    pub supersedes: Option<String>,
}

pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanUnit {
    Day,
    Week,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStart {
    Offset(u32),
    /// 0 = Monday.
    Weekday(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanStep {
    pub name: String,
    pub start: PlanStart,
    pub length: u32,
    pub visible: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanSpec {
    pub caption: String,
    pub unit: PlanUnit,
    pub steps: Vec<PlanStep>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareMode {
    Side,
    Slider,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompareSpec {
    pub before: String,
    pub after: String,
    pub image: bool,
    pub labels: Option<[String; 2]>,
    pub alt: Option<[String; 2]>,
    pub mode: CompareMode,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnnotatePin {
    pub x: f64,
    pub y: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnnotateSpec {
    pub image: String,
    pub alt: Option<String>,
    pub pins: Vec<AnnotatePin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSpec {
    pub path: String,
    pub commit: Option<String>,
    pub from: u32,
    pub to: u32,
    pub highlight: Option<(u32, u32)>,
    pub diff_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RichSpec {
    Metrics(MetricsSpec),
    Chart(ChartSpec),
    Table(TableSpec),
    Status(StatusSpec),
    Callout(CalloutSpec),
    Choice(ChoiceSpec),
    Decision(DecisionSpec),
    Plan(PlanSpec),
    Compare(CompareSpec),
    Annotate(AnnotateSpec),
    Code(CodeSpec),
}

// ---- Lenient field readers (`null` reads as absent) ----

fn get<'a>(o: &'a Map<String, Value>, k: &str) -> Option<&'a Value> {
    o.get(k).filter(|v| !v.is_null())
}

fn s(o: &Map<String, Value>, k: &str) -> String {
    opt_s(o, k).unwrap_or_default()
}

fn opt_s(o: &Map<String, Value>, k: &str) -> Option<String> {
    get(o, k).and_then(Value::as_str).map(str::to_string)
}

/// Text or a number, as display text (`label` in the kit's `fields.ts`).
fn label(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => n.as_f64().map(js_number),
        _ => None,
    }
}

fn texts(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn nums(v: Option<&Value>) -> Vec<f64> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

fn bool_of(o: &Map<String, Value>, k: &str) -> bool {
    get(o, k).and_then(Value::as_bool).unwrap_or(false)
}

fn pair(v: Option<&Value>) -> Option<[String; 2]> {
    let t = texts(v);
    (t.len() == 2).then(|| [t[0].clone(), t[1].clone()])
}

fn objs(v: Option<&Value>) -> impl Iterator<Item = &Map<String, Value>> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

/// True when `data` is a JSON object holding a non-null `key` (D16).
pub fn is_block_object(data: &Value, key: &str) -> bool {
    data.as_object().is_some_and(|o| get(o, key).is_some())
}

fn empty() -> &'static Map<String, Value> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Map::new)
}

/// A bare list or `{ items | tiles: [...] }`.
fn items_of<'a>(
    data: &'a Value,
    keys: &[&str],
) -> (Option<&'a Value>, Option<&'a Map<String, Value>>) {
    if data.is_array() {
        return (Some(data), None);
    }
    let o = data.as_object().unwrap_or(empty());
    let items = keys.iter().find_map(|k| get(o, k));
    (items, Some(o))
}

/// Build the typed spec of JSON that passed `validate(kind, data)`.
pub fn build(kind: BlockKind, data: &Value) -> RichSpec {
    let o = data.as_object().unwrap_or(empty());
    match kind {
        BlockKind::Metrics => {
            let (items, root) = items_of(data, &["tiles", "items"]);
            RichSpec::Metrics(MetricsSpec {
                caption: root.and_then(|r| opt_s(r, "caption")),
                items: objs(items)
                    .map(|t| MetricTile {
                        label: s(t, "label"),
                        value: label(t.get("value")).unwrap_or_default(),
                        delta: label(get(t, "delta")),
                        tone: match get(t, "tone").and_then(Value::as_str) {
                            Some("better") => Tone::Better,
                            Some("worse") => Tone::Worse,
                            _ => Tone::Neutral,
                        },
                        series: get(t, "series").map(|v| nums(Some(v))),
                    })
                    .collect(),
                source: root.and_then(|r| opt_s(r, "source")),
                as_of: root.and_then(|r| opt_s(r, "as_of")),
            })
        }
        BlockKind::Chart => {
            let x: Vec<String> = get(o, "x")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|v| label(Some(v)).unwrap_or_default())
                        .collect()
                })
                .unwrap_or_default();
            let highlight = get(o, "highlight")
                .and_then(Value::as_object)
                .and_then(|h| {
                    let target = label(h.get("x"))?;
                    let i = x.iter().position(|v| *v == target)?;
                    Some((i, opt_s(h, "label")))
                });
            RichSpec::Chart(ChartSpec {
                ty: if get(o, "type").and_then(Value::as_str) == Some("line") {
                    ChartType::Line
                } else {
                    ChartType::Bar
                },
                caption: opt_s(o, "caption"),
                title: opt_s(o, "title"),
                series: objs(get(o, "series"))
                    .map(|s_| ChartSeries {
                        name: s(s_, "name"),
                        values: nums(get(s_, "values")),
                        unit: opt_s(s_, "unit"),
                    })
                    .collect(),
                x,
                highlight,
                source: opt_s(o, "source"),
                as_of: opt_s(o, "as_of"),
            })
        }
        BlockKind::Table => {
            let columns: Vec<TableColumn> = objs(get(o, "columns"))
                .map(|c| TableColumn {
                    key: s(c, "key"),
                    label: opt_s(c, "label").unwrap_or_else(|| s(c, "key")),
                    unit: opt_s(c, "unit"),
                    mono: bool_of(c, "mono"),
                    align: match get(c, "align").and_then(Value::as_str) {
                        Some("left") => Some(Align::Left),
                        Some("right") => Some(Align::Right),
                        _ => None,
                    },
                    tone: match get(c, "tone").and_then(Value::as_str) {
                        Some("higher-is-better") => Some(ColumnTone::HigherIsBetter),
                        Some("lower-is-better") => Some(ColumnTone::LowerIsBetter),
                        _ => None,
                    },
                })
                .collect();
            let (source, source_label) = match get(o, "source") {
                Some(Value::String(p)) => (Some(p.trim().to_string()), None),
                Some(Value::Object(l)) => (None, opt_s(l, "label")),
                _ => (None, None),
            };
            let rows = source.is_none().then(|| {
                objs(get(o, "rows"))
                    .map(|r| {
                        columns
                            .iter()
                            .map(|c| Cell::from_json(r.get(&c.key)))
                            .collect()
                    })
                    .collect()
            });
            let sort = get(o, "sort")
                .and_then(Value::as_object)
                .map(|so| TableSort {
                    key: s(so, "key"),
                    dir: if get(so, "dir").and_then(Value::as_str) == Some("desc") {
                        SortDir::Desc
                    } else {
                        SortDir::Asc
                    },
                });
            RichSpec::Table(TableSpec {
                caption: opt_s(o, "caption"),
                columns,
                rows,
                source,
                source_label,
                as_of: opt_s(o, "as_of"),
                sort,
                limit: get(o, "limit")
                    .and_then(Value::as_f64)
                    .map(|n| n.max(1.0) as usize),
            })
        }
        BlockKind::Status => {
            let (items, root) = items_of(data, &["items"]);
            RichSpec::Status(StatusSpec {
                caption: root.and_then(|r| opt_s(r, "caption")),
                items: objs(items)
                    .map(|i| StatusItem {
                        name: s(i, "name"),
                        state: s(i, "state").trim().to_lowercase(),
                        meta: label(get(i, "meta")),
                    })
                    .collect(),
            })
        }
        BlockKind::Callout => RichSpec::Callout(CalloutSpec {
            level: match get(o, "kind").and_then(Value::as_str) {
                Some("ask") => CalloutKind::Ask,
                Some("risk") => CalloutKind::Risk,
                Some("caveat") => CalloutKind::Caveat,
                _ => CalloutKind::Note,
            },
            text: s(o, "text"),
            by: opt_s(o, "by"),
        }),
        BlockKind::Choice => RichSpec::Choice(ChoiceSpec {
            caption: s(o, "caption"),
            criteria: texts(get(o, "criteria")),
            options: objs(get(o, "options"))
                .map(|opt| ChoiceOption {
                    id: s(opt, "id"),
                    name: s(opt, "name"),
                    cells: texts(get(opt, "cells")),
                    recommended: bool_of(opt, "recommended"),
                })
                .collect(),
        }),
        BlockKind::Decision => RichSpec::Decision(DecisionSpec {
            decided: s(o, "decided"),
            because: s(o, "because"),
            rejected: texts(get(o, "rejected")),
            revisit_if: opt_s(o, "revisit_if"),
            supersedes: opt_s(o, "supersedes"),
        }),
        BlockKind::Plan => {
            let unit = if get(o, "unit").and_then(Value::as_str) == Some("week") {
                PlanUnit::Week
            } else {
                PlanUnit::Day
            };
            let len_key = if unit == PlanUnit::Day {
                "days"
            } else {
                "weeks"
            };
            RichSpec::Plan(PlanSpec {
                caption: s(o, "caption"),
                unit,
                steps: objs(get(o, "steps"))
                    .map(|st| PlanStep {
                        name: s(st, "name"),
                        start: match get(st, "start") {
                            Some(Value::String(d)) => PlanStart::Weekday(
                                WEEKDAYS.iter().position(|w| w == d).unwrap_or(0),
                            ),
                            v => PlanStart::Offset(
                                v.and_then(Value::as_f64).unwrap_or(0.0).max(0.0) as u32,
                            ),
                        },
                        length: get(st, len_key)
                            .and_then(Value::as_f64)
                            .unwrap_or(1.0)
                            .max(1.0) as u32,
                        visible: bool_of(st, "visible"),
                    })
                    .collect(),
            })
        }
        BlockKind::Compare => {
            let before = s(o, "before").trim().to_string();
            RichSpec::Compare(CompareSpec {
                image: is_image_path(&before),
                before,
                after: s(o, "after").trim().to_string(),
                labels: pair(get(o, "labels")),
                alt: pair(get(o, "alt")),
                mode: if get(o, "mode").and_then(Value::as_str) == Some("slider") {
                    CompareMode::Slider
                } else {
                    CompareMode::Side
                },
            })
        }
        BlockKind::Annotate => RichSpec::Annotate(AnnotateSpec {
            image: s(o, "image").trim().to_string(),
            alt: opt_s(o, "alt"),
            pins: objs(get(o, "pins"))
                .map(|p| AnnotatePin {
                    x: get(p, "x").and_then(Value::as_f64).unwrap_or(0.0),
                    y: get(p, "y").and_then(Value::as_f64).unwrap_or(0.0),
                    text: s(p, "text"),
                })
                .collect(),
        }),
        BlockKind::Code => {
            let range = |k: &str| {
                let n = nums(get(o, k));
                (n.len() == 2).then(|| (n[0].max(1.0) as u32, n[1].max(1.0) as u32))
            };
            let (from, to) = range("lines").unwrap_or((1, 1));
            RichSpec::Code(CodeSpec {
                path: s(o, "path").trim().to_string(),
                commit: opt_s(o, "commit"),
                from,
                to,
                highlight: range("highlight"),
                diff_from: get(o, "diff")
                    .and_then(Value::as_object)
                    .and_then(|d| opt_s(d, "from")),
            })
        }
    }
}

/// Whether a workspace path names one of the supported image types.
pub fn is_image_path(p: &str) -> bool {
    p.trim().rsplit_once('.').is_some_and(|(_, ext)| {
        claudette::documents::blocks::IMAGE_EXTENSIONS
            .iter()
            .any(|e| e.eq_ignore_ascii_case(ext))
    })
}
