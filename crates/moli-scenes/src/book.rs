//! The house's scenes and its rhythm, in `data/scenes.json`: written by a
//! person from the dashboard, read by the driver.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use anyhow::Context as _;
use moli_core::DeviceId;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::{Rhythm, Scene, check};

/// More would not fit a page, nor a mind.
const MAX_SCENES: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Data {
    pub scenes: Vec<Scene>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rhythm: Option<Rhythm>,
}

impl Data {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.scenes.is_empty() && self.rhythm.is_none()
    }

    /// Every light a scene or the rhythm names.
    #[must_use]
    pub fn lights(&self) -> HashSet<DeviceId> {
        let scenes = self
            .scenes
            .iter()
            .flat_map(|s| s.lights.iter().map(|l| l.id.as_str()));
        let rhythm = self
            .rhythm
            .iter()
            .flat_map(|r| r.lights.iter().map(String::as_str));
        scenes.chain(rhythm).map(DeviceId::from).collect()
    }

    pub fn check(&self) -> Result<(), String> {
        if self.scenes.len() > MAX_SCENES {
            return Err(format!("{MAX_SCENES} scenes at most"));
        }
        check(&self.scenes, self.rhythm.as_ref())
    }
}

/// Shared by the driver and the dashboard's API.
#[derive(Clone, Debug)]
pub struct Book(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    path: PathBuf,
    data: RwLock<Arc<Data>>,
    changed: watch::Sender<()>,
}

impl Book {
    /// An unreadable file is an error: writing over it would lose the scenes.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let data: Data = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is not readable", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Data::default(),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        data.check()
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        Ok(Self(Arc::new(Inner {
            path: path.to_owned(),
            data: RwLock::new(Arc::new(data)),
            changed: watch::Sender::new(()),
        })))
    }

    #[must_use]
    pub fn data(&self) -> Arc<Data> {
        Arc::clone(&self.0.data.read().unwrap_or_else(PoisonError::into_inner))
    }

    pub(crate) fn changed(&self) -> watch::Receiver<()> {
        self.0.changed.subscribe()
    }

    /// Changes the scenes, on disk first. `Err(Ok(why))`: what was asked is
    /// wrong; `Err(Err(e))`: the disk. Run on a blocking worker.
    pub fn update(
        &self,
        change: impl FnOnce(&mut Data) -> Result<(), String>,
    ) -> Result<Arc<Data>, Result<String, anyhow::Error>> {
        let next = {
            let mut now = self.0.data.write().unwrap_or_else(PoisonError::into_inner);
            let mut next = (**now).clone();
            change(&mut next).map_err(Ok)?;
            next.check().map_err(Ok)?;
            self.write(&next).map_err(Err)?;
            *now = Arc::new(next);
            Arc::clone(&now)
        };
        self.0.changed.send_replace(());
        Ok(next)
    }

    fn write(&self, data: &Data) -> anyhow::Result<()> {
        let temporary = self.0.path.with_extension("json.new");
        std::fs::write(&temporary, serde_json::to_vec_pretty(data)?)?;
        std::fs::File::open(&temporary)?.sync_all()?;
        std::fs::rename(&temporary, &self.0.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Step;

    fn evening() -> Scene {
        serde_json::from_str::<Scene>(
            r#"{ "id": "soiree", "name": "Soirée", "lights": [{ "id": "hue:a", "off": true }] }"#,
        )
        .unwrap()
    }

    #[test]
    fn scenes_survive_a_restart_and_a_wrong_one_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("moli-scenes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scenes.json");
        let _ = std::fs::remove_file(&path);
        let book = Book::open(&path).unwrap();
        assert!(book.data().is_empty());
        let heard = book.changed();
        book.update(|d| {
            d.scenes.push(evening());
            Ok(())
        })
        .unwrap();
        assert!(heard.has_changed().unwrap());
        // Twice the same id.
        let twice = book.update(|d| {
            d.scenes.push(evening());
            Ok(())
        });
        assert!(matches!(twice, Err(Ok(_))));
        assert_eq!(book.data().scenes, [evening()]);
        assert_eq!(*Book::open(&path).unwrap().data(), *book.data());
        // A file nobody can read is never replaced by an empty one.
        std::fs::write(&path, "{ oops").unwrap();
        assert!(Book::open(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_step_written_back_says_only_what_it_asks() {
        let step: Step = serde_json::from_str(r#"{ "id": "hue:a", "off": true }"#).unwrap();
        assert_eq!(
            serde_json::to_string(&step).unwrap(),
            r#"{"id":"hue:a","off":true}"#
        );
    }
}
