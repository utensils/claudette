//! A factory's plan as a blueprint: what of its tasks is exported, and what
//! makes an imported plan unusable.

use std::collections::HashMap;

use crate::factory::setup::check_index_graph;
use crate::factory::state::clean_optional_role;
use crate::model::{FactoryTask, Recipe, RoleKind, TaskStage};

use super::{FactoryBlueprint, FactoryBlueprintTask};

/// The plan's unfinished tasks, in order. Whoever imports it would do a
/// finished task again, so those are left out, and nothing waits for them.
/// A role `recipe` no longer has is left out too.
pub(super) fn exported_tasks(
    tasks: Vec<FactoryTask>,
    recipe: &Recipe,
) -> Vec<FactoryBlueprintTask> {
    let open: Vec<FactoryTask> = tasks
        .into_iter()
        .filter(|t| t.stage != TaskStage::Done)
        .collect();
    let kept = |role: &Option<String>, kind| {
        clean_optional_role(recipe, role.as_deref(), kind)
            .ok()
            .flatten()
    };
    let positions: HashMap<String, usize> = open
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), i))
        .collect();
    open.into_iter()
        .map(|t| FactoryBlueprintTask {
            depends_on: t
                .depends_on
                .iter()
                .filter_map(|id| positions.get(id).copied())
                .collect(),
            implement_role: kept(&t.implement_role, RoleKind::Implement),
            review_role: kept(&t.review_role, RoleKind::Review),
            title: t.title,
            spec: t.spec,
            risk: t.risk,
            hot_files: t.hot_files,
            acceptance: t.acceptance,
            out_of_scope: t.out_of_scope,
        })
        .collect()
}

/// Problems with a blueprint's plan. A task may only name roles its recipe has.
pub(super) fn plan_issues(blueprint: &FactoryBlueprint) -> Vec<String> {
    let tasks = &blueprint.tasks;
    let mut issues = Vec::new();
    let graph: Vec<&[usize]> = tasks.iter().map(|t| t.depends_on.as_slice()).collect();
    if let Err(e) = check_index_graph(&graph, |i| tasks[i].title.as_str()) {
        issues.push(e.to_string());
    }
    for task in tasks {
        for (role, kind) in [
            (&task.implement_role, RoleKind::Implement),
            (&task.review_role, RoleKind::Review),
        ] {
            if let Err(e) = clean_optional_role(&blueprint.recipe, role.as_deref(), kind) {
                issues.push(format!("task {:?}: {e}", task.title));
            }
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::factory::recipe::default_recipe;

    fn task(id: &str, stage: TaskStage, depends_on: &[&str]) -> FactoryTask {
        FactoryTask {
            id: id.into(),
            factory_id: "f".into(),
            title: id.to_uppercase(),
            spec: String::new(),
            acceptance: Vec::new(),
            out_of_scope: format!("not {id}"),
            stage,
            blocked_reason: None,
            risk: TaskRisk::Routine,
            depends_on: depends_on.iter().map(|d| (*d).to_string()).collect(),
            hot_files: Vec::new(),
            workspace_id: None,
            issue_number: None,
            issue_url: None,
            pr_number: None,
            pr_url: None,
            implement_role: Some("removed".into()),
            review_role: Some("review".into()),
            sort_order: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn blueprint(tasks: Vec<FactoryBlueprintTask>) -> FactoryBlueprint {
        FactoryBlueprint {
            name: "Plant".into(),
            goal: "Grow".into(),
            delivery_mode: DeliveryMode::default(),
            max_workers: 2,
            budget_usd: None,
            permissions: FactoryPermissions::default(),
            recipe: default_recipe(),
            tasks,
        }
    }

    fn previewed(blueprint: &impl Serialize) -> FactoryBlueprintImportPreview {
        let db = Database::open_in_memory().unwrap();
        let raw = serde_json::json!({ "factories": [blueprint] }).to_string();
        preview_import(&db, &raw).unwrap().factories.remove(0)
    }

    #[test]
    fn the_plan_survives_without_its_finished_tasks() {
        let mut tasks = vec![
            task("a", TaskStage::Done, &[]),
            task("b", TaskStage::InReview, &["a"]),
            task("c", TaskStage::Backlog, &["a", "b"]),
        ];
        tasks[2].implement_role = Some("implement-risky".into());
        let tasks = exported_tasks(tasks, &default_recipe());
        let item = previewed(&blueprint(tasks));
        assert_eq!(item.issues, [""; 0]);
        let read = item.blueprint.tasks;
        let titles: Vec<_> = read.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["B", "C"]);
        assert_eq!(read[0].depends_on, [0usize; 0]);
        assert_eq!(read[1].depends_on, [0]);
        assert_eq!(read[1].out_of_scope, "not c");
        assert_eq!(read[0].implement_role, None);
        assert_eq!(read[1].implement_role.as_deref(), Some("implement-risky"));
        assert_eq!(read[1].review_role.as_deref(), Some("review"));
    }

    #[test]
    fn a_blueprint_exported_before_plans_were_kept_still_reads() {
        let mut old = serde_json::to_value(blueprint(Vec::new())).unwrap();
        old["tasks"] = serde_json::json!([{ "title": "Old", "spec": "s", "risk": "routine" }]);
        let item = previewed(&old);
        assert_eq!(item.issues, [""; 0]);
        assert_eq!(item.blueprint.tasks[0].depends_on, [0usize; 0]);
        assert_eq!(item.blueprint.tasks[0].implement_role, None);
    }

    #[test]
    fn a_plan_that_cannot_be_set_up_is_reported() {
        let mut tasks = exported_tasks(vec![task("a", TaskStage::Backlog, &[])], &default_recipe());
        tasks[0].depends_on = vec![4];
        tasks[0].review_role = Some("ghost".into());
        let issues = previewed(&blueprint(tasks)).issues;
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert!(issues[0].contains("only 1 tasks"), "{issues:?}");
        assert!(issues[1].contains("ghost"), "{issues:?}");
    }

    #[test]
    fn tasks_that_wait_for_each_other_are_reported() {
        let tasks = ["a", "b"].map(|id| task(id, TaskStage::Backlog, &[]));
        let mut tasks = exported_tasks(tasks.into(), &default_recipe());
        tasks[0].depends_on = vec![1];
        tasks[1].depends_on = vec![0];
        let issues = previewed(&blueprint(tasks)).issues;
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].contains("cycle"), "{issues:?}");
    }
}
