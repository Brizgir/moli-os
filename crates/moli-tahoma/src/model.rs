//! What a TaHoma box knows → Moli's devices, and back.
//!
//! Only what opens and closes: roller shutters, blinds, awnings, gates and
//! garage doors. A device is recognised by the commands it declares, not by
//! its model. The points are those every shutter has in Moli: `control`
//! (`open`, `stop`, `close`, `my`) and `percent_control`, **100 = open**
//! (Somfy counts the other way: a closure of 100 is shut).

use std::collections::HashMap;
use std::sync::Arc;

use moli_core::{Access, Device, DeviceId, InstanceId, Kind, PointSpec, Semantic, Unit, Value};
use serde_json::Value as Json;

const CONTROL: &str = "control";
const POSITION: &str = "percent_control";
const OPEN: &str = "open";
const MOVING: &str = "moving";
const BATTERY: &str = "battery";
const BATTERY_LOW: &str = "battery_low";

/// What gives a way into the house: a person's approval is asked before an
/// agent opens it.
const DOORS: &[&str] = &["GarageDoor", "Gate", "Door"];

/// How a device says and takes its position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Travel {
    open: &'static str,
    close: &'static str,
    set: &'static str,
    state: &'static str,
    /// The box's 100 is « shut ».
    inverted: bool,
}

/// An awning is « open » once out.
const AWNING: Travel = Travel {
    open: "deploy",
    close: "undeploy",
    set: "setDeployment",
    state: "core:DeploymentState",
    inverted: false,
};
const SHUTTER: Travel = Travel {
    open: "open",
    close: "close",
    set: "setClosure",
    state: "core:ClosureState",
    inverted: true,
};

/// One device that opens and closes.
#[derive(Debug)]
pub struct Cover {
    pub url: String,
    pub id: DeviceId,
    pub name: String,
    travel: Travel,
    can_stop: bool,
    can_my: bool,
    can_set: bool,
}

