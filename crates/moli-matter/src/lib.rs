//! Moli as a Matter bridge: a voice assistant of the home (Alexa, Google,
//! Apple) finds Moli on the network and commands, by their names, the
//! lamps, plugs and shutters a person ticked. Nothing leaves the house on
//! Moli's side and no account is asked: the assistant talks to Moli over
//! the local network, with keys both exchanged when they were paired.
//!
//! Off until a person turns it on from the dashboard. Every order goes
//! through the hub, as an agent's: the guard has the last word.

pub mod expose;
mod house;
mod node;
mod vault;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use futures_lite::future::{block_on, or};
use moli_core::DeviceId;
use moli_runtime::{DurableSecrets, Hub};
use rs_matter::Matter;
use rs_matter::crypto::default_crypto;
use rs_matter::dm::clusters::basic_info::BasicInfoConfig;
use rs_matter::dm::clusters::desc::{self, ClusterHandler as _};
use rs_matter::dm::clusters::gen_diag::{NetifDiag, NetifInfo};
use rs_matter::dm::clusters::groups::{self, ClusterHandler as _};
use rs_matter::dm::clusters::identify;
use rs_matter::dm::devices::test::{DAC_PRIVKEY, TEST_DEV_ATT, TEST_PID, TEST_VID};
use rs_matter::dm::endpoints::ROOT_ENDPOINT_ID;
use rs_matter::dm::networks::eth::EthNetwork;
use rs_matter::dm::networks::{NetChangeNotif, SysNetifs};
use rs_matter::dm::{Async, DataModel, Dataver, EmptyHandler};
use rs_matter::error::Error;
use rs_matter::stack::MatterStack;
use rs_matter::stack::eth::PreexistingEthernet;
use rs_matter::stack::net::std::StdNetStack;
use rs_matter::transport::network::mdns::builtin::BuiltinMdns;
use rs_matter::utils::init::InitMaybeUninit as _;
use serde::Serialize;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::expose::{Candidate, Choice, candidates};
use crate::house::House;
use crate::node::{Devices, HouseNode, LIST, answers};
use crate::vault::{Identity, VaultStore};

/// The vault's section, and the driver name no other part of Moli takes.
const SECTION: &str = "matter";
/// The library's own arena for its tasks; an unoptimized build needs more.
const ARENA: usize = 256 * 1024;
/// The library keeps large values on the stack.
const THREAD_STACK: usize = 16 * 1024 * 1024;
/// After a failure (the network is not there yet), before trying again.
const RETRY: Duration = Duration::from_secs(30);

/// The bridge, as the dashboard drives it.
#[derive(Clone)]
pub struct Bridge(Arc<Inner>);

impl std::fmt::Debug for Bridge {
    // Never the identity: the code lets an assistant in.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Bridge")
    }
}

struct Inner {
    house: House,
    path: PathBuf,
    vault: Option<DurableSecrets>,
    link: Arc<Link>,
    /// One change at a time: file, house and thread stay in step.
    changing: Mutex<()>,
    /// Bumped when the bridge must start over: turned on, off, forgotten.
    start: watch::Sender<u64>,
}

/// Between the dashboard and the running bridge.
#[derive(Default)]
struct Link {
    /// The list of devices may be another one.
    list: Notify,
    /// A person wants to pair an assistant.
    pair: Notify,
    running: AtomicBool,
    paired: AtomicBool,
    pairing: AtomicBool,
    problem: Mutex<Option<String>>,
}

impl Link {
    fn stopped(&self, problem: Option<String>) {
        self.running.store(false, Ordering::Relaxed);
        self.pairing.store(false, Ordering::Relaxed);
        *self.problem.lock().unwrap_or_else(PoisonError::into_inner) = problem;
    }
}

/// What the dashboard shows.
#[derive(Clone, Debug, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct Status {
    /// Moli has an encrypted store to keep the pairing in.
    pub available: bool,
    pub enabled: bool,
    pub running: bool,
    /// An assistant is paired.
    pub paired: bool,
    /// An assistant may be paired now, with the code.
    pub pairing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub devices: Vec<Candidate>,
}

/// Why a change was refused.
#[derive(Debug)]
pub enum Refused {
    /// Nowhere to keep the pairing.
    NoVault,
    /// Not a lamp, a plug or a shutter Moli knows.
    NotOffered(DeviceId),
    /// In a room no agent commands.
    Protected(DeviceId),
    Failed(anyhow::Error),
}

