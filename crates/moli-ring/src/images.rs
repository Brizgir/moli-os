//! A doorbell's or camera's image, on demand. The camera is told to take
//! one now (`GET app-snaps.ring.com/snapshots/next/<id>?extras=force`, as
//! ring-client-api does; `PUT snapshots/update` no longer wakes a doorbell):
//! the answer comes with the image, seconds later. A device on battery wakes
//! up for it, and gives none while it records: then the last one Ring has
//! (`snapshots/timestamps`, `snapshots/image/<id>`) is given with its own
//! time, never as a new one. So one is asked seldom, only for the dashboard
//! or a message, one at a time.

use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use moli_core::DeviceId;
use moli_runtime::BoxFuture;
use moli_runtime::media::{Image, SnapshotSource};
use tokio::sync::{Mutex, mpsc};
use tokio::time::Instant;

use crate::api::{Client, Failure, SNAPS_HOST, Vault};
use crate::model::{self, RingDevice};

/// On battery: no new image asked within this of the last one.
const BATTERY_GAP: Duration = Duration::from_secs(60);
/// On mains: the same, shorter.
const MAINS_GAP: Duration = Duration::from_secs(15);
/// The camera has this long to take one (whoever asks waits 20 s in all).
const FORCED: Duration = Duration::from_secs(14);
/// An image taken this long before it was asked is as good as a new one.
const JUST_NOW: i64 = 5_000;

/// The account's client, shared with the driver's loop.
pub(crate) type Shared = Arc<Mutex<Client>>;

/// A new image's time, told to the driver's loop (it shows `image_at`).
pub(crate) type Taken = mpsc::UnboundedSender<(DeviceId, i64)>;

/// One device's images.
pub(crate) struct Images {
    client: Shared,
    vault: Arc<dyn Vault>,
    /// Ring's number for the device.
    id: u64,
    name: String,
    battery: bool,
    device: DeviceId,
    taken: Taken,
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    /// The last image read, and when Ring says it was taken.
    image: Option<(Option<i64>, Image)>,
    /// When one was last asked of Ring.
    asked: Option<Instant>,
    /// Whether the camera then took one: if not, it may be asked again
    /// sooner (it was recording).
    fresh: bool,
}

impl std::fmt::Debug for Images {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Images")
            .field("device", &self.device)
            .field("battery", &self.battery)
            .finish_non_exhaustive()
    }
}

impl Images {
    pub(crate) fn new(
        client: Shared,
        vault: Arc<dyn Vault>,
        d: &RingDevice,
        device: DeviceId,
        taken: Taken,
    ) -> Self {
        Self {
            client,
            vault,
            id: d.id,
            name: d.name.clone(),
            battery: d.on_battery(),
            device,
            taken,
            cache: Mutex::new(Cache::default()),
        }
    }

