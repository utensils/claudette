use super::*;

fn row(key: &str) -> EditorRow {
    EditorRow {
        key: key.into(),
        ..blank_row(0)
    }
}

#[test]
fn pristine_placeholder_is_only_an_untouched_new_row() {
    assert!(is_pristine_placeholder(&blank_row(1)));
    let mut r = blank_row(1);
    r.label = "Ticket".into();
    assert!(
        !is_pristine_placeholder(&r),
        "a cleared key mid-rename is not a placeholder"
    );
    let mut r = blank_row(1);
    r.ty = InputType::Boolean;
    assert!(!is_pristine_placeholder(&r));
    let mut r = blank_row(1);
    r.required = false;
    assert!(!is_pristine_placeholder(&r));
}

#[test]
fn row_to_field_trims_and_defaults_the_label_to_the_key() {
    let mut r = row(" TICKET ");
    r.placeholder = " ABC-1 ".into();
    r.min = "5".into(); // ignored for strings
    assert_eq!(
        row_to_field(&r).unwrap(),
        RepositoryInputField::String {
            key: "TICKET".into(),
            label: "TICKET".into(),
            description: None,
            default: None,
            placeholder: Some("ABC-1".into()),
            required: true,
        }
    );
    let mut b = row("FLAG");
    b.ty = InputType::Boolean;
    b.label = "Flag".into();
    b.default_bool = true;
    assert_eq!(
        row_to_field(&b).unwrap(),
        RepositoryInputField::Boolean {
            key: "FLAG".into(),
            label: "Flag".into(),
            description: None,
            default: Some(true),
            required: true,
        }
    );
}

#[test]
fn row_to_field_validates_keys_and_numbers() {
    assert_eq!(
        row_to_field(&row("1BAD")).unwrap_err(),
        "Input name \"1BAD\" must start with a letter or underscore."
    );
    let mut n = row("BUDGET");
    n.ty = InputType::Number;
    n.label = "Budget".into();
    n.min = "abc".into();
    assert_eq!(
        row_to_field(&n).unwrap_err(),
        "\"Budget\": min must be a number."
    );
    n.min = "10".into();
    n.max = "inf".into();
    assert_eq!(
        row_to_field(&n).unwrap_err(),
        "\"Budget\": max must be a number."
    );
    n.max = "2".into();
    assert_eq!(
        row_to_field(&n).unwrap_err(),
        "\"Budget\": min must be ≤ max."
    );
    n.max = "20".into();
    n.default_number = "x".into();
    assert_eq!(
        row_to_field(&n).unwrap_err(),
        "\"Budget\": default must be a number."
    );
    n.default_number = " 12.5 ".into();
    assert_eq!(
        row_to_field(&n).unwrap(),
        RepositoryInputField::Number {
            key: "BUDGET".into(),
            label: "Budget".into(),
            description: None,
            default: Some(12.5),
            min: Some(10.0),
            max: Some(20.0),
            step: None,
            unit: None,
            required: true,
        }
    );
}

#[test]
fn build_schema_drops_placeholders_holds_blank_keys_and_rejects_duplicates() {
    assert_eq!(build_schema(&[blank_row(0)]), Ok(Some(Vec::new())));
    let mut renaming = blank_row(1);
    renaming.label = "Ticket".into();
    assert_eq!(build_schema(&[row("A"), renaming]), Ok(None));
    assert_eq!(
        build_schema(&[row("A"), row("A")]).unwrap_err(),
        "Duplicate input name \"A\"."
    );
    let schema = build_schema(&[row("A"), blank_row(2), row("B")])
        .unwrap()
        .unwrap();
    assert_eq!(
        schema.iter().map(|f| f.key()).collect::<Vec<_>>(),
        ["A", "B"]
    );
}

#[test]
fn rows_round_trip_through_the_wire_shape() {
    let fields = vec![
        RepositoryInputField::Number {
            key: "N".into(),
            label: "Count".into(),
            description: Some("How many".into()),
            default: Some(3.0),
            min: Some(0.0),
            max: Some(2.5),
            step: None,
            unit: None,
            required: false,
        },
        RepositoryInputField::String {
            key: "S".into(),
            label: "S".into(),
            description: None,
            default: Some("x".into()),
            placeholder: None,
            required: true,
        },
    ];
    let rows: Vec<EditorRow> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| row_from_field(i as u64, f))
        .collect();
    assert_eq!(rows[0].default_number, "3");
    assert_eq!(rows[0].max, "2.5");
    assert_eq!(rows[0].ty, InputType::Number);
    // min 0 ≤ max 2.5 holds, so the schema comes back unchanged.
    assert_eq!(build_schema(&rows).unwrap().unwrap(), fields);
}

#[test]
fn flush_saves_valid_rows_and_reports_errors() {
    let mut ed = RequiredInputsUi::default();
    ed.load("repo-1", None);
    assert!(ed.rows.is_empty());
    ed.add_row();
    ed.rows[0].key = "TICKET".into();
    match ed.flush() {
        Some(Action::Repo(RepoAction::SaveRequiredInputs { repo_id, schema })) => {
            assert_eq!(repo_id, "repo-1");
            assert_eq!(schema.len(), 1);
        }
        other => panic!("expected a save, got {other:?}"),
    }
    ed.add_row();
    ed.rows[1].key = "TICKET".into();
    assert!(ed.flush().is_none());
    assert_eq!(
        ed.error.as_deref(),
        Some("Duplicate input name \"TICKET\".")
    );
    // Not mounted on a repo: nothing to save.
    ed.remount();
    ed.repo_id = None;
    assert!(ed.flush().is_none());
}

#[test]
fn on_saved_sets_the_error_for_the_shown_repo() {
    let mut s = AppState::default();
    s.settings_ui.agents.required.load("repo-1", None);
    on_saved(&mut s, "repo-1", Some("disk full".into()));
    assert_eq!(
        s.settings_ui.agents.required.error.as_deref(),
        Some("disk full")
    );
    on_saved(&mut s, "repo-1", None);
    assert_eq!(s.settings_ui.agents.required.error, None);
}

#[test]
fn leaving_saves_only_edited_rows() {
    let mut s = AppState::default();
    s.settings_ui.agents.required.load("r", None);
    flush(&mut s);
    assert!(s.actions.is_empty());
    let ed = &mut s.settings_ui.agents.required;
    ed.add_row();
    ed.rows[0].key = "TOKEN".into();
    flush(&mut s);
    flush(&mut s);
    assert_eq!(s.actions.len(), 1);
}
