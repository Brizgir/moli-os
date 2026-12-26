//! The engine against a real hub and a fake driver: a switch and a lamp.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use moli_automation::{
    Actor, Author, Automation, AutomationError, Automations, Config, Confirmed, Graph, Intent,
    Mode, RunStatus, Step, StepStatus, Writer,
};
use moli_core::{Access, Device, InstanceId, Kind, Origin, PointId, PointSpec, Semantic, Value};
use moli_runtime::{BoxFuture, Driver, DriverCtx, Hub, HubOptions, spawn_driver};
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
struct Fake;

fn onoff(key: &str) -> PointSpec {
    PointSpec {
        key: key.into(),
        label: key.into(),
        kind: Kind::Binary,
        access: Access {
            read: true,
            write: true,
        },
        unit: None,
        semantic: Semantic::OnOff,
    }
}

impl Driver for Fake {
    fn kind(&self) -> &'static str {
        "fake"
    }

    fn run<'a>(&'a self, ctx: &'a mut DriverCtx) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            for name in ["switch", "lamp"] {
                let id = ctx.device_id(name);
                ctx.upsert_device(Device {
                    id: id.clone(),
                    instance: ctx.instance().clone(),
                    native_name: name.into(),
                    manufacturer: None,
                    model: None,
                    description: None,
                    native_room: None,
                    members: Vec::new(),
                    points: vec![onoff("on")],
                });
                ctx.set_state(&id, "on", Value::Bool(false));
            }
            // A camera's motion: an occurrence, told again while still on.
            let sensor = ctx.device_id("sensor");
            ctx.upsert_device(Device {
                id: sensor.clone(),
                instance: ctx.instance().clone(),
                native_name: "sensor".into(),
                manufacturer: None,
                model: None,
                description: None,
                native_room: None,
                members: Vec::new(),
                points: vec![PointSpec {
                    semantic: Semantic::Occupancy,
                    ..onoff("motion")
                }],
            });
            ctx.set_state(&sensor, "motion", Value::Bool(false));
            // A speaker that can announce (write-only words).
            ctx.upsert_device(Device {
                id: ctx.device_id("speaker"),
                instance: ctx.instance().clone(),
                native_name: "speaker".into(),
                manufacturer: None,
                model: None,
                description: None,
                native_room: None,
                members: Vec::new(),
                points: vec![PointSpec {
                    key: "announce".into(),
                    label: "Annonce".into(),
                    kind: Kind::Text,
                    access: Access {
                        read: false,
                        write: true,
                    },
                    unit: None,
                    semantic: Semantic::Other,
                }],
            });
            ctx.ready();
            while let Some(cmd) = ctx.next_command().await {
                if &*cmd.key == "motion" {
                    ctx.pulse_state(&cmd.device.id, &cmd.key, cmd.value.clone());
                } else {
                    ctx.set_state(&cmd.device.id, &cmd.key, cmd.value.clone());
                }
                cmd.reply(Ok(()));
            }
            Ok(())
        })
    }
}

async fn setup() -> (Hub, Automations, CancellationToken) {
    setup_with_options(HubOptions::default()).await
}

