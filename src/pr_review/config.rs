//! The `review` block of `.claudette.json`.

use serde::Deserialize;
use serde_json::Value;

/// The usable parts of the block. Blank values count as not set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewConfig {
    pub prompt: Option<String>,
    pub model: Option<String>,
    /// The backend `model` runs on. Only set together with `model`.
    pub backend_id: Option<String>,
    /// What was ignored, one sentence each.
    pub problems: Vec<String>,
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    review: Option<Value>,
}

/// Read the block from the file's text. `None` when it is missing or `null`.
/// Nothing in it can fail the file: a value of the wrong type is ignored and
/// named in `problems`, and unknown keys are ignored.
pub fn read_review(contents: &str) -> Option<ReviewConfig> {
    let problem = |text: String| format!("Ignoring {text} in .claudette.json");
    let block = match serde_json::from_str::<Probe>(contents) {
        Ok(probe) => probe.review?,
        Err(e) => {
            return Some(ReviewConfig {
                problems: vec![problem(format!("\"review\" ({e})"))],
                ..Default::default()
            });
        }
    };
    let Value::Object(block) = block else {
        return Some(ReviewConfig {
            problems: vec![problem("\"review\", which must be an object,".into())],
            ..Default::default()
        });
    };

    let mut problems = Vec::new();
    let mut text = |key: &str| match block.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => super::set_text(Some(s)),
        Some(_) => {
            problems.push(problem(format!("\"review.{key}\", which must be text,")));
            None
        }
    };
    let prompt = text("prompt");
    let model = text("model").map(|m| m.trim().to_string());
    // `backend` as in `factory.recipe` agents.
    let backend_id = text("backend_id")
        .or_else(|| text("backend"))
        .map(|b| b.trim().to_string());
    if backend_id.is_some() && model.is_none() {
        problems.push(problem(
            "\"review.backend_id\", which needs a \"review.model\",".into(),
        ));
    }
    Some(ReviewConfig {
        prompt,
        backend_id: backend_id.filter(|_| model.is_some()),
        model,
        problems,
    })
}

#[cfg(test)]
mod tests {
    use crate::config::load_config;

    fn load(json: &str) -> crate::config::ClaudetteConfig {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".claudette.json"), json).unwrap();
        load_config(dir.path()).unwrap().unwrap()
    }

    #[test]
    fn a_file_without_the_block_has_none() {
        assert_eq!(load(r#"{"instructions": "x"}"#).review, None);
        assert_eq!(load(r#"{"review": null}"#).review, None);
    }

    #[test]
    fn reads_the_block_and_ignores_unknown_keys() {
        let review = load(
            r#"{"review": {"prompt": "Look at {number}", "model": " opus ",
                "backend": "anthropic", "effort": 3}}"#,
        )
        .review
        .unwrap();
        assert_eq!(review.prompt.as_deref(), Some("Look at {number}"));
        assert_eq!(review.model.as_deref(), Some("opus"));
        assert_eq!(review.backend_id.as_deref(), Some("anthropic"));
        assert_eq!(review.problems, Vec::<String>::new());
    }

    /// Files written before this key existed may use `review` for something
    /// else; their scripts and instructions must keep loading.
    #[test]
    fn a_wrong_block_never_costs_the_rest_of_the_file() {
        for block in [r#""yes""#, "true", "[1]", r#"{}, "review": {}"#] {
            let config = load(&format!(
                r#"{{"scripts": {{"setup": "make"}}, "instructions": "i", "review": {block}}}"#
            ));
            assert_eq!(config.scripts.unwrap().setup.as_deref(), Some("make"));
            assert_eq!(config.instructions.as_deref(), Some("i"));
            let review = config.review.unwrap();
            assert_eq!(review.problems.len(), 1, "{block}");
            assert_eq!(config.warnings, review.problems);
            assert_eq!((review.prompt, review.model), (None, None));
        }
    }

    #[test]
    fn a_wrong_field_costs_only_itself() {
        let review = load(r#"{"review": {"prompt": ["a"], "model": "opus"}}"#)
            .review
            .unwrap();
        assert_eq!(review.prompt, None);
        assert_eq!(review.model.as_deref(), Some("opus"));
        assert_eq!(review.problems.len(), 1);
    }

    #[test]
    fn a_backend_without_a_model_is_ignored_and_said() {
        let review = load(r#"{"review": {"backend_id": "codex", "model": " "}}"#)
            .review
            .unwrap();
        assert_eq!((review.model, review.backend_id), (None, None));
        assert_eq!(review.problems.len(), 1);
    }
}
