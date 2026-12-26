//! The Matter side of the house: one endpoint per device a person ticked,
//! answered by one handler. The list follows the house while the bridge
//! runs, so it is built at each question.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_lite::StreamExt as _;
use futures_lite::future::or;
use moli_core::Event;
use rs_matter::Matter;
use rs_matter::dm::clusters::decl::bridged_device_basic_information::{
    self as bridged, KeepActiveRequest,
};
use rs_matter::dm::clusters::decl::level_control::{
    self as level, MoveModeEnum, MoveRequest, MoveToClosestFrequencyRequest, MoveToLevelRequest,
    MoveToLevelWithOnOffRequest, MoveWithOnOffRequest, OptionsBitmap, StepModeEnum, StepRequest,
    StepWithOnOffRequest, StopRequest, StopWithOnOffRequest,
};
use rs_matter::dm::clusters::decl::on_off::{
    self as onoff, OffWithEffectRequest, OnWithTimedOffRequest, StartUpOnOffEnum,
};
use rs_matter::dm::clusters::decl::window_covering::{
    self as cover, ConfigStatus, EndProductType, GoToLiftPercentageRequest, GoToLiftValueRequest,
    GoToTiltPercentageRequest, GoToTiltValueRequest, Mode, OperationalStatus,
};
use rs_matter::dm::clusters::desc::{self, ClusterHandler as _};
use rs_matter::dm::clusters::groups::{self, ClusterHandler as _};
use rs_matter::dm::clusters::identify;
use rs_matter::dm::devices::{
    DEV_TYPE_AGGREGATOR, DEV_TYPE_BRIDGED_NODE, DEV_TYPE_DIMMABLE_LIGHT,
    DEV_TYPE_ON_OFF_PLUG_IN_UNIT, DEV_TYPE_WINDOW_COVERING,
};
use rs_matter::dm::{
    Cluster, Dataver, Endpoint, Handler, HandlerContext, InvokeContext, InvokeReply, MatchContext,
    Metadata, Node, NonBlockingHandler, ReadContext, ReadReply, WriteContext,
};
use rs_matter::error::{Error, ErrorCode};
use rs_matter::tlv::{Nullable, TLVBuilderParent, Utf8StrBuilder};
use rs_matter::{clusters, devices, root_endpoint, with};
use tokio::sync::broadcast::error::RecvError;

use crate::Link;
use crate::expose::{Shape, closed_100ths, level_of, open_percent, percent_of};
use crate::house::House;

/// The endpoint that lists the devices.
pub const LIST: u16 = 1;
/// The longest Matter lets a pairing stay open.
const PAIRING_S: u16 = 900;

const LIGHT: &[Cluster<'static>] = clusters!(
    desc::DescHandler::CLUSTER,
    identify::CLUSTER,
    groups::GroupsHandler::CLUSTER,
    <Device<'_> as bridged::ClusterHandler>::CLUSTER,
    <Device<'_> as onoff::ClusterHandler>::CLUSTER,
    <Device<'_> as level::ClusterHandler>::CLUSTER
);

const PLUG: &[Cluster<'static>] = clusters!(
    desc::DescHandler::CLUSTER,
    identify::CLUSTER,
    groups::GroupsHandler::CLUSTER,
    <Device<'_> as bridged::ClusterHandler>::CLUSTER,
    <Device<'_> as onoff::ClusterHandler>::CLUSTER
);

const SHUTTER: &[Cluster<'static>] = clusters!(
    desc::DescHandler::CLUSTER,
    identify::CLUSTER,
    groups::GroupsHandler::CLUSTER,
    <Device<'_> as bridged::ClusterHandler>::CLUSTER,
    <Device<'_> as cover::ClusterHandler>::CLUSTER
);

/// The house as a Matter node.
pub struct HouseNode(pub House);