async fn setup_with_options(options: HubOptions) -> (Hub, Automations, CancellationToken) {
    let hub = Hub::new(options).unwrap();
    let cancel = CancellationToken::new();
    spawn_driver(
        &hub,
        InstanceId::from("fake"),
        Arc::new(Fake),
        cancel.clone(),
    );
    for _ in 0..200 {
        if hub.state(&PointId::from("fake:lamp/on")).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let config = Config {
        // Past the second during which the hub shares one image.
        image_again: [Duration::from_millis(1100); 2],
        ..Config::default()
    };
    let (autos, _task) = Automations::start(&hub, config, None, cancel.clone())
        .await
        .unwrap();
    (hub, autos, cancel)
}

fn automation(graph: serde_json::Value) -> Automation {
    Automation {
        id: String::new(),
        name: "Test".into(),
        enabled: true,
        mode: Mode::Restart,
        graph: serde_json::from_value::<Graph>(graph).unwrap(),
        author: Author::Human,
        approved: None,
        approved_version: None,
        note: None,
        created: 0,
        updated: 0,
    }
}

fn switch_lights_lamp() -> serde_json::Value {
    serde_json::json!({
        "nodes": [
            { "id": "t", "type": "when_state", "point": "fake:switch/on", "to": true },
            { "id": "s", "type": "set", "point": "fake:lamp/on", "value": true }
        ],
        "edges": [{ "from": "t", "to": "s" }]
    })
}

const HUMAN: Actor = Actor {
    human: true,
    author: Author::Human,
};
const AGENT: Actor = Actor {
    human: false,
    author: Author::Agent,
};

async fn lamp_turns(hub: &Hub, on: bool) -> bool {
    for _ in 0..100 {
        if hub.state(&PointId::from("fake:lamp/on")).map(|s| s.value) == Some(Value::Bool(on)) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

async fn flip_switch(hub: &Hub, on: bool) {
    hub.command(
        &PointId::from("fake:switch/on"),
        Value::Bool(on),
        Origin::Api,
        None,
    )
    .await
    .unwrap();
}

/// A person saves, looks, and approves what they saw.
async fn approved(autos: &Automations, graph: serde_json::Value) -> Automation {
    let a = autos.save(automation(graph), HUMAN).await.unwrap();
    assert!(!a.is_live(), "saving alone never approves");
    autos.approve(&a.id, &a.fingerprint(), HUMAN).await.unwrap()
}

#[tokio::test]
async fn listed_fingerprints_follow_every_change() {
    let (_hub, autos, cancel) = setup().await;
    let listed = |autos: &Automations, id: &str| {
        autos
            .list_fingerprinted()
            .into_iter()
            .find(|(a, _)| a.id == id)
            .map(|(_, f)| f)
    };
    let a = approved(&autos, switch_lights_lamp()).await;
    assert_eq!(listed(&autos, &a.id), Some(a.fingerprint()));
    // Another version saved: the listing says so at once.
    let mut changed = a.clone();
    changed.graph.nodes[1].step = Step::Set {
        point: "fake:lamp/on".into(),
        value: serde_json::json!(false),
    };
    let changed = autos.save(changed, HUMAN).await.unwrap();
    assert_ne!(changed.fingerprint(), a.fingerprint());
    assert_eq!(listed(&autos, &a.id), Some(changed.fingerprint()));
    // Back to the approved version (an in-place change).
    let back = autos.restore(&a.id, HUMAN).await.unwrap();
    assert_eq!(listed(&autos, &a.id), Some(back.fingerprint()));
    assert_eq!(back.fingerprint(), a.fingerprint());
    autos.delete(&a.id, HUMAN).await.unwrap();
    assert_eq!(listed(&autos, &a.id), None);
    cancel.cancel();
}

#[tokio::test]
async fn an_approved_automation_acts() {
    let (hub, autos, _c) = setup().await;
    let a = approved(&autos, switch_lights_lamp()).await;
    assert!(a.is_live());
    assert_eq!(
        autos.check(&a.graph).summary,
        "Quand switch s'allume, allumer lamp."
    );

    flip_switch(&hub, true).await;
    assert!(lamp_turns(&hub, true).await, "the lamp follows the switch");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let runs = autos.runs(Some(&a.id), 10);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, RunStatus::Done);
    let journal = hub.journal(5);
    assert!(
        journal.iter().any(|e| e.origin == Origin::Automation),
        "journaled as an automation"
    );
}

#[tokio::test]
async fn an_agents_draft_waits_for_a_person() {
    let (hub, autos, _c) = setup().await;
    let a = autos
        .save(automation(switch_lights_lamp()), AGENT)
        .await
        .unwrap();
    assert!(!a.is_live(), "an agent's automation is a draft");
    assert!(
        autos
            .set_enabled(&a.id, true, Some(&a.fingerprint()), AGENT)
            .await
            .is_err()
    );
    assert!(autos.approve(&a.id, &a.fingerprint(), AGENT).await.is_err());
    assert!(
        autos
            .run_now(&a.id, false, Some(&a.fingerprint()), AGENT)
            .await
            .is_err(),
        "agents only get dry runs"
    );

    flip_switch(&hub, true).await;
    assert!(
        !lamp_turns(&hub, true).await,
        "nothing happens before approval"
    );

    autos.approve(&a.id, &a.fingerprint(), HUMAN).await.unwrap();
    flip_switch(&hub, false).await;
    flip_switch(&hub, true).await;
    assert!(lamp_turns(&hub, true).await, "approved, it runs");
}

#[tokio::test]
async fn approving_what_you_did_not_see_is_refused() {
    let (_hub, autos, _c) = setup().await;
    let a = autos
        .save(automation(switch_lights_lamp()), AGENT)
        .await
        .unwrap();
    let seen = a.fingerprint();
    // Someone changes it while the person reads.
    let mut b = a.clone();
    b.graph.nodes[1].step = Step::Set {
        point: "fake:lamp/on".into(),
        value: serde_json::json!(false),
    };
    autos.save(b, AGENT).await.unwrap();
    assert!(matches!(
        autos.approve(&a.id, &seen, HUMAN).await,
        Err(AutomationError::Conflict)
    ));
    assert!(!autos.get(&a.id).unwrap().is_live());
}

#[tokio::test]
async fn an_agent_cannot_switch_it_back_on() {
    let (_hub, autos, _c) = setup().await;
    let a = approved(&autos, switch_lights_lamp()).await;
    autos.set_enabled(&a.id, false, None, AGENT).await.unwrap();
    let mut again = autos.get(&a.id).unwrap();
    again.enabled = true;
    let saved = autos.save(again, AGENT).await.unwrap();
    assert!(!saved.enabled, "an agent's save cannot switch on");
    assert!(
        autos
            .set_enabled(&a.id, true, Some(&a.fingerprint()), AGENT)
            .await
            .is_err()
    );
    assert!(!autos.get(&a.id).unwrap().is_live());
}

/// The name heads its messages (Telegram, notices) and the note is read
/// before trusting it: once a person approved it, an agent changes neither.
#[tokio::test]
async fn only_a_person_renames_an_approved_automation() {
    let (_hub, autos, _c) = setup().await;
    // A draft: whoever wrote it names it as they like.
    let draft = autos
        .save(automation(switch_lights_lamp()), AGENT)
        .await
        .unwrap();
    let mut renamed = draft.clone();
    renamed.name = "Entrée".into();
    let draft = autos.save(renamed, AGENT).await.unwrap();
    assert_eq!(draft.name, "Entrée");

    let a = autos
        .approve(&draft.id, &draft.fingerprint(), HUMAN)
        .await
        .unwrap();
    let edits: [fn(&mut Automation); 2] = [
        |it| it.name = "Rien à signaler".into(),
        |it| it.note = Some("Tout va bien.".into()),
    ];
    for edit in edits {
        let mut edited = a.clone();
        edit(&mut edited);
        match autos.save(edited, AGENT).await {
            Err(AutomationError::HumanOnly(why)) => {
                assert_eq!(why, moli_i18n::tr!("moteur.refus.nom_note"));
            }
            other => panic!("{other:?}"),
        }
        let kept = autos.get(&a.id).unwrap();
        assert_eq!((kept.name.as_str(), kept.note.as_deref()), ("Entrée", None));
        assert!(kept.is_live());
    }
    // A change of logic under the same name is still an agent's to make
    // (it loses the approval): only the name and the note are a person's.
    let mut other = a.clone();
    other.graph.nodes[1].step = Step::Set {
        point: "fake:lamp/on".into(),
        value: serde_json::json!(false),
    };
    assert!(!autos.save(other, AGENT).await.unwrap().is_live());
    // A person renames it as they like.
    let mut renamed = autos.restore(&a.id, HUMAN).await.unwrap();
    renamed.name = "Rien à signaler".into();
    let renamed = autos.save(renamed, HUMAN).await.unwrap();
    assert_eq!(renamed.name, "Rien à signaler");
    assert!(renamed.is_live());
}

#[tokio::test]
async fn a_real_run_needs_the_approved_version() {
    let (_hub, autos, _c) = setup().await;
    let a = autos
        .save(automation(switch_lights_lamp()), HUMAN)
        .await
        .unwrap();
    assert!(
        autos
            .run_now(&a.id, false, Some(&a.fingerprint()), HUMAN)
            .await
            .is_err(),
        "not approved yet"
    );
    let a = autos.approve(&a.id, &a.fingerprint(), HUMAN).await.unwrap();
    assert!(matches!(
        autos.run_now(&a.id, false, Some("other"), HUMAN).await,
        Err(AutomationError::Conflict)
    ));
    assert!(
        autos
            .run_now(&a.id, false, Some(&a.fingerprint()), HUMAN)
            .await
            .is_ok()
    );
    // Switched off, a real run would be cancelled at birth: refused, not « running ».
    autos.set_enabled(&a.id, false, None, HUMAN).await.unwrap();
    assert!(matches!(
        autos
            .run_now(&a.id, false, Some(&a.fingerprint()), HUMAN)
            .await,
        Err(AutomationError::Invalid(_))
    ));
}

#[tokio::test]
async fn a_dry_run_reads_but_never_acts() {
    let (hub, autos, _c) = setup().await;
    let a = autos
        .save(automation(switch_lights_lamp()), AGENT)
        .await
        .unwrap();
    let run = autos.run_now(&a.id, true, None, AGENT).await.unwrap();
    assert!(run.dry);
    assert_eq!(run.steps.len(), 1);
    assert!(!lamp_turns(&hub, true).await);
}

async fn motion_seen(hub: &Hub) {
    hub.command(
        &PointId::from("fake:sensor/motion"),
        Value::Bool(true),
        Origin::Api,
        None,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_motion_seen_again_while_still_on_fires_again() {
    let (hub, autos, _c) = setup().await;
    let a = approved(
        &autos,
        serde_json::json!({
            "nodes": [
                { "id": "t", "type": "when_state", "point": "fake:sensor/motion", "to": true },
                { "id": "s", "type": "set", "point": "fake:lamp/on", "value": true }
            ],
            "edges": [{ "from": "t", "to": "s" }]
        }),
    )
    .await;

    motion_seen(&hub).await;
    assert!(
        lamp_turns(&hub, true).await,
        "the first motion lights the lamp"
    );
    hub.command(
        &PointId::from("fake:lamp/on"),
        Value::Bool(false),
        Origin::Api,
        None,
    )
    .await
    .unwrap();
    assert!(lamp_turns(&hub, false).await);

    // Still « motion », a new one seen: the automation runs again.
    motion_seen(&hub).await;
    assert!(lamp_turns(&hub, true).await, "a new motion lights it again");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(autos.runs(Some(&a.id), 10).len(), 2);
}

#[tokio::test]
async fn held_for_waits_and_gives_up_if_it_changes_back() {
    let (hub, autos, _c) = setup().await;
    let mut graph = switch_lights_lamp();
    graph["nodes"][0]["for_s"] = serde_json::json!(1);
    approved(&autos, graph).await;

    flip_switch(&hub, true).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    flip_switch(&hub, false).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(
        hub.state(&PointId::from("fake:lamp/on")).unwrap().value,
        Value::Bool(false),
        "released too early"
    );

    flip_switch(&hub, true).await;
    assert!(lamp_turns(&hub, true).await, "held one second: fires");
}

#[tokio::test]
async fn switching_off_cancels_the_queue() {
    let (hub, autos, _c) = setup().await;
    let mut a = automation(serde_json::json!({
        "nodes": [
            { "id": "t", "type": "when_state", "point": "fake:switch/on" },
            { "id": "w", "type": "wait", "seconds": 1 },
            { "id": "s", "type": "set", "point": "fake:lamp/on", "value": true }
        ],
        "edges": [{ "from": "t", "to": "w" }, { "from": "w", "to": "s" }]
    }));
    a.mode = Mode::Queued;
    let a = autos.save(a, HUMAN).await.unwrap();
    let a = autos.approve(&a.id, &a.fingerprint(), HUMAN).await.unwrap();
    for on in [true, false, true] {
        flip_switch(&hub, on).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    autos.set_enabled(&a.id, false, None, AGENT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(
        hub.state(&PointId::from("fake:lamp/on")).unwrap().value,
        Value::Bool(false),
        "no queued run survives switching off"
    );
}

#[tokio::test]
async fn a_changed_graph_needs_a_new_approval() {
    let (_hub, autos, _c) = setup().await;
    let mut a = approved(&autos, switch_lights_lamp()).await;
    a.graph.nodes[1].step = Step::Set {
        point: "fake:lamp/on".into(),
        value: serde_json::json!(false),
    };
    let a = autos.save(a, AGENT).await.unwrap();
    assert!(!a.is_live(), "an agent's edit is not approved");
    let checked = autos.check(&a.graph);
    assert!(checked.ok(), "{:?}", checked.problems);
    assert!(a.approved_version.is_some(), "the approved version is kept");
    let back = autos.restore(&a.id, HUMAN).await.unwrap();
    assert!(back.is_live(), "back to the version the person approved");
}

#[tokio::test]
async fn an_agent_switching_it_off_ends_its_runs_and_is_journaled() {
    let (hub, autos, _c) = setup().await;
    let graph = serde_json::json!({
        "nodes": [
            { "id": "t", "type": "when_state", "point": "fake:switch/on", "to": true },
            { "id": "w", "type": "wait", "seconds": 600 },
            { "id": "s", "type": "set", "point": "fake:lamp/on", "value": true }
        ],
        "edges": [{ "from": "t", "to": "w" }, { "from": "w", "to": "s" }]
    });
    let a = autos.save(automation(graph), HUMAN).await.unwrap();
    let a = autos.approve(&a.id, &a.fingerprint(), HUMAN).await.unwrap();
    flip_switch(&hub, true).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        autos.runs(Some(&a.id), 1).is_empty(),
        "still waiting (finished runs only)"
    );

    // Through a plain save (PUT), not set_enabled: off must still mean off.
    let mut off = a.clone();
    off.enabled = false;
    let saved = autos.save(off, AGENT).await.unwrap();
    assert!(!saved.enabled);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let runs = autos.runs(Some(&a.id), 1);
    assert_eq!(runs.len(), 1, "the waiting run ended");
    assert_eq!(runs[0].status, RunStatus::Cancelled);
    assert!(!lamp_turns(&hub, true).await, "and never acted");

    let changes: Vec<_> = hub
        .journal(20)
        .iter()
        .filter_map(|e| match &e.action {
            moli_core::Action::Automation { id, change, .. } if *id == a.id => {
                Some((e.origin, *change))
            }
            _ => None,
        })
        .collect();
    // Newest first, as the journal is read.
    assert_eq!(
        changes,
        vec![
            (Origin::Api, moli_core::AutomationChange::Updated),
            (Origin::Ui, moli_core::AutomationChange::Approved),
            (Origin::Ui, moli_core::AutomationChange::Created),
        ]
    );
}

/// A writer that keeps the prompts it is given, and never reads `on`.
#[derive(Debug, Default)]
struct Scribe(std::sync::Mutex<Vec<String>>);

impl Writer for Scribe {
    fn write(&self, prompt: String) -> BoxFuture<'_, anyhow::Result<String>> {
        self.0.lock().unwrap().push(prompt);
        Box::pin(async { Ok("Bonsoir".to_owned()) })
    }

    fn withholds(&self, key: &str) -> bool {
        key == "on"
    }
}

#[tokio::test]
async fn a_writer_never_reads_what_it_withholds() {
    let (_hub, autos, _c) = setup().await;
    let scribe = Arc::new(Scribe::default());
    autos.set_writer(scribe.clone());
    let a = approved(
        &autos,
        serde_json::json!({
            "nodes": [
                { "id": "t", "type": "manual" },
                { "id": "w", "type": "write", "prompt": "Lampe : {{fake:lamp/on}}. Il est {{heure}}." }
            ],
            "edges": [{ "from": "t", "to": "w" }]
        }),
    )
    .await;
    autos
        .run_now(&a.id, false, Some(&a.fingerprint()), HUMAN)
        .await
        .unwrap();
    for _ in 0..100 {
        if !autos.runs(Some(&a.id), 1).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let prompts = scribe.0.lock().unwrap().clone();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    // Withheld: « ? », as an unknown value; the rest is filled in.
    assert!(prompts[0].starts_with("Lampe : ?. Il est "), "{prompts:?}");
    assert!(!prompts[0].contains("{{"), "{prompts:?}");
}

#[tokio::test]
async fn said_aloud_through_every_speaker() {
    let (hub, autos, _c) = setup().await;
    assert!(autos.abilities().voice, "the fake speaker can announce");
    let graph = serde_json::json!({
        "nodes": [
            { "id": "t", "type": "when_state", "point": "fake:switch/on", "to": true },
            { "id": "n", "type": "notify", "message": "Quelqu'un est à la porte", "channels": ["voix"] }
        ],
        "edges": [{ "from": "t", "to": "n" }]
    });
    let a = autos.save(automation(graph), HUMAN).await.unwrap();
    assert!(
        autos.check(&a.graph).summary.contains("à voix haute"),
        "{}",
        autos.check(&a.graph).summary
    );
    autos.approve(&a.id, &a.fingerprint(), HUMAN).await.unwrap();
    flip_switch(&hub, true).await;
    let said = PointId::from("fake:speaker/announce");
    for _ in 0..100 {
        if hub.state(&said).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        hub.state(&said).map(|s| s.value),
        Some(Value::Text("Quelqu'un est à la porte".into()))
    );
}

const MOLI: Actor = Actor {
    human: false,
    author: Author::Assistant,
};

fn switch_lights_lamp_off() -> serde_json::Value {
    serde_json::json!({
        "nodes": [
            { "id": "t", "type": "when_state", "point": "fake:switch/on", "to": true },
            { "id": "s", "type": "set", "point": "fake:lamp/on", "value": false }
        ],
        "edges": [{ "from": "t", "to": "s" }]
    })
}

/// Moli proposes a new version of an approved automation: nothing changes,
/// the approved one keeps running, until a person confirms. Moli and agents
/// cannot confirm.
#[tokio::test]
async fn a_proposed_change_waits_for_a_person() {
    let (hub, autos, _c) = setup().await;
    let a = approved(&autos, switch_lights_lamp()).await;
    let mut new = automation(switch_lights_lamp_off());
    new.name = "Interrupteur éteint la lampe".into();
    let p = autos
        .propose(&a.id, Intent::Update(Box::new(new)), MOLI)
        .unwrap();
    assert_eq!(p.kind, "update");
    assert_eq!(p.summary, "Quand switch s'allume, éteindre lamp.");
    let now = autos.get(&a.id).unwrap();
    assert_eq!(now.fingerprint(), a.fingerprint(), "nothing moved");
    assert!(now.is_live(), "the approved version still runs");
    assert_eq!(autos.proposal_for(&a.id).unwrap().id, p.id);

    for who in [MOLI, AGENT] {
        assert!(matches!(
            autos.confirm(p.id, who).await,
            Err(AutomationError::NeedsHuman)
        ));
    }
    assert!(autos.proposal_for(&a.id).is_some(), "still waiting");
    flip_switch(&hub, true).await;
    assert!(lamp_turns(&hub, true).await, "the old version still acts");

    let Confirmed::Automation(done) = autos.confirm(p.id, HUMAN).await.unwrap() else {
        panic!("an update gives the automation back");
    };
    assert!(done.is_live(), "confirmed is approved and on");
    assert_eq!(done.name, "Interrupteur éteint la lampe");
    assert_eq!(done.author, Author::Human, "who wrote it first stays");
    assert!(autos.proposal_for(&a.id).is_none());
    assert!(
        matches!(
            autos.confirm(p.id, HUMAN).await,
            Err(AutomationError::Unknown)
        ),
        "a proposal is confirmed once"
    );
    flip_switch(&hub, false).await;
    flip_switch(&hub, true).await;
    assert!(lamp_turns(&hub, false).await, "the new version acts");
    let journal = hub.journal(10);
    assert!(
        journal.iter().any(|e| e.origin == Origin::Ui),
        "carried out in the person's name"
    );
}

/// Pause, resume, delete and run go through the same door.
#[tokio::test]
async fn pausing_resuming_deleting_and_running_need_a_person_too() {
    let (hub, autos, _c) = setup().await;
    let a = approved(&autos, switch_lights_lamp()).await;

    let pause = autos.propose(&a.id, Intent::Pause, MOLI).unwrap();
    assert!(autos.get(&a.id).unwrap().is_live(), "not off yet");
    autos.confirm(pause.id, HUMAN).await.unwrap();
    assert!(!autos.get(&a.id).unwrap().enabled);

    let resume = autos.propose(&a.id, Intent::Resume, MOLI).unwrap();
    assert!(!autos.get(&a.id).unwrap().enabled, "not on yet");
    autos.confirm(resume.id, HUMAN).await.unwrap();
    assert!(autos.get(&a.id).unwrap().is_live());

    let run = autos.propose(&a.id, Intent::Run, MOLI).unwrap();
    assert!(autos.runs(Some(&a.id), 5).is_empty(), "nothing ran yet");
    assert!(matches!(
        autos.confirm(run.id, HUMAN).await.unwrap(),
        Confirmed::Run(_)
    ));
    assert!(lamp_turns(&hub, true).await, "run for real once confirmed");

    // Saying no moves nothing.
    let delete = autos.propose(&a.id, Intent::Delete, MOLI).unwrap();
    autos.dismiss(delete.id).unwrap();
    assert!(autos.get(&a.id).is_some());
    assert!(autos.proposal_for(&a.id).is_none());
    let delete = autos.propose(&a.id, Intent::Delete, MOLI).unwrap();
    assert!(
        autos.get(&a.id).is_some(),
        "not gone before a person says so"
    );
    assert!(matches!(
        autos.confirm(delete.id, HUMAN).await.unwrap(),
        Confirmed::Deleted
    ));
    assert!(autos.get(&a.id).is_none());
}

/// What cannot be proposed: an unknown automation, a version that reaches
/// an unknown device or commands a value that only reads, running a draft,
/// resuming what runs, pausing what is off.
#[tokio::test]
async fn impossible_proposals_are_refused() {
    let (_hub, autos, _c) = setup().await;
    assert!(matches!(
        autos.propose("nope", Intent::Pause, MOLI),
        Err(AutomationError::Unknown)
    ));
    let a = approved(&autos, switch_lights_lamp()).await;
    let unknown = automation(serde_json::json!({
        "nodes": [
            { "id": "t", "type": "when_state", "point": "fake:switch/on", "to": true },
            { "id": "s", "type": "set", "point": "fake:garage/on", "value": true }
        ],
        "edges": [{ "from": "t", "to": "s" }]
    }));
    let Err(AutomationError::Invalid(why)) =
        autos.propose(&a.id, Intent::Update(Box::new(unknown)), MOLI)
    else {
        panic!("an unknown device is refused");
    };
    assert!(why.contains("garage"), "{why}");
    assert!(matches!(
        autos.propose(&a.id, Intent::Resume, MOLI),
        Err(AutomationError::Invalid(_))
    ));
    let draft = autos
        .save(automation(switch_lights_lamp_off()), MOLI)
        .await
        .unwrap();
    assert!(
        matches!(
            autos.propose(&draft.id, Intent::Run, MOLI),
            Err(AutomationError::Invalid(_))
        ),
        "a draft never runs for real"
    );
    assert!(matches!(
        autos.propose(&draft.id, Intent::Pause, MOLI),
        Err(AutomationError::Invalid(_))
    ));
    assert!(autos.proposals().is_empty(), "nothing waits");
}

/// Someone changes the automation while Moli's proposal waits: the proposal
/// no longer applies, confirming it finds nothing.
#[tokio::test]
async fn a_proposal_about_a_changed_automation_is_dropped() {
    let (_hub, autos, _c) = setup().await;
    let a = approved(&autos, switch_lights_lamp()).await;
    let p = autos
        .propose(
            &a.id,
            Intent::Update(Box::new(automation(switch_lights_lamp_off()))),
            MOLI,
        )
        .unwrap();
    let mut other = a.clone();
    other.graph.nodes[0].step = Step::WhenState {
        point: "fake:switch/on".into(),
        to: Some(serde_json::json!(false)),
        from: None,
        for_s: 0,
    };
    autos.save(other, HUMAN).await.unwrap();
    assert!(matches!(
        autos.confirm(p.id, HUMAN).await,
        Err(AutomationError::Unknown)
    ));
}

/// A camera that gives an image (or fails to), and a phone that says what it
/// received: its `push` point holds the text, then the size of the image.
#[derive(Debug)]
struct CameraAndPhone {
    broken: bool,
    /// A doorbell on battery: its image comes this late.
    slow: Option<Duration>,
    /// So many times it has only an old image to give.
    old: usize,
    room: &'static str,
}

#[derive(Debug)]
struct Lens {
    broken: bool,
    slow: Option<Duration>,
    old: usize,
    calls: AtomicUsize,
}

impl moli_runtime::media::SnapshotSource for Lens {
    fn snapshot(&self) -> BoxFuture<'_, anyhow::Result<moli_runtime::media::Image>> {
        Box::pin(async move {
            anyhow::ensure!(!self.broken, "camera asleep");
            if let Some(slow) = self.slow {
                tokio::time::sleep(slow).await;
            }
            Ok(moli_runtime::media::Image {
                content_type: "image/jpeg".into(),
                bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
                taken: (self.calls.fetch_add(1, Ordering::Relaxed) < self.old)
                    .then_some(1_700_000_000_000),
            })
        })
    }
}

impl Driver for CameraAndPhone {
    fn kind(&self) -> &'static str {
        "camera-phone-test"
    }

    fn run<'a>(&'a self, ctx: &'a mut DriverCtx) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let camera = ctx.device_id("porte");
            ctx.upsert_device(Device {
                id: camera.clone(),
                instance: ctx.instance().clone(),
                native_name: "Porte".into(),
                manufacturer: None,
                model: None,
                description: None,
                native_room: Some(self.room.into()),
                members: Vec::new(),
                points: Vec::new(),
            });
            ctx.provide_snapshots(
                &camera,
                Arc::new(Lens {
                    broken: self.broken,
                    slow: self.slow,
                    old: self.old,
                    calls: AtomicUsize::new(0),
                }) as Arc<dyn moli_runtime::media::SnapshotSource>,
            );
            ctx.upsert_device(Device {
                id: ctx.device_id("mine"),
                instance: ctx.instance().clone(),
                native_name: "mine".into(),
                manufacturer: None,
                model: None,
                description: None,
                native_room: None,
                members: Vec::new(),
                points: ["push", "push_alert", "notify"]
                    .map(|key| PointSpec {
                        key: key.into(),
                        label: "Notification".into(),
                        kind: Kind::Text,
                        access: Access {
                            read: false,
                            write: true,
                        },
                        unit: None,
                        semantic: Semantic::Other,
                    })
                    .into(),
            });
            ctx.ready();
            while let Some(cmd) = ctx.next_command().await {
                let Value::Text(text) = &cmd.value else {
                    cmd.reply(Err("text".into()));
                    continue;
                };
                let got = match &cmd.attachment {
                    Some(image) => format!("{text} [{} {}]", image.content_type, image.bytes.len()),
                    None => text.to_string(),
                };
                ctx.set_state(&cmd.device.id, &cmd.key, Value::Text(got.into()));
                cmd.reply(Ok(()));
            }
            Ok(())
        })
    }
}

