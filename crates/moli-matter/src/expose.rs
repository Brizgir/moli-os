//! What a voice assistant may see of the house: the devices a person ticked,
//! and among those only lamps, plugs and shutters. Never one of a protected
//! room, a gate, a garage door or a lock: a voice proves nobody's identity.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use moli_core::{DeviceId, PointId, PointSpec, Semantic, Value};
use moli_runtime::{DeviceView, Hub};
use serde::{Deserialize, Serialize};

/// Endpoints 0 (the bridge itself) and 1 (the list of what it carries) are
/// Matter's; a device's comes after, and is never given to another one.
const FIRST_ENDPOINT: u16 = 2;

/// What a person chose, and the numbers that must survive a restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub enabled: bool,
    pub devices: BTreeSet<DeviceId>,
    /// Each device's endpoint, kept when it is unticked: an assistant knows
    /// a device by this number.
    endpoints: BTreeMap<DeviceId, u16>,
}

impl Choice {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is not readable", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let temporary: PathBuf = path.with_extension("json.new");
        std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    }

    pub fn choose(&mut self, devices: BTreeSet<DeviceId>) {
        for id in &devices {
            if !self.endpoints.contains_key(id) {
                let next = self
                    .endpoints
                    .values()
                    .max()
                    .map_or(FIRST_ENDPOINT, |n| n.saturating_add(1));
                self.endpoints.insert(id.clone(), next);
            }
        }
        self.devices = devices;
    }
}

/// How a device answers a voice.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Shape {
    Light {
        on: PointId,
        level: PointId,
    },
    Plug {
        on: PointId,
    },
    /// `position`: 0 closed, 100 open.
    Shutter {
        position: PointId,
        control: PointId,
    },
}

/// Why a device is not offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    ProtectedRoom,
}

/// A device a person may tick.
#[derive(Clone, Debug, Serialize)]
pub struct Candidate {
    pub id: DeviceId,
    pub name: String,
    pub room: Option<String>,
    #[serde(flatten)]
    pub shape: Shape,
    pub exposed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refusal>,
}

/// A device carried by the bridge.
#[derive(Clone, Debug, PartialEq)]
pub struct Carried {
    pub endpoint: u16,
    pub id: DeviceId,
    pub name: String,
    pub shape: Shape,
}

fn writable<'a>(view: &'a DeviceView, key: &str) -> Option<&'a PointSpec> {
    view.device
        .points
        .iter()
        .find(|p| &*p.key == key && p.access.write)
}

/// `None`: not something a voice orders here.
fn shape_of(view: &DeviceView) -> Option<Shape> {
    let id = &view.device.id;
    let point = |key: &str| PointId::new(id, key);
    // A gate or a garage door has a shutter's points and the `control`
    // semantic: it opens the house.
    if let Some(control) = writable(view, "control") {
        return (control.semantic != Semantic::Control
            && writable(view, "percent_control").is_some())
        .then(|| Shape::Shutter {
            position: point("percent_control"),
            control: point("control"),
        });
    }
    if writable(view, "key").is_some() || writable(view, "power").is_some() {
        return None; // a television
    }
    let on = ["on", "switch"]
        .into_iter()
        .find(|key| writable(view, key).is_some_and(|p| p.semantic == Semantic::OnOff))?;
    Some(if writable(view, "brightness").is_some() {
        Shape::Light {
            on: point(on),
            level: point("brightness"),
        }
    } else {
        Shape::Plug { on: point(on) }
    })
}

fn name_of(view: &DeviceView) -> String {
    view.label
        .name
        .clone()
        .unwrap_or_else(|| view.device.native_name.to_string())
}

/// Everything a person may tick, by room then name.
#[must_use]
pub fn candidates(hub: &Hub, choice: &Choice) -> Vec<Candidate> {
    let mut list: Vec<Candidate> = hub
        .snapshot()
        .devices
        .iter()
        .filter_map(|view| {
            let id = view.device.id.clone();
            let refused = hub.protected_room(&id).map(|_| Refusal::ProtectedRoom);
            Some(Candidate {
                shape: shape_of(view)?,
                name: name_of(view),
                room: view
                    .label
                    .room
                    .clone()
                    .or_else(|| view.device.native_room.as_deref().map(str::to_owned)),
                exposed: refused.is_none() && choice.devices.contains(&id),
                refused,
                id,
            })
        })
        .collect();
    list.sort_by(|a, b| (&a.room, &a.name).cmp(&(&b.room, &b.name)));
    list
}

/// What the bridge carries now: ticked, known, and still allowed. Checked at
/// each change of the house, so a lamp moved to a protected room leaves.
#[must_use]
pub fn carried(hub: &Hub, choice: &Choice) -> Vec<Carried> {
    if !choice.enabled {
        return Vec::new();
    }
    let mut list: Vec<Carried> = candidates(hub, choice)
        .into_iter()
        .filter(|c| c.exposed)
        .filter_map(|c| {
            Some(Carried {
                endpoint: *choice.endpoints.get(&c.id)?,
                id: c.id,
                name: c.name,
                shape: c.shape,
            })
        })
        .collect();
    list.sort_by_key(|c| c.endpoint);
    list
}

/// Matter's level (1 to 254) for a percentage, and back.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn level_of(percent: f64) -> u8 {
    (percent.clamp(0.0, 100.0) * 2.54).round().max(1.0) as u8
}

#[must_use]
pub fn percent_of(level: u8) -> f64 {
    (f64::from(level.clamp(1, 254)) / 2.54).round().max(1.0)
}

/// Matter counts how far a shutter is closed, in hundredths of a percent;
/// Moli how far it is open, in percent.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn closed_100ths(open: f64) -> u16 {
    ((100.0 - open.clamp(0.0, 100.0)) * 100.0).round() as u16
}

#[must_use]
pub fn open_percent(closed_100ths: u16) -> f64 {
    (100.0 - f64::from(closed_100ths.min(10_000)) / 100.0).round()
}

/// A point's number, when the device said one.
#[must_use]
pub fn number(value: &Value) -> Option<f64> {
    match value {
        #[allow(clippy::cast_precision_loss)]
        Value::Int(n) => Some(*n as f64),
        Value::Float(n) => Some(*n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shutter_is_counted_the_other_way_round() {
        assert_eq!(closed_100ths(100.0), 0);
        assert_eq!(closed_100ths(0.0), 10_000);
        assert_eq!(closed_100ths(30.0), 7_000);
        assert!((open_percent(7_000) - 30.0).abs() < f64::EPSILON);
        assert!((open_percent(u16::MAX)).abs() < f64::EPSILON);
    }

    #[test]
    fn a_level_goes_there_and_back() {
        for percent in [1.0, 5.0, 50.0, 99.0, 100.0] {
            assert!((percent_of(level_of(percent)) - percent).abs() < f64::EPSILON);
        }
        assert_eq!(level_of(0.0), 1);
    }

    #[test]
    fn a_number_is_never_given_twice() {
        let id = |s: &str| DeviceId::from(s);
        let mut choice = Choice::default();
        choice.choose([id("a:1"), id("a:2")].into());
        choice.choose([id("a:2")].into());
        choice.choose([id("a:2"), id("a:3")].into());
        assert_eq!(choice.endpoints[&id("a:1")], 2);
        assert_eq!(choice.endpoints[&id("a:2")], 3);
        assert_eq!(choice.endpoints[&id("a:3")], 4);
        choice.choose([id("a:1")].into());
        assert_eq!(choice.endpoints[&id("a:1")], 2);
    }
}