impl Metadata for HouseNode {
    fn access<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&Node<'_>) -> R,
    {
        let root = root_endpoint!(eth);
        let mut endpoints = vec![
            root,
            Endpoint::new(
                LIST,
                devices!(DEV_TYPE_AGGREGATOR),
                clusters!(desc::DescHandler::CLUSTER),
            ),
        ];
        endpoints.extend(self.0.carried().iter().map(|c| match c.shape {
            Shape::Light { .. } => Endpoint::new(
                c.endpoint,
                devices!(DEV_TYPE_DIMMABLE_LIGHT, DEV_TYPE_BRIDGED_NODE),
                LIGHT,
            ),
            Shape::Plug { .. } => Endpoint::new(
                c.endpoint,
                devices!(DEV_TYPE_ON_OFF_PLUG_IN_UNIT, DEV_TYPE_BRIDGED_NODE),
                PLUG,
            ),
            Shape::Shutter { .. } => Endpoint::new(
                c.endpoint,
                devices!(DEV_TYPE_WINDOW_COVERING, DEV_TYPE_BRIDGED_NODE),
                SHUTTER,
            ),
        }));
        f(&Node::new(&endpoints))
    }
}

/// The clusters [`Devices`] answers.
pub fn answers(endpoint: u16, cluster: u32) -> bool {
    endpoint > LIST
        && [
            bridged::FULL_CLUSTER.id,
            onoff::FULL_CLUSTER.id,
            level::FULL_CLUSTER.id,
            cover::FULL_CLUSTER.id,
        ]
        .contains(&cluster)
}

/// Every carried device, whichever it is.
pub struct Devices<'a> {
    house: House,
    link: Arc<Link>,
    matter: &'a Matter<'a>,
    /// One version for all: a change anywhere makes an assistant read again,
    /// which is harmless and rare.
    version: Dataver,
}

impl<'a> Devices<'a> {
    pub const fn new(
        house: House,
        link: Arc<Link>,
        matter: &'a Matter<'a>,
        version: Dataver,
    ) -> Self {
        Self {
            house,
            link,
            matter,
            version,
        }
    }

    const fn device(&self, endpoint: u16) -> Device<'_> {
        Device {
            house: &self.house,
            version: &self.version,
            endpoint,
        }
    }

    /// The house changed: whoever listens is told.
    fn heard(&self, ctx: &impl HandlerContext, event: Result<Event, RecvError>) {
        let endpoint = match event {
            Ok(Event::State { point, .. }) => self.house.endpoint_of(&point),
            Ok(Event::Availability { device, .. }) => self.house.device_endpoint(&device),
            Ok(
                Event::DeviceUpserted { .. }
                | Event::DeviceRemoved { .. }
                | Event::LabelChanged { .. }
                | Event::HomeChanged,
            ) => {
                self.list_again(ctx);
                None
            }
            // Too many at once: some were missed.
            Err(RecvError::Lagged(_)) => {
                self.house.refresh();
                ctx.notify_all_changed();
                None
            }
            _ => None,
        };
        if let Some(endpoint) = endpoint {
            ctx.notify_endpoint_changed(endpoint);
        }
    }

    fn list_again(&self, ctx: &impl HandlerContext) {
        if self.house.refresh() {
            ctx.notify_all_changed();
        }
    }

    fn look(&self) {
        let open = self.matter.comm_window_state().is_open();
        self.link.pairing.store(open, Ordering::Relaxed);
        self.link
            .paired
            .store(self.matter.has_fabrics(), Ordering::Relaxed);
    }
}

/// What wakes the bridge.
enum Woken {
    House(Result<Event, RecvError>),
    List,
    Pair,
    Failed,
    Tick,
}

// Nothing here waits: an order is handed to the house, which answers later.
impl NonBlockingHandler for Devices<'_> {}

