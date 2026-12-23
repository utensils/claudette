//! The cache is shared with installed Tauri versions. Inspect only names and sizes
//! on startup. The download runs exclusively in response to the setup button.
use super::{Event, VoiceUpdate, Worker};
use std::path::{Path, PathBuf};

pub(crate) const CACHE: &str = "models/voice/distil-whisper-large-v3";
const STATUS_KEY: &str = "voice:voice-distil-whisper-candle:model_status";
const FILES: [(&str, u64, &str); 5] = [
    (
        "config.json",
        1372,
        "ef5ee106790d92c963ffba0f80c2986fb2ce7bd24593cb93d851b72c037e4ad0",
    ),
    (
        "generation_config.json",
        4247,
        "8350daa60c321d1f5a7996a3189a37d88d6fbc1bd69a3c3fe172361afa6086b5",
    ),
    (
        "preprocessor_config.json",
        340,
        "7ccc62c6f2765af1f3b46c00c9b5894426835a05021c8b9c01eecb6dfb542711",
    ),
    (
        "tokenizer.json",
        2480617,
        "6d8cbd7cd0d8d5815e478dac67b85a26bbe77c1f5e0c6d76d1ce2abc0e5f21ca",
    ),
    (
        "model.safetensors",
        1512874472,
        "065e3775409aa2fb0e6893a91f7210d3f4c930536ab79acaa56dafbf7be3a475",
    ),
];

#[derive(Debug, Default, Clone)]
pub struct State {
    pub worker: bool,
    pub installed: bool,
    pub has_files: bool,
    pub progress: Option<u8>,
    /// The file being fetched, while `progress` is set.
    pub file: &'static str,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Download,
    Remove,
}

fn metadata(path: &Path) -> Result<Option<std::fs::Metadata>, String> {
    match path.symlink_metadata() {
        Ok(m) if m.is_symlink() => Err("The offline voice cache contains a symbolic link.".into()),
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn cache(home: &Path) -> Result<PathBuf, String> {
    let mut dir = home.to_owned();
    for name in Path::new(CACHE) {
        dir.push(name);
        if metadata(&dir)?.is_some_and(|m| !m.is_dir()) {
            return Err("Invalid voice model directory.".into());
        }
    }
    Ok(dir)
}

fn inspect(home: &Path) -> Result<(bool, bool), String> {
    let dir = cache(home)?;
    let (mut ready, mut any) = (true, false);
    for (name, ..) in FILES {
        let Some(m) = metadata(&dir.join(name))? else {
            ready = false;
            continue;
        };
        if !m.is_file() {
            return Err(format!("Unexpected voice cache entry for {name}."));
        }
        any = true;
        ready &= if name == "model.safetensors" {
            m.len() >= 100_000_000
        } else {
            m.len() > 0
        };
    }
    Ok((ready, any))
}

fn remove(home: &Path) -> Result<(), String> {
    inspect(home)?;
    let dir = cache(home)?;
    for (name, ..) in FILES {
        if let Err(e) = std::fs::remove_file(dir.join(name))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e.to_string());
        }
    }
    // Other apps may have files alongside the model.
    let _ = std::fs::remove_dir(dir);
    Ok(())
}

pub(super) fn worker() -> Option<PathBuf> {
    if cfg!(all(target_os = "macos", not(claudette_speech_bridge))) {
        return None;
    }
    let path = std::env::current_exe()
        .ok()?
        .with_file_name(format!("claudette-voice{}", std::env::consts::EXE_SUFFIX));
    metadata(&path)
        .ok()
        .flatten()
        .filter(|m| m.is_file())
        .map(|_| path)
}

#[cfg(any(test, not(target_os = "macos"), claudette_speech_bridge))]
pub(super) fn paths() -> Result<(PathBuf, PathBuf), String> {
    let exe = worker().ok_or("This build lacks the local voice worker.")?;
    let home = claudette::path::claudette_home();
    if !inspect(&home)?.0 {
        return Err("Download Distil-Whisper in Settings → Plugins first.".into());
    }
    Ok((exe, cache(&home)?))
}

fn read_state() -> State {
    let mut state = State {
        worker: worker().is_some(),
        ..Default::default()
    };
    match inspect(&claudette::path::claudette_home()) {
        Ok((ready, any)) => {
            state.installed = ready;
            state.has_files = any;
        }
        Err(e) => state.error = Some(e),
    }
    state
}

fn update(w: &Worker, state: State) {
    w.emitter
        .emit(Event::Voice(Box::new(VoiceUpdate::Model(state))));
}

pub(super) static ACCESS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn refresh(w: &Worker) {
    let Ok(_lock) = ACCESS.try_lock() else { return };
    if let Ok(state) = crate::backend::blocking(read_state).await {
        update(w, state);
    }
}

