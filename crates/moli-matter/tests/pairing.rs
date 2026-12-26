//! A voice assistant, played by the library's own controller, pairs with
//! the bridge using the code the dashboard shows, then commands a lamp and
//! a shutter of a made-up house, over a real socket.

use std::num::NonZeroU8;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use futures_lite::future::{block_on, or};
use moli_core::{Access, Device, InstanceId, Kind, PointId, PointSpec, Semantic, Value};
use moli_matter::Bridge;
use moli_runtime::{BoxFuture, Driver, DriverCtx, Hub, HubOptions, MasterKey, spawn_driver};
use rs_matter::Matter;
use rs_matter::cert::r#gen::VALID_FOREVER;
use rs_matter::cert::{MAX_CERT_TLV_AND_ASN1_LEN, MAX_CERT_TLV_LEN};
use rs_matter::crypto::{
    CanonAeadKey, CanonPkcSecretKey, Crypto, Rng as _, SecretKey as _, SigningSecretKey as _,
    test_only_crypto,
};
use rs_matter::dm::clusters::decl::bridged_device_basic_information::BridgedDeviceBasicInformationClient as _;
use rs_matter::dm::clusters::decl::level_control::{LevelControlClient as _, OptionsBitmap};
use rs_matter::dm::clusters::decl::on_off::OnOffClient as _;
use rs_matter::dm::clusters::decl::window_covering::WindowCoveringClient as _;
use rs_matter::dm::devices::test::{TEST_DEV_ATT, TEST_DEV_COMM, TEST_DEV_DET};
use rs_matter::error::Error;
use rs_matter::onboard::cac::{IcacGenerator, RcacGenerator};
use rs_matter::onboard::noc::NocGenerator;
use rs_matter::onboard::{CommissionOptions, Commissioner};
use rs_matter::sc::ExchangeInitiator as _;
use rs_matter::tlv::Nullable;
use rs_matter::transport::exchange::Exchange;
use rs_matter::transport::network::mdns::{DottedName, MdnsRemoteService};
use rs_matter::transport::network::{
    Address, IpAddr, MatterRemoteService, NoNetwork, SocketAddr, SocketAddrV6,
};
use rs_matter::utils::storage::String as Text;
use tokio_util::sync::CancellationToken;

const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const CONTROLLER: u64 = 112_233;
const MOLI: u64 = 112_234;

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
    min: Some(0.0),
    max: Some(100.0),
    step: None,
};

impl Driver for Fake {
    fn kind(&self) -> &'static str {
        "fake"
    }

    fn run<'a>(&'a self, ctx: &'a mut DriverCtx) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let words = ["open", "close", "stop"].map(Into::into).to_vec();
            for (name, points) in [
                (
                    "Entrée",
                    vec![
                        point("on", Kind::Binary, Semantic::OnOff),
                        point("brightness", PERCENT, Semantic::Other),
                    ],
                ),
                (
                    "Volet",
                    vec![
                        point("control", Kind::Enum { values: words }, Semantic::Other),
                        point("percent_control", PERCENT, Semantic::Other),
                    ],
                ),
            ] {
                ctx.upsert_device(Device {
                    id: ctx.device_id(name),
                    instance: ctx.instance().clone(),
                    native_name: name.into(),
                    manufacturer: None,
                    model: None,
                    description: None,
                    native_room: Some("Entrée".into()),
                    members: Vec::new(),
                    points,
                });
            }
            let lamp = ctx.device_id("Entrée");
            ctx.set_state(&lamp, "on", Value::Bool(false));
            ctx.set_state(&lamp, "brightness", Value::Float(80.0));
            let shutter = ctx.device_id("Volet");
            ctx.set_state(&shutter, "percent_control", Value::Float(100.0));
            ctx.ready();
            while let Some(cmd) = ctx.next_command().await {
                ctx.set_state(&cmd.device.id, &cmd.key, cmd.value.clone());
                cmd.reply(Ok(()));
            }
            Ok(())
        })
    }
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..300 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never: {what}");
}

/// The passcode inside an 11-digit code, as an assistant's app reads it.
fn passcode(code: &str) -> u32 {
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    assert_eq!(digits.len(), 11, "{code}");
    let low: u32 = digits[1..6].parse().unwrap();
    let high: u32 = digits[6..10].parse().unwrap();
    (low & 0x3fff) | (high << 14)
}