impl Handler for Devices<'_> {
    fn read(&self, ctx: impl ReadContext, reply: impl ReadReply) -> Result<(), Error> {
        let device = self.device(ctx.attr().endpoint_id);
        match ctx.attr().cluster_id {
            id if id == bridged::FULL_CLUSTER.id => {
                bridged::HandlerAdaptor(device).read(ctx, reply)
            }
            id if id == onoff::FULL_CLUSTER.id => onoff::HandlerAdaptor(device).read(ctx, reply),
            id if id == level::FULL_CLUSTER.id => level::HandlerAdaptor(device).read(ctx, reply),
            id if id == cover::FULL_CLUSTER.id => cover::HandlerAdaptor(device).read(ctx, reply),
            _ => Err(ErrorCode::ClusterNotFound.into()),
        }
    }

    fn write(&self, ctx: impl WriteContext) -> Result<(), Error> {
        let device = self.device(ctx.attr().endpoint_id);
        match ctx.attr().cluster_id {
            id if id == bridged::FULL_CLUSTER.id => bridged::HandlerAdaptor(device).write(ctx),
            id if id == onoff::FULL_CLUSTER.id => onoff::HandlerAdaptor(device).write(ctx),
            id if id == level::FULL_CLUSTER.id => level::HandlerAdaptor(device).write(ctx),
            id if id == cover::FULL_CLUSTER.id => cover::HandlerAdaptor(device).write(ctx),
            _ => Err(ErrorCode::ClusterNotFound.into()),
        }
    }

    fn invoke(&self, ctx: impl InvokeContext, reply: impl InvokeReply) -> Result<(), Error> {
        let (endpoint, cluster) = (ctx.cmd().endpoint_id, ctx.cmd().cluster_id);
        let device = self.device(endpoint);
        match cluster {
            id if id == bridged::FULL_CLUSTER.id => {
                bridged::HandlerAdaptor(device).invoke(&ctx, reply)
            }
            id if id == onoff::FULL_CLUSTER.id => onoff::HandlerAdaptor(device).invoke(&ctx, reply),
            id if id == level::FULL_CLUSTER.id => level::HandlerAdaptor(device).invoke(&ctx, reply),
            id if id == cover::FULL_CLUSTER.id => cover::HandlerAdaptor(device).invoke(&ctx, reply),
            _ => Err(ErrorCode::ClusterNotFound.into()),
        }?;
        // What was asked shows at once, on every cluster of the device.
        ctx.notify_endpoint_changed(endpoint);
        Ok(())
    }

    fn bump_dataver(&self, _ctx: impl MatchContext) {
        self.version.changed();
    }

    async fn run(&self, ctx: impl HandlerContext) -> Result<(), Error> {
        let mut events = self.house.hub().subscribe();
        // Before anything is asked: the house may have moved while the
        // bridge was starting.
        self.list_again(&ctx);
        self.look();
        let mut ticks = async_io::Timer::interval(Duration::from_secs(2));
        loop {
            let woken = or(
                async { Woken::House(events.recv().await) },
                or(
                    async {
                        self.link.list.notified().await;
                        Woken::List
                    },
                    or(
                        async {
                            self.link.pair.notified().await;
                            Woken::Pair
                        },
                        or(
                            async {
                                self.house.order_failed().await;
                                Woken::Failed
                            },
                            async {
                                ticks.next().await;
                                Woken::Tick
                            },
                        ),
                    ),
                ),
            )
            .await;
            match woken {
                // The hub is gone: Moli stops.
                Woken::House(Err(RecvError::Closed)) => return Ok(()),
                Woken::House(event) => self.heard(&ctx, event),
                Woken::List => self.list_again(&ctx),
                Woken::Pair => {
                    if !self.matter.comm_window_state().is_open()
                        && let Err(error) =
                            self.matter
                                .open_basic_comm_window(PAIRING_S, ctx.crypto(), &ctx)
                    {
                        tracing::warn!(error = ?error.code(), "matter: cannot open the pairing");
                    }
                    self.look();
                }
                Woken::Failed => ctx.notify_all_changed(),
                Woken::Tick => {
                    for endpoint in self.house.settle() {
                        ctx.notify_endpoint_changed(endpoint);
                    }
                    self.look();
                }
            }
        }
    }
}