/// An order as the box takes it.
#[derive(Debug, PartialEq, Eq)]
pub struct Order {
    pub command: &'static str,
    pub parameters: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct Index {
    by_url: HashMap<String, Arc<Cover>>,
    by_id: HashMap<DeviceId, Arc<Cover>>,
}

/// A device's values and whether the box reaches it.
#[derive(Debug, PartialEq)]
pub struct Update {
    pub device: DeviceId,
    pub values: Vec<(&'static str, Value)>,
    pub online: Option<bool>,
}

/// What one event of the box means.
#[derive(Debug, PartialEq)]
pub enum Event {
    Changed(Update),
    /// Devices added, removed or renamed: load everything again.
    Reload,
    /// An execution ended badly; `why` is the box's word.
    Failed {
        execution: String,
        why: String,
    },
    Nothing,
}

#[derive(Debug, Default)]
pub struct Load {
    pub devices: Vec<Device>,
    pub updates: Vec<Update>,
    pub index: Index,
}

/// `io://1234-5678-9012/12345678#1` → `io-12345678-1`: the box's own number
/// stays out of Moli's ids (a new box would change them all, and it is
/// printed on every screen that shows an id).
fn native_id(url: &str) -> Option<String> {
    let (protocol, rest) = url.split_once("://")?;
    let (_, address) = rest.split_once('/')?;
    if protocol.is_empty() || address.is_empty() {
        return None;
    }
    let clean = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    Some(format!("{protocol}-{address}").chars().map(clean).collect())
}

fn point(key: &str, label: &str, kind: Kind, access: Access, semantic: Semantic) -> PointSpec {
    let percent = matches!(kind, Kind::Numeric { .. });
    PointSpec {
        key: key.into(),
        label: moli_i18n::tr(label).into(),
        kind,
        access,
        unit: percent.then_some(Unit::Percent),
        semantic,
    }
}

const READ: Access = Access {
    read: true,
    write: false,
};

fn percent() -> Kind {
    Kind::Numeric {
        min: Some(0.0),
        max: Some(100.0),
        step: Some(1.0),
    }
}

/// Builds the devices and the routing index from `GET /setup`.
pub fn load(instance: &InstanceId, setup: &Json) -> Load {
    let mut load = Load::default();
    for raw in setup["devices"].as_array().into_iter().flatten() {
        let Some((cover, device)) = cover(instance, raw) else {
            continue;
        };
        let cover = Arc::new(cover);
        load.updates.push(Update {
            device: cover.id.clone(),
            values: cover.decode(&raw["states"]),
            online: Some(raw["available"].as_bool().unwrap_or(true)),
        });
        load.devices.push(device);
        load.index
            .by_url
            .insert(cover.url.clone(), Arc::clone(&cover));
        load.index.by_id.insert(cover.id.clone(), cover);
    }
    load
}

fn cover(instance: &InstanceId, raw: &Json) -> Option<(Cover, Device)> {
    let url = raw["deviceURL"].as_str()?;
    let definition = &raw["definition"];
    let names = |list: &str, key: &str| -> Vec<&str> {
        definition[list]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c[key].as_str())
            .collect()
    };
    let commands = names("commands", "commandName");
    let can = |command: &str| commands.contains(&command);
    let travel = [AWNING, SHUTTER]
        .into_iter()
        .find(|t| can(t.open) && can(t.close))?;
    // Declared by the definition, or simply there.
    let mut states = names("states", "name");
    states.extend(
        raw["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["name"].as_str()),
    );
    let says = |state: &str| states.contains(&state);

    let id = DeviceId::new(instance, &native_id(url)?);
    let name = raw["label"].as_str().unwrap_or_default().trim().to_owned();
    let cover = Cover {
        url: url.to_owned(),
        id: id.clone(),
        name: name.clone(),
        travel,
        can_stop: can("stop"),
        can_my: can("my"),
        can_set: can(travel.set) && says(travel.state),
    };

    let class = definition["uiClass"].as_str().unwrap_or_default();
    let order = if DOORS.contains(&class) {
        Semantic::Control
    } else {
        Semantic::Other
    };
    let values = cover.orders().into_iter().map(Into::into).collect();
    let mut points = vec![point(
        CONTROL,
        "pilotes.tahoma.commande",
        Kind::Enum { values },
        Access {
            read: false,
            write: true,
        },
        order,
    )];
    if says(travel.state) {
        let access = Access {
            read: true,
            write: cover.can_set,
        };
        points.push(point(
            POSITION,
            "pilotes.tahoma.ouverture",
            percent(),
            access,
            order,
        ));
    }
    points.extend(readings(&says));

    let model = definition["widgetName"]
        .as_str()
        .or_else(|| raw["controllableName"].as_str());
    let device = Device {
        id,
        instance: instance.clone(),
        native_name: name.into(),
        manufacturer: Some("Somfy".into()),
        model: model.map(Into::into),
        description: None,
        native_room: None,
        members: Vec::new(),
        points,
    };
    Some((cover, device))
}

/// What the device only says: open or shut, moving, its battery.
fn readings(says: &dyn Fn(&str) -> bool) -> Vec<PointSpec> {
    [
        (
            "core:OpenClosedState",
            OPEN,
            "pilotes.tahoma.ouvert",
            Kind::Binary,
            Semantic::Other,
        ),
        (
            "core:MovingState",
            MOVING,
            "pilotes.tahoma.en_mouvement",
            Kind::Binary,
            Semantic::Other,
        ),
        (
            "core:BatteryLevelState",
            BATTERY,
            "pilotes.tahoma.batterie",
            percent(),
            Semantic::Battery,
        ),
        (
            "core:BatteryState",
            BATTERY_LOW,
            "pilotes.tahoma.batterie_faible",
            Kind::Binary,
            Semantic::BatteryLow,
        ),
    ]
    .into_iter()
    .filter(|(state, ..)| says(state))
    .map(|(_, key, label, kind, semantic)| point(key, label, kind, READ, semantic))
    .collect()
}

/// A number, however the box writes it.
fn number(value: &Json) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|v| v.is_finite())
}

impl Cover {
    fn orders(&self) -> Vec<&'static str> {
        let mut orders = vec!["open"];
        if self.can_stop {
            orders.push("stop");
        }
        orders.push("close");
        if self.can_my {
            orders.push("my");
        }
        orders
    }

    /// The states Moli shows, among those the box gives.
    fn decode(&self, states: &Json) -> Vec<(&'static str, Value)> {
        let mut values = Vec::new();
        for state in states.as_array().into_iter().flatten() {
            let value = &state["value"];
            let read = match state["name"].as_str().unwrap_or_default() {
                name if name == self.travel.state => number(value).map(|v| {
                    let v = v.clamp(0.0, 100.0);
                    let open = if self.travel.inverted { 100.0 - v } else { v };
                    (POSITION, Value::Float(open.round()))
                }),
                "core:OpenClosedState" => match value.as_str() {
                    Some("open") => Some((OPEN, Value::Bool(true))),
                    Some("closed") => Some((OPEN, Value::Bool(false))),
                    _ => None,
                },
                "core:MovingState" => value.as_bool().map(|v| (MOVING, Value::Bool(v))),
                "core:BatteryLevelState" => {
                    number(value).map(|v| (BATTERY, Value::Float(v.clamp(0.0, 100.0))))
                }
                "core:BatteryState" => value
                    .as_str()
                    .map(|v| (BATTERY_LOW, Value::Bool(matches!(v, "low" | "verylow")))),
                _ => None,
            };
            values.extend(read);
        }
        values
    }

    /// The box's order for a value written to `key`; `None`: it takes none.
    pub fn encode(&self, key: &str, value: &Value) -> Option<Order> {
        let simple = |command| {
            Some(Order {
                command,
                parameters: Vec::new(),
            })
        };
        match (key, value) {
            (CONTROL, Value::Text(order)) => match &**order {
                "open" => simple(self.travel.open),
                "close" => simple(self.travel.close),
                "stop" if self.can_stop => simple("stop"),
                "my" if self.can_my => simple("my"),
                _ => None,
            },
            (POSITION, value) if self.can_set => {
                let open = match value {
                    Value::Int(v) if (0..=100).contains(v) => *v,
                    #[allow(clippy::cast_possible_truncation)] // 0–100
                    Value::Float(v) if (0.0..=100.0).contains(v) => v.round() as i64,
                    _ => return None,
                };
                let asked = if self.travel.inverted {
                    100 - open
                } else {
                    open
                };
                Some(Order {
                    command: self.travel.set,
                    parameters: vec![asked],
                })
            }
            _ => None,
        }
    }
}

