//! App states (like Bevy's `States`): `State<S>` / `NextState<S>` +
//! the `in_state` / `on_enter` / `on_exit` conditions on top of the existing run
//! conditions.
//!
//! ```ignore
//! #[derive(Clone, Copy, PartialEq, Eq, Debug)]
//! enum GameState { Menu, Playing }
//!
//! init_state(&mut world, &mut sched, GameState::Menu);
//!
//! sched.add_systems(StageLabel::Update, (
//!     sys("menu_ui", MenuUi).run_if(in_state(GameState::Menu)),
//!     sys("spawn_level", SpawnLevel).run_if(on_enter(GameState::Playing)),
//!     sys("save", Save).run_if(on_exit(GameState::Playing)),
//! ));
//!
//! // Transition — from any system (the NextState resource):
//! next.set(GameState::Playing);
//! ```
//!
//! Semantics: the transition is applied by an exclusive system at the start of the
//! frame (`StageLabel::First`) — the whole frame sees ONE state; the `on_enter`/
//! `on_exit` conditions are true for exactly one frame (the frame the transition is
//! applied; `on_enter(initial)` — the first frame after `init_state`). This is a
//! condition model, not separate Bevy `OnEnter` schedules; functionally it covers
//! the same scenarios and plays well with any stage.

use apex_core::world::World;

use crate::{seq, Scheduler, StageLabel};

/// Marker/bound for a state type (enums with `derive(Clone, Copy, PartialEq)`).
pub trait States: Clone + Copy + PartialEq + Send + Sync + 'static {}
impl<T: Clone + Copy + PartialEq + Send + Sync + 'static> States for T {}

/// Current state (resource; read via [`in_state`] or directly).
pub struct State<S: States>(pub S);

impl<S: States> State<S> {
    /// The current state.
    #[inline]
    pub fn get(&self) -> S {
        self.0
    }
}

/// Transition request (resource). Applied at the start of the NEXT frame.
/// Multiple `set` calls per frame — the last one wins.
pub struct NextState<S: States>(pub Option<S>);

impl<S: States> NextState<S> {
    /// Ask for a change to `next` at the start of the next frame. Asking for the current state
    /// changes nothing and fires no `on_enter` / `on_exit`.
    #[inline]
    pub fn set(&mut self, next: S) {
        self.0 = Some(next);
    }
}

/// Transitions of the CURRENT frame (resource, set by the transition system):
/// the basis of the [`on_enter`]/[`on_exit`] conditions.
pub struct StateTransitions<S: States> {
    /// The state entered this frame, if any.
    pub entered: Option<S>,
    /// The state left this frame, if any.
    pub exited: Option<S>,
    /// True until `apply_state_transition` has run once. On that first run the
    /// initial-enter is preserved (not cleared) so `on_enter(initial)` is true
    /// for the whole first frame, including Update and later stages.
    first_apply: bool,
}

/// Register a state: the `State`/`NextState`/`StateTransitions` resources
/// plus an exclusive transition-applying system in `StageLabel::First`;
/// `on_enter(initial)` fires on the first frame.
pub fn init_state<S: States>(world: &mut World, sched: &mut Scheduler, initial: S) {
    // Registering the state twice would add a second transition system that
    // clears the flags the first one sets — on_enter/on_exit would then never be
    // true. Reject the second call loudly (D7).
    if world.try_resource::<State<S>>().is_some() {
        log::warn!(
            "init_state called twice for state {} — ignored",
            std::any::type_name::<S>()
        );
        return;
    }

    world.insert_resource(State(initial));
    world.insert_resource(NextState::<S>(None));
    world.insert_resource(StateTransitions::<S> {
        entered: Some(initial),
        exited: None,
        first_apply: true,
    });

    sched.add_systems(
        StageLabel::First,
        seq(
            format!("apply_state_transition<{}>", std::any::type_name::<S>()),
            apply_state_transition::<S>,
        ),
    );
}

/// Transition-applying system (exclusive, start of frame).
fn apply_state_transition<S: States>(world: &mut World) {
    // Clear the previous frame's transitions (on_enter/on_exit last one frame) —
    // EXCEPT on the very first run, where the initial-enter set by init_state must
    // survive the whole first frame so on_enter(initial) is visible to Update and
    // later stages, not just Startup (D7).
    {
        let mut tr = world.resource_mut::<StateTransitions<S>>();
        if tr.first_apply {
            tr.first_apply = false;
        } else if tr.entered.is_some() || tr.exited.is_some() {
            // PE-C6: only write when there is something to clear — an idle
            // frame must not stamp the transitions resource "changed".
            tr.entered = None;
            tr.exited = None;
        }
    }
    // PE-C6: probe read-only first — `take()` writes `None` even when there is
    // no pending state, which would stamp NextState "changed" every frame.
    if world.resource::<NextState<S>>().0.is_none() {
        return;
    }
    let Some(next) = world.resource_mut::<NextState<S>>().0.take() else {
        return;
    };
    let current = world.resource::<State<S>>().0;
    if next == current {
        return;
    }
    world.resource_mut::<State<S>>().0 = next;
    let mut tr = world.resource_mut::<StateTransitions<S>>();
    tr.exited = Some(current);
    tr.entered = Some(next);
}

/// Condition "world is in state `s`" — for `run_if`.
pub fn in_state<S: States>(s: S) -> impl Fn(&World) -> bool + Send + Sync + 'static {
    move |world: &World| {
        world
            .try_resource::<State<S>>()
            .map(|st| st.0 == s)
            .unwrap_or(false)
    }
}

/// Condition "entered `s` on THIS frame" (true for one frame).
pub fn on_enter<S: States>(s: S) -> impl Fn(&World) -> bool + Send + Sync + 'static {
    move |world: &World| {
        world
            .try_resource::<StateTransitions<S>>()
            .map(|tr| tr.entered == Some(s))
            .unwrap_or(false)
    }
}

/// Condition "exited `s` on THIS frame" (true for one frame).
pub fn on_exit<S: States>(s: S) -> impl Fn(&World) -> bool + Send + Sync + 'static {
    move |world: &World| {
        world
            .try_resource::<StateTransitions<S>>()
            .map(|tr| tr.exited == Some(s))
            .unwrap_or(false)
    }
}