/// One carried device, for the time of a question.
struct Device<'a> {
    house: &'a House,
    version: &'a Dataver,
    endpoint: u16,
}

impl Device<'_> {
    /// An order for a device that left meanwhile.
    fn done(carried_out: bool) -> Result<(), Error> {
        if carried_out {
            Ok(())
        } else {
            Err(ErrorCode::EndpointNotFound.into())
        }
    }

    fn switch(&self, on: bool) -> Result<(), Error> {
        Self::done(self.house.switch(self.endpoint, on))
    }

    /// `with_on_off`: the order also lights the lamp, and down to the bottom
    /// puts it out. Without it, a lamp that is off stays as it is.
    fn dim(&self, to: u8, with_on_off: bool) -> Result<(), Error> {
        if with_on_off && to <= 1 {
            return self.switch(false);
        }
        if !with_on_off && self.house.is_on(self.endpoint) != Some(true) {
            return Ok(());
        }
        Self::done(self.house.dim(self.endpoint, percent_of(to), with_on_off))
    }

    fn step(&self, mode: StepModeEnum, size: u8, with_on_off: bool) -> Result<(), Error> {
        let now = self.house.brightness(self.endpoint).map_or(1, level_of);
        let to = match mode {
            StepModeEnum::Up => now.saturating_add(size).min(254),
            StepModeEnum::Down => now.saturating_sub(size).max(1),
        };
        self.dim(to, with_on_off)
    }

    fn position(&self) -> Option<u16> {
        self.house.open(self.endpoint).map(closed_100ths)
    }

    fn target(&self) -> Option<u16> {
        self.house.target(self.endpoint).map(closed_100ths)
    }

    fn move_to(&self, open: f64) -> Result<(), Error> {
        Self::done(self.house.move_to(self.endpoint, open))
    }
}

/// At most 32 bytes, as Matter wants, never cut inside a letter.
fn short(text: &str) -> &str {
    let mut end = text.len().min(32);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

impl bridged::ClusterHandler for Device<'_> {
    const CLUSTER: Cluster<'static> = bridged::FULL_CLUSTER
        .with_features(0)
        .with_attrs(with!(
            required;
            bridged::AttributeId::NodeLabel | bridged::AttributeId::UniqueID
        ))
        .with_cmds(with!());

    fn dataver(&self) -> u32 {
        self.version.get()
    }

    fn dataver_changed(&self) {
        self.version.changed();
    }

    fn reachable(&self, _ctx: impl ReadContext) -> Result<bool, Error> {
        Ok(self.house.reachable(self.endpoint))
    }

    fn node_label<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        builder: Utf8StrBuilder<P>,
    ) -> Result<P, Error> {
        let name = self.house.at(self.endpoint).map(|c| c.name);
        Ok(builder.set(short(name.as_deref().unwrap_or_default()))?)
    }

    fn unique_id<P: TLVBuilderParent>(
        &self,
        _ctx: impl ReadContext,
        builder: Utf8StrBuilder<P>,
    ) -> Result<P, Error> {
        // An endpoint is never given to another device.
        Ok(builder.set(format!("moli-{}", self.endpoint).as_str())?)
    }

    fn handle_keep_active(
        &self,
        _ctx: impl InvokeContext,
        _request: KeepActiveRequest<'_>,
    ) -> Result<(), Error> {
        Err(ErrorCode::CommandNotFound.into())
    }
}

