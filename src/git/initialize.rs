//! Create a local project for the Add repository dialog.
use std::path::{Path, PathBuf};

use super::run_git;

/// A fresh project owned by this operation until registration succeeds.
/// Existing directories, even empty ones, are never reused or removed.
pub struct NewProject {
    path: PathBuf,
    registered: bool,
}

impl NewProject {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn registered(mut self) {
        self.registered = true;
    }
}

impl Drop for NewProject {
    fn drop(&mut self) {
        if !self.registered && self.path.canonicalize().is_ok_and(|p| p == self.path) {
            // Limit failure cleanup to our Git metadata. If another process
            // placed files in this folder, the final remove_dir will fail.
            let _ = std::fs::remove_dir_all(self.path.join(".git"));
            let _ = std::fs::remove_dir(&self.path);
        }
    }
}

pub async fn initialize_project(parent: &Path, name: &str) -> Result<NewProject, String> {
    let name = name.trim();
    if !matches!(
        Path::new(name).components().next(),
        Some(std::path::Component::Normal(_))
    ) || name.eq_ignore_ascii_case(".git")
        || name.contains(['/', '\\', '\0'])
    {
        return Err("Invalid project name".into());
    }
    if parent.as_os_str().is_empty() {
        return Err("Choose a parent directory".into());
    }
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("Invalid parent directory: {e}"))?;
    let path = parent.join(name);
    std::fs::create_dir(&path).map_err(|e| format!("Failed to create directory: {e}"))?;
    let project = NewProject {
        path,
        registered: false,
    };
    let dir = project
        .path
        .to_str()
        .ok_or_else(|| "Invalid project path".to_string())?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "--local", "user.email", "claudette@localhost"],
        &["config", "--local", "user.name", "Claudette"],
        &["commit", "--allow-empty", "-m", "init"],
    ] {
        run_git(dir, args).await.map_err(|e| e.to_string())?;
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn project_creation_has_one_component_and_never_reuses_an_existing_directory() {
        let parent = tempfile::tempdir().unwrap();
        let existing = parent.path().join("existing");
        std::fs::create_dir(&existing).unwrap();
        assert!(initialize_project(parent.path(), "existing").await.is_err());
        assert!(existing.read_dir().unwrap().next().is_none());
        let sentinel = existing.join("keep.txt");
        std::fs::write(&sentinel, "keep").unwrap();
        for name in [
            "",
            "  ",
            ".",
            "..",
            ".git",
            ".GIT",
            "../escape",
            "a/b",
            "a\\b",
            "bad\0name",
            "existing",
        ] {
            assert!(
                initialize_project(parent.path(), name).await.is_err(),
                "{name:?}"
            );
        }
        assert_eq!(std::fs::read_to_string(sentinel).unwrap(), "keep");
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn registration_failure_cleans_up_only_the_fresh_metadata() {
        let parent = tempfile::tempdir().unwrap();
        let project = initialize_project(parent.path(), "my fixture")
            .await
            .unwrap();
        let dir = project.path().to_path_buf();
        drop(project);
        assert!(!dir.exists());
        let project = initialize_project(parent.path(), "my fixture")
            .await
            .unwrap();
        let file = project.path().join("my-file");
        std::fs::write(&file, "added by someone else").unwrap();
        drop(project);
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            "added by someone else"
        );
    }
}
