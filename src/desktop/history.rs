use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Recording {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub folder: String,
    pub sources: String,
    pub profile: String,
    pub started_at: u64,
    pub elapsed: f64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct State {
    pub guide_seen: bool,
    #[serde(default)]
    pub system_preview_enabled: bool,
    pub recordings: Vec<Recording>,
}

impl State {
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let folder = path
            .parent()
            .ok_or_else(|| io::Error::other("Missing history folder"))?;
        fs::create_dir_all(folder)?;
        let mut draft = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(&mut draft, self)?;
        draft.flush()?;
        draft.as_file().sync_all()?;
        draft.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_reopens_and_corrupt_files_are_reported() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("AudioNote").join("history.json");
        assert!(!State::load(&path).unwrap().guide_seen);
        let state = State {
            guide_seen: true,
            system_preview_enabled: true,
            recordings: vec![Recording {
                id: "recording-1".into(),
                name: "recording.wav".into(),
                path: folder.path().join("recording.wav"),
                folder: "Music".into(),
                sources: "Mac".into(),
                profile: "WAV".into(),
                started_at: 1000,
                elapsed: 1.5,
            }],
        };
        state.save(&path).unwrap();
        let updated = State::load(&path).unwrap();
        assert!(updated.guide_seen);
        assert_eq!(updated.recordings[0].id, "recording-1");
        fs::write(&path, b"incomplete").unwrap();
        assert!(State::load(&path).is_err());
        assert_eq!(fs::read(path).unwrap(), b"incomplete");
    }
}