impl onoff::ClusterHandler for Device<'_> {
    const CLUSTER: Cluster<'static> = onoff::FULL_CLUSTER
        .with_features(onoff::Feature::LIGHTING.bits())
        .with_attrs(with!(
            required;
            onoff::AttributeId::GlobalSceneControl
                | onoff::AttributeId::OnTime
                | onoff::AttributeId::OffWaitTime
                | onoff::AttributeId::StartUpOnOff
        ))
        .with_cmds(with!(
            onoff::CommandId::Off
                | onoff::CommandId::On
                | onoff::CommandId::Toggle
                | onoff::CommandId::OffWithEffect
                | onoff::CommandId::OnWithRecallGlobalScene
                | onoff::CommandId::OnWithTimedOff
        ));

    fn dataver(&self) -> u32 {
        self.version.get()
    }

    fn dataver_changed(&self) {
        self.version.changed();
    }

    fn on_off(&self, _ctx: impl ReadContext) -> Result<bool, Error> {
        Ok(self.house.is_on(self.endpoint).unwrap_or(false))
    }

    fn global_scene_control(&self, _ctx: impl ReadContext) -> Result<bool, Error> {
        Ok(true)
    }

    fn on_time(&self, _ctx: impl ReadContext) -> Result<u16, Error> {
        Ok(0)
    }

    fn off_wait_time(&self, _ctx: impl ReadContext) -> Result<u16, Error> {
        Ok(0)
    }

    fn start_up_on_off(&self, _ctx: impl ReadContext) -> Result<Nullable<StartUpOnOffEnum>, Error> {
        Ok(Nullable::none())
    }

    fn handle_off(&self, _ctx: impl InvokeContext) -> Result<(), Error> {
        self.switch(false)
    }

    fn handle_on(&self, _ctx: impl InvokeContext) -> Result<(), Error> {
        self.switch(true)
    }

    fn handle_toggle(&self, _ctx: impl InvokeContext) -> Result<(), Error> {
        self.switch(self.house.is_on(self.endpoint) != Some(true))
    }

    fn handle_off_with_effect(
        &self,
        _ctx: impl InvokeContext,
        _request: OffWithEffectRequest<'_>,
    ) -> Result<(), Error> {
        self.switch(false)
    }

    fn handle_on_with_recall_global_scene(&self, _ctx: impl InvokeContext) -> Result<(), Error> {
        self.switch(true)
    }

    /// Refused rather than left on for good: Moli's own routines have timers.
    fn handle_on_with_timed_off(
        &self,
        _ctx: impl InvokeContext,
        _request: OnWithTimedOffRequest<'_>,
    ) -> Result<(), Error> {
        Err(ErrorCode::InvalidAction.into())
    }
}