impl Bridge {
    /// Reads what a person chose and starts what was on.
    pub fn open(hub: &Hub, data_dir: &Path, cancel: CancellationToken) -> anyhow::Result<Self> {
        let path = data_dir.join("matter.json");
        let choice = Choice::load(&path)?;
        let house = House::new(hub.clone(), tokio::runtime::Handle::current(), choice);
        let bridge = Self(Arc::new(Inner {
            house,
            path,
            vault: hub.durable_secrets(&SECTION.into()),
            link: Arc::default(),
            changing: Mutex::new(()),
            start: watch::Sender::new(0),
        }));
        let running = bridge.clone();
        std::thread::Builder::new()
            .name("matter".into())
            .stack_size(THREAD_STACK)
            .spawn(move || running.live(&cancel))
            .context("cannot start the Matter thread")?;
        Ok(bridge)
    }

    /// `code`: to a person only, it lets an assistant in.
    #[must_use]
    pub fn status(&self, code: bool) -> Status {
        let inner = &self.0;
        let choice = inner.house.choice();
        let pairing = inner.link.pairing.load(Ordering::Relaxed);
        Status {
            available: inner.vault.is_some(),
            enabled: choice.enabled,
            running: inner.link.running.load(Ordering::Relaxed),
            paired: inner.link.paired.load(Ordering::Relaxed),
            pairing,
            code: (code && pairing)
                .then(|| {
                    let identity = Identity::load(inner.vault.as_ref()?).ok()?;
                    Some(identity.basic().compute_pretty_pairing_code().to_string())
                })
                .flatten(),
            problem: inner
                .link
                .problem
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
            devices: candidates(inner.house.hub(), &choice),
        }
    }

    /// Turns the bridge on or off, and says which devices it carries. Run on
    /// a blocking worker: it writes a file.
    pub fn set(
        &self,
        enabled: Option<bool>,
        devices: Option<BTreeSet<DeviceId>>,
    ) -> Result<(), Refused> {
        let inner = &self.0;
        let _changing = inner
            .changing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let before = inner.house.choice();
        let mut choice = before.clone();
        if let Some(enabled) = enabled {
            if enabled && inner.vault.is_none() {
                return Err(Refused::NoVault);
            }
            choice.enabled = enabled;
        }
        if let Some(devices) = devices {
            let offered = candidates(inner.house.hub(), &choice);
            for id in &devices {
                match offered.iter().find(|c| c.id == *id) {
                    // Known before and away now (a driver restarts): kept.
                    None if before.devices.contains(id) => {}
                    None => return Err(Refused::NotOffered(id.clone())),
                    Some(c) if c.refused.is_some() => return Err(Refused::Protected(id.clone())),
                    Some(_) => {}
                }
            }
            choice.choose(devices);
        }
        choice.save(&inner.path).map_err(Refused::Failed)?;
        let toggled = choice.enabled != before.enabled;
        inner.house.choose(choice);
        if toggled {
            inner.start.send_modify(|n| *n += 1);
        } else {
            inner.link.list.notify_one();
        }
        Ok(())
    }

    /// Lets an assistant in for fifteen minutes.
    pub fn pair(&self) {
        self.0.link.pair.notify_one();
    }

    /// Forgets every assistant; the next one needs the new code. Run on a
    /// blocking worker.
    pub fn forget(&self) -> Result<(), Refused> {
        let inner = &self.0;
        let vault = inner.vault.as_ref().ok_or(Refused::NoVault)?;
        let _changing = inner
            .changing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        vault::forget(vault).map_err(Refused::Failed)?;
        inner.link.paired.store(false, Ordering::Relaxed);
        inner.start.send_modify(|n| *n += 1);
        Ok(())
    }

    /// The bridge's thread: on while a person wants it, tried again when the
    /// network was not there.
    fn live(&self, cancel: &CancellationToken) {
        let mut start = self.0.start.subscribe();
        while !cancel.is_cancelled() {
            start.borrow_and_update();
            let choice = self.0.house.choice();
            let again = async {
                let _ = start.changed().await;
            };
            let over = or(again, cancel.cancelled());
            let Some(vault) = self.0.vault.clone().filter(|_| choice.enabled) else {
                self.0.link.stopped(None);
                block_on(over);
                continue;
            };
            self.0.house.refresh();
            // A panic of the library must not take the feature away for good.
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run(&self.0.house, &self.0.link, vault, over)
            }))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the Matter library stopped")));
            match ran {
                Ok(()) => self.0.link.stopped(None),
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), "matter: stopped, will try again");
                    self.0.link.stopped(Some(format!("{error:#}")));
                    block_on(or(
                        async {
                            let _ = start.changed().await;
                        },
                        or(cancel.cancelled(), async {
                            async_io::Timer::after(RETRY).await;
                        }),
                    ));
                }
            }
        }
    }
}

fn matter_error(error: &Error) -> anyhow::Error {
    anyhow::anyhow!("Matter: {:?}", error.code())
}