async fn status(w: &Worker, value: String) -> Result<(), String> {
    crate::backend::with_db(w, move |db| {
        db.set_app_setting(STATUS_KEY, &value)
            .map_err(|e| e.to_string())
    })
    .await
}

pub(super) async fn run(w: &Worker, task: Task) {
    let Ok(_lock) = ACCESS.try_lock() else {
        let mut state = read_state();
        state.error =
            Some("The offline voice model is busy. Try again when transcription finishes.".into());
        update(w, state);
        return;
    };
    let home = claudette::path::claudette_home();
    let result = match task {
        Task::Remove => crate::backend::blocking(move || remove(&home))
            .await
            .map_err(|e| e.to_string())
            .and_then(|v| v),
        Task::Download => download(w, &home).await,
    };
    let mut state = crate::backend::blocking(read_state)
        .await
        .unwrap_or_default();
    let value = match result {
        Err(e) => {
            state.error = Some(e.clone());
            format!("error:{e}")
        }
        Ok(()) if state.installed => "installed".to_string(),
        Ok(()) => "not-installed".to_string(),
    };
    if let Err(e) = status(w, value).await {
        state.error = Some(e)
    }
    update(w, state);
}

#[cfg(all(target_os = "macos", not(claudette_speech_bridge)))]
async fn download(_: &Worker, _: &Path) -> Result<(), String> {
    Err("Offline recording is unavailable in this build.".into())
}

#[cfg(any(not(target_os = "macos"), claudette_speech_bridge))]
async fn download(w: &Worker, home: &Path) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;
    const URL: &str = "https://huggingface.co/distil-whisper/distil-large-v3/resolve/8d451f7dd78e428d06b6b2f4ee2b2b43f24932f5";
    let mut state = read_state();
    if !state.worker {
        return Err("This build lacks the local voice worker.".into());
    }
    if inspect(home)?.0 {
        return Ok(());
    }
    let dir = cache(home)?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    status(w, "downloading".into()).await?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(std::time::Duration::from_secs(90))
        .build()
        .map_err(|e| e.to_string())?;
    let total = FILES.iter().map(|v| v.1).sum::<u64>();
    let mut received = 0;
    let mut validated = Vec::new();
    for (name, size, hash) in FILES {
        let mut response = client
            .get(format!("{URL}/{name}"))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("Could not download {name}. {}", e.without_url()))?;
        let (file, path) = tempfile::NamedTempFile::new_in(&dir)
            .map_err(|e| e.to_string())?
            .into_parts();
        let mut file = tokio::fs::File::from_std(file);
        let mut digest = Sha256::new();
        let mut count = 0;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| e.without_url().to_string())?
        {
            count += chunk.len() as u64;
            if count > size {
                return Err(format!("{name} exceeds the expected size."));
            }
            digest.update(&chunk);
            file.write_all(&chunk).await.map_err(|e| e.to_string())?;
            received += chunk.len() as u64;
            let pct = (received * 100 / total) as u8;
            if state.progress != Some(pct) || state.file != name {
                state.progress = Some(pct);
                state.file = name;
                update(w, state.clone());
            }
        }
        file.flush().await.map_err(|e| e.to_string())?;
        if count != size || hex::encode(digest.finalize()) != hash {
            return Err(format!("Verification failed for {name}."));
        }
        validated.push((path, dir.join(name)));
    }
    // Leave the existing cache untouched on any network or validation error.
    inspect(home)?;
    for (file, dest) in validated {
        file.persist(dest).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognizes_existing_model_and_removes_only_owned_files() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let dir = cache(home).unwrap();
        assert_eq!(inspect(home), Ok((false, false)));
        assert!(!dir.exists());
        std::fs::create_dir_all(&dir).unwrap();
        for (name, ..) in FILES {
            std::fs::write(dir.join(name), b"{}").unwrap();
        }
        assert_eq!(inspect(home), Ok((false, true)));
        let weights = dir.join("model.safetensors");
        std::fs::File::create(weights)
            .unwrap()
            .set_len(100_000_000)
            .unwrap();
        assert_eq!(inspect(home), Ok((true, true)));
        std::fs::write(dir.join("notes"), "keep").unwrap();
        remove(home).unwrap();
        assert_eq!(inspect(home), Ok((false, false)));
        assert_eq!(std::fs::read_to_string(dir.join("notes")).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[test]
    fn voice_cleanup_refuses_links_and_leaves_other_files_alone() {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let outside = tempfile::tempdir().unwrap();
        let path = outside.path().join("config.json");
        std::fs::write(&path, "saved").unwrap();
        symlink(outside.path(), home.join("models")).unwrap();
        assert!(remove(home).is_err());
        std::fs::remove_file(home.join("models")).unwrap();
        let dir = cache(home).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), "real").unwrap();
        symlink(&path, dir.join("tokenizer.json")).unwrap();
        assert!(remove(home).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("config.json")).unwrap(),
            "real"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "saved");
    }
}
