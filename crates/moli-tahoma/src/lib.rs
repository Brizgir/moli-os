//! Somfy TaHoma driver: the box's official local API (« developer mode »),
//! no cloud.
//!
//! The person turns the developer mode on in the TaHoma app and creates a
//! token there; Moli keeps it in the encrypted store and sends it only to
//! the box whose certificate it pinned first. The box is found by its
//! announcement (`_kizboxdev._tcp`, only there once the developer mode is
//! on), so an address that changes is followed. One full load, then the
//! box's events, fetched once a second at most as Somfy asks.
//!
//! An answered order means the box took it. A shutter that then fails to
//! move is told to the house.

mod gateway;
mod model;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use moli_core::DeviceId;
use moli_net::{PIN_MISMATCH, mdns};
use moli_runtime::{BoxFuture, CommandRequest, Driver, DriverCtx, KnownAddress};
use serde::Deserialize;
use tokio::time::Instant;

use gateway::{Gateway, PORT, TokenRejected};
use model::{Event, Index, Load, Update};

const TOKEN: &str = "token";
const CERT: &str = "cert_sha256";

/// Announced by a box whose developer mode is on.
const READY: &str = "_kizboxdev._tcp";
/// Announced by any box: tells « not found » from « not opened yet ».
const PLAIN: &str = "_kizbox._tcp";
const LISTEN: Duration = Duration::from_secs(3);

/// A person is busy with the app or the dashboard: looked at this often.
const LOOK_BOX: Duration = Duration::from_secs(20);
const LOOK_TOKEN: Duration = Duration::from_secs(5);

/// Something moves (or was just asked to): the box's own limit.
const FETCH_BUSY: Duration = Duration::from_secs(1);
const FETCH_QUIET: Duration = Duration::from_secs(2);
/// Between two fetches when the box refuses them.
const FETCH_REFUSED: Duration = Duration::from_secs(60);
const BUSY: Duration = Duration::from_secs(60);
/// Everything again, in case an event was lost.
const RESYNC: Duration = Duration::from_secs(15 * 60);
/// Below the hub's 5 s command timeout, so the answer is always ours.
const COMMAND_BUDGET: Duration = Duration::from_millis(4500);
/// Orders whose end we still follow.
const MAX_FOLLOWED: usize = 64;

/// Driver configuration (`[driver.options]` in `moli.toml`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The box's address, when its announcement does not reach Moli
    /// (another network). Without it, the box is found by itself.
    #[serde(default)]
    pub host: Option<String>,
    /// The box's number (`1234-5678-9012`), when the house has several.
    #[serde(default)]
    pub gateway: Option<String>,
}

#[derive(Debug)]
pub struct Tahoma {
    config: Config,
}

impl Tahoma {
    #[must_use]
    pub fn new(config: Config) -> Self {
        Self { config }
    }
}

impl Driver for Tahoma {
    fn kind(&self) -> &'static str {
        "tahoma"
    }

    fn run<'a>(&'a self, ctx: &'a mut DriverCtx) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(run(&self.config, ctx))
    }
}

/// Orders the box took, by execution, with the device's name: only to say
/// which one failed.
type Followed = Arc<Mutex<HashMap<String, String>>>;

async fn run(config: &Config, ctx: &mut DriverCtx) -> anyhow::Result<()> {
    let Some((host, port)) = find(config, ctx).await? else {
        return Ok(()); // shutting down
    };
    let Some(pin) = pinned(ctx, &host, port).await? else {
        return Ok(());
    };
    let mut refused = None;
    let gateway = loop {
        let Some(token) = token(ctx, refused.as_deref()).await else {
            return Ok(());
        };
        let gateway = Gateway::new(&host, port, pin.clone(), token.clone())?;
        match gateway.setup().await {
            Ok(_) => break Arc::new(gateway),
            Err(e) if e.is::<TokenRejected>() => {
                tracing::warn!(instance = %ctx.instance(), "tahoma token refused by the box");
                refused = Some(token);
            }
            Err(e) if format!("{e:#}").contains(PIN_MISMATCH) => {
                let reason = moli_i18n::tr!(
                    "pilotes.tahoma.certificat_change",
                    host = host,
                    instance = ctx.instance(),
                    key = CERT
                );
                return park(ctx, reason).await;
            }
            Err(e) => return Err(e.context("tahoma")),
        }
    };
    remember(config, ctx, &host).await;
    // Listening before the load: nothing that happens in between is lost.
    let listener = gateway.listen().await?;
    let index = publish(ctx, &gateway.setup().await?);
    ctx.ready();
    follow(ctx, &gateway, listener, index).await
}

