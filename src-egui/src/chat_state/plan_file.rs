//! Lazy, bounded plan previews. A path extracted from prose is untrusted.
//! Only read it after a click and a successful canonical agent-file check.
use std::{
    io::Read,
    path::Path,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Preview {
    value: Option<Arc<OnceLock<Result<String, ()>>>>,
    pub copy_when_ready: bool,
    pub copied_until: Option<f64>,
}

impl Preview {
    pub fn content(&self) -> Option<&Result<String, ()>> {
        self.value.as_ref()?.get()
    }
    pub fn loading(&self) -> bool {
        self.value.is_some() && self.content().is_none()
    }
    pub fn request(&mut self, ctx: &egui::Context, cs: &str, path: &str) {
        if self.loading() || matches!(self.content(), Some(Ok(_))) {
            return;
        }
        let slot = Arc::new(OnceLock::new());
        self.value = Some(slot.clone());
        let (cs, path) = (cs.to_owned(), path.to_owned());
        let repaint = ctx.clone();
        let background = slot.clone();
        if std::thread::Builder::new()
            .name("plan-preview".into())
            .spawn(move || {
                let _ = background.set(load(&cs, &path));
                repaint.request_repaint();
            })
            .is_err()
        {
            let _ = slot.set(Err(()));
        }
    }
}

/// The plan of chat `cs`, from the machine the chat runs on. Off the UI
/// thread and outside an async task.
pub(crate) fn load(cs: &str, path: &str) -> Result<String, ()> {
    use crate::backend::remote::{ids, route};
    match ids::conn(cs) {
        Some(conn) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ())?
            .block_on(route::read_plan(conn, path)),
        None => read(Path::new(path)),
    }
}

fn read(path: &Path) -> Result<String, ()> {
    use claudette::agent_files::{AgentFileKind, classify_agent_file};
    let Ok((file, AgentFileKind::Plan)) = classify_agent_file(path) else {
        return Err(());
    };
    const MAX_BYTES: u64 = 2 * 1024 * 1024;
    let metadata = file.metadata().map_err(|_| ())?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return Err(());
    }
    let mut plan = String::new();
    std::fs::File::open(file)
        .map_err(|_| ())?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut plan)
        .map_err(|_| ())?;
    if plan.len() as u64 > MAX_BYTES {
        return Err(());
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_untrusted_workspace_file_is_not_a_plan() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("plans").join("untrusted.md");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "text").unwrap();
        assert!(read(&file).is_err());
    }
}
