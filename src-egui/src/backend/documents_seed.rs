//! Sample documents for the debug driver's `seed_documents` and the tests:
//! versions, rich blocks, decisions, a supersede chain and an interactive
//! page. Debug and test builds only; writes through the public store API
//! exactly as an agent's `doc_publish` would.

use claudette::documents::store::DocumentStore;
use claudette::model::{
    DocumentAuthor, DocumentEdit, DocumentMetaUpdate, NewDocument, WriteOrigin, WriteSource,
};

fn origin(workspace_id: Option<&str>) -> WriteOrigin {
    WriteOrigin {
        source: WriteSource::Mcp,
        author: DocumentAuthor {
            harness: Some("claude_code".into()),
            workspace_id: workspace_id.map(str::to_string),
            ..DocumentAuthor::default()
        },
    }
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title></head><body>{body}</body></html>"
    )
}

pub const LATENCY_V1: &str = r##"<h1>Checkout latency review</h1>
<p>p95 checkout latency over the last six weeks, after the connection-pool change.</p>
<script type="application/json" id="kpis">{"caption":"This week","items":[{"label":"p95 latency","value":"412 ms","delta":"−18%","tone":"better","series":[520,505,498,470,455,412]},{"label":"Error rate","value":"0.31%","delta":"+0.02 pt","tone":"worse"},{"label":"Checkouts","value":"48,210","delta":"+6%","tone":"better"}],"source":"Grafana checkout board","as_of":"2026-12-18"}</script>
<cd-metrics src="#kpis"></cd-metrics>
<h2>Trend</h2>
<script type="application/json" id="trend">{"type":"bar","title":"Latency fell every week since the pool change","x":["W46","W47","W48","W49","W50","W51"],"series":[{"name":"p95","unit":"ms","values":[520,505,498,470,455,412]}],"highlight":{"x":"W51","label":"pool change"},"source":"Grafana checkout board"}</script>
<cd-chart src="#trend"></cd-chart>
<p>Next we look at <strong>tail latency</strong> by region.</p>"##;

pub const LATENCY_V3_TAIL: &str = r##"<h2>By region</h2>
<script type="application/json" id="regions">{"caption":"p95 by region","columns":[{"key":"region","label":"Region"},{"key":"p95","label":"p95","unit":"ms"},{"key":"change","label":"Change","unit":"%","tone":"lower-is-better"}],"rows":[{"region":"us-east","p95":398,"change":-21},{"region":"eu-west","p95":431,"change":-12},{"region":"ap-south","p95":512,"change":3}],"sort":{"key":"p95","dir":"desc"},"source":{"label":"Grafana checkout board"}}</script>
<cd-table src="#regions"></cd-table>
<cd-callout kind="risk">ap-south regressed slightly; its pool is still on the old size.</cd-callout>
<script type="application/json" id="d1">{"decided":"Keep the larger connection pool in every region","because":"p95 fell 18% with no rise in database CPU","rejected":["Revert to the old pool size","Per-region tuning before rollout"],"revisit_if":"database CPU passes 70% at peak"}</script>
<cd-decision src="#d1"></cd-decision>"##;

pub const CACHE_CHOICE: &str = r##"<h1>Session cache</h1>
<p>We need a cache for session tokens. Three options were benchmarked.</p>
<script type="application/json" id="c">{"caption":"Pick a session cache","criteria":["p99 read","Ops cost","Failover"],"options":[{"id":"a","name":"Redis","cells":["0.8 ms","Managed","Automatic"],"recommended":true},{"id":"b","name":"Memcached","cells":["0.6 ms","Self-run","Manual"]},{"id":"c","name":"In-process LRU","cells":["0.05 ms","None","Lost on restart"]}]}</script>
<cd-choice src="#c"></cd-choice>
<script type="application/json" id="d">{"decided":"Use Memcached for session tokens","because":"lowest read latency","rejected":["Redis"]}</script>
<cd-decision src="#d"></cd-decision>"##;

pub fn cache_revised(supersedes: &str) -> String {
    format!(
        r##"<h1>Session cache (revised)</h1>
<p>Failover matters more than the last 0.2 ms, so this replaces the earlier pick.</p>
<script type="application/json" id="d">{{"decided":"Use managed Redis for session tokens","because":"automatic failover; read latency is within budget","rejected":["Memcached","In-process LRU"],"supersedes":"{supersedes}"}}</script>
<cd-decision src="#d"></cd-decision>"##
    )
}

