//! Isolated ECS worlds that talk to each other over channels.
//!
//! Contains:
//! - [`IsolatedWorld`] — a world with its own scheduler, ticked on its own
//! - [`WorldBridge`] — one end of a channel pair, driven from outside the worlds
//! - [`CloneableBridge`] — one end of a channel pair that lives in a world as a resource
//! - [`BridgeEvent`] — a message passed through a bridge: an action or a serialized event
//! - [`BridgeConfig`], [`BridgeOverflow`], [`BridgeStats`] — channel capacity, the policy
//!   when it is full, and send counters
//! - [`sync_bridge_cloneable`] — the exclusive system that applies what a [`CloneableBridge`]
//!   received
//! - [`exchange`] — moving entities between worlds with their `Entity` references remapped
//! - [`WorldRegistrar`] — a replayable world-schema recipe, so two worlds register the same
//!   components and events
#![warn(missing_docs)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use apex_core::World;
use apex_scheduler::Scheduler;

pub mod exchange;

// `WorldRegistrar` is a plain `World`-schema recipe and lives in `apex-core`; re-exported here because
// `IsolatedWorld` (via [`IsolatedWorld::from_registrar`]) is one of its consumers.
pub use apex_core::WorldRegistrar;

// ---------------------------------------------------------------------------
// BridgeEvent
// ---------------------------------------------------------------------------

/// An event passed through a [`WorldBridge`] or [`CloneableBridge`].
pub enum BridgeEvent {
    /// An arbitrary callable action.
    Action(Box<dyn FnOnce(&mut World) + Send>),
    /// A typed event (serialized with `postcard`: both worlds live in one process and one build).
    Event {
        /// The event type's `std::any::type_name`, the key of its deserializer.
        type_name: String,
        /// The serialized event.
        data: Vec<u8>,
    },
}

// ---------------------------------------------------------------------------
// Bounded channels — backpressure policy + telemetry (B4)
// ---------------------------------------------------------------------------

/// What a bounded bridge does when its queue is full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeOverflow {
    /// Block the sender until the receiver drains space — lossless backpressure.
    /// Correct when both worlds are ticking; a stalled receiver stalls the sender
    /// (visible), never silently unbounded memory growth.
    Block,
    /// Drop the message and count it — lossy but non-blocking. The drops are reported to the
    /// world of the sending end when that end next applies what it received (`apply_incoming`).
    /// For soft-real-time producers that must not stall (a render or telemetry feed) and
    /// prefer to shed load loudly.
    DropLoud,
}

/// Configuration for a bridge's channel.
///
/// The channels are bounded, so a slow consumer cannot grow memory without limit; the
/// overflow policy decides what a send does when the channel is full. The default is
/// 1024 messages per direction with [`BridgeOverflow::Block`].
#[derive(Clone, Copy, Debug)]
pub struct BridgeConfig {
    /// Channel capacity (messages) per direction.
    pub capacity: usize,
    /// Behaviour when the channel is full.
    pub overflow: BridgeOverflow,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        // Lossless by default: bounded so memory is capped, blocking so nothing
        // is silently lost. A soft-real-time producer opts into `DropLoud`.
        Self { capacity: 1024, overflow: BridgeOverflow::Block }
    }
}

/// Live counters for one direction of a bridge. Shared (`Arc`) with the peer's
/// receiver so both ends can observe the same figures.
#[derive(Debug, Default)]
pub struct BridgeStats {
    /// Messages successfully enqueued.
    pub sent:       AtomicU64,
    /// Messages dropped (channel full under `DropLoud`, or peer disconnected).
    pub dropped:    AtomicU64,
    /// Peak observed queue depth — how close the channel came to saturation.
    pub high_water: AtomicU64,
    /// Drops by [`DropReason`], and how many of them the world has been told of.
    by_reason:      [AtomicU64; 3],
    reported:       [AtomicU64; 3],
}

/// Why a send was dropped.
#[derive(Clone, Copy)]
enum DropReason {
    /// The channel was full under [`BridgeOverflow::DropLoud`].
    Full = 0,
    /// The other end is gone.
    Closed = 1,
    /// The event did not serialize.
    Unserializable = 2,
}

impl BridgeStats {
    fn record_sent(&self, queue_len: usize) {
        self.sent.fetch_add(1, Ordering::Relaxed);
        // Monotonic max — best-effort under Relaxed (telemetry, not a gate).
        let len = queue_len as u64;
        let mut hw = self.high_water.load(Ordering::Relaxed);
        while len > hw {
            match self.high_water.compare_exchange_weak(
                hw, len, Ordering::Relaxed, Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(cur) => hw = cur,
            }
        }
    }

    fn record_dropped(&self, why: DropReason) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
        self.by_reason[why as usize].fetch_add(1, Ordering::Relaxed);
    }

    /// Report the drops not reported yet through `world`'s error handler - the world of the end
    /// that sent them, which has no world in hand when it sends. One report per reason.
    fn report_drops(&self, world: &World, op: &'static str) {
        let fresh = |why: DropReason| {
            let total = self.by_reason[why as usize].load(Ordering::Relaxed);
            total - self.reported[why as usize].swap(total, Ordering::Relaxed)
        };
        let n = fresh(DropReason::Full);
        if n > 0 {
            apex_core::anomaly!(world, apex_core::Severity::Warn, op, None, None,
                "{n} message(s) this end sent were dropped: the channel was full (DropLoud)");
        }
        let n = fresh(DropReason::Closed);
        if n > 0 {
            apex_core::anomaly!(world, apex_core::Severity::Warn, op, None, None,
                "{n} message(s) this end sent were dropped: the other end is gone");
        }
        let n = fresh(DropReason::Unserializable);
        if n > 0 {
            apex_core::anomaly!(world, apex_core::Severity::Error, op, None, None,
                "{n} event(s) this end sent were dropped: they did not serialize");
        }
    }

    /// Messages successfully enqueued so far.
    pub fn sent(&self) -> u64 { self.sent.load(Ordering::Relaxed) }
    /// Messages dropped so far (full channel under `DropLoud`, or disconnect).
    pub fn dropped(&self) -> u64 { self.dropped.load(Ordering::Relaxed) }
    /// Peak observed queue depth.
    pub fn high_water(&self) -> u64 { self.high_water.load(Ordering::Relaxed) }
}

