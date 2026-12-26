//! What the bridge answers and orders: the house as the hub tells it, and
//! what was just asked while a device has not answered yet (a voice
//! assistant reads the lamp back right after its order; told « still off »,
//! it says the lamp does not respond).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use moli_core::{DeviceId, Kind, Origin, PointId, Value};
use moli_runtime::Hub;

use crate::expose::{Carried, Choice, Shape, carried, number};

/// Who the journal names.
pub const ACTOR: &str = "Assistant vocal (Matter)";
/// A lamp answers within a second; past this, what the device says wins.
const LAMP_ANSWERS: Duration = Duration::from_secs(4);
/// A shutter's whole course.
const SHUTTER_ARRIVES: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct House(Arc<Inner>);

struct Inner {
    hub: Hub,
    /// The hub's orders run there: the bridge has a thread of its own.
    runtime: tokio::runtime::Handle,
    choice: Mutex<Choice>,
    carried: RwLock<Vec<Carried>>,
    /// What was asked, and until when it is believed.
    asked: Mutex<HashMap<PointId, (Value, Instant)>>,
    /// An order was refused or failed: the bridge tells the truth again.
    failed: tokio::sync::Notify,
}

impl House {
    pub fn new(hub: Hub, runtime: tokio::runtime::Handle, choice: Choice) -> Self {
        let list = carried(&hub, &choice);
        Self(Arc::new(Inner {
            hub,
            runtime,
            choice: Mutex::new(choice),
            carried: RwLock::new(list),
            asked: Mutex::default(),
            failed: tokio::sync::Notify::new(),
        }))
    }

    pub fn hub(&self) -> &Hub {
        &self.0.hub
    }

    pub fn choice(&self) -> Choice {
        self.0
            .choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn choose(&self, choice: Choice) {
        *self.0.choice.lock().unwrap_or_else(PoisonError::into_inner) = choice;
    }

    pub fn carried(&self) -> Vec<Carried> {
        self.0
            .carried
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Looks at the house again: a device renamed, gone, or moved to a
    /// protected room. Whether what is carried changed.
    pub fn refresh(&self) -> bool {
        let list = carried(&self.0.hub, &self.choice());
        let mut now = self
            .0
            .carried
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let changed = *now != list;
        *now = list;
        changed
    }

    /// The endpoint a point belongs to.
    pub fn endpoint_of(&self, point: &PointId) -> Option<u16> {
        self.device_endpoint(&point.split()?.0)
    }

    pub fn device_endpoint(&self, device: &DeviceId) -> Option<u16> {
        self.0
            .carried
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|c| c.id == *device)
            .map(|c| c.endpoint)
    }

    pub fn at(&self, endpoint: u16) -> Option<Carried> {
        self.0
            .carried
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|c| c.endpoint == endpoint)
            .cloned()
    }

    pub async fn order_failed(&self) {
        self.0.failed.notified().await;
    }

    pub fn reachable(&self, endpoint: u16) -> bool {
        self.at(endpoint).is_some_and(|c| {
            self.0
                .hub
                .device(&c.id)
                .is_some_and(|view| view.online != Some(false))
        })
    }

    /// What was asked a moment ago, else what the device says.
    fn shown(&self, point: &PointId) -> Option<Value> {
        let asked = self
            .0
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(point)
            .filter(|(_, until)| Instant::now() < *until)
            .map(|(value, _)| value.clone());
        asked.or_else(|| self.0.hub.state(point).map(|s| s.value))
    }