pub const RELEASE: &str = r##"<h1>Release 0.31 checklist</h1>
<script type="application/json" id="s">{"caption":"Release gates","items":[{"name":"Unit tests","state":"passed","meta":"1,204 tests"},{"name":"Windows build","state":"running","meta":"12 min"},{"name":"Notarization","state":"queued"},{"name":"Changelog review","state":"needs-you"},{"name":"Docs deploy","state":"failed","meta":"link check"}]}</script>
<cd-status src="#s"></cd-status>
<script type="application/json" id="p">{"caption":"Rollout","unit":"day","steps":[{"name":"Freeze","start":0,"days":1},{"name":"Beta","start":1,"days":3},{"name":"Stable","start":4,"days":2,"visible":true}]}</script>
<cd-plan src="#p"></cd-plan>
<ul><li>Bump all five crate versions</li><li>Tag and push<ul><li>release-please opens the PR</li></ul></li></ul>"##;

pub const INTERACTIVE: &str = r##"<h1>Live dashboard</h1>
<p>A canvas chart drawn by script; the native preview shows this text only.</p>
<canvas id="c" width="400" height="200"></canvas>
<script>const c = document.getElementById("c").getContext("2d"); c.fillRect(10, 10, 100, 100);</script>"##;

/// Publish the samples; returns their ids (latency, cache, revised cache,
/// release, interactive).
pub fn seed(store: &DocumentStore<'_>, workspace_id: Option<&str>) -> Result<Vec<String>, String> {
    let o = origin(workspace_id);
    let e = |e: claudette::documents::error::DocumentError| e.to_string();
    let new = |title: &str, html: String, description: &str, tags: &[&str]| NewDocument {
        title: Some(title.into()),
        html,
        description: Some(description.into()),
        tags: tags.iter().map(|t| t.to_string()).collect(),
        change_summary: None,
    };

    // Three versions, in review, with every data block.
    let lat = store
        .create(
            &new(
                "Checkout latency review",
                page("Checkout latency review", LATENCY_V1),
                "p95 latency after the connection-pool change",
                &["perf", "checkout"],
            ),
            &o,
        )
        .map_err(e)?;
    let id = lat.document.id.clone();
    store
        .edit(
            &id,
            1,
            &[DocumentEdit {
                old_string: "over the last six weeks".into(),
                new_string: "over the last six weeks (all regions)".into(),
            }],
            Some("Say the trend covers all regions"),
            &o,
        )
        .map_err(e)?;
    store
        .edit(
            &id,
            2,
            &[DocumentEdit {
                old_string: "<p>Next we look at <strong>tail latency</strong> by region.</p>"
                    .into(),
                new_string: LATENCY_V3_TAIL.into(),
            }],
            Some("Add the regional table and the decision"),
            &o,
        )
        .map_err(e)?;
    store
        .update_meta(
            &id,
            &DocumentMetaUpdate {
                status: Some(claudette::model::DocumentStatus::InReview),
                reviewers: Some(vec!["perf team".into()]),
                ..DocumentMetaUpdate::default()
            },
        )
        .map_err(e)?;

    // A choice that a revised document supersedes once accepted.
    let cache = store
        .create(
            &new(
                "Session cache",
                page("Session cache", CACHE_CHOICE),
                "Benchmarks for the session token cache",
                &["architecture"],
            ),
            &o,
        )
        .map_err(e)?;
    let revised = store
        .create(
            &new(
                "Session cache (revised)",
                page(
                    "Session cache (revised)",
                    &cache_revised(&cache.document.id),
                ),
                "Failover first",
                &["architecture"],
            ),
            &o,
        )
        .map_err(e)?;
    store
        .update_meta(
            &revised.document.id,
            &DocumentMetaUpdate {
                supersedes: Some(cache.document.id.clone()),
                ..DocumentMetaUpdate::default()
            },
        )
        .map_err(e)?;
    store.accept(&revised.document.id, 1).map_err(e)?;

    let release = store
        .create(
            &new(
                "Release 0.31 checklist",
                page("Release 0.31 checklist", RELEASE),
                "Gates and rollout",
                &["release"],
            ),
            &o,
        )
        .map_err(e)?;
    store.set_pinned(&release.document.id, true).map_err(e)?;

    let live = store
        .create(
            &new(
                "Live dashboard",
                page("Live dashboard", INTERACTIVE),
                "Scripted canvas",
                &[],
            ),
            &o,
        )
        .map_err(e)?;

    Ok(vec![
        id,
        cache.document.id,
        revised.document.id,
        release.document.id,
        live.document.id,
    ])
}