/// Shows `reason` on every surface and idles until shutdown.
async fn park(ctx: &DriverCtx, reason: String) -> anyhow::Result<()> {
    ctx.wait_for(reason);
    ctx.cancelled().await;
    Ok(())
}

/// Waits `pause`, refusing orders with `why`. `false`: shutting down.
async fn pause(ctx: &mut DriverCtx, pause: Duration, why: &str) -> bool {
    let until = Instant::now() + pause;
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(until) => return true,
            command = ctx.next_command() => match command {
                Some(command) => command.reply(Err(why.to_owned())),
                None => return false,
            },
        }
    }
}

/// Where the box is, once its developer mode is on. `None`: shutting down.
async fn find(config: &Config, ctx: &mut DriverCtx) -> anyhow::Result<Option<(String, u16)>> {
    if let Some(host) = &config.host {
        return Ok(Some((host.clone(), PORT)));
    }
    loop {
        let services = mdns::browse(&[READY, PLAIN], LISTEN).await?;
        let seen = |kind| {
            services
                .iter()
                .find(|s| s.kind == kind && wanted(config.gateway.as_deref(), s))
        };
        if let Some(found) = seen(READY) {
            return Ok(Some((
                found.address.to_string(),
                found.port.unwrap_or(PORT),
            )));
        }
        let reason = if seen(PLAIN).is_some() {
            moli_i18n::tr!("pilotes.tahoma.mode_developpeur")
        } else if let Some(known) = ctx.known_address() {
            // An announcement lost on the way: where it was last.
            return Ok(Some((known.host, PORT)));
        } else {
            moli_i18n::tr!("pilotes.tahoma.introuvable")
        };
        ctx.wait_for(reason.clone());
        if !pause(ctx, LOOK_BOX, &reason).await {
            return Ok(None);
        }
    }
}

/// Whether this announcement is the box asked for (any, when none is).
fn wanted(gateway: Option<&str>, service: &mdns::Service) -> bool {
    gateway.is_none_or(|number| {
        let number = number.trim();
        service.name.contains(number)
            || service
                .txt
                .iter()
                .any(|t| t.strip_prefix("gateway_pin=") == Some(number))
    })
}

/// The certificate to expect: the one seen the first time, stored before
/// the token ever leaves. `None`: shutting down.
async fn pinned(ctx: &DriverCtx, host: &str, port: u16) -> anyhow::Result<Option<String>> {
    if let Some(pin) = ctx.secret(CERT) {
        return Ok(Some(pin));
    }
    if !ctx.can_store_secrets() {
        let reason = moli_i18n::tr!(
            "pilotes.tahoma.coffre",
            problem = ctx.secrets_problem().unwrap_or_default()
        );
        park(ctx, reason).await?;
        return Ok(None);
    }
    let seen = Gateway::first_contact(host, port).await.context("tahoma")?;
    ctx.store_secret(CERT, &seen).await?;
    tracing::info!(instance = %ctx.instance(), "tahoma certificate pinned");
    Ok(Some(seen))
}

/// The person's token, other than the one the box just refused. `None`:
/// shutting down.
async fn token(ctx: &mut DriverCtx, refused: Option<&str>) -> Option<String> {
    let mut said = false;
    loop {
        let filed = ctx
            .secret(TOKEN)
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty() && Some(t.as_str()) != refused);
        if filed.is_some() {
            return filed;
        }
        let reason = if refused.is_some() {
            moli_i18n::tr!("pilotes.tahoma.jeton_refuse")
        } else {
            moli_i18n::tr!("pilotes.tahoma.jeton_a_donner")
        };
        if !said {
            ctx.wait_for(reason.clone());
            said = true;
        }
        if !pause(ctx, LOOK_TOKEN, &reason).await {
            return None;
        }
    }
}

/// Remembers where the box answered (journaled when it moved).
async fn remember(config: &Config, ctx: &DriverCtx, host: &str) {
    let address = KnownAddress {
        configured: config.host.clone().unwrap_or_default(),
        host: host.to_owned(),
        mac: None,
        identity: None,
    };
    match ctx.known_address() {
        Some(known) if known.host != host => ctx.moved(None, &known.host, address).await,
        _ => ctx.remember_address(address).await,
    }
}

/// Publishes every device of the setup, and forgets those that left.
fn publish(ctx: &DriverCtx, setup: &serde_json::Value) -> Index {
    let Load {
        devices,
        updates,
        index,
    } = model::load(ctx.instance(), setup);
    let keep: Vec<DeviceId> = devices.iter().map(|d| d.id.clone()).collect();
    for id in ctx.devices() {
        if !keep.contains(&id) {
            ctx.remove_device(&id);
        }
    }
    tracing::info!(instance = %ctx.instance(), devices = devices.len(), "tahoma loaded");
    for device in devices {
        ctx.upsert_device(device);
    }
    for update in updates {
        apply(ctx, update);
    }
    index
}

