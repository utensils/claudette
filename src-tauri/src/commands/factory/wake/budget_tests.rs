//! D44: a factory whose spend has reached its budget stops waking its
//! lead, but for one final wake per budget value. Real database, fake host.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use claudette::db::Database;
use claudette::factory::budget_hold::{BUDGET_FINAL_WAKE, FINAL_WAKE_ATTEMPTS};
use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
use claudette::factory::recipe::default_recipe;
use claudette::factory::state::{self as fstate, FactorySettingsPatch, NewFactory, NewTask};
use claudette::factory::{journal, lead_hold};
use claudette::model::{
    AgentStatus, Factory, FactoryTask, Repository, TurnUsage, Workspace, WorkspaceStatus,
};

use super::{Delivery, deliver_with};
use crate::commands::factory::host::fake::FakeHost;
use crate::commands::factory::host::{Host, SessionLiveness};
use crate::commands::factory::manage::{
    self, CmdResult, CreatedLeadWorkspace, FactoryHost as ManageHost,
};

/// The management host the owner's settings change and task creation go
/// through. It records the wakes they ask for.
struct Owner {
    db_path: PathBuf,
    woken: Mutex<Vec<String>>,
}

impl ManageHost for Owner {
    fn membership(&self) -> Option<&claudette::factory::membership::Membership> {
        None
    }
    fn db_path(&self) -> &Path {
        &self.db_path
    }
    async fn create_lead_workspace(
        &self,
        _: &claudette::factory::workspace_hold::WorkspaceHold,
        _: &str,
        _: Option<&str>,
    ) -> CmdResult<CreatedLeadWorkspace> {
        unreachable!()
    }
    async fn discard_workspace(&self, _: &str) {
        unreachable!()
    }
    async fn send_prompt(
        &self,
        _: &str,
        _: String,
        _: &claudette::model::RecipeAgent,
        _: &str,
    ) -> Result<(), String> {
        unreachable!()
    }
    async fn archive_workspace(&self, _: &str) -> Result<(), String> {
        unreachable!()
    }
    async fn stop_session(&self, _: &str) -> Result<(), String> {
        unreachable!()
    }
    fn try_begin_create(&self, _: &str) -> bool {
        unreachable!()
    }
    fn end_create(&self, _: &str) {
        unreachable!()
    }
    fn factory_updated(&self, _: &str) {}
    fn wake_lead(&self, factory_id: &str) {
        self.woken.lock().unwrap().push(factory_id.to_string());
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    fake: Arc<FakeHost>,
    host: Host,
    owner: Owner,
    factory: Factory,
    lead: String,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&Repository {
        id: "r1".into(),
        path: dir.path().to_string_lossy().into(),
        name: "r1".into(),
        path_slug: "r1".into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: Some("main".into()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    })
    .unwrap();
    db.insert_workspace(&Workspace {
        id: "lead".into(),
        repository_id: "r1".into(),
        name: "lead".into(),
        branch_name: "claudette/lead".into(),
        worktree_path: Some("/tmp/lead".into()),
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    })
    .unwrap();
    let lead = db
        .default_session_id_for_workspace("lead")
        .unwrap()
        .unwrap();
    let (factory, _) = create_factory_with_lead(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead".into(),
            lead_session_id: None,
            name: "Alpha".into(),
            goal: "Ship".into(),
            recipe: default_recipe(),
            permissions: Default::default(),
            max_workers: 3,
            budget_usd: None,
            delivery_mode: None,
            integration_branch: None,
        },
        Vec::new(),
        NewLeadRun {
            role_id: "lead".into(),
            agent: Default::default(),
            permission: "full".into(),
            chat_session_id: lead.clone(),
            choice_reason: None,
        },
    )
    .unwrap();
    let fake = FakeHost::new(&path);
    Fx {
        _dir: dir,
        owner: Owner {
            db_path: path.clone(),
            woken: Mutex::default(),
        },
        host: fake.host(),
        fake,
        path,
        factory,
        lead,
    }
}

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    /// The owner sets the budget (or clears it), as the app and CLI do.
    fn budget(&self, budget: Option<f64>) {
        manage::update_factory_settings_with(
            &self.owner,
            &self.factory.id,
            FactorySettingsPatch {
                budget_usd: Some(budget),
                ..Default::default()
            },
        )
        .unwrap();
    }

    /// One more lead turn that cost `usd`.
    fn spend(&self, usd: f64) {
        let db = self.db();
        db.upsert_turn_usage(&TurnUsage {
            message_id: uuid::Uuid::new_v4().to_string(),
            chat_session_id: self.lead.clone(),
            workspace_id: "lead".into(),
            repository_id: Some("r1".into()),
            backend_id: None,
            backend_kind: None,
            harness: None,
            model: None,
            effort: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            subagent_tokens: None,
            cost_usd: Some(usd),
            cost_source: None,
            duration_ms: None,
            created_at: (chrono::Utc::now() + chrono::Duration::seconds(5)).to_rfc3339(),
        })
        .unwrap();
    }

    /// The owner adds a task: one pending wake item.
    fn owner_task(&self, title: &str) -> FactoryTask {
        manage::create_owner_factory_task_with(
            &self.owner,
            NewTask {
                factory_id: self.factory.id.clone(),
                title: title.into(),
                ..Default::default()
            },
        )
        .unwrap()
    }

    async fn deliver(&self) -> Delivery {
        let d = deliver_with(&self.host, &self.factory.id).await.unwrap();
        // The lead's turn ends at once.
        self.fake.set_idle(&self.lead);
        d
    }

    fn sends(&self) -> Vec<String> {
        sends_of(&self.fake)
    }

    fn open_actions(&self) -> Vec<String> {
        journal::list_open_owner_actions(&self.db(), &self.factory.id)
            .unwrap()
            .into_iter()
            .map(|e| e.body)
            .collect()
    }

    /// The notes claiming a final wake, one per budget value reached.
    fn final_wake_claims(&self) -> Vec<claudette::model::FactoryEvent> {
        self.db()
            .list_factory_events(&self.factory.id)
            .unwrap()
            .into_iter()
            .filter(|e| {
                e.data
                    .as_ref()
                    .and_then(|d| d.get("event"))
                    .and_then(|v| v.as_str())
                    == Some(BUDGET_FINAL_WAKE)
            })
            .collect()
    }

    fn pending(&self) -> usize {
        claudette::factory::orchestration::pending_wake(&self.db(), &self.factory.id)
            .unwrap()
            .map_or(0, |b| b.items.len())
    }
}