    /// Forgets what is no longer believed; the endpoints whose answer may
    /// have changed with it.
    pub fn settle(&self) -> Vec<u16> {
        let mut over = Vec::new();
        self.0
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|point, (_, until)| {
                let believed = Instant::now() < *until;
                if !believed {
                    over.push(point.clone());
                }
                believed
            });
        over.iter().filter_map(|p| self.endpoint_of(p)).collect()
    }

    pub fn is_on(&self, endpoint: u16) -> Option<bool> {
        let (Shape::Light { on, .. } | Shape::Plug { on }) = self.at(endpoint)?.shape else {
            return None;
        };
        Some(self.shown(&on) == Some(Value::Bool(true)))
    }

    /// A lamp's brightness, in percent.
    pub fn brightness(&self, endpoint: u16) -> Option<f64> {
        let Shape::Light { level, .. } = self.at(endpoint)?.shape else {
            return None;
        };
        number(&self.shown(&level)?)
    }

    /// How far a shutter is open, in percent, as it says.
    pub fn open(&self, endpoint: u16) -> Option<f64> {
        let Shape::Shutter { position, .. } = self.at(endpoint)?.shape else {
            return None;
        };
        number(&self.0.hub.state(&position)?.value)
    }

    /// Where a shutter goes: what was asked while it moves, else where it is.
    pub fn target(&self, endpoint: u16) -> Option<f64> {
        let Shape::Shutter { position, .. } = self.at(endpoint)?.shape else {
            return None;
        };
        number(&self.shown(&position)?)
    }

    pub fn switch(&self, endpoint: u16, on: bool) -> bool {
        match self.at(endpoint).map(|c| c.shape) {
            Some(Shape::Light { on: point, .. } | Shape::Plug { on: point }) => {
                self.order(vec![(point, Value::Bool(on))], LAMP_ANSWERS);
                true
            }
            _ => false,
        }
    }

    /// Dims a lamp; `light`: and switches it on.
    pub fn dim(&self, endpoint: u16, percent: f64, light: bool) -> bool {
        let Some(Carried {
            id,
            shape: Shape::Light { on, level },
            ..
        }) = self.at(endpoint)
        else {
            return false;
        };
        let mut orders = Vec::new();
        if light && self.is_on(endpoint) != Some(true) {
            orders.push((on, Value::Bool(true)));
        }
        // A lamp has a floor (a Hue lamp's is 5 %, another's 1 %).
        let floor = self
            .0
            .hub
            .device(&id)
            .and_then(|view| match view.device.point("brightness")?.kind {
                Kind::Numeric { min, .. } => min,
                _ => None,
            })
            .unwrap_or(1.0)
            .max(1.0);
        orders.push((level, Value::Float(percent.max(floor).min(100.0))));
        self.order(orders, LAMP_ANSWERS);
        true
    }

    /// Moves a shutter to `open` percent.
    pub fn move_to(&self, endpoint: u16, open: f64) -> bool {
        let Some(Shape::Shutter { position, .. }) = self.at(endpoint).map(|c| c.shape) else {
            return false;
        };
        self.order(
            vec![(position, Value::Float(open.clamp(0.0, 100.0)))],
            SHUTTER_ARRIVES,
        );
        true
    }

    pub fn stop(&self, endpoint: u16) -> bool {
        let Some(Shape::Shutter { position, control }) = self.at(endpoint).map(|c| c.shape) else {
            return false;
        };
        self.forget(&position);
        self.order(vec![(control, Value::from("stop"))], Duration::ZERO);
        true
    }

    fn forget(&self, point: &PointId) {
        self.0
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(point);
    }

    /// One after the other, as an agent under the guard: a voice proves
    /// nobody's identity. What fails is forgotten, so the truth shows.
    fn order(&self, orders: Vec<(PointId, Value)>, believed: Duration) {
        {
            let mut asked = self.0.asked.lock().unwrap_or_else(PoisonError::into_inner);
            let until = Instant::now() + believed;
            for (point, value) in &orders {
                asked.insert(point.clone(), (value.clone(), until));
            }
        }
        let house = self.clone();
        self.0.runtime.spawn(async move {
            for (point, value) in orders {
                let sent = house
                    .0
                    .hub
                    .command(&point, value, Origin::Api, Some(ACTOR.to_owned()))
                    .await;
                if let Err(e) = sent {
                    tracing::warn!(%point, error = %e, "matter: order not carried out");
                    house.forget(&point);
                    house.0.failed.notify_one();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use moli_core::{Access, Device, InstanceId, PointSpec, Semantic};
    use moli_runtime::guard::GuardPolicy;
    use moli_runtime::{BoxFuture, Driver, DriverCtx, HubOptions, LabelPatch, spawn_driver};
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::expose::{Refusal, candidates};

    /// A house: lamps, a shutter, a gate, a television.
    #[derive(Debug)]
    struct Fake;

    fn point(key: &str, kind: Kind, semantic: Semantic) -> PointSpec {
        PointSpec {
            key: key.into(),
            label: key.into(),
            kind,
            access: Access {
                read: true,
                write: true,
            },
            unit: None,
            semantic,
        }
    }

    const PERCENT: Kind = Kind::Numeric {
        min: Some(5.0),
        max: Some(100.0),
        step: None,
    };

    fn moves(semantic: Semantic) -> Vec<PointSpec> {
        let words = ["open", "close", "stop"].map(Into::into).to_vec();
        vec![
            point("control", Kind::Enum { values: words }, semantic),
            point(
                "percent_control",
                Kind::Numeric {
                    min: Some(0.0),
                    max: Some(100.0),
                    step: None,
                },
                Semantic::Other,
            ),
        ]
    }

    impl Driver for Fake {
        fn kind(&self) -> &'static str {
            "fake"
        }

        fn run<'a>(&'a self, ctx: &'a mut DriverCtx) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async move {
                let light = || {
                    vec![
                        point("on", Kind::Binary, Semantic::OnOff),
                        point("brightness", PERCENT, Semantic::Other),
                    ]
                };
                let tv = vec![
                    point("on", Kind::Binary, Semantic::OnOff),
                    point("key", Kind::Text, Semantic::Other),
                ];
                for (name, room, points) in [
                    ("lamp", "Salon", light()),
                    ("bedside", "Chambre", light()),
                    (
                        "plug",
                        "Salon",
                        vec![point("switch", Kind::Binary, Semantic::OnOff)],
                    ),
                    ("shutter", "Salon", moves(Semantic::Other)),
                    ("gate", "Salon", moves(Semantic::Control)),
                    ("tv", "Salon", tv),
                ] {
                    let id = ctx.device_id(name);
                    ctx.upsert_device(Device {
                        id: id.clone(),
                        instance: ctx.instance().clone(),
                        native_name: name.into(),
                        manufacturer: None,
                        model: None,
                        description: None,
                        native_room: Some(room.into()),
                        members: Vec::new(),
                        points,
                    });
                }
                let lamp = ctx.device_id("lamp");
                ctx.set_state(&lamp, "on", Value::Bool(false));
                ctx.set_state(&lamp, "brightness", Value::Float(80.0));
                let shutter = ctx.device_id("shutter");
                ctx.set_state(&shutter, "percent_control", Value::Float(100.0));
                ctx.ready();
                while let Some(cmd) = ctx.next_command().await {
                    // The shutter takes its time: it only accepts.
                    if &*cmd.key != "percent_control" {
                        ctx.set_state(&cmd.device.id, &cmd.key, cmd.value.clone());
                    }
                    cmd.reply(Ok(()));
                }
                Ok(())
            })
        }
    }

    async fn hub() -> Hub {
        let hub = Hub::new(HubOptions {
            guard: GuardPolicy {
                protected_rooms: vec!["Chambre".into()],
                ..GuardPolicy::default()
            },
            ..HubOptions::default()
        })
        .unwrap();
        spawn_driver(
            &hub,
            InstanceId::from("fake"),
            Arc::new(Fake),
            CancellationToken::new(),
        );
        for _ in 0..200 {
            if hub
                .state(&PointId::from("fake:shutter/percent_control"))
                .is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        hub
    }

    fn all(hub: &Hub) -> Choice {
        let mut choice = Choice::default();
        choice.enabled = true;
        // Everything, even what is refused: a hand-edited file.
        choice.choose(
            hub.snapshot()
                .devices
                .iter()
                .map(|v| v.device.id.clone())
                .collect(),
        );
        choice
    }

    fn endpoint(house: &House, id: &str) -> u16 {
        house.device_endpoint(&id.into()).unwrap()
    }

    async fn says(hub: &Hub, point: &str, value: &Value) -> bool {
        for _ in 0..100 {
            if hub.state(&point.into()).map(|s| s.value).as_ref() == Some(value) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test]
    async fn only_lamps_plugs_and_shutters_outside_protected_rooms() {
        let hub = hub().await;
        let offered = candidates(&hub, &Choice::default());
        let ids: BTreeSet<String> = offered.iter().map(|c| c.id.to_string()).collect();
        assert_eq!(
            ids,
            ["fake:bedside", "fake:lamp", "fake:plug", "fake:shutter"]
                .map(str::to_owned)
                .into()
        );
        let refused: Vec<_> = offered.iter().filter(|c| c.refused.is_some()).collect();
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].refused, Some(Refusal::ProtectedRoom));
        assert_eq!(&*refused[0].id.to_string(), "fake:bedside");

        // Even ticked, the protected one, the gate and the television stay out.
        let house = House::new(hub.clone(), tokio::runtime::Handle::current(), all(&hub));
        let mut carried: Vec<_> = house.carried().iter().map(|c| c.id.to_string()).collect();
        carried.sort();
        assert_eq!(carried, ["fake:lamp", "fake:plug", "fake:shutter"]);
    }

    #[tokio::test]
    async fn a_lamp_moved_to_a_protected_room_leaves() {
        let hub = hub().await;
        let house = House::new(hub.clone(), tokio::runtime::Handle::current(), all(&hub));
        let lamp = endpoint(&house, "fake:lamp");
        let patch = LabelPatch {
            room: Some("Chambre".into()),
            ..LabelPatch::default()
        };
        hub.set_label(&"fake:lamp".into(), patch, Origin::Ui, None)
            .await
            .unwrap();
        assert!(house.refresh());
        assert!(!house.switch(lamp, true));
        assert!(!house.dim(lamp, 50.0, true));
    }

    #[tokio::test]
    async fn an_order_shows_at_once_and_reaches_the_lamp() {
        let hub = hub().await;
        let house = House::new(hub.clone(), tokio::runtime::Handle::current(), all(&hub));
        let lamp = endpoint(&house, "fake:lamp");
        assert_eq!(house.is_on(lamp), Some(false));
        assert!(house.switch(lamp, true));
        assert_eq!(house.is_on(lamp), Some(true));
        assert!(says(&hub, "fake:lamp/on", &Value::Bool(true)).await);
        // Never under the lamp's own floor.
        assert!(house.dim(lamp, 1.0, true));
        assert!(says(&hub, "fake:lamp/brightness", &Value::Float(5.0)).await);
        let entry = hub.journal(1).remove(0);
        assert_eq!(entry.actor.as_deref(), Some(ACTOR));
    }

    #[tokio::test]
    async fn a_shutter_tells_where_it_goes_and_where_it_is() {
        let hub = hub().await;
        let house = House::new(hub.clone(), tokio::runtime::Handle::current(), all(&hub));
        let shutter = endpoint(&house, "fake:shutter");
        assert!(house.move_to(shutter, 0.0));
        assert_eq!(house.open(shutter), Some(100.0));
        assert_eq!(house.target(shutter), Some(0.0));
        // Stopped: it goes nowhere any more.
        assert!(house.stop(shutter));
        assert_eq!(house.target(shutter), Some(100.0));
        assert!(says(&hub, "fake:shutter/control", &Value::from("stop")).await);
        // A lamp is no shutter.
        assert!(!house.move_to(endpoint(&house, "fake:lamp"), 0.0));
    }
}
