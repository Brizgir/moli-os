//! Scenes, the bridge to voice assistants and Telegram, through the API:
//! anyone of the house plays a scene; only a person makes one, lets an
//! assistant in, or gives a bot its token.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use moli_core::{Access, Device, InstanceId, Kind, PointId, PointSpec, Semantic, Value};
use moli_runtime::guard::GuardPolicy;
use moli_runtime::{BoxFuture, Driver, DriverCtx, Hub, HubOptions, spawn_driver};
use moli_scenes::{Book, Scenes};
use serde_json::{Value as Json, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const PIN: &str = "482915";
const UI: &str = "X-Moli-Origin: ui\r\n";

struct Lamps;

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

impl Driver for Lamps {
    fn kind(&self) -> &'static str {
        "fake"
    }

    fn run<'a>(&'a self, ctx: &'a mut DriverCtx) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            for (name, room) in [("a", "Salon"), ("b", "Salon"), ("bedside", "Chambre")] {
                let id = ctx.device_id(name);
                let range = |min, max| Kind::Numeric {
                    min: Some(min),
                    max: Some(max),
                    step: None,
                };
                ctx.upsert_device(Device {
                    id: id.clone(),
                    instance: ctx.instance().clone(),
                    native_name: name.into(),
                    manufacturer: None,
                    model: None,
                    description: None,
                    native_room: Some(room.into()),
                    members: Vec::new(),
                    points: vec![
                        point("on", Kind::Binary, Semantic::OnOff),
                        point("brightness", range(0.0, 100.0), Semantic::Other),
                        point("color", Kind::Text, Semantic::Other),
                        point("color_temp", range(153.0, 500.0), Semantic::Other),
                    ],
                });
                ctx.set_state(&id, "on", Value::Bool(name == "a"));
                ctx.set_state(&id, "brightness", Value::Float(35.0));
                ctx.set_state(&id, "color", Value::from("#ff8800"));
                ctx.set_state(&id, "color_temp", Value::Null);
            }
            ctx.ready();
            while let Some(cmd) = ctx.next_command().await {
                ctx.set_state(&cmd.device.id, &cmd.key, cmd.value.clone());
                cmd.reply(Ok(()));
            }
            Ok(())
        })
    }
}

struct House {
    hub: Hub,
    addr: String,
    dir: PathBuf,
    person: String,
}