impl level::ClusterHandler for Device<'_> {
    const CLUSTER: Cluster<'static> = level::FULL_CLUSTER
        .with_features(level::Feature::ON_OFF.bits() | level::Feature::LIGHTING.bits())
        .with_attrs(with!(
            required;
            level::AttributeId::RemainingTime
                | level::AttributeId::MinLevel
                | level::AttributeId::MaxLevel
                | level::AttributeId::StartUpCurrentLevel
        ))
        .with_cmds(with!(
            level::CommandId::MoveToLevel
                | level::CommandId::Move
                | level::CommandId::Step
                | level::CommandId::Stop
                | level::CommandId::MoveToLevelWithOnOff
                | level::CommandId::MoveWithOnOff
                | level::CommandId::StepWithOnOff
                | level::CommandId::StopWithOnOff
        ));

    fn dataver(&self) -> u32 {
        self.version.get()
    }

    fn dataver_changed(&self) {
        self.version.changed();
    }

    fn current_level(&self, _ctx: impl ReadContext) -> Result<Nullable<u8>, Error> {
        Ok(Nullable::new(
            self.house.brightness(self.endpoint).map(level_of),
        ))
    }

    fn remaining_time(&self, _ctx: impl ReadContext) -> Result<u16, Error> {
        Ok(0)
    }

    fn min_level(&self, _ctx: impl ReadContext) -> Result<u8, Error> {
        Ok(1)
    }

    fn max_level(&self, _ctx: impl ReadContext) -> Result<u8, Error> {
        Ok(254)
    }

    fn options(&self, _ctx: impl ReadContext) -> Result<OptionsBitmap, Error> {
        Ok(OptionsBitmap::empty())
    }

    fn on_level(&self, _ctx: impl ReadContext) -> Result<Nullable<u8>, Error> {
        Ok(Nullable::none())
    }

    fn start_up_current_level(&self, _ctx: impl ReadContext) -> Result<Nullable<u8>, Error> {
        Ok(Nullable::none())
    }

    fn set_options(&self, _ctx: impl WriteContext, _value: OptionsBitmap) -> Result<(), Error> {
        Err(ErrorCode::InvalidAction.into())
    }

    fn set_on_level(&self, _ctx: impl WriteContext, _value: Nullable<u8>) -> Result<(), Error> {
        Err(ErrorCode::InvalidAction.into())
    }

    fn handle_move_to_level(
        &self,
        _ctx: impl InvokeContext,
        request: MoveToLevelRequest<'_>,
    ) -> Result<(), Error> {
        self.dim(request.level()?, false)
    }

    /// Moli has no slow drift: it goes to the end.
    fn handle_move(&self, _ctx: impl InvokeContext, request: MoveRequest<'_>) -> Result<(), Error> {
        self.dim(end_of(request.move_mode()?), false)
    }

    fn handle_step(&self, _ctx: impl InvokeContext, request: StepRequest<'_>) -> Result<(), Error> {
        self.step(request.step_mode()?, request.step_size()?, false)
    }

    fn handle_stop(
        &self,
        _ctx: impl InvokeContext,
        _request: StopRequest<'_>,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn handle_move_to_level_with_on_off(
        &self,
        _ctx: impl InvokeContext,
        request: MoveToLevelWithOnOffRequest<'_>,
    ) -> Result<(), Error> {
        self.dim(request.level()?, true)
    }

    fn handle_move_with_on_off(
        &self,
        _ctx: impl InvokeContext,
        request: MoveWithOnOffRequest<'_>,
    ) -> Result<(), Error> {
        self.dim(end_of(request.move_mode()?), true)
    }

    fn handle_step_with_on_off(
        &self,
        _ctx: impl InvokeContext,
        request: StepWithOnOffRequest<'_>,
    ) -> Result<(), Error> {
        self.step(request.step_mode()?, request.step_size()?, true)
    }

    fn handle_stop_with_on_off(
        &self,
        _ctx: impl InvokeContext,
        _request: StopWithOnOffRequest<'_>,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn handle_move_to_closest_frequency(
        &self,
        _ctx: impl InvokeContext,
        _request: MoveToClosestFrequencyRequest<'_>,
    ) -> Result<(), Error> {
        Err(ErrorCode::CommandNotFound.into())
    }
}

const fn end_of(mode: MoveModeEnum) -> u8 {
    match mode {
        MoveModeEnum::Up => 254,
        MoveModeEnum::Down => 1,
    }
}