fn with_the_door(image: &str) -> serde_json::Value {
    serde_json::json!({
        "nodes": [
            { "id": "t", "type": "when_state", "point": "fake:switch/on", "to": true },
            { "id": "n", "type": "notify", "title": "Porte", "message": "On sonne", "channels": ["telephone"], "image": image },
            { "id": "s", "type": "set", "point": "fake:lamp/on", "value": true }
        ],
        "edges": [{ "from": "t", "to": "n" }, { "from": "n", "to": "s" }]
    })
}

/// The run of `id` once it went past the message (the lamp after it is on).
async fn after_the_message(hub: &Hub, autos: &Automations, id: &str) -> moli_automation::Run {
    let lamp = PointId::from("fake:lamp/on");
    for _ in 0..300 {
        if hub.state(&lamp).map(|s| s.value) == Some(Value::Bool(true)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        hub.state(&lamp).map(|s| s.value),
        Some(Value::Bool(true)),
        "the run went on"
    );
    autos.runs(Some(id), 1).remove(0)
}

async fn with_camera(broken: bool) -> (Hub, Automations, CancellationToken) {
    camera_in("Entrée", broken).await
}

/// The door camera in `room` ("Chambre" is protected).
async fn camera_in(room: &'static str, broken: bool) -> (Hub, Automations, CancellationToken) {
    camera(room, broken, None, 0).await
}

async fn camera(
    room: &'static str,
    broken: bool,
    slow: Option<Duration>,
    old: usize,
) -> (Hub, Automations, CancellationToken) {
    let (hub, autos, cancel) = setup_with_options(HubOptions {
        guard: moli_runtime::guard::GuardPolicy {
            protected_rooms: vec!["Chambre".into()],
            protect_unassigned: false,
            ..Default::default()
        },
        ..Default::default()
    })
    .await;
    spawn_driver(
        &hub,
        InstanceId::from("maison"),
        Arc::new(CameraAndPhone {
            broken,
            slow,
            old,
            room,
        }),
        cancel.clone(),
    );
    for _ in 0..200 {
        if autos.abilities().phone {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (hub, autos, cancel)
}

#[tokio::test]
async fn a_message_carries_its_cameras_image_and_says_so_before_approval() {
    let (hub, autos, _c) = with_camera(false).await;
    let a = autos
        .save(automation(with_the_door("maison:porte")), HUMAN)
        .await
        .unwrap();
    let check = autos.check(&a.graph);
    assert!(check.ok(), "{:?}", check.problems);
    assert!(
        check.summary.contains("avec l'image de Porte"),
        "{}",
        check.summary
    );
    let a = autos.approve(&a.id, &a.fingerprint(), HUMAN).await.unwrap();
    autos
        .run_now(&a.id, false, Some(&a.fingerprint()), HUMAN)
        .await
        .unwrap();
    after_the_message(&hub, &autos, &a.id).await;
    assert_eq!(
        hub.state(&PointId::from("maison:mine/push"))
            .map(|s| s.value),
        Some(Value::Text("Porte\nOn sonne [image/jpeg 4]".into()))
    );
    let journaled = serde_json::to_string(&hub.journal(50)).unwrap();
    assert!(!journaled.contains("image/jpeg"), "never journaled");
}

#[tokio::test]
async fn a_camera_that_does_not_answer_never_keeps_the_text_from_leaving() {
    let (hub, autos, _c) = with_camera(true).await;
    let a = approved(&autos, with_the_door("maison:porte")).await;
    autos
        .run_now(&a.id, false, Some(&a.fingerprint()), HUMAN)
        .await
        .unwrap();
    let run = after_the_message(&hub, &autos, &a.id).await;
    assert_eq!(
        hub.state(&PointId::from("maison:mine/push"))
            .map(|s| s.value),
        Some(Value::Text("Porte\nOn sonne".into())),
        "the text, without the image"
    );
    let step = run.steps.iter().find(|s| s.node == "n").unwrap();
    assert_eq!(step.status, StepStatus::Done);
    assert!(
        step.detail
            .as_deref()
            .unwrap()
            .contains("sans l'image de maison:porte"),
        "{:?}",
        step.detail
    );
}

/// What the door's camera sent on Telegram: its text at once, then what
/// followed, for a camera that has `old` old images to give first.
async fn on_telegram(slow: Option<Duration>, old: usize) -> (String, String) {
    let (hub, autos, _c) = camera("Entrée", false, slow, old).await;
    let mut graph = with_the_door("maison:porte");
    graph["nodes"][1]["channels"] = serde_json::json!(["telegram"]);
    let a = approved(&autos, graph).await;
    autos
        .run_now(&a.id, false, Some(&a.fingerprint()), HUMAN)
        .await
        .unwrap();
    let run = after_the_message(&hub, &autos, &a.id).await;
    let sent = || {
        let state = hub.state(&PointId::from("maison:mine/notify"));
        match state.map(|s| s.value) {
            Some(Value::Text(text)) => text.to_string(),
            other => panic!("{other:?}"),
        }
    };
    let first = sent();
    let step = run.steps.iter().find(|s| s.node == "n").unwrap();
    assert_eq!(step.status, StepStatus::Done);
    assert!(step.detail.as_deref().unwrap().contains("suit"));
    for _ in 0..700 {
        if sent() != first {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (first, sent())
}

/// A doorbell on battery takes seconds to give an image: on Telegram the text
/// leaves at once, the image follows.
#[tokio::test]
async fn a_late_image_follows_its_text_on_telegram() {
    let (first, then) = on_telegram(Some(Duration::from_secs(3)), 0).await;
    assert_eq!(first, "Porte\nOn sonne", "the text did not wait");
    assert_eq!(then, "Porte [image/jpeg 4]");
}

/// It records, and has only the last alert's image: a new one is asked again.
#[tokio::test]
async fn an_old_image_is_not_sent_again_a_new_one_is_awaited() {
    let (first, then) = on_telegram(None, 1).await;
    assert_eq!(first, "Porte\nOn sonne");
    assert_eq!(then, "Porte [image/jpeg 4]");
}

#[tokio::test]
async fn a_camera_without_a_new_image_says_so() {
    let (first, then) = on_telegram(None, 9).await;
    assert_eq!(first, "Porte\nOn sonne");
    assert_eq!(then, "Porte\nLa caméra n'a pas donné de nouvelle photo.");
}

/// A protected room's camera: refused at the check, so nobody approves it.
#[tokio::test]
async fn a_protected_camera_never_goes_with_a_message() {
    let (_hub, autos, _c) = camera_in("Chambre", false).await;
    let a = autos
        .save(automation(with_the_door("maison:porte")), HUMAN)
        .await
        .unwrap();
    let check = autos.check(&a.graph);
    assert!(!check.ok());
    assert!(
        check
            .problems
            .iter()
            .any(|p| p.message.contains("ne quitte jamais") && p.message.contains("Chambre")),
        "{:?}",
        check.problems
    );
    assert!(autos.approve(&a.id, &a.fingerprint(), HUMAN).await.is_err());
}

/// Approved while the camera was in an open room, then moved into a
/// protected one: the room is read again as the message leaves, the text
/// goes alone.
#[tokio::test]
async fn a_camera_moved_into_a_protected_room_gives_no_more_images() {
    let (hub, autos, _c) = camera_in("Entrée", false).await;
    let a = approved(&autos, with_the_door("maison:porte")).await;
    hub.set_label(
        &moli_core::DeviceId::from("maison:porte"),
        moli_runtime::LabelPatch {
            name: None,
            room: Some("Chambre".into()),
        },
        Origin::Ui,
        None,
    )
    .await
    .unwrap();
    // A person can no longer run it by hand (the check refuses it now); its
    // trigger still fires.
    assert!(
        autos
            .run_now(&a.id, false, Some(&a.fingerprint()), HUMAN)
            .await
            .is_err()
    );
    flip_switch(&hub, true).await;
    let run = after_the_message(&hub, &autos, &a.id).await;
    assert_eq!(
        hub.state(&PointId::from("maison:mine/push"))
            .map(|s| s.value),
        Some(Value::Text("Porte\nOn sonne".into())),
        "the text, without the image"
    );
    let step = run.steps.iter().find(|s| s.node == "n").unwrap();
    assert!(
        step.detail.as_deref().unwrap().contains("Chambre"),
        "{:?}",
        step.detail
    );
}

#[tokio::test]
async fn only_a_device_that_gives_images_goes_with_a_message() {
    let (_hub, autos, _c) = with_camera(false).await;
    for (image, said) in [
        ("maison:mine", "ne donne pas d'image"),
        ("nulle:part", "Appareil introuvable"),
    ] {
        let check = autos.check(&serde_json::from_value::<Graph>(with_the_door(image)).unwrap());
        assert!(!check.ok(), "{image}");
        assert!(
            check.problems.iter().any(|p| p.message.contains(said)),
            "{image}: {:?}",
            check.problems
        );
    }
}