/// Enqueue `ev` on `tx` honouring `config`, recording telemetry. Returns whether
/// the message was accepted. A closed peer or a full `DropLoud` channel are both
/// surfaced loudly (§0.2a) and counted, never swallowed silently.
fn send_with_policy(
    tx: &crossbeam_channel::Sender<BridgeEvent>,
    ev: BridgeEvent,
    config: BridgeConfig,
    stats: &BridgeStats,
    what: &str,
) -> bool {
    use crossbeam_channel::TrySendError;
    match config.overflow {
        BridgeOverflow::Block => match tx.send(ev) {
            Ok(()) => {
                stats.record_sent(tx.len());
                true
            }
            Err(_) => {
                stats.record_dropped(DropReason::Closed);
                log::debug!("bridge send ({what}): peer channel closed - message dropped");
                false
            }
        },
        BridgeOverflow::DropLoud => match tx.try_send(ev) {
            Ok(()) => {
                stats.record_sent(tx.len());
                true
            }
            Err(TrySendError::Full(_)) => {
                stats.record_dropped(DropReason::Full);
                log::debug!("bridge send ({what}): channel full - message dropped (DropLoud)");
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                stats.record_dropped(DropReason::Closed);
                log::debug!("bridge send ({what}): peer channel closed - message dropped");
                false
            }
        },
    }
}

// ---------------------------------------------------------------------------
// WorldBridge
// ---------------------------------------------------------------------------

type EventHandler = Box<dyn Fn(&[u8], &mut World) + Send + Sync>;

/// One end of a bidirectional channel between an [`IsolatedWorld`] and the main [`World`].
///
/// Uses a lock-free queue (`crossbeam::channel`) to pass events. [`WorldBridge::new`] makes
/// two ends; each sends to the other, and `apply_incoming` on an end runs what the other end
/// sent. An end is used from outside the worlds; for an end that systems send through, see
/// [`CloneableBridge`].
///
/// # Creation
///
/// ```
/// use apex_core::World;
/// use apex_isolated::WorldBridge;
///
/// let (main_end, sim_end) = WorldBridge::new();
/// main_end.send_action(Box::new(|sim: &mut World| {
///     sim.spawn(());
/// }));
///
/// let mut sim = World::new();
/// sim_end.apply_incoming(&mut sim); // runs what `main_end` sent
/// assert_eq!(sim.entity_count(), 1);
/// ```
pub struct WorldBridge {
    /// Events from the main world into the IsolatedWorld.
    inbound: crossbeam_channel::Sender<BridgeEvent>,
    /// Events from the IsolatedWorld into the main world.
    outbound: crossbeam_channel::Receiver<BridgeEvent>,
    /// Registry of deserializers: type_name → (data, world).
    event_handlers: Arc<RwLock<HashMap<String, EventHandler>>>,
    /// Channel capacity + overflow policy for this direction's sends.
    config: BridgeConfig,
    /// Telemetry for this direction's sends.
    stats: Arc<BridgeStats>,
}

impl WorldBridge {
    /// Create a pair of linked bridges with the default (bounded, blocking) config.
    ///
    /// Returns `(main_to_sub, sub_to_main)`, where:
    /// - `main_to_sub` — used by the main world to send into the IsolatedWorld
    /// - `sub_to_main` — used by the IsolatedWorld to send into the main world
    pub fn new() -> (Self, Self) {
        Self::with_config(BridgeConfig::default())
    }

    /// Create a pair of linked bridges with an explicit channel config.
    ///
    /// Returns `(main_to_sub, sub_to_main)` as [`new`](Self::new) does.
    pub fn with_config(config: BridgeConfig) -> (Self, Self) {
        let (main_tx, sub_rx) = crossbeam_channel::bounded(config.capacity);
        let (sub_tx, main_rx) = crossbeam_channel::bounded(config.capacity);

        let handlers = Arc::new(RwLock::new(HashMap::new()));

        let main_to_sub = Self {
            inbound: main_tx,
            outbound: main_rx,
            event_handlers: Arc::clone(&handlers),
            config,
            stats: Arc::new(BridgeStats::default()),
        };

        let sub_to_main = Self {
            inbound: sub_tx,
            outbound: sub_rx,
            event_handlers: handlers,
            config,
            stats: Arc::new(BridgeStats::default()),
        };

        (main_to_sub, sub_to_main)
    }

    /// Telemetry for this direction's sends (sent / dropped / peak depth).
    pub fn stats(&self) -> &BridgeStats {
        &self.stats
    }

    /// Register an event type for deserialization on the receiving side.
    ///
    /// Calls `world.add_event::<T>()` and stores the deserializer
    /// in the bridge's shared registry.
    pub fn register_event<T>(&self, world: &mut World)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
    {
        world.add_event::<T>();
        let type_name = std::any::type_name::<T>().to_string();
        self.event_handlers.write().unwrap().insert(
            type_name,
            Box::new(|data: &[u8], world: &mut World| {
                if let Ok(event) = apex_core::binary::from_bytes::<T>(data) {
                    world.send_event(event);
                } else {
                    apex_core::anomaly!(world, apex_core::Severity::Error, "WorldBridge::apply_incoming",
                        None, Some(std::any::type_name::<T>()),
                        "received event dropped: its bytes do not deserialize");
                }
            }),
        );
    }