impl Index {
    pub fn cover(&self, id: &DeviceId) -> Option<&Arc<Cover>> {
        self.by_id.get(id)
    }

    /// Reads one event of `POST /events/{id}/fetch`.
    pub fn event(&self, event: &Json) -> Event {
        let known = || self.by_url.get(event["deviceURL"].as_str()?);
        let online = |now| {
            known().map_or(Event::Nothing, |cover| {
                Event::Changed(Update {
                    device: cover.id.clone(),
                    values: Vec::new(),
                    online: Some(now),
                })
            })
        };
        match event["name"].as_str().unwrap_or_default() {
            "DeviceStateChangedEvent" => known().map_or(Event::Nothing, |cover| {
                Event::Changed(Update {
                    device: cover.id.clone(),
                    values: cover.decode(&event["deviceStates"]),
                    online: None,
                })
            }),
            "DeviceAvailableEvent" => online(true),
            "DeviceUnavailableEvent" => online(false),
            "DeviceCreatedEvent" | "DeviceRemovedEvent" | "DeviceUpdatedEvent" => Event::Reload,
            "ExecutionStateChangedEvent" if event["newState"] == "FAILED" => Event::Failed {
                execution: event["execId"].as_str().unwrap_or_default().to_owned(),
                why: event["failureType"]
                    .as_str()
                    .unwrap_or("FAILED")
                    .chars()
                    .take(80)
                    .collect(),
            },
            _ => Event::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Load {
        let setup: Json = serde_json::from_str(include_str!(
            "../../../integrations/tahoma/fixtures/setup.json"
        ))
        .unwrap();
        load(&InstanceId::from("tahoma"), &setup)
    }

    fn device<'a>(load: &'a Load, id: &str) -> &'a Device {
        load.devices.iter().find(|d| d.id.as_str() == id).unwrap()
    }