fn sends_of(fake: &FakeHost) -> Vec<String> {
    fake.sends()
        .into_iter()
        .map(|(_, prompt, _)| prompt)
        .collect()
}

const NOTICE: &str = "Budget reached: $";

#[tokio::test]
async fn at_the_budget_one_final_wake_goes_out_and_everything_after_waits() {
    let f = fx();
    f.budget(Some(10.0));
    f.spend(10.5);
    let first = f.owner_task("Export CSV");
    assert_eq!(f.deliver().await, Delivery::Sent);
    let sends = f.sends();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].contains(&first.id), "{}", sends[0]);
    assert!(
        sends[0].contains("Budget reached: $10.50 spent of $10.00.")
            && sends[0].contains("No run can be planned")
            && sends[0].contains("until the owner raises the budget")
            && sends[0].contains("record where things stand"),
        "{}",
        sends[0]
    );
    assert_eq!(f.pending(), 0);

    // Everything after it waits: an added task, and the owner's approval
    // of a task (D44 item 5), which is a wake like any other.
    let second = f.owner_task("Import CSV");
    let ask =
        journal::add_owner_action(&f.db(), &f.factory.id, Some(&first.id), "Approve").unwrap();
    manage::complete_factory_owner_action_with(&f.owner, &f.factory.id, ask.id, None).unwrap();
    for _ in 0..3 {
        assert_eq!(f.deliver().await, Delivery::BudgetHeld);
    }
    assert_eq!(f.sends().len(), 1, "nothing more was sent");
    assert_eq!(f.pending(), 2, "the items stay pending");

    // The app restarts: a fresh host and runtime over the same database.
    let restarted = FakeHost::new(&f.path);
    assert_eq!(
        deliver_with(&restarted.host(), &f.factory.id)
            .await
            .unwrap(),
        Delivery::BudgetHeld
    );
    assert!(sends_of(&restarted).is_empty());
    assert_eq!(f.final_wake_claims().len(), 1);

    // Raising the budget asks for a wake, and one message carries what
    // waited, with no budget line.
    let woken = f.owner.woken.lock().unwrap().len();
    f.budget(Some(25.0));
    assert_eq!(f.owner.woken.lock().unwrap().len(), woken + 1);
    assert_eq!(f.deliver().await, Delivery::Sent);
    let sends = f.sends();
    assert_eq!(sends.len(), 2);
    assert!(
        sends[1].contains(&second.id) && sends[1].contains("Owner completed action"),
        "{}",
        sends[1]
    );
    assert!(!sends[1].contains(NOTICE), "{}", sends[1]);
    assert_eq!(f.pending(), 0);
    // The raise closed the "budget reached" action itself, and that
    // closure is not the owner's: the lead got one completion line.
    assert!(f.open_actions().is_empty(), "{:?}", f.open_actions());
    assert_eq!(sends[1].matches("Owner completed action").count(), 1);

    // The higher budget, reached in turn, is a new crossing: one more
    // final wake, then held again.
    f.spend(20.0);
    f.owner_task("Third");
    assert_eq!(f.deliver().await, Delivery::Sent);
    assert!(f.sends()[2].contains("$30.50 spent of $25.00"));
    f.owner_task("Fourth");
    assert_eq!(f.deliver().await, Delivery::BudgetHeld);
    assert_eq!(f.sends().len(), 3);

    // Clearing the budget ends the hold too.
    f.budget(None);
    assert_eq!(f.deliver().await, Delivery::Sent);
    assert!(!f.sends()[3].contains(NOTICE));
}