/// The bridge's address, answered in place of the network's discovery.
async fn found(matter: &Matter<'_>, at: SocketAddrV6) -> Result<(), Error> {
    // Kept: a request is dropped with the responder that took it.
    let responder = matter.transport().mdns_responder();
    loop {
        let service = responder.wait_resolve_request().await;
        if !matches!(service, MatterRemoteService::Operational { .. }) {
            continue;
        }
        let mut name = Text::<128>::new();
        service.instance_name(&mut name);
        matter.transport().try_deposit_mdns_resolve(
            &MdnsRemoteService {
                instance_name: DottedName(name.as_str()),
                port: Some(at.port()),
                addrs: std::iter::once(IpAddr::V6(*at.ip())),
                txt: std::iter::empty(),
                scope_id: 0,
            },
            &[],
        );
    }
}

/// The assistant's own keys, then the pairing.
async fn pair<C: Crypto>(
    matter: &Matter<'_>,
    crypto: &C,
    at: Address,
    code: u32,
) -> Result<NonZeroU8, Error> {
    let mut root = [0u8; MAX_CERT_TLV_AND_ASN1_LEN];
    let mut root = RcacGenerator::new(&mut root);
    let (root_key, root) = root.generate(crypto, 1, VALID_FOREVER)?;
    let mut middle = [0u8; MAX_CERT_TLV_AND_ASN1_LEN];
    let mut middle = IcacGenerator::new(&mut middle);
    let (middle_key, middle) =
        middle.generate(crypto, root_key.reference(), root, VALID_FOREVER)?;
    let mut nodes = [0u8; MAX_CERT_TLV_AND_ASN1_LEN];
    let mut nodes = NocGenerator::create(middle_key.reference(), root, middle, &mut nodes)?;

    let key = crypto.generate_secret_key()?;
    let mut request = [0u8; 256];
    let request = key.csr(&mut request)?;
    let mut own = CanonPkcSecretKey::new();
    key.write_canon(&mut own)?;
    let cert = nodes.generate(crypto, request, CONTROLLER, &[], VALID_FOREVER)?;
    let mut group = CanonAeadKey::new();
    crypto.rand()?.fill_bytes(group.access_mut());
    let fabric = matter.with_state(|state| {
        state
            .fabrics
            .add(
                crypto,
                own.reference(),
                root,
                cert,
                middle,
                Some(group.reference()),
                0xFFF1,
                CONTROLLER,
            )
            .map(|f| f.fab_idx())
    })?;

    let mut paper = [0u8; MAX_CERT_TLV_LEN];
    let mut assistant = Commissioner::new(matter, crypto, fabric, &mut nodes, &mut paper);
    let options = CommissionOptions {
        allow_test_attestation: true,
        ..CommissionOptions::default()
    };
    let done = assistant
        .commission(at, code, &options, MOLI, VALID_FOREVER, &())
        .await?;
    assistant.complete_via_case(&done, &()).await?;
    Ok(fabric)
}

/// Everything the assistant does, in the order the user would.
async fn assistant(port: SocketAddrV6, code: u32) -> Result<(), Error> {
    let matter = Box::leak(Box::new(Matter::new(
        &TEST_DEV_DET,
        TEST_DEV_COMM,
        &TEST_DEV_ATT,
        0,
    )));
    let matter: &Matter<'_> = matter;
    let crypto = test_only_crypto();
    let socket = async_io::Async::<std::net::UdpSocket>::bind(([0u16; 8], 0))?;
    let life = or(
        matter.run(&crypto, &socket, &socket, NoNetwork),
        found(matter, port),
    );
    let talk = async {
        let at = Address::Udp(SocketAddr::V6(port));
        assert!(
            pair(matter, &crypto, at, code ^ 1).await.is_err(),
            "paired with a wrong code"
        );
        let fabric = pair(matter, &crypto, at, code).await?;
        let ask = || Exchange::initiate(matter, test_only_crypto(), fabric, MOLI);

        // The names are Moli's; the first number is the lamp's.
        let name = ask()
            .await?
            .bridged_device_basic_information()
            .node_label_read_with(2, |v| v.map(ToString::to_string))
            .await??;
        assert_eq!(name, "Entrée");
        assert!(!ask().await?.on_off().on_off_read(2).await?);
        ask().await?.on_off().on(2).await?;
        // Read back at once, as an assistant does.
        assert!(ask().await?.on_off().on_off_read(2).await?);

        ask()
            .await?
            .level_control()
            .move_to_level_with_on_off(2, |r| {
                r.level(127)?
                    .transition_time(Nullable::none())?
                    .options_mask(OptionsBitmap::empty())?
                    .options_override(OptionsBitmap::empty())?
                    .end()
            })
            .await?;
        let level = ask().await?.level_control().current_level_read(2).await?;
        assert_eq!(level.into_option(), Some(127));

        // « ferme le volet à 30 % » : 70 % closed for Matter.
        ask()
            .await?
            .window_covering()
            .go_to_lift_percentage(3, |r| r.lift_percent_100_ths_value(7_000)?.end())
            .await?;
        // A device nobody ticked does not exist for the assistant.
        assert!(ask().await?.on_off().on(4).await.is_err());
        Ok(())
    };
    or(
        async {
            life.await?;
            panic!("the assistant's network stopped")
        },
        talk,
    )
    .await
}