/// The bridge until `over`.
fn run(
    house: &House,
    link: &Arc<Link>,
    vault: DurableSecrets,
    over: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let identity = Identity::load(&vault)?;
    let mut store = VaultStore::open(vault)?;
    // Matter's test maker: Moli is not a certified product, and an assistant
    // says so when it is paired.
    let about = BasicInfoConfig {
        vid: TEST_VID,
        pid: TEST_PID,
        vendor_name: "Moli",
        product_name: "Moli OS",
        device_name: "Moli",
        hw_ver: 1,
        hw_ver_str: "1",
        sw_ver: 1,
        sw_ver_str: env!("CARGO_PKG_VERSION"),
        serial_no: "moli",
        unique_id: "moli",
        ..BasicInfoConfig::new()
    };
    let mut place = Box::<MatterStack<'_, ARENA, EthNetwork>>::new_uninit();
    let stack = place.init_with(MatterStack::init(&about, identity.comm(), &TEST_DEV_ATT));
    let crypto = default_crypto(rand::rng(), DAC_PRIVKEY);
    block_on(stack.startup(&crypto, &mut store)).map_err(|e| matter_error(&e))?;
    let kv = stack.kv(store);
    let handler = data_model(house, link, stack.matter(), &crypto).map_err(|e| matter_error(&e))?;
    let bridge = pin!(stack.run_eth(
        PreexistingEthernet::new(StdNetStack::new(), HomeNetwork, &(), BuiltinMdns::new()),
        &crypto,
        handler,
        kv,
        (),
    ));
    link.running.store(true, Ordering::Relaxed);
    *link.problem.lock().unwrap_or_else(PoisonError::into_inner) = None;
    tracing::info!(devices = house.carried().len(), "matter: bridge started");
    block_on(or(
        async { bridge.await.map_err(|e| matter_error(&e)) },
        async {
            over.await;
            Ok(())
        },
    ))
}

fn data_model<'a>(
    house: &House,
    link: &Arc<Link>,
    matter: &'a Matter<'a>,
    crypto: impl rs_matter::crypto::Crypto,
) -> Result<impl DataModel + 'a, Error> {
    let mut rand = crypto.rand()?;
    let devices = Devices::new(
        house.clone(),
        Arc::clone(link),
        matter,
        Dataver::new_rand(&mut rand),
    );
    Ok((
        HouseNode(house.clone()),
        EmptyHandler
            .chain(
                |e, _| e == ROOT_ENDPOINT_ID,
                Async(MatterStack::<0, EthNetwork>::root_handler(
                    matter,
                    &(),
                    rand::rng(),
                )),
            )
            .chain(
                |e, c| e == LIST && c == desc::DescHandler::CLUSTER.id,
                Async(desc::DescHandler::new_aggregator(Dataver::new_rand(&mut rand)).adapt()),
            )
            .chain(
                |e, c| e > LIST && c == desc::DescHandler::CLUSTER.id,
                Async(desc::DescHandler::new(Dataver::new_rand(&mut rand)).adapt()),
            )
            .chain(
                |e, c| e > LIST && c == identify::CLUSTER.id,
                Async(identify::IdentifyHandler::new(Dataver::new_rand(&mut rand)).adapt()),
            )
            .chain(
                |e, c| e > LIST && c == groups::GroupsHandler::CLUSTER.id,
                Async(groups::GroupsHandler::new(Dataver::new_rand(&mut rand), matter).adapt()),
            )
            .chain(answers, Async(devices)),
    ))
}

/// The home's network only: the computer also has virtual ones (containers,
/// the remote access), where no assistant is, and Matter would pick any.
struct HomeNetwork;

impl NetifDiag for HomeNetwork {
    fn netifs(&self, f: &mut dyn FnMut(&NetifInfo) -> Result<(), Error>) -> Result<(), Error> {
        let home = std::fs::read_to_string("/proc/net/route")
            .ok()
            .and_then(|table| way_out(&table).map(str::to_owned));
        SysNetifs.netifs(&mut |netif| {
            if home.as_deref().is_none_or(|name| name == netif.name) {
                f(netif)
            } else {
                Ok(())
            }
        })
    }
}

impl NetChangeNotif for HomeNetwork {
    async fn wait_changed(&self) {
        SysNetifs.wait_changed().await;
    }
}

/// The interface of the default route (`/proc/net/route`: interface,
/// destination, gateway, flags, two counters, metric…), the nearest first.
fn way_out(table: &str) -> Option<&str> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (name, to) = (fields.next()?, fields.next()?);
            let metric: u32 = fields.nth(4)?.parse().ok()?;
            (to == "00000000").then_some((metric, name))
        })
        .min()
        .map(|(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::way_out;

    #[test]
    fn the_home_network_is_the_way_out() {
        let table = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
            docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\n\
            wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\n\
            eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\n";
        assert_eq!(way_out(table), Some("eth0"));
        assert_eq!(way_out("Iface\tDestination\n"), None);
    }
}