#[tokio::test]
async fn a_factory_with_no_budget_or_under_it_is_woken_as_before() {
    let f = fx();
    f.spend(1_000.0);
    f.owner_task("One");
    assert_eq!(f.deliver().await, Delivery::Sent);
    f.budget(Some(2_000.0));
    f.owner_task("Two");
    assert_eq!(f.deliver().await, Delivery::Sent);
    for prompt in f.sends() {
        assert!(!prompt.contains(NOTICE), "{prompt}");
        assert!(prompt.ends_with(&format!(
            "{}\n</factory_update>",
            claudette::factory::orchestration::WAKE_FOOTER
        )));
    }
    assert!(f.open_actions().is_empty());
    assert!(f.final_wake_claims().is_empty());
}

#[tokio::test]
async fn the_owner_action_opens_when_the_hold_starts_and_only_once() {
    let f = fx();
    f.budget(Some(5.0));
    f.spend(5.0);
    // Nothing is pending (the lead's own turn crossed the budget): the
    // delivery its turn end asks for still opens the action.
    assert_eq!(f.deliver().await, Delivery::Nothing);
    let open = f.open_actions();
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(open[0].starts_with("Budget reached: $5.00 spent of $5.00."));
    assert_eq!(f.fake.updated.lock().unwrap().len(), 1, "announced once");
    assert!(f.sends().is_empty(), "no wake with nothing to tell");

    f.owner_task("One");
    assert_eq!(f.deliver().await, Delivery::Sent);
    f.owner_task("Two");
    assert_eq!(f.deliver().await, Delivery::BudgetHeld);
    assert_eq!(f.open_actions().len(), 1);

    // Closed by the owner without raising the budget: not re-opened by the
    // deliveries that keep finding the hold.
    let id = journal::list_open_owner_actions(&f.db(), &f.factory.id).unwrap()[0].id;
    journal::complete_owner_action(&f.db(), &f.factory.id, id, "").unwrap();
    assert_eq!(f.deliver().await, Delivery::BudgetHeld);
    assert!(f.open_actions().is_empty());
}