fn folder() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("moli-matter-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test(flavor = "multi_thread")]
async fn an_assistant_pairs_and_commands() {
    let dir = folder();
    let hub = Hub::new(HubOptions {
        secrets: Some((dir.join("secrets.enc"), MasterKey::new(KEY.into()))),
        ..HubOptions::default()
    })
    .unwrap();
    spawn_driver(
        &hub,
        InstanceId::from("fake"),
        Arc::new(Fake),
        CancellationToken::new(),
    );
    let says = |id: &str| hub.state(&PointId::from(id)).map(|s| s.value);
    until("the house", || says("fake:Volet/percent_control").is_some()).await;

    let cancel = CancellationToken::new();
    let bridge = Bridge::open(&hub, &dir, cancel.clone()).unwrap();
    let state = bridge.status(true);
    assert!(state.available && !state.enabled && !state.running && state.code.is_none());

    // Off by default; a person turns it on and ticks the devices.
    let to = bridge.clone();
    let on = move |devices: &[&str]| {
        let to = to.clone();
        let devices = devices.iter().map(|&id| id.into()).collect();
        tokio::task::spawn_blocking(move || to.set(Some(true), Some(devices)))
    };
    assert!(on(&["fake:unknown"]).await.unwrap().is_err());
    on(&["fake:Entrée"]).await.unwrap().unwrap();
    on(&["fake:Entrée", "fake:Volet"]).await.unwrap().unwrap();
    until("the pairing opens", || bridge.status(true).pairing).await;
    // The code is a person's to read.
    assert!(bridge.status(false).code.is_none());
    let code = passcode(&bridge.status(true).code.unwrap());

    let port = SocketAddrV6::new(
        std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped(),
        rs_matter::MATTER_PORT,
        0,
        0,
    );
    // The library keeps large values on the stack.
    let done = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || block_on(pin!(assistant(port, code))))
        .unwrap();
    until("the assistant is done", || done.is_finished()).await;
    done.join().unwrap().unwrap();

    until("the lamp", || {
        says("fake:Entrée/on") == Some(Value::Bool(true))
            && says("fake:Entrée/brightness") == Some(Value::Float(50.0))
    })
    .await;
    until("the shutter", || {
        says("fake:Volet/percent_control") == Some(Value::Float(30.0))
    })
    .await;
    until("paired", || bridge.status(false).paired).await;

    // Nothing of the pairing lies in the clear.
    let plain = std::fs::read_to_string(dir.join("matter.json")).unwrap();
    assert!(
        !plain.contains(&code.to_string()) && !plain.contains("passcode"),
        "{plain}"
    );

    // Moli restarts: the assistant is still known, and the door stays shut.
    cancel.cancel();
    until("stopped", || !bridge.status(false).running).await;
    let again = Bridge::open(&hub, &dir, CancellationToken::new()).unwrap();
    until("back", || {
        again.status(false).running && again.status(false).paired
    })
    .await;
    assert!(!again.status(false).pairing);

    // Forgotten: nobody is known, and the code is another one.
    let to = again.clone();
    tokio::task::spawn_blocking(move || to.forget())
        .await
        .unwrap()
        .unwrap();
    until("the pairing opens again", || {
        again.status(true).code.is_some()
    })
    .await;
    assert!(!again.status(false).paired);
    assert_ne!(passcode(&again.status(true).code.unwrap()), code);
    let _ = std::fs::remove_dir_all(&dir);
}