impl cover::ClusterHandler for Device<'_> {
    const CLUSTER: Cluster<'static> = cover::FULL_CLUSTER
        .with_features(cover::Feature::LIFT.bits() | cover::Feature::POSITION_AWARE_LIFT.bits())
        .with_attrs(with!(
            required;
            cover::AttributeId::CurrentPositionLiftPercentage
                | cover::AttributeId::CurrentPositionLiftPercent100ths
                | cover::AttributeId::TargetPositionLiftPercent100ths
        ))
        .with_cmds(with!(
            cover::CommandId::UpOrOpen
                | cover::CommandId::DownOrClose
                | cover::CommandId::StopMotion
                | cover::CommandId::GoToLiftPercentage
        ));

    fn dataver(&self) -> u32 {
        self.version.get()
    }

    fn dataver_changed(&self) {
        self.version.changed();
    }

    fn r#type(&self, _ctx: impl ReadContext) -> Result<cover::Type, Error> {
        Ok(cover::Type::RollerShade)
    }

    fn end_product_type(&self, _ctx: impl ReadContext) -> Result<EndProductType, Error> {
        Ok(EndProductType::RollerShutter)
    }

    fn config_status(&self, _ctx: impl ReadContext) -> Result<ConfigStatus, Error> {
        Ok(ConfigStatus::OPERATIONAL | ConfigStatus::LIFT_POSITION_AWARE)
    }

    /// Two bits for the whole, two for the lift: 1 opens, 2 closes.
    fn operational_status(&self, _ctx: impl ReadContext) -> Result<OperationalStatus, Error> {
        let way = match (self.position(), self.target()) {
            (Some(now), Some(to)) if to + 200 < now => 1,
            (Some(now), Some(to)) if now + 200 < to => 2,
            _ => 0,
        };
        Ok(OperationalStatus::from_bits_truncate(way | (way << 2)))
    }

    fn mode(&self, _ctx: impl ReadContext) -> Result<Mode, Error> {
        Ok(Mode::empty())
    }

    fn set_mode(&self, _ctx: impl WriteContext, _value: Mode) -> Result<(), Error> {
        Err(ErrorCode::InvalidAction.into())
    }

    fn current_position_lift_percentage(
        &self,
        _ctx: impl ReadContext,
    ) -> Result<Nullable<u8>, Error> {
        Ok(Nullable::new(
            self.position()
                .map(|p| u8::try_from(p / 100).unwrap_or(100)),
        ))
    }

    fn current_position_lift_percent_100_ths(
        &self,
        _ctx: impl ReadContext,
    ) -> Result<Nullable<u16>, Error> {
        Ok(Nullable::new(self.position()))
    }

    fn target_position_lift_percent_100_ths(
        &self,
        _ctx: impl ReadContext,
    ) -> Result<Nullable<u16>, Error> {
        Ok(Nullable::new(self.target()))
    }

    fn handle_up_or_open(&self, _ctx: impl InvokeContext) -> Result<(), Error> {
        self.move_to(100.0)
    }

    fn handle_down_or_close(&self, _ctx: impl InvokeContext) -> Result<(), Error> {
        self.move_to(0.0)
    }

    fn handle_stop_motion(&self, _ctx: impl InvokeContext) -> Result<(), Error> {
        Self::done(self.house.stop(self.endpoint))
    }

    fn handle_go_to_lift_value(
        &self,
        _ctx: impl InvokeContext,
        _request: GoToLiftValueRequest<'_>,
    ) -> Result<(), Error> {
        Err(ErrorCode::CommandNotFound.into())
    }

    fn handle_go_to_lift_percentage(
        &self,
        _ctx: impl InvokeContext,
        request: GoToLiftPercentageRequest<'_>,
    ) -> Result<(), Error> {
        let to = request.lift_percent_100_ths_value()?;
        if to > 10_000 {
            return Err(ErrorCode::ConstraintError.into());
        }
        self.move_to(open_percent(to))
    }

    fn handle_go_to_tilt_value(
        &self,
        _ctx: impl InvokeContext,
        _request: GoToTiltValueRequest<'_>,
    ) -> Result<(), Error> {
        Err(ErrorCode::CommandNotFound.into())
    }

    fn handle_go_to_tilt_percentage(
        &self,
        _ctx: impl InvokeContext,
        _request: GoToTiltPercentageRequest<'_>,
    ) -> Result<(), Error> {
        Err(ErrorCode::CommandNotFound.into())
    }
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn a_name_is_never_cut_inside_a_letter() {
        assert_eq!(short("Lampe"), "Lampe");
        let name = "é".repeat(17);
        assert_eq!(short(&name), "é".repeat(16));
        assert_eq!(short(&format!("a{name}")).len(), 31);
    }
}