#[tokio::test]
async fn the_final_wake_waits_for_a_pause_a_stopped_lead_and_a_busy_one() {
    let f = fx();
    f.budget(Some(5.0));
    f.spend(6.0);
    let task = f.owner_task("One");
    let claimed = |f: &Fx| f.final_wake_claims().len();

    fstate::pause_factory(&f.db(), &f.factory.id).unwrap();
    assert_eq!(f.deliver().await, Delivery::NotAllowed);
    fstate::resume_factory(&f.db(), &f.factory.id).unwrap();

    lead_hold::hold_wakes(&f.db(), &f.factory).unwrap();
    assert_eq!(f.deliver().await, Delivery::Held);
    lead_hold::release_wakes(&f.db(), &f.factory, "message").unwrap();

    f.fake.set_live(
        &f.lead,
        SessionLiveness {
            busy: true,
            ..Default::default()
        },
    );
    assert_eq!(
        deliver_with(&f.host, &f.factory.id).await.unwrap(),
        Delivery::LeadBusy
    );
    assert_eq!(claimed(&f), 0, "none of them used up the final wake");
    assert!(f.sends().is_empty());

    f.fake.set_idle(&f.lead);
    assert_eq!(f.deliver().await, Delivery::Sent);
    assert_eq!(claimed(&f), 1);
    assert!(f.sends()[0].contains(&task.id) && f.sends()[0].contains(NOTICE));

    // An ended factory keeps its items and is not "held by the budget".
    f.owner_task("Two");
    claudette::factory::lead::complete_factory_with_lead(&f.db(), &f.factory.id).unwrap();
    assert_eq!(f.deliver().await, Delivery::NotAllowed);
}

#[tokio::test]
async fn a_final_wake_whose_send_fails_is_tried_again_a_few_times_only() {
    let f = fx();
    f.budget(Some(5.0));
    f.spend(5.0);
    f.owner_task("One");
    f.fake.fail.lock().unwrap().insert("send");
    for _ in 1..FINAL_WAKE_ATTEMPTS {
        let err = deliver_with(&f.host, &f.factory.id).await.unwrap_err();
        assert_eq!(err.code, super::codes::SEND_FAILED);
    }
    assert_eq!(f.pending(), 1, "the cursor did not move");
    // The backend is back: the wake goes out, once.
    f.fake.fail.lock().unwrap().clear();
    assert_eq!(f.deliver().await, Delivery::Sent);
    assert!(f.sends().last().unwrap().contains(NOTICE));
    assert_eq!(f.pending(), 0);
    f.owner_task("Two");
    assert_eq!(f.deliver().await, Delivery::BudgetHeld);

    // A backend that stays down is given up on: after the last attempt the
    // items wait for the budget like the rest, with no further sends.
    let g = fx();
    g.budget(Some(5.0));
    g.spend(5.0);
    g.owner_task("One");
    g.fake.fail.lock().unwrap().insert("send");
    for _ in 0..FINAL_WAKE_ATTEMPTS {
        deliver_with(&g.host, &g.factory.id).await.unwrap_err();
    }
    let attempts = g.fake.sends().len();
    assert_eq!(attempts as i64, FINAL_WAKE_ATTEMPTS);
    assert_eq!(g.deliver().await, Delivery::BudgetHeld);
    assert_eq!(g.fake.sends().len(), attempts);
    assert_eq!(g.pending(), 1);
}