    /// Send an action to the target world.
    ///
    /// Honours the bridge's overflow policy; a closed peer or a full `DropLoud`
    /// channel logs a warning (once) and is counted in [`stats`](Self::stats).
    pub fn send_action(&self, f: Box<dyn FnOnce(&mut World) + Send>) {
        send_with_policy(
            &self.inbound,
            BridgeEvent::Action(f),
            self.config,
            &self.stats,
            "WorldBridge::send_action",
        );
    }

    /// Send a typed event to the target world.
    ///
    /// The event is serialized with `postcard` before sending.
    /// [`register_event::<T>`](Self::register_event) must be called on the receiving side.
    pub fn send_event<T: serde::Serialize + Send + Sync + 'static>(&self, event: &T) {
        let type_name = std::any::type_name::<T>().to_string();
        let data = match apex_core::binary::to_vec(event) {
            Ok(bytes) => bytes,
            // §0.2a (E12): a serialize failure silently discarded the event.
            Err(e) => {
                self.stats.record_dropped(DropReason::Unserializable);
                log::debug!("WorldBridge::send_event: serialize of `{type_name}` failed ({e}) - event dropped");
                return;
            }
        };
        send_with_policy(
            &self.inbound,
            BridgeEvent::Event { type_name, data },
            self.config,
            &self.stats,
            "WorldBridge::send_event",
        );
    }

    /// Apply all accumulated messages to the world.
    ///
    /// Drains all messages from the `outbound` channel and applies them:
    /// - `Action(f)` — calls `f(world)`
    /// - `Event { type_name, data }` — deserializes via the registered
    ///   handler and calls `world.send_event()`
    ///
    /// Sends this end dropped since the last call are reported first, through `world`'s
    /// [`ErrorHandler`](apex_core::ErrorHandler): this end sends on behalf of `world`.
    pub fn apply_incoming(&self, world: &mut World) {
        self.stats.report_drops(world, "WorldBridge::send");
        while let Ok(event) = self.outbound.try_recv() {
            match event {
                BridgeEvent::Action(f) => {
                    f(world);
                }
                BridgeEvent::Event { type_name, data } => {
                    let handlers = self.event_handlers.read().unwrap();
                    if let Some(handler) = handlers.get(&type_name) {
                        handler(&data, world);
                    } else {
                        apex_core::anomaly!(world, apex_core::Severity::Warn, "WorldBridge::apply_incoming",
                            None, Some(type_name.as_str()),
                            "received event dropped: no handler is registered - call register_event::<T>() for it");
                    }
                }
            }
        }
    }

    /// Send an event as an `Action`.
    ///
    /// Lets you send a closure that will call `world.send_event(event)`.
    /// Unlike [`send_event`](Self::send_event), it requires no serialization and
    /// works without a registry on the receiving side.
    pub fn send_action_event<T: Send + Sync + 'static>(&self, event: T) {
        self.send_action(Box::new(move |world: &mut World| {
            world.send_event(event);
        }));
    }
}

// ---------------------------------------------------------------------------
// IsolatedWorld
// ---------------------------------------------------------------------------

/// A fully isolated world with its own scheduler.
///
/// Useful for:
/// - Simulation (physics, AI) on a separate thread
/// - Level sub-worlds (each level is its own world)
/// - Testing (an isolated world for unit tests)
///
/// # Example
///
/// ```
/// use apex_core::prelude::*;
/// use apex_isolated::IsolatedWorld;
/// use apex_scheduler::StageLabel;
///
/// #[derive(Default)]
/// struct Steps(u32);
///
/// fn step(mut steps: ResMut<Steps>) {
///     steps.0 += 1;
/// }
///
/// let mut iso = IsolatedWorld::new();
/// iso.world_mut().insert_resource(Steps::default());
/// iso.scheduler_mut().add_systems(StageLabel::Update, step);
/// iso.tick();
/// assert_eq!(iso.read_resource::<Steps>().unwrap().0, 1);
/// ```
pub struct IsolatedWorld {
    world: World,
    scheduler: Scheduler,
}

// `IsolatedWorld` is `Send` because its `World` and `Scheduler` are: a scheduler keeps a `!Send`
// system bound to the thread that registered it, which runs it only there and leaks it rather
// than drop it anywhere else. No `unsafe impl` is needed, and so none can be wrong. It is not
// `Sync`: nothing shares an `&IsolatedWorld` across threads; the renderer transfers ownership.
const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<IsolatedWorld>();
};

impl IsolatedWorld {
    /// Create a new isolated world.
    pub fn new() -> Self {
        Self {
            world: World::new(),
            scheduler: Scheduler::new(),
        }
    }

    /// Create an isolated world whose schema is registered from a shared recipe:
    /// the same components, events and relations as the world it will exchange data
    /// with, without duplicating the registrations by hand.
    pub fn from_registrar(recipe: &WorldRegistrar) -> Self {
        Self {
            world: recipe.new_world(),
            scheduler: Scheduler::new(),
        }
    }

    /// Export this world's entire state as a snapshot (fork it out).
    /// See [`exchange`] for the subtree-scoped and apply-back variants.
    pub fn export(
        &self,
        ctx: &mut dyn apex_core::SerdeContext,
    ) -> Result<apex_serialization::WorldSnapshot, apex_serialization::SerializationError> {
        exchange::export_world(&self.world, ctx)
    }