    /// `alert`: only an image from then on is good enough, whatever the gap.
    async fn take(&self, alert: Option<i64>) -> anyhow::Result<Image> {
        let mut cache = self.cache.lock().await;
        let gap = if self.battery && cache.fresh {
            BATTERY_GAP
        } else {
            MAINS_GAP
        };
        if let (Some(asked), Some((_, image))) = (cache.asked, &cache.image)
            && asked.elapsed() < gap
            && alert.is_none_or(|at| image.taken.is_some_and(|t| t >= at - JUST_NOW))
        {
            return Ok(image.clone());
        }
        cache.asked = Some(Instant::now());
        let now = || i64::try_from(moli_core::now_ms()).unwrap_or(i64::MAX);
        let since = alert.unwrap_or_else(now) - JUST_NOW;
        cache.fresh = false;
        if let Some((at, image)) = self.take_now(since).await? {
            cache.fresh = true;
            cache.image = Some((Some(at), image.clone()));
            let _ = self.taken.send((self.device.clone(), at));
            return Ok(image);
        }
        // It took none (recording, asleep): the last one Ring has will do.
        let ids = model::doorbot_ids(self.id);
        let answer = self
            .client
            .lock()
            .await
            .post(&*self.vault, "/clients_api/snapshots/timestamps", &ids)
            .await;
        let latest = match answer {
            Ok(a) => model::snapshot_taken(&a, self.id),
            Err(Failure::Other(e)) => {
                tracing::debug!(device = %self.name, error = %format!("{e:#}"), "ring snapshot time");
                None
            }
            Err(e) => bail!("{e}"),
        };
        // Nothing newer than the image kept: it stays, with its own time.
        if let Some((Some(had), image)) = &cache.image
            && latest.is_some_and(|t| t <= *had)
        {
            return Ok(image.clone());
        }
        let bytes = self
            .client
            .lock()
            .await
            .fetch(&*self.vault, &self.image_path(), "image/jpeg")
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        match bytes {
            Some(b) if b.starts_with(&[0xFF, 0xD8]) => {
                let image = Image {
                    content_type: "image/jpeg".into(),
                    bytes: b.to_vec(),
                    taken: latest,
                };
                cache.image = Some((latest, image.clone()));
                if let Some(at) = latest {
                    let _ = self.taken.send((self.device.clone(), at));
                }
                Ok(image)
            }
            // Ring has none right now (recording, asleep): the last one.
            _ => match &cache.image {
                Some((_, image)) => Ok(image.clone()),
                None => bail!(moli_i18n::tr!("pilotes.ring.aucune_image")),
            },
        }
    }

    /// An image taken since `since`, and when; `None` if the camera gave none
    /// in time.
    async fn take_now(&self, since: i64) -> anyhow::Result<Option<(i64, Image)>> {
        let path = format!("/snapshots/next/{}?after-ms={since}&extras=force", self.id);
        let ready = self
            .client
            .lock()
            .await
            .image_now(&*self.vault, &path)
            .await;
        let (net, request) = match ready {
            Ok(ready) => ready,
            Err(Failure::Other(e)) => {
                tracing::info!(device = %self.name, error = %format!("{e:#}"), "ring: no new image");
                return Ok(None);
            }
            Err(e) => bail!("{e}"),
        };
        let asked = Instant::now();
        let answer = tokio::time::timeout(FORCED, net.send_full(SNAPS_HOST, request)).await;
        let waited_ms = u64::try_from(asked.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (status, headers, bytes) = match answer {
            Ok(Ok(answer)) => answer,
            Ok(Err(e)) => {
                tracing::info!(device = %self.name, waited_ms, error = %format!("{e:#}"), "ring: no new image");
                return Ok(None);
            }
            Err(_) => {
                tracing::info!(device = %self.name, waited_ms, "ring: no new image in time");
                return Ok(None);
            }
        };
        let at = headers
            .get("x-time-millis")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<i64>().ok());
        match at {
            Some(at) if status.is_success() && at >= since && bytes.starts_with(&[0xFF, 0xD8]) => {
                tracing::info!(device = %self.name, waited_ms, "ring: new image");
                let image = Image {
                    content_type: "image/jpeg".into(),
                    bytes: bytes.to_vec(),
                    taken: Some(at),
                };
                Ok(Some((at, image)))
            }
            _ => {
                tracing::info!(
                    device = %self.name,
                    waited_ms,
                    status = status.as_u16(),
                    size = bytes.len(),
                    older_ms = at.map(|at| since - at),
                    "ring: no new image"
                );
                Ok(None)
            }
        }
    }

    fn image_path(&self) -> String {
        format!("/clients_api/snapshots/image/{}", self.id)
    }
}

impl SnapshotSource for Images {
    fn snapshot(&self) -> BoxFuture<'_, anyhow::Result<Image>> {
        Box::pin(self.take(None))
    }

    fn snapshot_since(&self, since: i64) -> BoxFuture<'_, anyhow::Result<Image>> {
        Box::pin(self.take(Some(since)))
    }
}