/// The exactly-once action: two app processes (two hosts, each with its
/// own delivery lock) over one database deliver at the same moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_processes_delivering_at_once_send_one_final_wake() {
    for _ in 0..8 {
        let f = fx();
        f.budget(Some(5.0));
        f.spend(5.0);
        f.owner_task("One");
        let other = FakeHost::new(&f.path);
        // Hold both sends open so neither finishes before the other claims.
        *f.fake.send_delay.lock().unwrap() = std::time::Duration::from_millis(30);
        *other.send_delay.lock().unwrap() = std::time::Duration::from_millis(30);
        let (a, b) = tokio::join!(
            tokio::spawn({
                let (host, id) = (f.host.clone(), f.factory.id.clone());
                async move { deliver_with(&host, &id).await.unwrap() }
            }),
            tokio::spawn({
                let (host, id) = (other.host(), f.factory.id.clone());
                async move { deliver_with(&host, &id).await.unwrap() }
            }),
        );
        let mut outcomes = vec![a.unwrap(), b.unwrap()];
        outcomes.sort_by_key(|d| *d == Delivery::Sent);
        assert_eq!(outcomes, vec![Delivery::BudgetHeld, Delivery::Sent]);
        assert_eq!(f.sends().len() + sends_of(&other).len(), 1);
        assert_eq!(f.open_actions().len(), 1);
    }
}

/// The owner raises the budget while a delivery is under way, after it
/// read the hold and before it claims the final wake. The claim reads the
/// budget again, so the lead gets an ordinary wake: no "Budget reached"
/// line for a budget that no longer holds, and no claim used up.
#[tokio::test]
async fn a_budget_raised_during_a_delivery_sends_no_budget_reached_wake() {
    for raised_to in [Some(50.0), None] {
        let f = fx();
        f.budget(Some(10.0));
        f.spend(12.0);
        let task = f.owner_task("Export CSV");
        // The lead's liveness is read between the two.
        let fid = f.factory.id.clone();
        *f.fake.on_live_sessions.lock().unwrap() = Some(Arc::new(move |host: Host| {
            let fid = fid.clone();
            Box::pin(async move {
                let db = Database::open(host.db_path()).unwrap();
                fstate::update_factory_settings(
                    &db,
                    &fid,
                    FactorySettingsPatch {
                        budget_usd: Some(raised_to),
                        ..Default::default()
                    },
                )
                .unwrap();
            })
        }));
        assert_eq!(f.deliver().await, Delivery::Sent, "{raised_to:?}");
        let sends = f.sends();
        assert_eq!(sends.len(), 1);
        assert!(sends[0].contains(&task.id), "{}", sends[0]);
        assert!(!sends[0].contains(NOTICE), "{}", sends[0]);
        assert!(f.final_wake_claims().is_empty());
        assert_eq!(f.pending(), 0);
    }
}

/// Changed during a delivery to another budget that is still not enough:
/// the final wake goes out for the budget that holds now.
#[tokio::test]
async fn a_budget_changed_during_a_delivery_to_one_still_reached_names_the_new_one() {
    let f = fx();
    f.budget(Some(10.0));
    f.spend(12.0);
    f.owner_task("Export CSV");
    let fid = f.factory.id.clone();
    *f.fake.on_live_sessions.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let fid = fid.clone();
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            fstate::update_factory_settings(
                &db,
                &fid,
                FactorySettingsPatch {
                    budget_usd: Some(Some(11.0)),
                    ..Default::default()
                },
            )
            .unwrap();
        })
    }));
    assert_eq!(f.deliver().await, Delivery::Sent);
    let sends = f.sends();
    assert!(
        sends[0].contains("Budget reached: $12.00 spent of $11.00."),
        "{}",
        sends[0]
    );
    let claims = f.final_wake_claims();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].data.as_ref().unwrap()["budget_usd"], 11.0);
}

#[tokio::test]
async fn autonomous_lead_wakes_set_quiet_completion_and_budget_hold_notifies_owner() {
    let f = fx();
    f.budget(Some(10.0));
    f.spend(10.5);
    f.owner_task("Export CSV");
    assert_eq!(f.deliver().await, Delivery::Sent);

    let sends = f.fake.sends();
    assert_eq!(sends.len(), 1);
    assert!(
        sends[0].2.quiet_completion,
        "autonomous lead wake must set quiet_completion = true"
    );

    let notifications = f.fake.owner_notifications.lock().unwrap().clone();
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0].0, f.factory.id);
    assert!(
        notifications[0].1.contains("Budget reached"),
        "expected budget notification, got {:?}",
        notifications[0]
    );
    assert!(!notifications[0].2);
}