    /// Import a snapshot into this world (fresh entities, `Entity` refs remapped);
    /// returns the old-index → new-`Entity` map.
    pub fn import(
        &mut self,
        snapshot: &apex_serialization::WorldSnapshot,
        ctx:      &mut dyn apex_core::SerdeContext,
    ) -> Result<apex_serialization::RestoreEntityMap, apex_serialization::SerializationError> {
        exchange::import(&mut self.world, snapshot, ctx)
    }

    /// Access to the internal [`World`] (careful: structural changes).
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Swap the internal World with another.
    /// Used by pipelined rendering to exchange worlds between threads.
    pub fn swap_world(&mut self, other: &mut World) {
        std::mem::swap(&mut self.world, other);
    }

    /// Access to the [`Scheduler`] for configuration.
    pub fn scheduler_mut(&mut self) -> &mut Scheduler {
        &mut self.scheduler
    }

    /// Run one frame: the scheduler runs once over this world.
    ///
    /// The world's tick advances exactly as under a plain `Scheduler::run` (it opens a
    /// change-detection window per stage and advances the tick at the frame boundary), so
    /// `Changed<T>` and `Added<T>` behave in an isolated world as in any other.
    ///
    /// `compile` is called first so that a schedule error (a cycle, an unknown name in
    /// `.before`/`.after`) is logged and the frame skipped instead of panicking inside `run`.
    /// It rebuilds the plan only when systems were added or removed since the last compile;
    /// otherwise it returns at once.
    pub fn tick(&mut self) {
        if let Err(e) = self.scheduler.compile() {
            log::error!("IsolatedWorld::tick — scheduler compile error: {e}");
            return;
        }
        self.scheduler.run(&mut self.world);
    }

    /// Read a resource by type.
    pub fn read_resource<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.world.try_resource::<T>()
    }

    /// Send an event into the IsolatedWorld.
    pub fn send_event<T: Send + Sync + 'static>(&mut self, event: T) {
        self.world.send_event(event);
    }
}

impl Default for IsolatedWorld {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// CloneableBridge
// ---------------------------------------------------------------------------

/// One end of a bridge that can live in a world as a resource.
///
/// A [`WorldBridge`] end is used from outside the worlds: the code that runs the frames calls
/// `apply_incoming(&mut world)`, which it cannot do while the same end is a resource of that
/// world. A `CloneableBridge` end is `Clone` (its channels, registry and counters are shared by
/// the clones), so it can be both: systems send through `Res<CloneableBridge>`, and the
/// exclusive system [`sync_bridge_cloneable`] applies what arrived, from a clone.
///
/// Make the two ends with [`pair`](Self::pair): each sends to the other. Put one into each
/// world and add `sync_bridge_cloneable` to each world's scheduler.
///
/// ```
/// use apex_core::prelude::*;
/// use apex_isolated::{sync_bridge_cloneable, CloneableBridge, IsolatedWorld};
/// use apex_scheduler::{Scheduler, StageLabel};
///
/// struct Ping(u32);
///
/// fn ping(bridge: Res<CloneableBridge>) {
///     bridge.send_action_event(Ping(7));
/// }
///
/// #[derive(Default)]
/// struct Received(u32);
///
/// fn receive(mut pings: EventReader<Ping>, mut received: ResMut<Received>) {
///     for p in pings.read() {
///         received.0 += p.0;
///     }
/// }
///
/// let (main_end, sim_end) = CloneableBridge::pair();
///
/// let mut world = World::new();
/// world.insert_resource(main_end);
/// let mut scheduler = Scheduler::new();
/// scheduler.add_systems(StageLabel::Update, ping);
///
/// let mut sim = IsolatedWorld::new();
/// sim.world_mut().add_event::<Ping>();
/// sim.world_mut().insert_resource(sim_end);
/// sim.world_mut().insert_resource(Received::default());
/// sim.scheduler_mut().add_systems(StageLabel::First, sync_bridge_cloneable);
/// sim.scheduler_mut().add_systems(StageLabel::Update, receive);
///
/// scheduler.run(&mut world); // the main world's system sends
/// sim.tick(); // the simulation applies it in `First` and reads it in `Update`
/// assert_eq!(sim.read_resource::<Received>().unwrap().0, 7);
/// ```
#[derive(Clone)]
pub struct CloneableBridge {
    /// Sends to the other end.
    outgoing: crossbeam_channel::Sender<BridgeEvent>,
    /// Receives from the other end.
    incoming: crossbeam_channel::Receiver<BridgeEvent>,
    /// Registry of deserializers for the typed events this end receives.
    event_handlers: Arc<RwLock<HashMap<String, EventHandler>>>,
    /// Overflow policy applied on send (the channel capacity is fixed when the
    /// channels are made; only the policy lives here).
    config: BridgeConfig,
    /// Telemetry for this end's sends (shared across clones — same channels).
    stats: Arc<BridgeStats>,
}

impl CloneableBridge {
    /// Make the two ends of a bridge with the default config (1024 messages each way,
    /// blocking when full). Each end sends to the other; neither is "main" or "sub".
    pub fn pair() -> (Self, Self) {
        Self::pair_with_config(BridgeConfig::default())
    }

    /// Make the two ends of a bridge with an explicit channel config.
    pub fn pair_with_config(config: BridgeConfig) -> (Self, Self) {
        let (a_tx, b_rx) = crossbeam_channel::bounded(config.capacity);
        let (b_tx, a_rx) = crossbeam_channel::bounded(config.capacity);
        (
            Self::with_overflow(a_tx, a_rx, config.overflow),
            Self::with_overflow(b_tx, b_rx, config.overflow),
        )
    }