impl House {
    async fn open(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("moli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hub = Hub::new(HubOptions {
            secrets: Some((
                dir.join("secrets.enc"),
                moli_runtime::MasterKey::generate().unwrap(),
            )),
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
            Arc::new(Lamps),
            CancellationToken::new(),
        );
        let book = Book::open(&dir.join("scenes.json")).unwrap();
        spawn_driver(
            &hub,
            InstanceId::from(moli_scenes::INSTANCE),
            Arc::new(Scenes::new(
                hub.clone(),
                book.clone(),
                jiff::tz::TimeZone::UTC,
            )),
            CancellationToken::new(),
        );
        until("the lamps", || {
            hub.state(&"fake:bedside/color_temp".into()).is_some()
        })
        .await;
        let options = moli_api::Options {
            ui_pin: Some(moli_api::UiPin::new(PIN)),
            scenes: Some(book),
            matter: Some(moli_matter::Bridge::open(&hub, &dir, CancellationToken::new()).unwrap()),
            // Cancelled: its driver never calls Telegram.
            telegram: Some(moli_telegram::Setup::open(&hub, {
                let stopped = CancellationToken::new();
                stopped.cancel();
                stopped
            })),
            ..moli_api::Options::default()
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let app = moli_api::router(hub.clone(), CancellationToken::new(), &options)
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (status, head, _) =
            request(&addr, "POST", "/api/session", &json!({ "pin": PIN }), "").await;
        assert_eq!(status, 200);
        let cookie = head
            .lines()
            .find_map(|l| l.split_once("moli_session="))
            .map(|(_, rest)| rest.split(';').next().unwrap().to_owned())
            .unwrap();
        Self {
            hub,
            addr,
            dir,
            person: format!("{UI}Cookie: moli_session={cookie}\r\n"),
        }
    }

    async fn ask(&self, who: &str, method: &str, path: &str, body: Json) -> (u16, Json) {
        let (status, _, body) = request(&self.addr, method, path, &body, who).await;
        (status, serde_json::from_str(&body).unwrap_or(Json::Null))
    }

    fn says(&self, point: &str) -> Option<Value> {
        self.hub.state(&PointId::from(point)).map(|s| s.value)
    }
}

impl Drop for House {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(Path::new(&self.dir));
    }
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

async fn request(
    addr: &str,
    method: &str,
    path: &str,
    body: &Json,
    extra: &str,
) -> (u16, String, String) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         Content-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(body.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let raw = String::from_utf8_lossy(&raw).to_string();
    let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
    (
        raw[9..12].parse().unwrap(),
        headers.to_owned(),
        body.to_owned(),
    )
}

#[tokio::test]
async fn a_person_saves_the_lights_and_anyone_puts_them_back() {
    let house = House::open("scenes").await;
    let wish = json!({ "name": "Soirée film", "icon": "movie", "lights": ["fake:a", "fake:b"] });
    // Without the code: read, not written.
    let (status, _) = house.ask(UI, "GET", "/api/scenes", json!(null)).await;
    assert_eq!(status, 200);
    let (status, _) = house.ask(UI, "POST", "/api/scenes", wish.clone()).await;
    assert_eq!(status, 403);
    let (status, _) = house
        .ask(UI, "PUT", "/api/rhythm", json!({ "lights": ["fake:a"] }))
        .await;
    assert_eq!(status, 403);
    assert!(house.hub.device(&"scenes:maison".into()).is_none());

    // The bedroom is no part of a scene, which anyone may ask for.
    let bedroom = json!({ "name": "Nuit", "lights": ["fake:bedside"] });
    let (status, _) = house
        .ask(&house.person, "POST", "/api/scenes", bedroom)
        .await;
    assert_eq!(status, 422);
    let empty = json!({ "name": "Rien", "lights": [] });
    let (status, _) = house.ask(&house.person, "POST", "/api/scenes", empty).await;
    assert_eq!(status, 422);

    let (status, saved) = house.ask(&house.person, "POST", "/api/scenes", wish).await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["scenes"][0]["id"], "soiree-film");
    assert_eq!(
        saved["scenes"][0]["lights"],
        json!([
            { "id": "fake:a", "color": "#ff8800", "brightness": 35.0 },
            { "id": "fake:b", "off": true },
        ])
    );

    // The room is lit otherwise, then the scene is asked without a code.
    until("the device", || house.says("scenes:maison/scene").is_some()).await;
    for (point, value) in [
        ("fake:a/brightness", json!(100)),
        ("fake:a/color", json!("#ffffff")),
        ("fake:b/on", json!(true)),
        ("scenes:maison/scene", json!("soiree-film")),
    ] {
        let order = json!({ "point": point, "value": value });
        let (status, body) = house.ask(UI, "POST", "/api/command", order).await;
        assert_eq!(status, 200, "{point}: {body}");
    }
    until("the scene", || {
        house.says("fake:a/brightness") == Some(Value::Float(35.0))
            && house.says("fake:a/color") == Some(Value::from("#ff8800"))
            && house.says("fake:b/on") == Some(Value::Bool(false))
    })
    .await;
    assert_eq!(
        house.says("scenes:maison/scene"),
        Some(Value::from("soiree-film"))
    );
    // The bedroom did not move.
    assert_eq!(house.says("fake:bedside/on"), Some(Value::Bool(false)));