    fn cover<'a>(load: &'a Load, id: &str) -> &'a Cover {
        load.index
            .by_id
            .iter()
            .find(|(i, _)| i.as_str() == id)
            .unwrap()
            .1
    }

    fn text(v: &str) -> Value {
        Value::Text(v.into())
    }

    #[test]
    fn only_what_opens_and_closes_becomes_a_device() {
        let load = fixture();
        let mut ids: Vec<_> = load.devices.iter().map(|d| d.id.as_str()).collect();
        ids.sort_unstable();
        // The box itself and the light sensor stay out.
        assert_eq!(
            ids,
            [
                "tahoma:io-11111111",
                "tahoma:io-22222222-1",
                "tahoma:io-33333333",
                "tahoma:rts-16700001",
            ]
        );
    }

    #[test]
    fn no_id_carries_the_number_of_the_box() {
        assert!(
            fixture()
                .devices
                .iter()
                .all(|d| !d.id.as_str().contains("1234-5678"))
        );
        assert_eq!(native_id("io://1234-5678-9012/"), None);
        assert_eq!(native_id("nonsense"), None);
    }

    #[test]
    fn a_shutter_says_how_open_it_is() {
        let load = fixture();
        let d = device(&load, "tahoma:io-11111111");
        assert_eq!(&*d.native_name, "Volet salon");
        let update = load.updates.iter().find(|u| u.device == d.id).unwrap();
        assert_eq!(update.online, Some(true));
        // A closure of 30 is 70 % open.
        assert!(update.values.contains(&(POSITION, Value::Float(70.0))));
        assert!(update.values.contains(&(OPEN, Value::Bool(true))));
        assert!(update.values.contains(&(MOVING, Value::Bool(false))));
        assert!(update.values.contains(&(BATTERY_LOW, Value::Bool(false))));
        let control = d.points.iter().find(|p| &*p.key == CONTROL).unwrap();
        assert_eq!(control.semantic, Semantic::Other);
        assert!(matches!(&control.kind, Kind::Enum { values }
            if values.iter().map(|v| &**v).eq(["open", "stop", "close", "my"])));
    }

    #[test]
    fn orders_as_the_box_takes_them() {
        let load = fixture();
        let shutter = cover(&load, "tahoma:io-11111111");
        let sent = |cover: &Cover, key: &str, value: Value| {
            cover.encode(key, &value).map(|o| (o.command, o.parameters))
        };
        assert_eq!(sent(shutter, CONTROL, text("open")), Some(("open", vec![])));
        assert_eq!(sent(shutter, CONTROL, text("stop")), Some(("stop", vec![])));
        assert_eq!(sent(shutter, CONTROL, text("my")), Some(("my", vec![])));
        // Open at 80 %: closed at 20.
        for value in [Value::Int(80), Value::Float(80.0)] {
            assert_eq!(
                sent(shutter, POSITION, value),
                Some(("setClosure", vec![20]))
            );
        }
        for bad in [Value::Int(101), Value::Float(-1.0), Value::Bool(true)] {
            assert_eq!(sent(shutter, POSITION, bad), None);
        }
        assert_eq!(sent(shutter, CONTROL, text("setName")), None);
        // An awning counts the other way: 100 is fully out.
        let awning = cover(&load, "tahoma:io-33333333");
        assert_eq!(
            sent(awning, CONTROL, text("open")),
            Some(("deploy", vec![]))
        );
        assert_eq!(
            sent(awning, POSITION, Value::Int(80)),
            Some(("setDeployment", vec![80]))
        );
    }

    #[test]
    fn a_one_way_shutter_has_buttons_and_no_position() {
        let load = fixture();
        let d = device(&load, "tahoma:rts-16700001");
        assert_eq!(d.points.len(), 1);
        let shutter = cover(&load, "tahoma:rts-16700001");
        assert_eq!(shutter.encode(POSITION, &Value::Int(50)), None);
    }

    #[test]
    fn opening_a_garage_door_is_a_guarded_order() {
        let load = fixture();
        let d = device(&load, "tahoma:io-22222222-1");
        for key in [CONTROL, POSITION] {
            let p = d.points.iter().find(|p| &*p.key == key).unwrap();
            assert_eq!(p.semantic, Semantic::Control, "{key}");
        }
        // The box does not reach it now.
        let update = load.updates.iter().find(|u| u.device == d.id).unwrap();
        assert_eq!(update.online, Some(false));
    }

    #[test]
    fn events() {
        let index = fixture().index;
        let url = "io://1234-5678-9012/11111111";
        let changed = |values, online| {
            Event::Changed(Update {
                device: DeviceId::new(&InstanceId::from("tahoma"), "io-11111111"),
                values,
                online,
            })
        };
        assert_eq!(
            index.event(&json!({
                "name": "DeviceStateChangedEvent", "deviceURL": url,
                "deviceStates": [
                    { "name": "core:ClosureState", "type": 1, "value": 100 },
                    { "name": "core:MovingState", "type": 6, "value": true },
                    { "name": "core:PriorityLockTimerState", "type": 1, "value": 0 },
                ],
            })),
            changed(
                vec![(POSITION, Value::Float(0.0)), (MOVING, Value::Bool(true))],
                None
            )
        );
        assert_eq!(
            index.event(&json!({ "name": "DeviceUnavailableEvent", "deviceURL": url })),
            changed(vec![], Some(false))
        );
        // Not a device of ours, or nothing we use.
        for event in [
            json!({ "name": "DeviceAvailableEvent", "deviceURL": "io://1234-5678-9012/999" }),
            json!({ "name": "ExecutionStateChangedEvent", "newState": "COMPLETED", "execId": "e" }),
            json!({}),
        ] {
            assert_eq!(index.event(&event), Event::Nothing);
        }
        assert_eq!(
            index.event(&json!({ "name": "DeviceRemovedEvent", "deviceURL": url })),
            Event::Reload
        );
        assert_eq!(
            index.event(&json!({
                "name": "ExecutionStateChangedEvent", "newState": "FAILED", "execId": "e1",
                "failureType": "WHILEEXEC_BLOCKED_BY_HAZARD",
            })),
            Event::Failed {
                execution: "e1".into(),
                why: "WHILEEXEC_BLOCKED_BY_HAZARD".into()
            }
        );
    }
}