    /// Make one end from raw channels (default blocking policy).
    ///
    /// `outgoing` must be the sender whose receiver the other end reads, and `incoming` the
    /// receiver the other end's sender feeds; prefer [`pair`](Self::pair), which cannot
    /// wire them backwards. Bound the channels (`crossbeam_channel::bounded`) for
    /// backpressure; an unbounded pair grows without limit when the other side stalls.
    pub fn new(
        outgoing: crossbeam_channel::Sender<BridgeEvent>,
        incoming: crossbeam_channel::Receiver<BridgeEvent>,
    ) -> Self {
        Self::with_overflow(outgoing, incoming, BridgeConfig::default().overflow)
    }

    /// [`new`](Self::new) with an explicit overflow policy.
    pub fn with_overflow(
        outgoing: crossbeam_channel::Sender<BridgeEvent>,
        incoming: crossbeam_channel::Receiver<BridgeEvent>,
        overflow: BridgeOverflow,
    ) -> Self {
        Self {
            outgoing,
            incoming,
            event_handlers: Arc::new(RwLock::new(HashMap::new())),
            config: BridgeConfig { capacity: 0, overflow },
            stats: Arc::new(BridgeStats::default()),
        }
    }

    /// Telemetry for this bridge's sends (sent / dropped / peak depth).
    pub fn stats(&self) -> &BridgeStats {
        &self.stats
    }

    /// Register an event type that this end receives, for `world` - the world this end
    /// applies to.
    ///
    /// Calls `world.add_event::<T>()` and stores the deserializer.
    pub fn register_event<T>(&self, world: &mut World)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
    {
        world.add_event::<T>();
        let type_name = std::any::type_name::<T>().to_string();
        self.event_handlers.write().unwrap().insert(
            type_name,
            Box::new(|data: &[u8], world: &mut World| {
                if let Ok(event) = apex_core::binary::from_bytes::<T>(data) {
                    world.send_event(event);
                } else {
                    apex_core::anomaly!(world, apex_core::Severity::Error, "CloneableBridge::apply_incoming",
                        None, Some(std::any::type_name::<T>()),
                        "received event dropped: its bytes do not deserialize");
                }
            }),
        );
    }

    /// Send an action to the other end's world.
    ///
    /// Honours the overflow policy; a closed peer or a full `DropLoud` channel logs a
    /// warning (once) and is counted in [`stats`](Self::stats).
    pub fn send_action(&self, f: Box<dyn FnOnce(&mut World) + Send>) {
        send_with_policy(
            &self.outgoing,
            BridgeEvent::Action(f),
            self.config,
            &self.stats,
            "CloneableBridge::send_action",
        );
    }

    /// Send a typed event to the target world (serialized with `postcard`).
    ///
    /// [`register_event::<T>`](Self::register_event) must be called on the receiving side.
    pub fn send_event<T: serde::Serialize + Send + Sync + 'static>(&self, event: &T) {
        let type_name = std::any::type_name::<T>().to_string();
        let data = match apex_core::binary::to_vec(event) {
            Ok(bytes) => bytes,
            // §0.2a (E12): a serialize failure silently discarded the event.
            Err(e) => {
                self.stats.record_dropped(DropReason::Unserializable);
                log::debug!("CloneableBridge::send_event: serialize of `{type_name}` failed ({e}) - event dropped");
                return;
            }
        };
        send_with_policy(
            &self.outgoing,
            BridgeEvent::Event { type_name, data },
            self.config,
            &self.stats,
            "CloneableBridge::send_event",
        );
    }