    // Removed: the device goes with its last scene.
    let path = "/api/scenes/soiree-film";
    let (status, _) = house.ask(UI, "DELETE", path, json!(null)).await;
    assert_eq!(status, 403);
    let (status, _) = house.ask(&house.person, "DELETE", path, json!(null)).await;
    assert_eq!(status, 200);
    until("no scene", || {
        house.hub.device(&"scenes:maison".into()).is_none()
    })
    .await;
    let (status, _) = house.ask(&house.person, "DELETE", path, json!(null)).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn a_light_of_the_rhythm_takes_the_hour_when_it_is_switched_on() {
    let house = House::open("rhythm").await;
    let (status, body) = house
        .ask(
            &house.person,
            "PUT",
            "/api/rhythm",
            json!({ "lights": ["fake:b"] }),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    until("the rhythm", || {
        house.says("scenes:maison/rhythm") == Some(Value::Bool(true))
    })
    .await;
    let on = |id: &str| json!({ "point": format!("fake:{id}/on"), "value": true });
    house.ask(UI, "POST", "/api/command", on("b")).await;
    // Whatever the hour, a white between the curve's ends.
    until("a white", || {
        house
            .says("fake:b/color_temp")
            .and_then(|v| v.as_f64())
            .is_some_and(|m| (230.0..=456.0).contains(&m))
    })
    .await;
    // The other lamp does not follow.
    assert_eq!(house.says("fake:a/color_temp"), Some(Value::Null));
}

#[tokio::test]
async fn only_a_person_lets_an_assistant_in() {
    let house = House::open("matter").await;
    let (status, seen) = house.ask(UI, "GET", "/api/matter", json!(null)).await;
    assert_eq!(status, 200);
    assert_eq!(seen["enabled"], false);
    for (method, path) in [
        ("PUT", "/api/matter"),
        ("POST", "/api/matter/pair"),
        ("POST", "/api/matter/forget"),
    ] {
        let (status, _) = house
            .ask(UI, method, path, json!({ "enabled": true }))
            .await;
        assert_eq!(status, 403, "{path}");
    }
    // The protected room stays out, even for a person.
    let bedroom = json!({ "devices": ["fake:bedside"] });
    let (status, body) = house
        .ask(&house.person, "PUT", "/api/matter", bedroom)
        .await;
    assert_eq!(status, 422, "{body}");
    // Chosen, not enabled: nothing listens.
    let lamp = json!({ "devices": ["fake:a"] });
    let (status, body) = house.ask(&house.person, "PUT", "/api/matter", lamp).await;
    assert_eq!(status, 200, "{body}");
    let (_, seen) = house.ask(UI, "GET", "/api/matter", json!(null)).await;
    assert_eq!(seen["enabled"], false);
    assert!(seen["code"].is_null(), "{seen}");
}

#[tokio::test]
async fn only_a_person_gives_the_bot_its_token() {
    let house = House::open("telegram").await;
    let token = "123456:abcdefghijabcdefghijabcdefghijabcde";
    let (status, seen) = house.ask(UI, "GET", "/api/telegram", json!(null)).await;
    assert_eq!(status, 200);
    assert_eq!(
        (&seen["available"], &seen["token"]),
        (&json!(true), &json!(false))
    );
    for (method, path) in [
        ("PUT", "/api/telegram/token"),
        ("POST", "/api/telegram/pair"),
        ("POST", "/api/telegram/forget"),
    ] {
        let (status, _) = house.ask(UI, method, path, json!({ "token": token })).await;
        assert_eq!(status, 403, "{path}");
    }
    let put = async |given: &str| {
        house
            .ask(
                &house.person,
                "PUT",
                "/api/telegram/token",
                json!({ "token": given }),
            )
            .await
    };
    assert_eq!(put("bonjour").await.0, 422);
    let (status, body) = put(token).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["token"], true);
    assert!(!body.to_string().contains("abcdefghij"), "never sent back");
    // No bot has answered: no link to give.
    let (status, _) = house
        .ask(&house.person, "POST", "/api/telegram/pair", json!(null))
        .await;
    assert_eq!(status, 409);
    let (status, body) = house
        .ask(&house.person, "POST", "/api/telegram/forget", json!(null))
        .await;
    assert_eq!(status, 200);
    assert_eq!(body["token"], false);
}