fn apply(ctx: &DriverCtx, update: Update) {
    for (key, value) in update.values {
        ctx.set_state(&update.device, key, value);
    }
    if let Some(online) = update.online {
        ctx.set_availability(&update.device, online);
    }
}

/// Events and orders, until the box stops answering.
async fn follow(
    ctx: &mut DriverCtx,
    gateway: &Arc<Gateway>,
    mut listener: String,
    mut index: Index,
) -> anyhow::Result<()> {
    let followed = Followed::default();
    let mut busy_until = Instant::now();
    let mut loaded = Instant::now();
    let mut answered = false;
    let mut refused = false;
    loop {
        let now = Instant::now();
        let rest = if refused {
            FETCH_REFUSED
        } else if now < busy_until {
            FETCH_BUSY
        } else {
            FETCH_QUIET
        };
        let next = now + rest;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(next) => break,
                command = ctx.next_command() => match command {
                    Some(command) => {
                        spawn_command(gateway, &index, &followed, command);
                        busy_until = Instant::now() + BUSY;
                    }
                    None => return Ok(()),
                },
            }
        }
        let mut reload = loaded.elapsed() > RESYNC;
        if let Some(events) = gateway.events(&listener).await? {
            answered = true;
            refused = false;
            if !events.is_empty() {
                busy_until = Instant::now() + BUSY;
            }
            for event in &events {
                match index.event(event) {
                    Event::Changed(update) => apply(ctx, update),
                    Event::Reload => reload = true,
                    Event::Failed { execution, why } => {
                        failed(ctx, &followed, &execution, &why);
                    }
                    Event::Nothing => {}
                }
            }
        } else {
            // A listener that never answered once: the box refuses them,
            // asking again at once would only wear it out.
            refused = !answered;
            answered = false;
            listener = gateway.listen().await?;
            reload = true;
        }
        if reload {
            index = publish(ctx, &gateway.setup().await?);
            loaded = Instant::now();
        }
    }
}

/// An order of ours the box took, then could not carry out: the house is
/// told. A person who stops a shutter on the way is no failure.
fn failed(ctx: &DriverCtx, followed: &Followed, execution: &str, why: &str) {
    let name = followed
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(execution);
    let Some(name) = name else { return };
    if why.contains("CANCELLED") {
        return;
    }
    tracing::warn!(instance = %ctx.instance(), device = name, why, "tahoma order failed");
    ctx.media_publisher().tell(
        "TaHoma",
        moli_i18n::tr!("pilotes.tahoma.echec", name = name, why = why),
    );
}

/// Orders run beside the event loop: a slow box never freezes events.
fn spawn_command(
    gateway: &Arc<Gateway>,
    index: &Index,
    followed: &Followed,
    command: CommandRequest,
) {
    let order = index.cover(&command.device.id).and_then(|cover| {
        let order = cover.encode(&command.key, &command.value)?;
        Some((Arc::clone(cover), order))
    });
    let Some((cover, order)) = order else {
        command.reply(Err(moli_i18n::tr!("pilotes.tahoma.non_ecrivable")));
        return;
    };
    let gateway = Arc::clone(gateway);
    let followed = Arc::clone(followed);
    tokio::spawn(async move {
        let sent = gateway.execute(&cover.url, order.command, &order.parameters);
        let result = match tokio::time::timeout(COMMAND_BUDGET, sent).await {
            Ok(Ok(execution)) => {
                let mut followed = followed.lock().unwrap_or_else(PoisonError::into_inner);
                if followed.len() >= MAX_FOLLOWED {
                    followed.clear();
                }
                followed.insert(execution, cover.name.clone());
                Ok(())
            }
            Ok(Err(e)) => Err(moli_i18n::tr!(
                "pilotes.tahoma.refus",
                why = format!("{e:#}")
            )),
            Err(_) => Err(moli_i18n::tr!("pilotes.tahoma.muette")),
        };
        command.reply(result);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_asked_for_is_recognised_by_its_number() {
        let service = |name: &str, txt: &[&str]| mdns::Service {
            kind: READY.into(),
            name: name.into(),
            address: [192, 168, 1, 20].into(),
            port: Some(PORT),
            txt: txt.iter().map(|t| (*t).to_owned()).collect(),
        };
        let named = service("gateway-1234-5678-9012", &["api_version=1"]);
        let told = service("tahoma", &["gateway_pin=1234-5678-9012"]);
        for s in [&named, &told] {
            assert!(wanted(None, s));
            assert!(wanted(Some(" 1234-5678-9012 "), s));
            assert!(!wanted(Some("9999-5678-9012"), s));
        }
    }
}