    /// Send an event as an `Action`.
    ///
    /// Unlike [`send_event`](Self::send_event), it requires no serialization
    /// and no registration on the receiving side.
    pub fn send_action_event<T: Send + Sync + 'static>(&self, event: T) {
        self.send_action(Box::new(move |world: &mut World| {
            world.send_event(event);
        }));
    }

    /// Apply everything the other end has sent to `world`, in the order it was sent.
    ///
    /// Sends this end dropped since the last call are reported first, through `world`'s
    /// [`ErrorHandler`](apex_core::ErrorHandler): this end sends on behalf of `world`.
    pub fn apply_incoming(&self, world: &mut World) {
        self.stats.report_drops(world, "CloneableBridge::send");
        while let Ok(event) = self.incoming.try_recv() {
            match event {
                BridgeEvent::Action(f) => {
                    f(world);
                }
                BridgeEvent::Event { type_name, data } => {
                    let handlers = self.event_handlers.read().unwrap();
                    if let Some(handler) = handlers.get(&type_name) {
                        handler(&data, world);
                    } else {
                        apex_core::anomaly!(world, apex_core::Severity::Warn, "CloneableBridge::apply_incoming",
                            None, Some(type_name.as_str()),
                            "received event dropped: no handler is registered - call register_event::<T>() for it");
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// SyncBridgeSystem
// ---------------------------------------------------------------------------

/// The exclusive system that applies what arrived at the world's [`CloneableBridge`] resource.
///
/// Add it to the scheduler of each world that holds an end, usually in `StageLabel::First`,
/// so the frame's systems read what the other world sent:
/// `scheduler.add_systems(StageLabel::First, sync_bridge_cloneable)`. Without the resource it
/// does nothing. The full pattern is on [`CloneableBridge`].
pub fn sync_bridge_cloneable(world: &mut World) {
    // Clone the bridge (its channels/registry are Arc-shared, so the clone drives
    // the SAME queues) and release the resource borrow BEFORE draining. An incoming
    // Action may remove/replace the CloneableBridge resource — a borrow held across
    // apply_incoming would then dangle (UAF, E2). Cloning does this safely.
    let bridge = match world.try_resource::<CloneableBridge>() {
        Some(b) => b.clone(),
        None => return,
    };
    bridge.apply_incoming(world);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use apex_core::World;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    // -----------------------------------------------------------------------
    // IsolatedWorld
    // -----------------------------------------------------------------------

    // -----------------------------------------------------------------------
    // §0.2a (E12): bridge send paths surface dropped events/actions instead of
    // swallowing them silently. Behaviour is a graceful no-op (no panic); the
    // drops are counted, and reported to the sending end's world on its next apply.
    // -----------------------------------------------------------------------

    #[test]
    fn e12_closed_channel_drops_without_panic() {
        let (main, sub) = WorldBridge::new();
        drop(sub); // receiver for `main.inbound` is gone → send() errors
        main.send_action(Box::new(|_w: &mut World| {}));
        main.send_event(&7u32);
        // The drop is counted, not swallowed silently (B4 telemetry).
        assert_eq!(main.stats().dropped(), 2);
        assert_eq!(main.stats().sent(), 0);
    }

    /// A bridge end sends with no world in hand, so its drops reach the world it applies to:
    /// on the next `apply_incoming`, once per reason, through that world's error handler -
    /// counted, and a panic in strict mode. They used to be a log line, once per process.
    #[test]
    fn dropped_sends_are_reported_to_the_sending_world() {
        struct NoJson;
        impl serde::Serialize for NoJson {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("refuses"))
            }
        }
        let (main, sub) = WorldBridge::new();
        drop(sub);
        main.send_action(Box::new(|_w: &mut World| {}));
        main.send_action(Box::new(|_w: &mut World| {}));
        main.send_event(&NoJson);

        let mut world = World::new();
        world.set_error_mode(apex_core::ErrorMode::Silent);
        main.apply_incoming(&mut world);
        let counts = world.error_handler().counts();
        assert_eq!((counts.warn, counts.error), (1, 1), "one report per reason: gone peer, bad event");
        main.apply_incoming(&mut world);
        assert_eq!(world.error_handler().counts().total(), 2, "a drop is reported once");

        let mut strict = World::new();
        strict.set_error_mode(apex_core::ErrorMode::Panic);
        main.send_action(Box::new(|_w: &mut World| {}));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| main.apply_incoming(&mut strict)));
        assert!(caught.is_err(), "strict mode stops on a dropped send");
    }

    /// An event that arrives with no handler registered is dropped and reported to the world
    /// it was meant for.
    #[test]
    fn an_event_with_no_handler_is_reported() {
        let (main, sub) = CloneableBridge::pair();
        main.send_event(&7u32);
        let mut world = World::new();
        world.set_error_mode(apex_core::ErrorMode::Silent);
        sub.apply_incoming(&mut world);
        assert_eq!(world.error_handler().counts().warn, 1);
    }

    // -----------------------------------------------------------------------
    // B4: bounded channels + backpressure policy + telemetry
    // -----------------------------------------------------------------------

    #[test]
    fn iso_world_is_send_not_sync() {
        // Send is asserted (renderer moves the world into its thread); Sync is
        // deliberately withheld. This pins the Send contract at compile time.
        fn assert_send<T: Send>() {}
        assert_send::<IsolatedWorld>();
    }

    #[test]
    fn bridge_stats_count_successful_sends() {
        let (main, _sub) = WorldBridge::new();
        main.send_action(Box::new(|_w: &mut World| {}));
        main.send_action(Box::new(|_w: &mut World| {}));
        assert_eq!(main.stats().sent(), 2);
        assert_eq!(main.stats().dropped(), 0);
        assert!(main.stats().high_water() >= 1, "peak depth observed");
    }

    #[test]
    fn drop_loud_sheds_load_when_full_and_counts_it() {
        // A tiny DropLoud channel: fill it, then the next send is dropped (loud)
        // rather than blocking or growing memory. The consumer never drains here.
        let (to_sub, sub_rx) = crossbeam_channel::bounded(2);
        let (_unused_tx, from_sub) = crossbeam_channel::bounded::<BridgeEvent>(2);
        let bridge = CloneableBridge::with_overflow(to_sub, from_sub, BridgeOverflow::DropLoud);

        bridge.send_action(Box::new(|_w: &mut World| {})); // 1 → queued
        bridge.send_action(Box::new(|_w: &mut World| {})); // 2 → queued (full)
        bridge.send_action(Box::new(|_w: &mut World| {})); // 3 → dropped (loud)
        bridge.send_action(Box::new(|_w: &mut World| {})); // 4 → dropped (loud)

        assert_eq!(bridge.stats().sent(), 2, "capacity accepted");
        assert_eq!(bridge.stats().dropped(), 2, "overflow shed loudly");
        assert_eq!(sub_rx.len(), 2, "channel bounded at capacity");
    }

    #[test]
    fn block_policy_backpressures_without_dropping() {
        // With Block policy and a draining consumer on another thread, every
        // message is delivered — bounded memory, zero loss.
        let (to_sub, sub_rx) = crossbeam_channel::bounded(4);
        let (_unused_tx, from_sub) = crossbeam_channel::bounded::<BridgeEvent>(4);
        let bridge = CloneableBridge::with_overflow(to_sub, from_sub, BridgeOverflow::Block);

        let drainer = std::thread::spawn(move || {
            let mut count = 0;
            while let Ok(_ev) = sub_rx.recv() {
                count += 1;
                if count == 100 {
                    break;
                }
            }
            count
        });

        for _ in 0..100 {
            bridge.send_action(Box::new(|_w: &mut World| {}));
        }
        let received = drainer.join().unwrap();
        assert_eq!(received, 100, "Block policy loses nothing");
        assert_eq!(bridge.stats().sent(), 100);
        assert_eq!(bridge.stats().dropped(), 0);
    }

    #[test]
    fn e12_serialize_failure_drops_event_without_panic() {
        struct FailSer;
        impl serde::Serialize for FailSer {
            fn serialize<S: serde::Serializer>(&self, _s: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("intentional serialize failure"))
            }
        }
        let (main, _sub) = WorldBridge::new();
        // Serialization fails before the channel is touched — event dropped.
        main.send_event(&FailSer);
    }

    #[test]
    fn isolated_world_tick() {
        let mut iso = IsolatedWorld::new();

        let invoked = Arc::new(AtomicBool::new(false));
        let inv = invoked.clone();

        iso.scheduler_mut().add_systems(
            apex_scheduler::StageLabel::Update,
            apex_scheduler::par("test", move |_ctx| {
                inv.store(true, Ordering::SeqCst);
            }),
        );

        iso.tick();
        assert_eq!(iso.world.entity_count(), 0);
    }

    #[test]
    fn isolated_world_independent() {
        let mut main_world = World::new();
        let iso = IsolatedWorld::new();

        // Spawn an entity in the main world
        main_world.spawn(());

        // The isolated world contains nothing
        assert_eq!(iso.world.entity_count(), 0);
        assert_eq!(main_world.entity_count(), 1);
    }

    #[test]
    fn isolated_world_read_resource() {
        let mut iso = IsolatedWorld::new();

        iso.world_mut()
            .insert_resource::<String>("hello".to_string());

        let val: Option<&String> = iso.read_resource();
        assert_eq!(val, Some(&"hello".to_string()));
    }

    #[test]
    fn isolated_world_read_resource_missing() {
        let iso = IsolatedWorld::new();
        let val: Option<&String> = iso.read_resource();
        assert!(val.is_none());
    }

    #[test]
    fn isolated_world_send_event() {
        let mut iso = IsolatedWorld::new();
        // Register the event type, then send
        iso.world_mut().add_event::<u32>();
        iso.send_event(42u32);
        iso.world_mut().tick(); // increments the tick
    }

    // -----------------------------------------------------------------------
    // WorldBridge
    // -----------------------------------------------------------------------

    #[test]
    fn world_bridge_send_action() {
        let (bridge_a, bridge_b) = WorldBridge::new();

        let invoked = Arc::new(AtomicBool::new(false));
        let inv = invoked.clone();

        bridge_a.send_action(Box::new(move |_: &mut World| {
            inv.store(true, Ordering::SeqCst);
        }));

        let mut world = World::new();
        bridge_b.apply_incoming(&mut world);

        assert!(invoked.load(Ordering::SeqCst));
    }

    #[test]
    fn world_bridge_action_spawns_entity() {
        let (bridge_a, bridge_b) = WorldBridge::new();

        bridge_a.send_action(Box::new(|world: &mut World| {
            world.spawn(());
        }));

        let mut world = World::new();
        bridge_b.apply_incoming(&mut world);

        assert_eq!(world.entity_count(), 1);
    }

    #[test]
    fn world_bridge_multiple_actions() {
        let (bridge_a, bridge_b) = WorldBridge::new();

        let counter = Arc::new(AtomicUsize::new(0));
        let c1 = counter.clone();
        bridge_a.send_action(Box::new(move |_: &mut World| {
            c1.fetch_add(1, Ordering::SeqCst);
        }));
        let c2 = counter.clone();
        bridge_a.send_action(Box::new(move |_: &mut World| {
            c2.fetch_add(1, Ordering::SeqCst);
        }));

        let mut world = World::new();
        bridge_b.apply_incoming(&mut world);

        assert_eq!(counter.load(Ordering::SeqCst), 2);
    }

    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    struct ScoreEvent(u32);

    #[test]
    fn world_bridge_send_event_round_trip() {
        let (bridge_a, bridge_b) = WorldBridge::new();
        let mut world = World::new();

        bridge_b.register_event::<ScoreEvent>(&mut world);
        bridge_a.send_event(&ScoreEvent(42));
        bridge_b.apply_incoming(&mut world);

        assert_eq!(
            world.events::<ScoreEvent>().len(),
            1,
            "event should be in pending buffer"
        );
    }

    #[test]
    fn world_bridge_send_event_missing_handler() {
        let (bridge_a, bridge_b) = WorldBridge::new();
        let mut world = World::new();

        bridge_a.send_event(&ScoreEvent(99));
        // No crash, just a log warning
        bridge_b.apply_incoming(&mut world);
    }

    // -----------------------------------------------------------------------
    // CloneableBridge
    // -----------------------------------------------------------------------

    #[test]
    fn cloneable_bridge_basic() {
        let (main_tx, sub_rx) = crossbeam_channel::unbounded();
        let (sub_tx, main_rx) = crossbeam_channel::unbounded();

        let to_main = CloneableBridge::new(main_tx, main_rx);
        let to_sub_bridge = CloneableBridge::new(sub_tx, sub_rx);

        // Send an action from the sub-world into the main one
        to_sub_bridge.send_action(Box::new(|world: &mut World| {
            world.spawn(());
        }));

        let mut world = World::new();
        to_main.apply_incoming(&mut world);

        assert_eq!(world.entity_count(), 1);
    }

    // -----------------------------------------------------------------------
    // SyncBridgeSystem
    // -----------------------------------------------------------------------

    #[test]
    fn sync_bridge_system_works() {
        // Create an IsolatedWorld with a system that counts entity_count
        let mut iso = IsolatedWorld::new();

        let entity_count = Arc::new(AtomicUsize::new(0));
        let ec = entity_count.clone();

        iso.scheduler_mut().add_systems(
            apex_scheduler::StageLabel::Update,
            apex_scheduler::par("counter", move |ctx| {
                ec.store(ctx.entity_count(), Ordering::SeqCst);
            }),
        );

        iso.world_mut().spawn(());
        iso.tick();

        assert_eq!(iso.world.entity_count(), 1);
    }

    // -----------------------------------------------------------------------
    // The isolated frame and change detection
    // -----------------------------------------------------------------------

    #[derive(apex_core::prelude::Component)]
    struct Health(u32);

    #[derive(Default)]
    struct Seen(Vec<u32>);

    fn record_changed(
        health: apex_core::prelude::Query<&Health, apex_core::prelude::Changed<Health>>,
        mut seen: apex_core::prelude::ResMut<Seen>,
    ) {
        for h in health.iter() {
            seen.0.push(h.0);
        }
    }

    /// `IsolatedWorld::tick` is one `Scheduler::run`: the world's clock advances by exactly
    /// what a plain scheduler advances it by, frame after frame.
    #[test]
    fn isolated_tick_advances_the_clock_like_a_scheduler_run() {
        use apex_scheduler::StageLabel;

        let mut iso = IsolatedWorld::new();
        iso.world_mut().insert_resource(Seen::default());
        iso.scheduler_mut().add_systems(StageLabel::Update, record_changed);

        let mut world = World::new();
        world.insert_resource(Seen::default());
        let mut scheduler = Scheduler::new();
        scheduler.add_systems(StageLabel::Update, record_changed);

        for frame in 1..=3 {
            iso.tick();
            scheduler.run(&mut world);
            assert_eq!(
                iso.world_mut().current_tick(),
                world.current_tick(),
                "frame {frame}: an isolated frame must advance the tick as Scheduler::run does"
            );
        }
    }

    /// A change made between frames is seen by the isolated world's `Changed` query in the
    /// next frame, once.
    #[test]
    fn changed_in_an_isolated_world_is_seen_once() {
        use apex_scheduler::StageLabel;

        let mut iso = IsolatedWorld::new();
        iso.world_mut().insert_resource(Seen::default());
        let e = iso.world_mut().spawn(Health(10));
        iso.scheduler_mut().add_systems(StageLabel::Update, record_changed);

        iso.tick(); // the spawn
        iso.tick(); // nothing
        iso.world_mut().get_mut::<Health>(e).unwrap().0 = 4;
        iso.tick(); // the write
        iso.tick(); // nothing
        assert_eq!(iso.read_resource::<Seen>().unwrap().0, vec![10, 4]);
    }

    // -----------------------------------------------------------------------
    // CloneableBridge::pair
    // -----------------------------------------------------------------------

    #[test]
    fn cloneable_pair_sends_both_ways() {
        let (a, b) = CloneableBridge::pair();
        let mut world_a = World::new();
        let mut world_b = World::new();

        a.send_action(Box::new(|w: &mut World| {
            w.spawn(());
        }));
        b.send_action(Box::new(|w: &mut World| {
            w.spawn(());
            w.spawn(());
        }));
        a.apply_incoming(&mut world_a); // what b sent
        b.apply_incoming(&mut world_b); // what a sent
        assert_eq!(world_a.entity_count(), 2);
        assert_eq!(world_b.entity_count(), 1);
    }

    #[test]
    fn cloneable_pair_honours_its_config() {
        let config = BridgeConfig { capacity: 1, overflow: BridgeOverflow::DropLoud };
        let (a, _b) = CloneableBridge::pair_with_config(config);
        a.send_action_event(1u32);
        a.send_action_event(2u32);
        assert_eq!((a.stats().sent(), a.stats().dropped()), (1, 1));
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Damage(u32);

    #[derive(Default)]
    struct Taken(u32);

    fn strike(bridge: apex_core::prelude::Res<CloneableBridge>) {
        bridge.send_event(&Damage(3));
    }

    fn take(
        mut hits: apex_core::prelude::EventReader<Damage>,
        mut taken: apex_core::prelude::ResMut<Taken>,
    ) {
        for hit in hits.read() {
            taken.0 += hit.0;
        }
    }

    /// The pattern the ends exist for: each world holds its end as a resource, its systems send
    /// through it, and `sync_bridge_cloneable` in its scheduler applies what arrived.
    #[test]
    fn systems_send_through_a_cloneable_bridge_resource() {
        use apex_scheduler::StageLabel;

        let (main_end, sim_end) = CloneableBridge::pair();

        let mut sim = IsolatedWorld::new();
        sim.world_mut().insert_resource(sim_end);
        sim.scheduler_mut().add_systems(StageLabel::Update, strike);

        let mut world = World::new();
        main_end.register_event::<Damage>(&mut world);
        world.insert_resource(main_end);
        world.insert_resource(Taken::default());
        let mut scheduler = Scheduler::new();
        scheduler.add_systems(StageLabel::First, sync_bridge_cloneable);
        scheduler.add_systems(StageLabel::Update, take);

        for _ in 0..3 {
            sim.tick();
            scheduler.run(&mut world);
        }
        assert_eq!(world.resource::<Taken>().0, 9);
    }

    /// E2: an incoming Action that removes the CloneableBridge resource must not
    /// leave `sync_bridge_cloneable` dereferencing freed memory. The system now
    /// clones the bridge (Arc-shared channels) before draining, so the removal is
    /// safe.
    #[test]
    fn sync_bridge_action_removing_bridge_resource_does_not_uaf() {
        let (to_sub_tx, _to_sub_rx) = crossbeam_channel::unbounded();
        let (from_sub_tx, from_sub_rx) = crossbeam_channel::unbounded();
        let bridge = CloneableBridge::new(to_sub_tx, from_sub_rx);

        let mut world = World::new();
        world.insert_resource(bridge);

        from_sub_tx
            .send(BridgeEvent::Action(Box::new(|w: &mut World| {
                w.remove_resource::<CloneableBridge>();
            })))
            .unwrap();

        sync_bridge_cloneable(&mut world); // must not crash / UAF
        assert!(
            world.try_resource::<CloneableBridge>().is_none(),
            "the incoming Action removed the bridge resource"
        );
    }
}
