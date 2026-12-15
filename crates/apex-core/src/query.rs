use crate::par_utils::compute_par_chunks;
use crate::{
    access::AccessDescriptor,
    archetype::Archetype,
    component::{Component, ComponentId, Tick},
    entity::Entity,
    sub_world::SubWorld,
    system_param::WorldQuerySystemAccess,
    unsafe_world_cell::UnsafeWorldCell,
    world::World,
};

// ── WorldQuery ─────────────────────────────────────────────────

#[doc(hidden)]
/// Inline buffer of ComponentId for a query shape: up to 8 components with NO
/// heap allocation (W2-0 — `fill_ids` on the hot path `ctx.query`, every call).
pub type IdBuf = smallvec::SmallVec<[ComponentId; 8]>;

#[doc(hidden)]
/// Component roles in the query cache key (high bits above ComponentId).
pub const KEY_ROLE_WITHOUT: u64 = 1 << 32;
#[doc(hidden)]
/// Role of an optional component (`Maybe`/`MaybeWrite`) in the query cache key.
pub const KEY_ROLE_OPTIONAL: u64 = 2 << 32;
#[doc(hidden)]
/// Structural markers for an `Or<>` group in the cache key (W2-5). They carry no
/// ComponentId and are SKIPPED when reconstructing ids from the key (see
/// [`KEY_MARKER_BIT`]): `(Or<(With<A>,)>, With<B>)` and `Or<(With<A>, With<B>)>`
/// must produce different cache entries — they have different match semantics
/// for the same ids.
pub const KEY_OR_OPEN: u64 = 4 << 32;
#[doc(hidden)]
/// Structural marker that closes an `Or<>` group in the cache key (see [`KEY_OR_OPEN`]).
pub const KEY_OR_CLOSE: u64 = 5 << 32;
#[doc(hidden)]
/// Bit "the key entry is a structural marker, not a component".
pub const KEY_MARKER_BIT: u64 = 4 << 32;

/// The seal of [`WorldQuery`]: only this crate's shapes implement it, so its methods - the
/// iteration machinery - can change without breaking code that names the trait as a bound.
mod sealed {
    pub trait Sealed {}
}

/// The shape of a query: what it reads or writes for each entity, and which entities it keeps.
///
/// Implemented for `&T`, `&mut T`, `Entity`, `Maybe<T>`, `MaybeWrite<T>`, the filters `With`,
/// `Without`, `Changed`, `Added` and `Or`, `()` and tuples of all of these. Code that is generic
/// over queries names it as a bound. The trait is sealed - no other crate can implement it - and
/// its methods are the crate's iteration machinery, hidden from these docs and free to change.
///
/// # Safety
///
/// The implementation is part of the unsafe iteration contract (safe code in
/// `for_each`/`iter` relies on it without checks):
/// - `fetch_state`/`fetch_item` are called only for an archetype that passed
///   `matches_archetype`, with `row < arch.len()`; the returned `Item`s must not
///   alias other rows.
/// - If `has_row_filter()` returns `false`, then `fetch_item` MUST return `Some`
///   for EVERY row of a matched non-empty archetype — otherwise
///   `fetch_item_unchecked` (its `unwrap_unchecked`) is UB. A shape that may
///   filter out a row must return `has_row_filter() == true`.
/// - `component_count()` = the number of entries that `fill_ids`/`fill_cache_key`
///   push, and equals the number of segments `fetch_state` expects.
pub unsafe trait WorldQuery: Sized + sealed::Sealed {
    /// What the shape yields for one entity: `&T` for `&T`, `Mut<T>` for `&mut T`, `()` for a
    /// filter, a tuple of items for a tuple.
    type Item<'w>;
    #[doc(hidden)]
    /// What the shape takes from an archetype once, before its rows: column pointers and the
    /// ticks it compares. Valid only until the next structural change.
    type State: Copy;

    /// Read-only projection of this shape: every `&mut T` / `Mut<T>` becomes
    /// `&T`. `&T::ReadOnly = &T`, `&mut T::ReadOnly = &T`,
    /// filters map to themselves, tuples element-wise. Lets a shared-borrow
    /// (`&self`) iterator hand out read-only items even for a write-shaped query
    /// (Bevy `QueryData::ReadOnly`): the bound guarantees the projection yields
    /// no mutable component access.
    type ReadOnly: ReadOnlyWorldQuery;

    #[doc(hidden)]
    /// How many entries the shape takes in the query's component-id list: 1 for each
    /// component it names, filters included; 0 for `Entity` and `()`; the sum for a tuple or an
    /// `Or`.
    fn component_count() -> usize;

    #[doc(hidden)]
    /// Fills the ComponentId of the shape. INVARIANT (W2): every shape pushes
    /// EXACTLY `component_count()` entries — an unregistered component is encoded
    /// with the [`ComponentId::INVALID`] sentinel. This guarantees the alignment
    /// of id segments in tuples/`Or` for any combination of registrations; an
    /// "empty query for an unregistered required component" falls out naturally:
    /// `has_component(INVALID)` matches nowhere.
    fn fill_ids(world: &World, ids: &mut IdBuf);

    #[doc(hidden)]
    /// Fills only the "positive" (non-Without) component IDs.
    /// By default — the same as fill_ids.
    fn fill_positive_ids(world: &World, ids: &mut IdBuf) {
        Self::fill_ids(world, ids);
    }

    #[doc(hidden)]
    /// Fills only the REQUIRED component IDs — those without which an archetype
    /// definitely cannot match (Read/Write/Ref/With/Changed). Unlike
    /// `fill_positive_ids` it does NOT include optionals (`Maybe`/`MaybeWrite`).
    /// Used by `Query::new` to pick candidate archetypes from
    /// `component_arch_index` (candidates = archetypes of the rarest required
    /// component).
    fn fill_required_ids(world: &World, ids: &mut IdBuf) {
        Self::fill_positive_ids(world, ids);
    }

    #[doc(hidden)]
    /// Query cache key (CR-M2b): one `u64` per component — ComponentId in the low
    /// 32 bits, the role in the high bits ([`KEY_ROLE_WITHOUT`]/[`KEY_ROLE_OPTIONAL`];
    /// required — 0). Unambiguously encodes the match semantics of the query shape
    /// (`(&A, &B)` ≠ `(&A, Without<B>)` ≠ `(&A, Maybe<B>)`).
    ///
    /// IMPORTANT: the sequence of low 32 bits must match `fill_ids` (CachedQuery
    /// reconstructs the ids from the key without a second registry pass). A single
    /// pass, no heap allocations up to 8 components.
    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>);

    #[doc(hidden)]
    /// Reports this form's DATA borrows for the runtime self-alias check (C2):
    /// pushes `(component_id, exclusive)` for every component whose data this
    /// form hands out as a reference. Pure filters (`With`/`Without`/`Changed`/
    /// `Added`/`Or`), `Entity` and `()` borrow no component data, so the default
    /// is a no-op; data-yielding forms (`Read`/`Write`/`&T`/`&mut T`/`Maybe`/
    /// `MaybeWrite`) and tuples override / union. Used by
    /// [`Query`] constructors to reject shapes that would
    /// alias one row's data (e.g. `Query<(&mut T, &mut T)>`).
    fn fill_data_access(world: &World, out: &mut smallvec::SmallVec<[(ComponentId, bool); 8]>) {
        let _ = (world, out);
    }

    #[doc(hidden)]
    /// Whether the archetype can hold entities of this shape, decided by its component set
    /// alone. `ids` is this shape's segment of the query's id list (see
    /// [`fill_ids`](Self::fill_ids)). Per-row filters (`Changed`, `Added`) only require their
    /// component here and decide row by row later.
    fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool;

    #[doc(hidden)]
    /// Captures per-archetype state for iteration.
    ///
    /// `last_run` — the tick of the previous run (for `Changed<T>` filtering).
    /// `this_run` — the current world tick; `&mut T`/`MaybeWrite<T>` stamp it
    /// into the row's change-tick on `DerefMut` through the returned `Mut<T>`.
    ///
    /// # Safety
    /// `arch` must have matched this query (`matches_archetype`), and `ids` must
    /// be this query's component-id list. The returned state holds raw pointers
    /// into `arch` valid only until the next structural change.
    unsafe fn fetch_state(
        arch: &Archetype,
        ids: &[ComponentId],
        last_run: Tick,
        this_run: Tick,
    ) -> Self::State;

    #[doc(hidden)]
    /// # Safety
    /// `state` must come from [`fetch_state`](Self::fetch_state) on the same
    /// archetype and `row` must be a valid row of it. For write-forms the row
    /// must be accessed exclusively (no aliasing across parallel chunks).
    /// `SCOPED` — the CALLER's promise that every item fetched from this state
    /// is consumed before the state is touched again. True for the closure
    /// drivers, whose item lifetime is late-bound (`FnMut(Entity, D::Item<'_>)`),
    /// so an item cannot be stored past its call; false for `iter_mut`/
    /// `get_mut`/`single_mut`, whose items outlive the state. Write shapes use
    /// it to raise the PE-C2 column aggregate ONCE per archetype instead of once
    /// per row (see `Mut::stamp`, BENCH-REGRESS-0824). A const parameter, not a
    /// state field, so the choice folds at monomorphisation and the row loop
    /// carries neither branch. `false` is always correct — only slower.
    unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>>;

    /// Settle whatever a `SCOPED` fetch deferred out of the row loop — for write
    /// shapes, raise the PE-C2 column aggregate if any row of this archetype was
    /// actually stamped (see `settle_column_aggregate`). MUST run once per
    /// state fetched with `SCOPED = true`, including on unwind; `ScopedState` is
    /// the only thing that calls it, so a driver cannot forget. A no-op for
    /// every shape that defers nothing.
    #[inline(always)]
    #[doc(hidden)]
    fn flush_scoped(state: &mut Self::State) {
        let _ = state;
    }

    /// `true` if `fetch_item` may return `None` on SOME rows of an
    /// already-matched archetype — i.e. the shape carries a **per-row** filter
    /// (`Changed`/`Added`/`Or`/a tuple with such). `false` ⇒ for a matched
    /// archetype `fetch_item` is ALWAYS `Some`, so iteration may skip the per-row
    /// Option check and run a dense loop through
    /// [`fetch_item_unchecked`](Self::fetch_item_unchecked) (Bevy's
    /// "archetype-level filter" fast-path; perf campaign §3.1A). This is a **pure
    /// perf flag**: the semantics do not change (`Mut<T>` still stamps the
    /// change-tick on `DerefMut`, and lazy entity loading for row filters is
    /// preserved).
    ///
    /// Default `false` — most shapes (`Read`/`Write`/`With`/`Without`/
    /// `Maybe`/`Entity`/`()`) are infallible. Only per-row filters and the
    /// combinators over them override it.
    #[inline(always)]
    #[doc(hidden)]
    fn has_row_filter() -> bool {
        false
    }

    /// Archetype-level early-out by the per-column tick aggregates (PE-C2,
    /// CORE_ECONOMY): `true` ⇒ NO row of this MATCHED archetype can pass this
    /// shape's row filter for the given `last_run`, so iteration may skip the
    /// whole archetype without fetching state or scanning rows.
    ///
    /// Purely a perf hook: `false` is always correct; `true` while some row
    /// could still match would LOSE changes, so overrides must rest on the
    /// aggregate's upper-bound invariant
    /// ([`Column::max_change_tick`](crate::archetype::Column::max_change_tick)).
    /// `Changed<T>`/`Added<T>` compare their column aggregate against
    /// `last_run`; a tuple skips when ANY conjunct skips; `Or` — only when
    /// EVERY matching branch skips. Default: never skip (data shapes and
    /// archetype-level filters carry no tick semantics).
    #[inline(always)]
    #[doc(hidden)]
    fn skip_archetype(_arch: &Archetype, _ids: &[ComponentId], _last_run: Tick) -> bool {
        false
    }

    /// Bring the per-block tick bounds this shape reads up to date for `arch`
    /// (`Column::catch_up_blocks`). A driver
    /// that skips blocks calls it once per archetype BEFORE fetching any state - a parallel
    /// driver before it splits, never inside a leaf, where the catch-up's tick reads would race
    /// with a neighbouring leaf's writes. Purely a perf step: without it the bounds of rows
    /// appended or moved since the last catch-up answer "may pass". Default: nothing to do.
    #[inline(always)]
    #[doc(hidden)]
    fn prepare_block_bounds(_arch: &Archetype, _ids: &[ComponentId]) {}

    /// Block-level early-out inside a matched archetype: `false` proves no row of the 256-row
    /// block `block` can pass this shape's row filter, so a driver may skip the block. Purely a
    /// perf hook resting on the block bounds' upper-bound invariant: `true` is always correct.
    /// `Changed<T>` compares its block bound against `last_run`; a tuple passes only where every
    /// element may pass; `Or` where any matching branch may pass; everything else answers `true`.
    ///
    /// # Safety
    /// `state` must come from [`fetch_state`](Self::fetch_state) on the archetype being
    /// iterated, and `block` must hold a row of it.
    #[inline(always)]
    #[doc(hidden)]
    unsafe fn block_may_pass(_state: &Self::State, _block: usize) -> bool {
        true
    }

    /// Narrow the rows [`flush_scoped`](Self::flush_scoped) examines to `[lo, hi)`: a driver
    /// that hands out only part of an archetype (a row range, a parallel leaf) settles only the
    /// rows it could have stamped. Required of a parallel leaf - a settle over the whole column
    /// would read the ticks a neighbouring leaf is writing. Default: nothing to narrow.
    #[inline(always)]
    #[doc(hidden)]
    fn set_scope(_state: &mut Self::State, _lo: usize, _hi: usize) {}

    /// Infallible variant of [`fetch_item`](Self::fetch_item) for
    /// archetype-level shapes. Call ONLY when [`has_row_filter`](Self::has_row_filter)
    /// is false — otherwise UB (`unwrap_unchecked` on a per-row-filtered row).
    /// The default delegates to `fetch_item().unwrap_unchecked()`: for infallible
    /// shapes the optimizer inlines the `Some(..)` construction and eliminates
    /// the Option entirely.
    ///
    /// # Safety
    /// Same contract as [`fetch_item`](Self::fetch_item), AND
    /// [`has_row_filter`](Self::has_row_filter) must be `false` for this shape —
    /// otherwise the internal `unwrap_unchecked` hits a `None` (UB).
    #[inline(always)]
    #[doc(hidden)]
    unsafe fn fetch_item_unchecked<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Self::Item<'w> {
        Self::fetch_item::<SCOPED>(state, row).unwrap_unchecked()
    }

    #[doc(hidden)]
    /// Whether the shape is a pure filter that yields no data (`With`, `Without`, `Changed`,
    /// `Added`, `Or`). Default `false`.
    fn is_filter() -> bool {
        false
    }
    #[doc(hidden)]
    /// Returns true for components that MUST be present.
    /// For `Without<T>` returns false.
    fn is_positive() -> bool {
        true
    }
}

/// Settle the tick bounds of the rows `[lo, hi)` a `SCOPED` write iteration handed out: every
/// 256-row block holding a row stamped `this_run` has its bound raised, and then the column
/// aggregate (PE-C2) (see [`WorldQuery::flush_scoped`] and `Mut::stamp`).
///
/// The row loop deliberately records NOTHING: a per-row memo of "somebody stamped" is a store to
/// a loop-invariant address, and that alone cost 15-18 % of the write path (measured,
/// BENCH-REGRESS-0824) because it forbids vectorising the loop. So the question is answered here
/// instead, and answered EXACTLY - a stamp writes `this_run` into its row tick, so "was this block
/// stamped" is "does any of its row ticks equal `this_run`".
///
/// Per block: a bound already at `this_run` needs nothing (a block written whole, by this query,
/// an earlier system of the run or a neighbouring leaf); a stamped first row answers in one
/// compare (the dense-write case); otherwise the block is folded 32 rows at a time with a
/// branch-free `|`, which vectorises, up to the first run that holds a stamp. An iteration that writes nothing (`set_if_neq`, a guard that rejects every row)
/// still leaves `Changed<T>` consumers able to skip the archetype and every block of it.
///
/// The trade against the aggregate-only settle: that one returned at once when the aggregate was
/// already current and otherwise stopped at the first stamped row; per-block bounds need an answer
/// for every block, so an iteration that stamps a few early rows of an otherwise untouched column
/// now reads the rest of its range (vectorised). That is the price of skipping unchanged blocks on
/// the reading side, measured on the `changed_blocks_ab` stand.
///
/// Only `[lo, hi)` is read: a parallel leaf settles its own rows and never reads the ticks a
/// neighbouring leaf is writing.
///
/// # Safety
/// `agg`, `blocks` and `ticks` must point into the same live column, `[lo, hi)` must lie within
/// its rows, and its blocks must cover them.
#[inline]
unsafe fn settle_column_aggregate(
    agg: *const crate::archetype::TickAggregate,
    blocks: *const crate::archetype::TickAggregate,
    ticks: *const Tick,
    lo: usize,
    hi: usize,
    this_run: Tick,
) {
    use crate::archetype::TICK_BLOCK_SHIFT;
    if lo >= hi {
        return;
    }
    let mut any = false;
    for block in (lo >> TICK_BLOCK_SHIFT)..=((hi - 1) >> TICK_BLOCK_SHIFT) {
        let bound = &*blocks.add(block);
        if bound.get() == this_run {
            any = true;
            continue;
        }
        let row_lo = (block << TICK_BLOCK_SHIFT).max(lo);
        let row_hi = ((block + 1) << TICK_BLOCK_SHIFT).min(hi);
        let rows = std::slice::from_raw_parts(ticks.add(row_lo), row_hi - row_lo);
        // Folded 32 rows at a time: a run is branch-free and vectorises, and a stamped run ends
        // the block - a block with a few stamps is read up to its first one, not to its end.
        let stamped = rows[0] == this_run
            || rows
                .chunks(32)
                .any(|run| run.iter().fold(false, |hit, t| hit | (*t == this_run)));
        if stamped {
            bound.raise(this_run);
            any = true;
        }
    }
    if any {
        (*agg).raise(this_run);
    }
}

/// RAII owner of an iteration state fetched with `SCOPED = true`.
///
/// A scoped fetch defers work out of the row loop (the PE-C2 aggregate raise —
/// see `Mut::stamp`), and that work MUST still happen: on the normal exit, on an
/// early `continue`, and on unwind, because a closure that panics halfway
/// through an archetype has already stamped rows whose column aggregate would
/// otherwise never rise — a `Changed<T>` consumer would then skip them forever.
/// Hence a destructor rather than a call at the end of the driver: the
/// obligation cannot be forgotten and cannot be jumped over.
struct ScopedState<Q: WorldQuery> {
    state: Q::State,
}

impl<Q: WorldQuery> ScopedState<Q> {
    /// # Safety
    /// `state` must come from [`WorldQuery::fetch_state`], and the caller must
    /// honour the `SCOPED` contract of [`WorldQuery::fetch_item`]: every item
    /// fetched from it is consumed before the state is next touched.
    #[inline(always)]
    unsafe fn new(state: Q::State) -> Self {
        Self { state }
    }
}

impl<Q: WorldQuery> Drop for ScopedState<Q> {
    #[inline(always)]
    fn drop(&mut self) {
        Q::flush_scoped(&mut self.state);
    }
}

// ── Mut<T> — smart-pointer for &mut T (change detection) ──────

/// Row loop of a per-row-filtered shape over the rows `[start, end)` of one archetype: hands `f`
/// every row that passes, with its item.
///
/// Whole 256-row blocks whose tick bounds prove that no row can pass are skipped
/// ([`WorldQuery::block_may_pass`]) - the reading side of the block bounds: a `Changed<T>` scan
/// of a column where few rows changed reads the bounds and the blocks that hold a change, not
/// every row. Adaptive: when three blocks in four may pass (changes scattered over the whole
/// range, or a shape with no block semantics, whose every block answers `true`), the block walk
/// only adds work and the flat loop runs instead - the loop the drivers always ran.
///
/// # Safety
/// `state` must come from [`WorldQuery::fetch_state`] on the archetype holding the rows, fetched
/// for a `SCOPED` driver (see [`WorldQuery::fetch_item`]), and `start < end <= len`.
#[inline(always)]
unsafe fn for_each_passing_row<'w, Q: WorldQuery>(
    state: &mut Q::State,
    start: usize,
    end: usize,
    mut f: impl FnMut(usize, Q::Item<'w>),
) {
    use crate::archetype::TICK_BLOCK_SHIFT;
    let first = start >> TICK_BLOCK_SHIFT;
    let last = (end - 1) >> TICK_BLOCK_SHIFT;
    let mut passing = 0usize;
    for block in first..=last {
        passing += Q::block_may_pass(state, block) as usize;
    }
    if passing * 4 >= (last - first + 1) * 3 {
        for row in start..end {
            if let Some(item) = Q::fetch_item::<true>(state, row) {
                f(row, item);
            }
        }
        return;
    }
    if passing == 0 {
        return;
    }
    let mut row = start;
    while row < end {
        let block = row >> TICK_BLOCK_SHIFT;
        let block_end = ((block + 1) << TICK_BLOCK_SHIFT).min(end);
        if Q::block_may_pass(state, block) {
            for r in row..block_end {
                if let Some(item) = Q::fetch_item::<true>(state, r) {
                    f(r, item);
                }
            }
        }
        row = block_end;
    }
}

/// Mutable access to a component with automatic change-detection.
///
/// Returned from `Query<&mut T>`. On `DerefMut` it stamps the current world
/// tick into the row's change-tick → `Changed<T>` reliably fires on ALL mutation
/// paths (not only `World::get_mut`). Semantics as in Bevy `Mut<T>`: any mutable
/// borrow marks the component changed, even if it was in fact only read — an
/// acceptable and standard trade-off.
pub struct Mut<'w, T: 'static> {
    pub(crate) value: &'w mut T,
    /// Pointer to this row's change-tick (inside `Column::change_ticks`).
    pub(crate) change_tick: *mut Tick,
    /// Pointer to the column's tick aggregate (PE-C2): a row stamp also raises
    /// the column upper bound, so `Changed<T>` consumers can skip untouched
    /// archetypes wholesale. Lives in `Column`, valid for `'w`.
    pub(crate) max_change_tick: *const crate::archetype::TickAggregate,
    /// Pointer to the bound of this row's 256-row block (`Column::block_change_ticks`), raised
    /// together with the column aggregate - on the stamp, or by the scoped settle.
    pub(crate) block_tick: *const crate::archetype::TickAggregate,
    /// `true` — the column aggregate is settled by
    /// [`WorldQuery::flush_scoped`] once this archetype is done, so a row stamp
    /// touches nothing but its own tick (BENCH-REGRESS-0824). `false` — this
    /// item may outlive its state, so the stamp raises the aggregate itself.
    pub(crate) defer_agg: bool,
    /// Current world tick — stamped on `DerefMut`.
    pub(crate) this_run: Tick,
}

impl<T: 'static> Mut<'_, T> {
    /// Stamp the row tick AND raise the column aggregate (PE-C2).
    ///
    /// The aggregate is an ATOMIC, and an atomic in a row loop is not hoistable:
    /// PE-C2 shipped the raise here per row and cost the core 2.3x on
    /// `schedule`, 2.2x on `wide_iter`, 1.9x on `fragmented_iter` — not for the
    /// instruction (a relaxed load is a `mov` on x86) but because an opaque
    /// memory op forbids vectorising the whole write loop (BENCH-REGRESS-0824).
    /// A CONDITIONAL atomic is no better, and neither is a plain per-row memo
    /// byte: any store to a loop-invariant address blocks the same optimisation
    /// (all three were measured). So where the handed-out item provably cannot
    /// outlive its state (`fetch_item::<true>` — the closure drivers, whose item
    /// lifetime is late-bound) the row loop records NOTHING beyond its own tick,
    /// and [`settle_column_aggregate`] reconstructs the answer exactly once the
    /// archetype is done — run by `ScopedState` on the normal exit AND on
    /// unwind, so a panicking closure cannot swallow a change stamp. `defer_agg`
    /// is `SCOPED`, a const, so this branch folds away in both
    /// monomorphisations: the write loop is byte-for-byte the pre-PE-C2 loop.
    ///
    /// Where the item CAN escape its state (`iter_mut`, `get_mut`, `single_mut`,
    /// one-shot `Mut`s) there is no later moment guaranteed to run while the
    /// column is still identified, so the aggregate is raised on every stamp,
    /// exactly as PE-C2 wrote it.
    #[inline(always)]
    fn stamp(&mut self) {
        // SAFETY: both cells live in the `Column` and outlive `'w`; exclusive
        // access to the row is the scheduler's guarantee for this `Mut`, and
        // the aggregate is interior-mutable (atomic) by design.
        unsafe {
            *self.change_tick = self.this_run;
            if !self.defer_agg {
                (*self.max_change_tick).raise(self.this_run);
                (*self.block_tick).raise(self.this_run);
            }
        }
    }

    /// Explicitly mark the component changed without mutating the value.
    #[inline]
    pub fn set_changed(&mut self) {
        self.stamp();
    }

    /// Get `&mut T` without marking a change (escape-hatch).
    #[inline]
    pub fn bypass_change_detection(&mut self) -> &mut T {
        self.value
    }

    /// Assign `value` ONLY if it differs — the change-detection guard for
    /// per-frame writers (Bevy `Mut::set_if_neq` parity). The compare happens
    /// WITHOUT a mutable dereference, so an equal value stamps nothing and
    /// `Changed<T>` stays quiet; a differing value writes and stamps. This is
    /// the correct form of the "compare before write" idiom: calling a
    /// `&mut self` compare-helper ON THE COMPONENT through `Mut` auto-derefs
    /// mutably and stamps the tick before the helper ever compares.
    #[inline]
    pub fn set_if_neq(&mut self, value: T) -> bool
    where
        T: PartialEq,
    {
        if *self.value == value {
            return false;
        }
        *self.value = value;
        self.stamp();
        true
    }
}

impl<T: 'static> std::ops::Deref for Mut<'_, T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        self.value
    }
}

impl<T: 'static> std::ops::DerefMut for Mut<'_, T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        self.stamp();
        self.value
    }
}

impl<T: std::fmt::Debug + 'static> std::fmt::Debug for Mut<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.fmt(f)
    }
}

#[doc(hidden)]
/// Per-archetype state of `&mut T`: base data pointer + pointer to the
/// change-ticks array + current world tick.
pub struct WriteState<T> {
    data: *mut T,
    ticks: *mut Tick,
    agg: *const crate::archetype::TickAggregate,
    /// Block bounds of the column (`Column::block_change_ticks`), covering every row.
    blocks: *const crate::archetype::TickAggregate,
    /// Rows `[lo, hi)` [`WorldQuery::flush_scoped`] settles: the whole column unless the driver
    /// narrowed them with [`WorldQuery::set_scope`]. See `Mut::stamp`.
    lo: usize,
    hi: usize,
    this_run: Tick,
}

impl<T> Clone for WriteState<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for WriteState<T> {}

// ── &T / &mut T (the ADR-004 Р-5 canon; the sole single-component specifiers
// since the pre-release removal of the `&T`/`&mut T` markers, wave P) ──

// ── ReadOnlyWorldQuery ─────────────────────────────────────────

/// Marker for query shapes that can never hand out mutable component access.
///
/// This is the type-level knob of the borrow model: `Query::new(&World)` (and
/// every other shared-`&World` constructor) is only available for shapes that
/// are read-only end to end, so safe code cannot obtain two aliasing `&mut T`
/// through shared world borrows. Write shapes construct from `&mut World`
/// ([`Query::new_mut`]) or through the scheduler's validated unsafe escape.
///
/// # Safety
/// Implement only for shapes whose `Item` (and the items of every nested
/// element) provides no mutable access to component data. `&mut T` and
/// `MaybeWrite<T>` must NOT implement this.
pub unsafe trait ReadOnlyWorldQuery: WorldQuery {}

// SAFETY: items are shared references / entity ids / filter unit types.
unsafe impl<T: Component> ReadOnlyWorldQuery for &T {}
unsafe impl ReadOnlyWorldQuery for Entity {}
unsafe impl<T: Component> ReadOnlyWorldQuery for With<T> {}
unsafe impl<T: Component> ReadOnlyWorldQuery for Without<T> {}
unsafe impl<T: Component> ReadOnlyWorldQuery for Maybe<T> {}
unsafe impl<T: Component> ReadOnlyWorldQuery for Changed<T> {}
unsafe impl<T: Component> ReadOnlyWorldQuery for Added<T> {}
unsafe impl ReadOnlyWorldQuery for () {}

/// `&T` as a query specifier (the read canon): yields `&T`, no change-tick
/// bookkeeping — plain shared access to the component data.
impl<T: Component> sealed::Sealed for &T {}
unsafe impl<'a, T: Component> WorldQuery for &'a T {
    type Item<'w> = &'w T;
    type State = *const T;
    type ReadOnly = &'a T;

    #[inline]
    fn component_count() -> usize {
        1
    }

    fn fill_ids(world: &World, ids: &mut IdBuf) {
        ids.push(world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID));
    }

    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
        let id = world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID);
        key.push(id.0 as u64); // role REQUIRED = 0
    }

    fn fill_data_access(world: &World, out: &mut smallvec::SmallVec<[(ComponentId, bool); 8]>) {
        out.push((
            world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID),
            false,
        ));
    }

    fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool {
        !ids.is_empty() && arch.has_component(ids[0])
    }

    unsafe fn fetch_state(arch: &Archetype, ids: &[ComponentId], _: Tick, _: Tick) -> Self::State {
        let col_idx = arch.column_index(ids[0]).unwrap_unchecked();
        arch.columns[col_idx].get_ptr(0) as *const T
    }

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
        Some(&*state.add(row))
    }
}

impl<T: Component + 'static> WorldQuerySystemAccess for &T {
    fn system_access() -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
    fn param_access(out: &mut crate::access::ParamAccess) {
        out.read_component::<T>();
        out.require::<T>();
    }
}

/// `&mut T` as a query specifier (the write canon): yields [`Mut<T>`],
/// stamping the change-tick on `DerefMut` — change detection is inherent to
/// mutable access, there is no untracked mutable specifier.
impl<T: Component> sealed::Sealed for &mut T {}
unsafe impl<'a, T: Component> WorldQuery for &'a mut T {
    type Item<'w> = Mut<'w, T>;
    type State = WriteState<T>;
    type ReadOnly = &'a T;

    #[inline]
    fn component_count() -> usize {
        1
    }

    fn fill_ids(world: &World, ids: &mut IdBuf) {
        ids.push(world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID));
    }

    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
        let id = world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID);
        key.push(id.0 as u64); // role REQUIRED = 0
    }

    fn fill_data_access(world: &World, out: &mut smallvec::SmallVec<[(ComponentId, bool); 8]>) {
        out.push((
            world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID),
            true,
        ));
    }

    fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool {
        !ids.is_empty() && arch.has_component(ids[0])
    }

    unsafe fn fetch_state(
        arch: &Archetype,
        ids: &[ComponentId],
        _: Tick,
        this_run: Tick,
    ) -> Self::State {
        let col_idx = arch.column_index(ids[0]).unwrap_unchecked();
        let col = &arch.columns[col_idx];
        // Every item carries a pointer to its row's block bound: a real check, once per state.
        assert!(col.blocks_cover_len(), "a write column without a tick block for every row");
        WriteState {
            data: col.get_ptr(0) as *mut T,
            ticks: col.ticks_ptr() as *mut Tick,
            agg: &col.max_change_tick,
            blocks: col.blocks_ptr(),
            lo: 0,
            hi: col.len,
            this_run,
        }
    }

    #[inline(always)]
    fn flush_scoped(state: &mut Self::State) {
        // SAFETY: `agg`/`blocks`/`ticks` point into the column this state was fetched from,
        // alive for the whole world borrow; `[lo, hi)` lies within its rows, all of which have
        // a block (asserted at fetch).
        unsafe {
            settle_column_aggregate(
                state.agg,
                state.blocks,
                state.ticks,
                state.lo,
                state.hi,
                state.this_run,
            )
        };
    }

    #[inline(always)]
    fn set_scope(state: &mut Self::State, lo: usize, hi: usize) {
        state.lo = lo;
        state.hi = hi;
    }

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
        Some(Mut {
            value: &mut *state.data.add(row),
            change_tick: state.ticks.add(row),
            max_change_tick: state.agg,
            // A deferred stamp never touches its block (the settle raises it): no pointer to
            // compute per row of a scoped loop.
            block_tick: if SCOPED {
                std::ptr::null()
            } else {
                state.blocks.add(row >> crate::archetype::TICK_BLOCK_SHIFT)
            },
            defer_agg: SCOPED,
            this_run: state.this_run,
        })
    }
}

impl<T: Component + 'static> WorldQuerySystemAccess for &mut T {
    fn system_access() -> AccessDescriptor {
        AccessDescriptor::new().write::<T>()
    }
    fn param_access(out: &mut crate::access::ParamAccess) {
        out.write_component::<T>();
        out.require::<T>();
    }
}

// ── Entity as a query shape (P1/TD-8, Bevy parity) ─────────────

/// `Entity` — an ordinary query shape: `Query<(Entity, &Pos)>` yields the
/// entity id as part of the item. After P1, `iter()`/the for-loop yield ONLY the
/// item — entity is no longer forced; if you need it, request it explicitly (as
/// in Bevy).
impl sealed::Sealed for Entity {}
unsafe impl WorldQuery for Entity {
    type Item<'w> = Entity;
    /// Pointer to the `Archetype::entities` array (valid as long as the world is
    /// alive and there is no structural change — the standard iteration
    /// invariant).
    type State = *const Entity;
    type ReadOnly = Entity;

    #[inline]
    fn component_count() -> usize {
        0
    }

    fn fill_ids(_world: &World, _ids: &mut IdBuf) {}

    fn fill_cache_key(_world: &World, _key: &mut smallvec::SmallVec<[u64; 8]>) {}

    fn matches_archetype(_arch: &Archetype, _ids: &[ComponentId]) -> bool {
        true
    }

    unsafe fn fetch_state(arch: &Archetype, _: &[ComponentId], _: Tick, _: Tick) -> Self::State {
        arch.entities().as_ptr()
    }

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
        Some(*state.add(row))
    }
}

impl WorldQuerySystemAccess for Entity {
    fn system_access() -> AccessDescriptor {
        AccessDescriptor::new()
    }
}

// ── With<T> ────────────────────────────────────────────────────

/// Filter: keeps the entities that have `T`, without reading it.
///
/// Decided by archetype. A `T` the world has never registered matches nothing.
pub struct With<T: Component>(std::marker::PhantomData<T>);

impl<T: Component> sealed::Sealed for With<T> {}
unsafe impl<T: Component> WorldQuery for With<T> {
    type Item<'w> = ();
    type State = ();
    type ReadOnly = With<T>;

    #[inline]
    fn component_count() -> usize {
        1
    }
    #[inline]
    fn is_filter() -> bool {
        true
    }

    fn fill_ids(world: &World, ids: &mut IdBuf) {
        ids.push(world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID));
    }

    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
        let id = world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID);
        key.push(id.0 as u64); // role REQUIRED = 0
    }

    fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool {
        !ids.is_empty() && arch.has_component(ids[0])
    }

    unsafe fn fetch_state(_: &Archetype, _: &[ComponentId], _: Tick, _: Tick) -> Self::State {}

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(_: &mut Self::State, _: usize) -> Option<Self::Item<'w>> {
        Some(())
    }
}

impl<T: Component + 'static> WorldQuerySystemAccess for With<T> {
    fn system_access() -> AccessDescriptor {
        // With<T> only checks presence — read semantics
        AccessDescriptor::new().read::<T>()
    }
    fn param_access(out: &mut crate::access::ParamAccess) {
        // Presence only: no borrow of `T`'s data, a bound on the entities.
        out.require::<T>();
    }
}

// ── Without<T> ─────────────────────────────────────────────────

/// Filter: keeps the entities that do not have `T`.
///
/// Decided by archetype. A `T` the world has never registered matches everything.
pub struct Without<T: Component>(std::marker::PhantomData<T>);

impl<T: Component> sealed::Sealed for Without<T> {}
unsafe impl<T: Component> WorldQuery for Without<T> {
    type Item<'w> = ();
    type State = ();
    type ReadOnly = Without<T>;

    #[inline]
    fn component_count() -> usize {
        1
    }
    #[inline]
    fn is_filter() -> bool {
        true
    }
    #[inline]
    fn is_positive() -> bool {
        false
    }

    fn fill_ids(world: &World, ids: &mut IdBuf) {
        ids.push(world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID));
    }

    fn fill_positive_ids(_: &World, _: &mut IdBuf) {}

    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
        let id = world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID);
        key.push(id.0 as u64 | KEY_ROLE_WITHOUT);
    }

    fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool {
        ids.is_empty() || !arch.has_component(ids[0])
    }

    unsafe fn fetch_state(_: &Archetype, _: &[ComponentId], _: Tick, _: Tick) -> Self::State {}

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(_: &mut Self::State, _: usize) -> Option<Self::Item<'w>> {
        Some(())
    }
}

impl<T: Component + 'static> WorldQuerySystemAccess for Without<T> {
    fn system_access() -> AccessDescriptor {
        // Without does not read T's data — no access to T at all
        AccessDescriptor::new()
    }
    fn param_access(out: &mut crate::access::ParamAccess) {
        out.exclude::<T>();
    }
}

// ── Maybe<T> — optional read (Optional <T>) ────────────────────

/// Optional component — the analogue of `Option<&T>`.
///
/// Unlike `&T`, it does not require the component to be present.
/// Always iterates every entity: if the component is absent — returns `None`.
///
/// # Example
///
/// ```ignore
/// Query::<(&A, Maybe<B>)>::new(&world)
///     .for_each(|entity, (a, b)| {
///         // a: &A — always present
///         // b: Option<&B> — may be None
///     });
/// ```
pub struct Maybe<T: Component>(std::marker::PhantomData<T>);

/// The per-archetype [`WorldQuery::State`] of [`Maybe`]: where `T`'s column is, if the archetype
/// has one.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct MaybeState {
    data: *const u8,
    item_size: usize,
    present: bool,
}

unsafe impl Send for MaybeState {}
unsafe impl Sync for MaybeState {}

impl MaybeState {
    fn absent() -> Self {
        MaybeState {
            data: std::ptr::null(),
            item_size: 0,
            present: false,
        }
    }
}

impl<T: Component> sealed::Sealed for Maybe<T> {}
unsafe impl<T: Component> WorldQuery for Maybe<T> {
    type Item<'w> = Option<&'w T>;
    type State = MaybeState;
    type ReadOnly = Maybe<T>;

    #[inline]
    fn component_count() -> usize {
        1
    }

    /// Optional ALWAYS pushes an entry (the [`ComponentId::INVALID`] sentinel for
    /// an unregistered T) — otherwise components AFTER it in the tuple would read
    /// the wrong ids (alignment by `component_count`).
    fn fill_ids(world: &World, ids: &mut IdBuf) {
        ids.push(world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID));
    }

    /// Optional component: presence is NOT required — does not narrow candidates.
    fn fill_required_ids(_: &World, _: &mut IdBuf) {}

    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
        let id = world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID);
        key.push(id.0 as u64 | KEY_ROLE_OPTIONAL);
    }

    fn fill_data_access(world: &World, out: &mut smallvec::SmallVec<[(ComponentId, bool); 8]>) {
        // Optional shared read: still aliases if paired with a write of the same T.
        out.push((
            world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID),
            false,
        ));
    }

    fn matches_archetype(_: &Archetype, _: &[ComponentId]) -> bool {
        true
    }

    unsafe fn fetch_state(
        arch: &Archetype,
        ids: &[ComponentId],
        _: Tick,
        _: Tick,
    ) -> Self::State {
        // The INVALID sentinel is not matched by has_component in any archetype.
        if ids.is_empty() || !arch.has_component(ids[0]) {
            return MaybeState::absent();
        }
        let col_idx = arch.column_index(ids[0]).unwrap_unchecked();
        let col = &arch.columns[col_idx];
        MaybeState {
            data: col.data,
            item_size: col.item_size,
            present: true,
        }
    }

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
        if state.present {
            if state.item_size == 0 {
                // ZST — the column allocates no memory, use a dangling pointer
                Some(Some(&*(std::ptr::NonNull::<T>::dangling().as_ptr())))
            } else {
                Some(Some(&*(state.data.add(row * state.item_size) as *const T)))
            }
        } else {
            Some(None)
        }
    }
}

impl<T: Component + 'static> WorldQuerySystemAccess for Maybe<T> {
    fn system_access() -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
    fn param_access(out: &mut crate::access::ParamAccess) {
        // Optional: a borrow where `T` is present, no bound on the entities.
        out.read_component::<T>();
    }
}

// ── MaybeWrite<T> — optional write (Optional <&mut T>) ─────────

/// Optional mutable component — the analogue of `Option<&mut T>`.
///
/// Always iterates every entity: if the component is absent — returns `None`.
pub struct MaybeWrite<T: Component>(std::marker::PhantomData<T>);

/// The per-archetype [`WorldQuery::State`] of [`MaybeWrite`]: where `T`'s column and its change
/// ticks are, if the archetype has them.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct MaybeMutState {
    data: *mut u8,
    ticks: *mut Tick,
    agg: *const crate::archetype::TickAggregate,
    blocks: *const crate::archetype::TickAggregate,
    item_size: usize,
    present: bool,
    /// See [`WriteState`] — the rows the flush settles.
    lo: usize,
    hi: usize,
    this_run: Tick,
}

unsafe impl Send for MaybeMutState {}
unsafe impl Sync for MaybeMutState {}

impl MaybeMutState {
    fn absent() -> Self {
        MaybeMutState {
            data: std::ptr::null_mut(),
            ticks: std::ptr::null_mut(),
            agg: std::ptr::null(),
            blocks: std::ptr::null(),
            item_size: 0,
            present: false,
            lo: 0,
            hi: 0,
            this_run: Tick::ZERO,
        }
    }
}

impl<T: Component> sealed::Sealed for MaybeWrite<T> {}
unsafe impl<T: Component> WorldQuery for MaybeWrite<T> {
    type Item<'w> = Option<Mut<'w, T>>;
    type State = MaybeMutState;
    type ReadOnly = Maybe<T>;

    #[inline]
    fn component_count() -> usize {
        1
    }

    /// Optional ALWAYS pushes an entry (the [`ComponentId::INVALID`] sentinel for
    /// an unregistered T) — id alignment by `component_count`.
    fn fill_ids(world: &World, ids: &mut IdBuf) {
        ids.push(world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID));
    }

    /// Optional component: presence is NOT required — does not narrow candidates.
    fn fill_required_ids(_: &World, _: &mut IdBuf) {}

    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
        let id = world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID);
        key.push(id.0 as u64 | KEY_ROLE_OPTIONAL);
    }

    fn fill_data_access(world: &World, out: &mut smallvec::SmallVec<[(ComponentId, bool); 8]>) {
        out.push((
            world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID),
            true,
        ));
    }

    fn matches_archetype(_: &Archetype, _: &[ComponentId]) -> bool {
        true
    }

    unsafe fn fetch_state(
        arch: &Archetype,
        ids: &[ComponentId],
        _: Tick,
        this_run: Tick,
    ) -> Self::State {
        // The INVALID sentinel is not matched by has_component in any archetype.
        if ids.is_empty() || !arch.has_component(ids[0]) {
            return MaybeMutState::absent();
        }
        let col_idx = arch.column_index(ids[0]).unwrap_unchecked();
        let col = &arch.columns[col_idx];
        assert!(col.blocks_cover_len(), "a write column without a tick block for every row");
        MaybeMutState {
            data: col.data,
            ticks: col.ticks_ptr() as *mut Tick,
            agg: &col.max_change_tick,
            blocks: col.blocks_ptr(),
            item_size: col.item_size,
            present: true,
            lo: 0,
            hi: col.len,
            this_run,
        }
    }

    #[inline(always)]
    fn flush_scoped(state: &mut Self::State) {
        if !state.present {
            return;
        }
        // SAFETY: `present` implies `agg`/`blocks`/`ticks` point into a live column whose
        // blocks cover its rows (asserted at fetch); `[lo, hi)` lies within them.
        unsafe {
            settle_column_aggregate(
                state.agg,
                state.blocks,
                state.ticks,
                state.lo,
                state.hi,
                state.this_run,
            )
        };
    }

    #[inline(always)]
    fn set_scope(state: &mut Self::State, lo: usize, hi: usize) {
        state.lo = lo;
        state.hi = hi;
    }

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
        if state.present {
            let value = if state.item_size == 0 {
                &mut *std::ptr::NonNull::<T>::dangling().as_ptr()
            } else {
                &mut *(state.data.add(row * state.item_size) as *mut T)
            };
            Some(Some(Mut {
                value,
                change_tick: state.ticks.add(row),
                max_change_tick: state.agg,
                block_tick: if SCOPED {
                    std::ptr::null()
                } else {
                    state.blocks.add(row >> crate::archetype::TICK_BLOCK_SHIFT)
                },
                defer_agg: SCOPED,
                this_run: state.this_run,
            }))
        } else {
            Some(None)
        }
    }
}

impl<T: Component + 'static> WorldQuerySystemAccess for MaybeWrite<T> {
    fn system_access() -> AccessDescriptor {
        AccessDescriptor::new().write::<T>()
    }
    fn param_access(out: &mut crate::access::ParamAccess) {
        out.write_component::<T>();
    }
}

// ── Changed<T> ─────────────────────────────────────────────────

/// Filter: keeps the entities whose `T` was written after the reader's starting tick.
///
/// In a system the starting tick is the system's last run; outside the scheduler `world.query`
/// and `Query::new` start at the end of the last frame, and `Query::new_with_tick` at the tick
/// it is given. A write is a write through `Mut<T>` (whether or not the value
/// differs) or an `insert` of `T`; adding `T` counts as a change too. The entity must have `T`.
/// Decided row by row, so it does not go with dense iteration
/// ([`DenseQuery`](crate::dense::DenseQuery)).
pub struct Changed<T: Component>(std::marker::PhantomData<T>);

/// The per-archetype [`WorldQuery::State`] of [`Changed`]: the change ticks of `T`'s column and
/// the tick they are compared with.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct ChangedState {
    ticks: *const Tick,
    /// Block bounds of the column and how many of them are exact (as of the fetch).
    blocks: *const crate::archetype::TickAggregate,
    exact_blocks: usize,
    last_run: Tick,
}

unsafe impl Send for ChangedState {}
unsafe impl Sync for ChangedState {}

impl<T: Component> sealed::Sealed for Changed<T> {}
unsafe impl<T: Component> WorldQuery for Changed<T> {
    type Item<'w> = ();
    type State = ChangedState;
    type ReadOnly = Changed<T>;

    #[inline]
    fn component_count() -> usize {
        1
    }
    #[inline]
    fn is_filter() -> bool {
        true
    }
    #[inline(always)]
    fn has_row_filter() -> bool {
        true
    }

    fn fill_ids(world: &World, ids: &mut IdBuf) {
        ids.push(world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID));
    }

    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
        let id = world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID);
        key.push(id.0 as u64); // role REQUIRED = 0
    }

    fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool {
        !ids.is_empty() && arch.has_component(ids[0])
    }

    /// PE-C2: the column aggregate is an upper bound of the row ticks — if it
    /// is not newer than `last_run`, no row of this archetype passes.
    #[inline]
    fn skip_archetype(arch: &Archetype, ids: &[ComponentId], last_run: Tick) -> bool {
        match ids.first().and_then(|&id| arch.column_index(id)) {
            Some(col_idx) => !arch.columns[col_idx].max_change_tick().is_newer_than(last_run),
            None => false,
        }
    }

    unsafe fn fetch_state(
        arch: &Archetype,
        ids: &[ComponentId],
        last_run: Tick,
        _: Tick,
    ) -> Self::State {
        let col_idx = arch.column_index(ids[0]).unwrap_unchecked();
        let col = &arch.columns[col_idx];
        ChangedState {
            ticks: col.ticks_ptr(),
            blocks: col.blocks_ptr(),
            exact_blocks: col.exact_block_count(),
            last_run,
        }
    }

    /// The column's block bounds fold in the rows appended or moved since the last reader.
    #[inline]
    fn prepare_block_bounds(arch: &Archetype, ids: &[ComponentId]) {
        if let Some(col_idx) = ids.first().and_then(|&id| arch.column_index(id)) {
            arch.columns[col_idx].catch_up_blocks();
        }
    }

    /// A block bound not newer than `last_run` proves no row of the block changed since.
    #[inline(always)]
    unsafe fn block_may_pass(state: &Self::State, block: usize) -> bool {
        block >= state.exact_blocks || (*state.blocks.add(block)).get().is_newer_than(state.last_run)
    }

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
        let tick = *state.ticks.add(row);
        if tick.is_newer_than(state.last_run) {
            Some(())
        } else {
            None
        }
    }
}

impl<T: Component + 'static> WorldQuerySystemAccess for Changed<T> {
    fn system_access() -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
    fn param_access(out: &mut crate::access::ParamAccess) {
        // Reads `T`'s change ticks (a `Mut<T>` elsewhere writes them); only archetypes with `T`.
        out.read_component::<T>();
        out.require::<T>();
    }
}

// ── Added<T> ───────────────────────────────────────────────────

/// Filter "component `T` was ADDED to the entity after `last_run`" (parity
/// with Bevy `Added<T>`).
///
/// Added-tick semantics: set when the component APPEARS on the entity
/// (spawn / insert of a new one), survives an archetype move (insert/remove of
/// neighboring components), and is NOT updated by mutation (`Changed`) nor by an
/// `insert` over an existing component (replace = Changed, not Added — as in
/// Bevy). A per-row filter: like `Changed<T>`, it does not compile with dense
/// iteration ([`DenseQuery`](crate::dense::DenseQuery)).
pub struct Added<T: Component>(std::marker::PhantomData<T>);

/// The per-archetype [`WorldQuery::State`] of [`Added`]: the added ticks of `T`'s column and the
/// tick they are compared with.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct AddedState {
    added: *const Tick,
    blocks: *const crate::archetype::TickAggregate,
    exact_blocks: usize,
    last_run: Tick,
}

unsafe impl Send for AddedState {}
unsafe impl Sync for AddedState {}

impl<T: Component> sealed::Sealed for Added<T> {}
unsafe impl<T: Component> WorldQuery for Added<T> {
    type Item<'w> = ();
    type State = AddedState;
    type ReadOnly = Added<T>;

    #[inline]
    fn component_count() -> usize {
        1
    }
    #[inline]
    fn is_filter() -> bool {
        true
    }
    #[inline(always)]
    fn has_row_filter() -> bool {
        true
    }

    fn fill_ids(world: &World, ids: &mut IdBuf) {
        ids.push(world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID));
    }

    fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
        let id = world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID);
        key.push(id.0 as u64); // role REQUIRED = 0
    }

    fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool {
        !ids.is_empty() && arch.has_component(ids[0])
    }

    /// PE-C2: same skip as `Changed<T>`, against the added-tick aggregate.
    #[inline]
    fn skip_archetype(arch: &Archetype, ids: &[ComponentId], last_run: Tick) -> bool {
        match ids.first().and_then(|&id| arch.column_index(id)) {
            Some(col_idx) => !arch.columns[col_idx].max_added_tick().is_newer_than(last_run),
            None => false,
        }
    }

    unsafe fn fetch_state(
        arch: &Archetype,
        ids: &[ComponentId],
        last_run: Tick,
        _: Tick,
    ) -> Self::State {
        let col_idx = arch.column_index(ids[0]).unwrap_unchecked();
        let col = &arch.columns[col_idx];
        AddedState {
            added: col.added_ticks_ptr(),
            blocks: col.added_blocks_ptr(),
            exact_blocks: col.exact_added_block_count(),
            last_run,
        }
    }

    /// The column's block bounds fold in the rows appended or moved since the last reader (one
    /// catch-up serves `Changed<T>` and `Added<T>`: they share the watermark).
    #[inline]
    fn prepare_block_bounds(arch: &Archetype, ids: &[ComponentId]) {
        if let Some(col_idx) = ids.first().and_then(|&id| arch.column_index(id)) {
            arch.columns[col_idx].catch_up_blocks();
        }
    }

    /// A block bound not newer than `last_run` proves no row of the block was added since.
    #[inline(always)]
    unsafe fn block_may_pass(state: &Self::State, block: usize) -> bool {
        block >= state.exact_blocks || (*state.blocks.add(block)).get().is_newer_than(state.last_run)
    }

    #[inline(always)]
    unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
        let tick = *state.added.add(row);
        if tick.is_newer_than(state.last_run) {
            Some(())
        } else {
            None
        }
    }
}

impl<T: Component + 'static> WorldQuerySystemAccess for Added<T> {
    fn system_access() -> AccessDescriptor {
        AccessDescriptor::new().read::<T>()
    }
    fn param_access(out: &mut crate::access::ParamAccess) {
        // Reads `T`'s added ticks; only archetypes with `T`.
        out.read_component::<T>();
        out.require::<T>();
    }
}

// ── Or<> — disjunction of filters (W2-5) ───────────────────────

/// Bevy-level disjunction of filters: a row passes if AT LEAST ONE branch
/// passes. The main consumer is `Or<(Changed<A>, Changed<B>)>` instead of two
/// queries + a dedup-set (the pattern of the engine's extract systems).
///
/// ```ignore
/// Query::<(&A, &B, Or<(Changed<A>, Changed<B>)>)>::new(&world)
///     .for_each(|e, (a, b, _)| { /* A OR B changed */ });
/// ```
///
/// Semantics:
/// - an archetype matches if at least one branch matches;
/// - a branch with an unregistered component simply does not match
///   (the others still work);
/// - branches are filters (`With`/`Without`/`Changed`/a nested `Or`/conjunction
///   tuples of them); a branch's item is ignored, so data shapes (`Read` etc.)
///   inside `Or` are allowed but pointless;
/// - `Or` does not narrow the query's candidates (`fill_required_ids` is empty):
///   a row may pass via any branch.
pub struct Or<T>(std::marker::PhantomData<T>);

macro_rules! impl_or_query {
    ( $( ($F:ident, $idx:tt) ),+ ) => {
        impl< $($F: WorldQuery),+ > sealed::Sealed for Or<( $($F,)+ )> {}
        unsafe impl< $($F: WorldQuery),+ > WorldQuery for Or<( $($F,)+ )> {
            type Item<'w> = ();
            /// Per-arch state of a branch: `Some(state)` — the branch matches
            /// this archetype, `None` — the branch is dead (state is NOT fetched,
            /// otherwise UB on a missing column).
            type State = ( $(Option<$F::State>,)+ );
            type ReadOnly = Or<( $(<$F as WorldQuery>::ReadOnly,)+ )>;

            #[inline]
            fn component_count() -> usize { 0 $( + $F::component_count() )+ }
            #[inline]
            fn is_filter() -> bool { true }
            /// The disjunction is per-row if AT LEAST ONE branch is per-row: a
            /// row-filter branch (`Changed`/`Added`) may null out a row even in a
            /// matched archetype (when only it matched). Conservatively correct:
            /// at `false` every branch is infallible ⇒ `Or` is infallible.
            #[inline(always)]
            fn has_row_filter() -> bool { false $( || $F::has_row_filter() )+ }

            /// A branch with an unregistered component carries the INVALID
            /// sentinel (the `fill_ids` invariant) — a dead branch does not empty
            /// the query.
            fn fill_ids(world: &World, ids: &mut IdBuf) {
                $( $F::fill_ids(world, ids); )+
            }

            fn fill_positive_ids(world: &World, ids: &mut IdBuf) {
                Self::fill_ids(world, ids);
            }

            /// The disjunction does not narrow candidates: a row may pass via any
            /// branch, so NO component of Or is "required".
            fn fill_required_ids(_: &World, _: &mut IdBuf) {}

            fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
                key.push(KEY_OR_OPEN);
                $( $F::fill_cache_key(world, key); )+
                key.push(KEY_OR_CLOSE);
            }

            fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool {
                let mut offset = 0;
                $(
                    let n = $F::component_count();
                    let slice = if offset + n <= ids.len() { &ids[offset..offset + n] } else { &[] };
                    if $F::matches_archetype(arch, slice) { return true; }
                    #[allow(unused_assignments)] { offset += n; }
                )+
                false
            }

            /// PE-C2: a row passes `Or` via ANY branch, so the archetype may be
            /// skipped only when EVERY branch is ruled out — either it does not
            /// match the archetype at all, or its own skip proves no row passes.
            /// A matching non-tick branch (`With` etc.) never skips ⇒ `Or` does
            /// not skip. Conservatively correct.
            #[inline]
            fn skip_archetype(arch: &Archetype, ids: &[ComponentId], last_run: Tick) -> bool {
                let mut offset = 0;
                $(
                    let n = $F::component_count();
                    let slice = if offset + n <= ids.len() { &ids[offset..offset + n] } else { &[] };
                    if $F::matches_archetype(arch, slice) && !$F::skip_archetype(arch, slice, last_run) {
                        return false;
                    }
                    #[allow(unused_assignments)] { offset += n; }
                )+
                true
            }

            unsafe fn fetch_state(arch: &Archetype, ids: &[ComponentId], last_run: Tick, this_run: Tick) -> Self::State {
                let mut offset = 0;
                ($(
                    {
                        let n = $F::component_count();
                        let slice = if offset + n <= ids.len() { &ids[offset..offset + n] } else { &[] };
                        let s = if $F::matches_archetype(arch, slice) {
                            Some($F::fetch_state(arch, slice, last_run, this_run))
                        } else {
                            None
                        };
                        #[allow(unused_assignments)] { offset += n; }
                        s
                    },
                )+)
            }

            #[inline(always)]
            fn flush_scoped(state: &mut Self::State) {
                $( if let Some(s) = state.$idx.as_mut() { $F::flush_scoped(s); } )+
            }

            fn prepare_block_bounds(arch: &Archetype, ids: &[ComponentId]) {
                let mut offset = 0;
                $(
                    let n = $F::component_count();
                    let slice = if offset + n <= ids.len() { &ids[offset..offset + n] } else { &[] };
                    if $F::matches_archetype(arch, slice) { $F::prepare_block_bounds(arch, slice); }
                    #[allow(unused_assignments)] { offset += n; }
                )+
            }

            /// A row passes `Or` via any matching branch, so a block may be skipped only when
            /// every matching branch rules it out; a dead branch rules out everything.
            #[inline(always)]
            unsafe fn block_may_pass(state: &Self::State, block: usize) -> bool {
                $(
                    if let Some(s) = state.$idx.as_ref() {
                        if $F::block_may_pass(s, block) { return true; }
                    }
                )+
                false
            }

            #[inline(always)]
            fn set_scope(state: &mut Self::State, lo: usize, hi: usize) {
                $( if let Some(s) = state.$idx.as_mut() { $F::set_scope(s, lo, hi); } )+
            }

            #[inline(always)]
            unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
                $(
                    if let Some(s) = state.$idx.as_mut() {
                        if $F::fetch_item::<SCOPED>(s, row).is_some() {
                            return Some(());
                        }
                    }
                )+
                None
            }
        }

        impl< $($F: WorldQuery + WorldQuerySystemAccess + 'static),+ >
            WorldQuerySystemAccess for Or<( $($F,)+ )>
        {
            fn system_access() -> AccessDescriptor {
                AccessDescriptor::new()
                    $( .merge(&$F::system_access()) )+
            }
            fn param_access(out: &mut crate::access::ParamAccess) {
                // An entity matches at least one branch: every branch's borrows count, and a
                // bound holds only if every branch has it.
                let mut with: Option<Vec<std::any::TypeId>> = None;
                let mut without: Option<Vec<std::any::TypeId>> = None;
                $(
                    let mut branch = crate::access::ParamAccess::default();
                    $F::param_access(&mut branch);
                    for &(t, name) in &branch.components_read {
                        out.read_component_id(t, name);
                    }
                    for &(t, name) in &branch.components_written {
                        out.write_component_id(t, name);
                    }
                    with = Some(match with {
                        None => branch.with.clone(),
                        Some(w) => w.into_iter().filter(|t| branch.with.contains(t)).collect(),
                    });
                    without = Some(match without {
                        None => branch.without.clone(),
                        Some(w) => w.into_iter().filter(|t| branch.without.contains(t)).collect(),
                    });
                )+
                for t in with.unwrap_or_default() {
                    out.require_id(t);
                }
                for t in without.unwrap_or_default() {
                    out.exclude_id(t);
                }
            }
        }

        // SAFETY: `Or` yields `()`; it is read-only iff every branch is
        // read-only (branch states are still fetched, so a write branch
        // would create transient mutable state).
        unsafe impl< $($F: ReadOnlyWorldQuery),+ > ReadOnlyWorldQuery for Or<( $($F,)+ )> {}
    };
}

impl_or_query!((A, 0));
impl_or_query!((A, 0), (B, 1));
impl_or_query!((A, 0), (B, 1), (C, 2));
impl_or_query!((A, 0), (B, 1), (C, 2), (D, 3));
impl_or_query!((A, 0), (B, 1), (C, 2), (D, 3), (E, 4));
impl_or_query!((A, 0), (B, 1), (C, 2), (D, 3), (E, 4), (F, 5));
impl_or_query!((A, 0), (B, 1), (C, 2), (D, 3), (E, 4), (F, 5), (G, 6));
impl_or_query!(
    (A, 0),
    (B, 1),
    (C, 2),
    (D, 3),
    (E, 4),
    (F, 5),
    (G, 6),
    (H, 7)
);

// ── Tuple impls ────────────────────────────────────────────────

macro_rules! impl_world_query_tuple {
    ( $( ($Q:ident, $idx:tt) ),+ ) => {
        impl< $($Q: WorldQuery),+ > sealed::Sealed for ( $($Q,)+ ) {}
        unsafe impl< $($Q: WorldQuery),+ > WorldQuery for ( $($Q,)+ ) {
            type Item<'w> = ( $($Q::Item<'w>,)+ );
            type State    = ( $($Q::State,)+ );
            type ReadOnly = ( $(<$Q as WorldQuery>::ReadOnly,)+ );

            #[inline]
            fn component_count() -> usize { 0 $( + $Q::component_count() )+ }
            /// A tuple is per-row if AT LEAST ONE element is per-row: the tuple's
            /// `fetch_item` returns `None` as soon as any element yields `None`.
            #[inline(always)]
            fn has_row_filter() -> bool { false $( || $Q::has_row_filter() )+ }

            fn fill_ids(world: &World, ids: &mut IdBuf) {
                $( $Q::fill_ids(world, ids); )+
            }

            fn fill_positive_ids(world: &World, ids: &mut IdBuf) {
                $( $Q::fill_positive_ids(world, ids); )+
            }

            fn fill_required_ids(world: &World, ids: &mut IdBuf) {
                $( $Q::fill_required_ids(world, ids); )+
            }

            fn fill_cache_key(world: &World, key: &mut smallvec::SmallVec<[u64; 8]>) {
                $( $Q::fill_cache_key(world, key); )+
            }

            fn fill_data_access(world: &World, out: &mut smallvec::SmallVec<[(ComponentId, bool); 8]>) {
                $( $Q::fill_data_access(world, out); )+
            }

            fn matches_archetype(arch: &Archetype, ids: &[ComponentId]) -> bool {
                let mut offset = 0;
                $(
                    let n = $Q::component_count();
                    let slice = if offset + n <= ids.len() { &ids[offset..offset + n] } else { &[] };
                    if !$Q::matches_archetype(arch, slice) { return false; }
                    #[allow(unused_assignments)] { offset += n; }
                )+
                true
            }

            /// PE-C2: elements are conjunctive — if ANY element proves no row
            /// can pass, the whole tuple passes nowhere in this archetype.
            #[inline]
            fn skip_archetype(arch: &Archetype, ids: &[ComponentId], last_run: Tick) -> bool {
                let mut offset = 0;
                $(
                    let n = $Q::component_count();
                    let slice = if offset + n <= ids.len() { &ids[offset..offset + n] } else { &[] };
                    if $Q::skip_archetype(arch, slice, last_run) { return true; }
                    #[allow(unused_assignments)] { offset += n; }
                )+
                false
            }

            unsafe fn fetch_state(arch: &Archetype, ids: &[ComponentId], last_run: Tick, this_run: Tick) -> Self::State {
                let mut offset = 0;
                ($(
                    {
                        let n = $Q::component_count();
                        let slice = if offset + n <= ids.len() { &ids[offset..offset + n] } else { &[] };
                        let s = $Q::fetch_state(arch, slice, last_run, this_run);
                        #[allow(unused_assignments)] { offset += n; }
                        s
                    },
                )+)
            }


            #[inline(always)]
            fn flush_scoped(state: &mut Self::State) {
                $( $Q::flush_scoped(&mut state.$idx); )+
            }

            fn prepare_block_bounds(arch: &Archetype, ids: &[ComponentId]) {
                let mut offset = 0;
                $(
                    let n = $Q::component_count();
                    let slice = if offset + n <= ids.len() { &ids[offset..offset + n] } else { &[] };
                    $Q::prepare_block_bounds(arch, slice);
                    #[allow(unused_assignments)] { offset += n; }
                )+
            }

            /// Elements are conjunctive: a block passes only where every element may pass.
            #[inline(always)]
            unsafe fn block_may_pass(state: &Self::State, block: usize) -> bool {
                true $( && $Q::block_may_pass(&state.$idx, block) )+
            }

            #[inline(always)]
            fn set_scope(state: &mut Self::State, lo: usize, hi: usize) {
                $( $Q::set_scope(&mut state.$idx, lo, hi); )+
            }

            #[inline(always)]
            unsafe fn fetch_item<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Option<Self::Item<'w>> {
                Some(( $( {
                    let item = $Q::fetch_item::<SCOPED>(&mut state.$idx, row);
                    if item.is_none() { return None; }
                    item.unwrap_unchecked()
                }, )+ ))
            }

            /// Dense fetch without Option: every element is infallible (call only
            /// when `has_row_filter() == false`), so build the tuple directly via
            /// the elements' `fetch_item_unchecked` — not a single per-element
            /// Option check.
            #[inline(always)]
            unsafe fn fetch_item_unchecked<'w, const SCOPED: bool>(state: &mut Self::State, row: usize) -> Self::Item<'w> {
                ( $( $Q::fetch_item_unchecked::<SCOPED>(&mut state.$idx, row), )+ )
            }
        }

        // WorldQuerySystemAccess for tuples
        impl< $($Q: WorldQuery + WorldQuerySystemAccess + 'static),+ >
            WorldQuerySystemAccess for ( $($Q,)+ )
        {
            fn system_access() -> AccessDescriptor {
                AccessDescriptor::new()
                    $( .merge(&$Q::system_access()) )+
            }
            fn param_access(out: &mut crate::access::ParamAccess) {
                $( $Q::param_access(out); )+
            }
        }

        // SAFETY: a tuple is read-only iff every element is read-only.
        unsafe impl< $($Q: ReadOnlyWorldQuery),+ > ReadOnlyWorldQuery for ( $($Q,)+ ) {}
    };
}

// ── () — empty query (for AutoSystem without component access) ─

impl sealed::Sealed for () {}
unsafe impl WorldQuery for () {
    type Item<'w> = ();
    type State = ();
    type ReadOnly = ();

    fn component_count() -> usize {
        0
    }

    fn fill_ids(_world: &World, _ids: &mut IdBuf) {}

    fn fill_cache_key(_world: &World, _key: &mut smallvec::SmallVec<[u64; 8]>) {}

    fn matches_archetype(_arch: &Archetype, _ids: &[ComponentId]) -> bool {
        true
    }

    unsafe fn fetch_state(
        _arch: &Archetype,
        _ids: &[ComponentId],
        _last_run: Tick,
        _this_run: Tick,
    ) -> Self::State {
    }

    unsafe fn fetch_item<'w, const SCOPED: bool>(_state: &mut Self::State, _row: usize) -> Option<Self::Item<'w>> {
        Some(())
    }
}

impl WorldQuerySystemAccess for () {
    fn system_access() -> AccessDescriptor {
        AccessDescriptor::new()
    }
}

impl_world_query_tuple!((A, 0));
impl_world_query_tuple!((A, 0), (B, 1));
impl_world_query_tuple!((A, 0), (B, 1), (C, 2));
impl_world_query_tuple!((A, 0), (B, 1), (C, 2), (D, 3));
impl_world_query_tuple!((A, 0), (B, 1), (C, 2), (D, 3), (E, 4));
impl_world_query_tuple!((A, 0), (B, 1), (C, 2), (D, 3), (E, 4), (F, 5));
impl_world_query_tuple!((A, 0), (B, 1), (C, 2), (D, 3), (E, 4), (F, 5), (G, 6));
impl_world_query_tuple!(
    (A, 0),
    (B, 1),
    (C, 2),
    (D, 3),
    (E, 4),
    (F, 5),
    (G, 6),
    (H, 7)
);

// ── ArchetypeFilter (D2-2) ─────────────────────────────────────

/// Marker "the filter is entirely archetype-level" — it does not look at rows.
/// Implemented for `()`, `With<T>`, `Without<T>` and their tuples. Required by
/// dense iteration (`for_each_chunk`): per-row filters (`Changed`/`Added`/`Or`
/// with them) are incompatible with slice-based yielding.
pub trait ArchetypeFilter: WorldQuery {}

impl ArchetypeFilter for () {}
impl<T: Component> ArchetypeFilter for With<T> {}
impl<T: Component> ArchetypeFilter for Without<T> {}

macro_rules! impl_archetype_filter_tuple {
    ( $($F:ident),+ ) => {
        impl< $($F: ArchetypeFilter),+ > ArchetypeFilter for ( $($F,)+ ) {}
    };
}
impl_archetype_filter_tuple!(A);
impl_archetype_filter_tuple!(A, B);
impl_archetype_filter_tuple!(A, B, C);
impl_archetype_filter_tuple!(A, B, C, D);
impl_archetype_filter_tuple!(A, B, C, D, E);
impl_archetype_filter_tuple!(A, B, C, D, E, F);
impl_archetype_filter_tuple!(A, B, C, D, E, F, G);
impl_archetype_filter_tuple!(A, B, C, D, E, F, G, H);

// ── Query<'w, 's, D, F = ()> — the single view (C6) ────────────
//
// One query type over a lazy per-archetype fetch machine: collapses the former
// `Query` (inline-owned), `CachedQuery` (Arc-cache) and the view half of
// `QueryState` (borrowed) into ONE type. The matched-archetype list comes from
// [`StateSrc`] ({Owned | Shared | Borrowed}); component data always lives in the
// archetype columns (their own allocations), so a single method set serves all
// three sources. The public signature carries TWO lifetime parameters (`'w` —
// the world borrow, `'s` — the state borrow), like Bevy `Query<'w, 's>`: today
// they coincide on every construction path, but they are split up front so the
// signature is stable before crates.io publication and forward-compatible with a
// future borrowed-`QueryState` fast path (`'s` outliving `'w`) without a major
// version bump.
//
// Read/write split (S1): the `&self` accessors (`iter`/`for_each`/`par_*`/
// `*_chunk`/`get`/`single`) require a read-only projection of the shape
// ([`ReadOnlyWorldQuery`]) — otherwise two scoped threads sharing `&q` (the type
// is `Sync`) could each obtain `&mut` to the same row (a data race from safe
// code). Write shapes go through the `&mut self` `*_mut` variants: the exclusive
// borrow proves the query is not shared.

/// Source of the matched-archetype list for [`Query`]:
/// - `Owned` — computed in place (ad-hoc `Query::new`), inline up to 8, no heap;
/// - `Shared` — from the global `QueryCache` (`World::query`), a shared `Arc`;
/// - `Borrowed` — borrowed from [`QueryState`]/`SubWorld` (per-system, zero-copy).
enum StateSrc<'s> {
    Owned(smallvec::SmallVec<[usize; 8]>),
    Shared(std::sync::Arc<[usize]>),
    Borrowed(&'s [usize]),
}

impl<'s> StateSrc<'s> {
    #[inline]
    fn as_slice(&self) -> &[usize] {
        match self {
            StateSrc::Owned(v) => v,
            StateSrc::Shared(a) => a,
            StateSrc::Borrowed(s) => s,
        }
    }
}

/// Source of the component ids of a [`Query`]: computed for an ad-hoc query, borrowed from the
/// [`QueryState`] that already holds them.
///
/// Borrowed rather than copied because a copy is not free even at one id: the copy is written
/// id by id into a buffer, the buffer travels inside the returned `Query` as wide moves, and the
/// first archetype of the iteration reads `ids[0]` back at once. A narrow load of what a wide
/// move just wrote, which was itself read from narrow writes, waits for those writes to retire.
/// Measured on `frag_profile`: building the query 7.8 -> 3.2 ns (bevy 3.0), a one-row read
/// 16.8 -> 4.2 ns (bevy 4.6) - the copy cost more than the whole iteration of that archetype.
enum IdSrc<'s> {
    Owned(IdBuf),
    Borrowed(&'s [ComponentId]),
}

impl<'s> IdSrc<'s> {
    #[inline(always)]
    fn as_slice(&self) -> &[ComponentId] {
        match self {
            IdSrc::Owned(v) => v,
            IdSrc::Borrowed(s) => s,
        }
    }
}

/// C2: reject a query shape that borrows the same component's data mutably
/// more than once (`(&mut T, &mut T)`) or both mutably and immutably
/// (`(&T, &mut T)`, `(&T, &mut T)`). Such a shape would hand out
/// aliasing references to one row on every iteration — undefined behavior
/// reachable from entirely safe code. Mirrors Bevy, which panics on the same
/// shapes. Runs once at construction over the (typically ≤ 8) declared
/// accesses, so the cost is negligible. Shared by every query construction path.
pub(crate) fn assert_no_self_alias<S: WorldQuery>(world: &World) {
    let mut access: smallvec::SmallVec<[(ComponentId, bool); 8]> = smallvec::SmallVec::new();
    S::fill_data_access(world, &mut access);
    for i in 0..access.len() {
        let (id_i, excl_i) = access[i];
        // Unregistered components collapse to INVALID and match no archetype,
        // so a duplicate INVALID can never actually alias — skip it.
        if id_i == ComponentId::INVALID {
            continue;
        }
        for &(id_j, excl_j) in &access[i + 1..] {
            if id_j == id_i && (excl_i || excl_j) {
                let name = world
                    .registry
                    .get_info(id_i)
                    .map(|info| info.name)
                    .unwrap_or("<component>");
                panic!(
                    "Query aliases component `{name}`: it is accessed mutably more than \
                     once (or both mutably and immutably) within a single query \
                     (e.g. `Query<(&mut {name}, &mut {name})>` or `(Read, Write)` of the \
                     same component). This would create aliasing references to one row. \
                     Access each component at most once per query, or split into separate \
                     queries."
                );
            }
        }
    }
}

/// A component query. The second parameter is the FILTER (Bevy form):
/// `Query<(&A, &mut B), (With<C>, Changed<A>)>` — data and filtering are split,
/// the filter's item is not yielded. `F` defaults to `()`; the single-tuple form
/// stays valid too (`Query<(&A, With<C>)>` is equivalent).
///
/// The shape `(D, F)` runs in a single pass: `matches_archetype` is the AND of
/// both, and the filter's `fetch_item` is dropped on output (leaving `D::Item`).
pub struct Query<'w, 's, D: WorldQuery, F: WorldQuery = ()> {
    world: &'w World,
    arch: StateSrc<'s>,
    /// Component ids of the shape `(D, F)` in `fill_ids` order: inline up to 8 for an ad-hoc
    /// query, borrowed from its [`QueryState`] otherwise (see [`IdSrc`]).
    ids: IdSrc<'s>,
    last_run: Tick,
    /// Row restrictions (SubWorld row-level splits): `(arch_idx, start, end)`.
    row_ranges: &'s [(usize, usize, usize)],
    /// `true` if every index in `arch` has ALREADY passed `matches_archetype`
    /// (`Owned`/`Shared`/`QueryState`: the list is an exact match). `from_sub_world`
    /// sets `false`: the scheduler's indices are a superset, so filter while
    /// iterating.
    match_verified: bool,
    _phantom: std::marker::PhantomData<fn() -> (D, F)>,
}

impl<'w, 's, D: WorldQuery, F: WorldQuery> Query<'w, 's, D, F> {
    // ── Constructors (ad-hoc owned; see also World::query / QueryState) ──

    /// Read-only ad-hoc query over a shared world borrow.
    ///
    /// Write shapes (`&mut T`, `&mut T`, `MaybeWrite<T>`) do not satisfy
    /// [`ReadOnlyWorldQuery`]: construct those with [`Query::new_mut`] (the
    /// exclusive borrow proves no aliasing), or receive the query from the
    /// scheduler as a system parameter — cross-system exclusivity is validated
    /// there from the declared access.
    ///
    /// `Changed<T>`/`Added<T>` compare against the world's window,
    /// [`World::last_run_tick`] (in an exclusive system: what changed since it last ran); an
    /// explicit base - [`Query::new_with_tick`].
    pub fn new(world: &'w World) -> Self
    where
        D: ReadOnlyWorldQuery,
        F: ReadOnlyWorldQuery,
    {
        Self::build_owned(world, world.last_run_tick())
    }

    /// [`Query::new`] with an explicit change-detection base tick.
    pub fn new_with_tick(world: &'w World, last_run: Tick) -> Self
    where
        D: ReadOnlyWorldQuery,
        F: ReadOnlyWorldQuery,
    {
        Self::build_owned(world, last_run)
    }

    /// Any-shape query (including writes) over an exclusive world borrow.
    /// The `&mut World` receiver proves no other world view is live, so the
    /// yielded `Mut<T>` items cannot alias anything.
    /// Change filters compare against the world's window, as in [`Query::new`].
    pub fn new_mut(world: &'w mut World) -> Self {
        let last_run = world.last_run_tick();
        Self::build_owned(world, last_run)
    }

    /// [`Query::new_mut`] with an explicit change-detection base tick.
    pub fn new_mut_with_tick(world: &'w mut World, last_run: Tick) -> Self {
        Self::build_owned(world, last_run)
    }

    /// Any-shape query through the unsafe world escape.
    ///
    /// # Safety
    /// For the lifetime of the query the declared component access must not alias
    /// any other live access to the same world: components this shape writes are
    /// accessed by no other view, components it reads — by no mutable view. The
    /// scheduler upholds this for systems by validating the declared accesses of
    /// everything that runs concurrently.
    ///
    /// Change filters compare against the world's window, as in [`Query::new`].
    pub unsafe fn new_unchecked(world: UnsafeWorldCell<'w>) -> Self {
        let world = world.world();
        Self::build_owned(world, world.last_run_tick())
    }

    /// [`Query::new_unchecked`] with an explicit change-detection base tick.
    ///
    /// # Safety
    /// Same contract as [`Query::new_unchecked`].
    pub unsafe fn new_unchecked_with_tick(world: UnsafeWorldCell<'w>, last_run: Tick) -> Self {
        Self::build_owned(world.world(), last_run)
    }

    /// C2: see [`assert_no_self_alias`] — checks the whole `(D, F)` shape.
    #[inline]
    fn assert_no_self_alias(world: &World) {
        assert_no_self_alias::<(D, F)>(world);
    }

    /// Shared inline path (ad-hoc `Query::new*`): computes matching archetypes in
    /// place, without the global cache (no lock, no shared state — suitable for a
    /// read-only `&World`). Candidates are narrowed through `component_arch_index`
    /// only on a large world (a linear scan is cheaper on a small one).
    fn build_owned(world: &'w World, last_run: Tick) -> Self {
        Self::assert_no_self_alias(world);
        let mut ids = IdBuf::new();
        <(D, F)>::fill_ids(world, &mut ids);
        debug_assert_eq!(
            ids.len(),
            <(D, F)>::component_count(),
            "fill_ids invariant violated"
        );

        // Without semantics live entirely in matches_archetype (Without checks the
        // absence itself), so no separate exclude mask is needed (CR-M4).
        let arch_filter = |arch_idx: usize| -> bool {
            let arch = &world.archetypes[arch_idx];
            !arch.is_empty() && <(D, F)>::matches_archetype(arch, &ids)
        };

        // Linear-scan threshold: on a small world scanning every archetype is
        // cheaper than a component_arch_index hash-lookup per component.
        const LINEAR_SCAN_MAX_ARCHETYPES: usize = 128;

        let indices: smallvec::SmallVec<[usize; 8]> = {
            let mut required_ids = IdBuf::new();
            if world.archetypes.len() > LINEAR_SCAN_MAX_ARCHETYPES {
                <(D, F)>::fill_required_ids(world, &mut required_ids);
            }

            if required_ids.is_empty() {
                // Linear scan: the world is small OR the query has no required
                // components (Without-only / Maybe-only / empty).
                (0..world.archetypes.len())
                    .filter(|&arch_idx| arch_filter(arch_idx))
                    .collect()
            } else {
                // Candidates = archetypes of the rarest required component.
                let mut candidates: &[crate::archetype::ArchetypeId] = &[];
                let mut best = usize::MAX;
                for id in &required_ids {
                    let list = world
                        .component_arch_index
                        .get(id)
                        .map(|v| v.as_slice())
                        .unwrap_or(&[]);
                    if list.len() < best {
                        best = list.len();
                        candidates = list;
                    }
                }
                candidates
                    .iter()
                    .map(|id| id.0 as usize)
                    .filter(|&arch_idx| arch_filter(arch_idx))
                    .collect()
            }
        };

        Self {
            world,
            arch: StateSrc::Owned(indices),
            ids: IdSrc::Owned(ids),
            last_run,
            row_ranges: &[],
            match_verified: true,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Cached path (`World::query`/`query_mut`): the archetype list comes from the
    /// incremental global [`QueryCache`] (a shared `Arc`). Single registry pass —
    /// the cache key carries both the ids and the shape roles.
    pub(crate) fn from_world_cached(world: &'w World, last_run: Tick) -> Self {
        Self::assert_no_self_alias(world);
        let mut key: smallvec::SmallVec<[u64; 8]> = smallvec::SmallVec::new();
        <(D, F)>::fill_cache_key(world, &mut key);
        let ids: smallvec::SmallVec<[ComponentId; 8]> = key
            .iter()
            .filter(|&&e| e & KEY_MARKER_BIT == 0)
            .map(|&e| ComponentId(e as u32))
            .collect();
        debug_assert_eq!(
            ids.len(),
            <(D, F)>::component_count(),
            "fill_cache_key invariant violated"
        );

        let arch_indices = world
            .query_cache
            .get_or_compute(&key, &world.archetypes, |arch| {
                <(D, F)>::matches_archetype(arch, &ids)
            });

        Self {
            world,
            arch: StateSrc::Shared(arch_indices),
            ids: IdSrc::Owned(ids),
            last_run,
            row_ranges: &[],
            match_verified: true, // get_or_compute filtered by matches_archetype
            _phantom: std::marker::PhantomData,
        }
    }

    /// Query over the archetypes/rows of a SubWorld (the scheduler's transport).
    ///
    /// Zero-alloc: the archetype indices are BORROWED from the SubWorld
    /// (precomputed per system by the scheduler). The indices are a superset;
    /// filtering by `matches_archetype` happens while iterating
    /// (`match_verified == false`).
    ///
    /// # Safety
    /// The `SubWorld` must have been vended by the scheduler for a system whose
    /// declared access covers this query's shape, and no conflicting access may
    /// run concurrently (row ranges keep same-system splits disjoint).
    pub unsafe fn from_sub_world(sub: &'s SubWorld<'w>, last_run: Tick) -> Self {
        Self::assert_no_self_alias(sub.world());
        let mut ids = IdBuf::new();
        <(D, F)>::fill_ids(sub.world(), &mut ids);
        Self {
            world: sub.world(),
            arch: StateSrc::Borrowed(sub.archetype_indices()),
            ids: IdSrc::Owned(ids),
            last_run,
            row_ranges: sub.row_ranges(),
            match_verified: false, // scheduler indices are a superset
            _phantom: std::marker::PhantomData,
        }
    }

    /// Internal constructor for [`QueryState`]: borrows the state's ready-made
    /// indices and ids — zero allocations, zero locks.
    pub(crate) fn from_state_parts(
        world: &'w World,
        arch_indices: &'s [usize],
        ids: &'s [ComponentId],
        last_run: Tick,
    ) -> Self {
        Self {
            world,
            arch: StateSrc::Borrowed(arch_indices),
            ids: IdSrc::Borrowed(ids),
            last_run,
            row_ranges: &[],
            match_verified: true, // QueryState.update filtered by matches_archetype
            _phantom: std::marker::PhantomData,
        }
    }

    #[inline]
    fn row_range(&self, arch_idx: usize) -> (usize, usize) {
        self.row_ranges
            .iter()
            .find_map(|&(a, s, e)| if a == arch_idx { Some((s, e)) } else { None })
            .unwrap_or((0, usize::MAX))
    }

    // ── Iteration ─────────────────────────────────────────────────

    /// Lazy iterator (no read-only bound) over the matched archetypes, tied to the
    /// `&self` borrow. Private: the public [`iter`](Self::iter) (`&self`, read-only
    /// bound) / [`iter_mut`](Self::iter_mut) (`&mut self`, exclusive) add the
    /// aliasing discipline. Internal counters (`len`/`is_empty`) go through here.
    #[inline]
    fn iter_raw(&self) -> QueryIter<'_, D, F> {
        QueryIter {
            world: self.world,
            arch_indices: self.arch.as_slice(),
            ids: self.ids.as_slice(),
            last_run: self.last_run,
            row_ranges: self.row_ranges,
            match_verified: self.match_verified,
            arch_pos: 0,
            row: 0,
            row_end: 0,
            state: None,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Read-only iterator over the query items (entity — via the shape
    /// `Query<(Entity, …)>`, as in Bevy).
    ///
    /// Requires a read-only shape: a shared `&self` iterator over a write shape
    /// would hand out `Mut<T>`, and because a query is `Sync` two scoped threads
    /// sharing `&q` could each obtain `&mut` to the same row — a data race from
    /// safe code (S1). Write shapes iterate via [`iter_mut`](Self::iter_mut)
    /// (`&mut self` proves the query is not shared).
    #[inline]
    pub fn iter(&self) -> QueryIter<'_, D, F>
    where
        D: ReadOnlyWorldQuery,
        F: ReadOnlyWorldQuery,
    {
        self.iter_raw()
    }

    /// Iterator yielding `Mut<T>` for write shapes. `&mut self` proves the query
    /// is not shared, so the yielded mutable items cannot alias across threads.
    #[inline]
    pub fn iter_mut(&mut self) -> QueryIter<'_, D, F> {
        self.iter_raw()
    }

    #[inline]
    fn get_impl(&self, entity: Entity) -> Option<D::Item<'_>> {
        let loc = self.world.entities.get_location(entity)?;
        let arch_idx = loc.archetype_id.as_usize();
        if !self.arch.as_slice().contains(&arch_idx) {
            return None;
        }
        let arch = &self.world.archetypes[arch_idx];
        if !self.match_verified && !<(D, F)>::matches_archetype(arch, self.ids.as_slice()) {
            return None;
        }
        let row = loc.row as usize;
        let (r_start, r_end) = self.row_range(arch_idx);
        if row < r_start || row >= r_end.min(arch.len()) {
            return None;
        }
        let mut state =
            unsafe { <(D, F)>::fetch_state(arch, self.ids.as_slice(), self.last_run, self.world.current_tick()) };
        unsafe { <(D, F)>::fetch_item::<false>(&mut state, row) }.map(|(item, _)| item)
    }

    /// Item of a specific entity, if it matches the query (Bevy parity
    /// `Query::get`). Read-only shapes: item on `&self`. Write shapes —
    /// [`get_mut`](Self::get_mut): calling `q.get(e)` twice on a write shape would
    /// yield TWO `Mut<T>` to the same row (aliasing from safe code, S1).
    #[inline]
    pub fn get(&self, entity: Entity) -> Option<D::Item<'_>>
    where
        D: ReadOnlyWorldQuery,
    {
        self.get_impl(entity)
    }

    /// Item of a specific entity for mutable shapes. `&mut self` proves
    /// exclusivity — there cannot be a second live item on the same row.
    #[inline]
    pub fn get_mut(&mut self, entity: Entity) -> Option<D::Item<'_>> {
        self.get_impl(entity)
    }

    #[inline]
    fn single_impl(&self) -> Result<D::Item<'_>, QuerySingleError> {
        let mut it = self.iter_raw();
        let first = it.next().ok_or(QuerySingleError::NoEntities)?;
        if it.next().is_some() {
            return Err(QuerySingleError::MultipleEntities);
        }
        Ok(first)
    }

    /// Exactly one matching entity (Bevy parity). `Err(QuerySingleError)` on zero
    /// or several. Yields `D::Item`; if you need the entity, include it in the
    /// query: `Query<(Entity, &Hp)>`. Read-only shape (`&self`); write —
    /// [`single_mut`](Self::single_mut).
    #[inline]
    pub fn single(&self) -> Result<D::Item<'_>, QuerySingleError>
    where
        D: ReadOnlyWorldQuery,
    {
        self.single_impl()
    }

    /// [`single`](Self::single) for mutable shapes (`&mut self` is exclusive — no
    /// second `Mut` to the same row).
    #[inline]
    pub fn single_mut(&mut self) -> Result<D::Item<'_>, QuerySingleError> {
        self.single_impl()
    }

    /// Consuming form of [`single`](Self::single): the item lives for `'w` (the
    /// world borrow), not the `&self` borrow — needed by the `Single<D>` system
    /// parameter, which stores the extracted item in a field that outlives the
    /// local query.
    pub fn single_inner(self) -> Result<(Entity, D::Item<'w>), QuerySingleError> {
        let ids = self.ids.as_slice();
        let this_run = self.world.current_tick();
        let mut found: Option<(Entity, D::Item<'w>)> = None;
        for &arch_idx in self.arch.as_slice() {
            let arch = &self.world.archetypes[arch_idx];
            if arch.is_empty() || (!self.match_verified && !<(D, F)>::matches_archetype(arch, ids)) {
                continue;
            }
            // PE-C2: the tick aggregates prove no row can pass — skip wholesale.
            if <(D, F)>::has_row_filter() && <(D, F)>::skip_archetype(arch, ids, self.last_run) {
                continue;
            }
            let (row_start, row_end) = self.row_range(arch_idx);
            let end = row_end.min(arch.len());
            if end <= row_start {
                continue;
            }
            // SAFETY: the state holds column pointers valid for the whole world
            // borrow 'w; `self` is consumed, so no further access through this
            // Query is possible (the same aliasing discipline as iter()).
            let mut state = unsafe { <(D, F)>::fetch_state(arch, ids, self.last_run, this_run) };
            let entities = &arch.entities[row_start..end];
            for (offset, &entity) in entities.iter().enumerate() {
                let row = row_start + offset;
                if let Some((item, _)) = unsafe { <(D, F)>::fetch_item::<false>(&mut state, row) } {
                    if found.is_some() {
                        return Err(QuerySingleError::MultipleEntities);
                    }
                    found = Some((entity, item));
                }
            }
        }
        found.ok_or(QuerySingleError::NoEntities)
    }

    #[inline]
    fn for_each_raw<Func: FnMut(Entity, D::Item<'_>)>(&self, mut f: Func) {
        let ids = self.ids.as_slice();
        debug_assert_eq!(ids.len(), <(D, F)>::component_count(), "fill_ids invariant violated");
        let this_run = self.world.current_tick();
        for &arch_idx in self.arch.as_slice() {
            let arch = &self.world.archetypes[arch_idx];
            if arch.is_empty() {
                continue;
            }
            if !self.match_verified && !<(D, F)>::matches_archetype(arch, ids) {
                continue;
            }
            // PE-C2: the tick aggregates prove no row can pass — skip wholesale.
            if <(D, F)>::has_row_filter() && <(D, F)>::skip_archetype(arch, ids, self.last_run) {
                continue;
            }
            if <(D, F)>::has_row_filter() {
                <(D, F)>::prepare_block_bounds(arch, ids);
            }
            // SCOPED: the closure takes `D::Item<'_>` (late-bound), so no item
            // outlives its call — the PE-C2 aggregate is raised once, by the
            // guard's destructor, instead of on every row.
            let mut guard = unsafe {
                ScopedState::<(D, F)>::new(<(D, F)>::fetch_state(arch, ids, self.last_run, this_run))
            };
            let state = &mut guard.state;
            let (row_start, row_end) = self.row_range(arch_idx);
            let end = row_end.min(arch.len());
            // The guard settles only the rows this driver hands out (none, if the range is empty).
            <(D, F)>::set_scope(state, row_start, end.max(row_start));
            let len = end.saturating_sub(row_start);
            if len == 0 {
                continue;
            }
            let entities = &arch.entities[row_start..end];
            if <(D, F)>::has_row_filter() {
                // Row-level filter: load the entity LAZILY — only for passing rows — and skip
                // the blocks whose tick bounds rule every row out.
                unsafe {
                    for_each_passing_row::<(D, F)>(state, row_start, end, |row, (item, _)| {
                        f(entities[row - row_start], item)
                    })
                };
            } else {
                // Archetype-level shape: dense loop without the Option branch (§3.1A).
                //
                // The entity comes from iterating the slice, not from indexing it. An index the
                // compiler cannot prove in bounds is a panic edge inside the row loop, and a panic
                // edge makes the unwind path of the `ScopedState` guard live: the state has to sit
                // in memory for it, written on every archetype. Measured on `frag_profile`: 26 x 20
                // rows 194 -> 170 ns, with the tick advanced 215 -> 195 ns - what removing the
                // guard outright saved, while the guard keeps its settle on unwind.
                for (offset, &entity) in entities.iter().enumerate() {
                    let (item, _) =
                        unsafe { <(D, F)>::fetch_item_unchecked::<true>(state, row_start + offset) };
                    f(entity, item);
                }
            }
        }
    }

    /// Read-only `for_each` — see [`iter`](Self::iter) for the read-only bound.
    /// Write shapes: [`for_each_mut`](Self::for_each_mut).
    #[inline]
    pub fn for_each<Func: FnMut(Entity, D::Item<'_>)>(&self, f: Func)
    where
        D: ReadOnlyWorldQuery,
        F: ReadOnlyWorldQuery,
    {
        self.for_each_raw(f);
    }

    /// `for_each` yielding `Mut<T>` for write shapes; `&mut self` proves
    /// exclusivity.
    #[inline]
    pub fn for_each_mut<Func: FnMut(Entity, D::Item<'_>)>(&mut self, f: Func) {
        self.for_each_raw(f);
    }

    fn par_for_each_raw<Func>(&self, f: Func)
    where
        D: Send,
        F: Send,
        Func: Fn(Entity, D::Item<'_>) + Send + Sync,
    {
        let ids = self.ids.as_slice();
        let world = self.world;
        let last_run = self.last_run;
        let this_run = world.current_tick();
        let num_threads = rayon::current_num_threads();
        let row_ranges = self.row_ranges;
        let match_verified = self.match_verified;
        let rr = |arch_idx: usize| -> (usize, usize) {
            row_ranges
                .iter()
                .find_map(|&(a, s, e)| if a == arch_idx { Some((s, e)) } else { None })
                .unwrap_or((0, usize::MAX))
        };
        // Flat disjoint (arch, start, end) row ranges — one per matched archetype.
        let items: smallvec::SmallVec<[(usize, usize, usize); 32]> = self
            .arch
            .as_slice()
            .iter()
            .copied()
            .filter(|&a| !world.archetypes[a].is_empty())
            .filter(|&a| match_verified || <(D, F)>::matches_archetype(&world.archetypes[a], ids))
            // PE-C2: the tick aggregates prove no row can pass — skip wholesale.
            .filter(|&a| {
                !<(D, F)>::has_row_filter()
                    || !<(D, F)>::skip_archetype(&world.archetypes[a], ids, last_run)
            })
            // The block bounds are caught up HERE, on this thread, before the split: a leaf that
            // did it would read row ticks a neighbouring leaf of a write shape is writing.
            .inspect(|&a| {
                if <(D, F)>::has_row_filter() {
                    <(D, F)>::prepare_block_bounds(&world.archetypes[a], ids);
                }
            })
            .filter_map(|a| {
                let (s, e) = rr(a);
                let start = s;
                let end = e.min(world.archetypes[a].len());
                if start >= end {
                    None
                } else {
                    Some((a, start, end))
                }
            })
            .collect();
        let total: usize = items.iter().map(|&(_, s, e)| e - s).sum();
        let threshold = crate::world::adaptive_chunk_size(total, num_threads, world.chunk_config());
        // SAFETY: each leaf gets a disjoint row range of a matched archetype, so
        // `&mut` access never aliases across the parallel `join`; `ids` is the
        // query id list.
        let process = |arch_idx: usize, start: usize, end: usize| {
            let arch = &world.archetypes[arch_idx];
            // SCOPED, per leaf: the memo lives in this thread's own state, so
            // the parallel split shares nothing (see `Mut::stamp`).
            let mut guard = unsafe {
                ScopedState::<(D, F)>::new(<(D, F)>::fetch_state(arch, ids, last_run, this_run))
            };
            let state = &mut guard.state;
            // The guard settles this leaf's rows only: a settle over the whole column would read
            // the row ticks the neighbouring leaves are writing.
            <(D, F)>::set_scope(state, start, end);
            let entities = &arch.entities[start..end];
            if <(D, F)>::has_row_filter() {
                unsafe {
                    for_each_passing_row::<(D, F)>(state, start, end, |row, (item, _)| {
                        f(entities[row - start], item)
                    })
                };
            } else {
                for (offset, &entity) in entities.iter().enumerate() {
                    let (item, _) =
                        unsafe { <(D, F)>::fetch_item_unchecked::<true>(state, start + offset) };
                    f(entity, item);
                }
            }
        };
        let policy = crate::par_utils::leaf_policy();
        let config = world.chunk_config();
        let min_work = config.par_wake_ns_per_worker.saturating_mul(num_threads as u64);
        // Once the probe has found few rows heavy enough for the pool, they are worth small leaves.
        let leaf_config = crate::world::ChunkConfig { auto_serial_fallback: false, dynamic_min_chunk: 1, ..config.clone() };
        let run = |p: &(dyn Fn(usize, usize, usize) + Sync)| {
            // Only a row count that would run inline is timed; above it the pool is taken as before.
            if min_work == 0 || num_threads <= 1 || total > threshold {
                crate::par_utils::run_leaves(&items, threshold, num_threads, policy, &p);
            } else {
                crate::par_utils::probe_few_rows(&items, min_work, &p, |rest| {
                    let rest_total: usize = rest.iter().map(|&(_, s, e)| e - s).sum();
                    let t = crate::world::adaptive_chunk_size(rest_total, num_threads, &leaf_config);
                    crate::par_utils::run_leaves(rest, t, num_threads, policy, &p);
                });
            }
        };
        // `APEX_IDLE_PROBE=1`: each leaf's span, folded into how long workers stood idle.
        match crate::idle_probe::IdleProbe::start(|| "par_for_each".to_string()) {
            Some(probe) => {
                let probed = |a: usize, s: usize, e: usize| probe.task(|| process(a, s, e));
                run(&probed);
                probe.finish();
            }
            None => run(&process),
        }
    }

    /// Parallel iteration via an adaptive split (recursive `rayon::join` across
    /// archetypes). Order is nondeterministic. Read-only shape (see
    /// [`iter`](Self::iter)); write shapes — [`par_for_each_mut`](Self::par_for_each_mut).
    pub fn par_for_each<Func>(&self, f: Func)
    where
        D: ReadOnlyWorldQuery + Send,
        F: ReadOnlyWorldQuery + Send,
        Func: Fn(Entity, D::Item<'_>) + Send + Sync,
    {
        self.par_for_each_raw(f);
    }

    /// Parallel iteration with `Mut<T>` for write shapes; `&mut self` proves
    /// exclusivity (each leaf gets a disjoint row range).
    pub fn par_for_each_mut<Func>(&mut self, f: Func)
    where
        D: Send,
        F: Send,
        Func: Fn(Entity, D::Item<'_>) + Send + Sync,
    {
        self.par_for_each_raw(f);
    }

    /// Number of query matches.
    ///
    /// Fast path (match_verified, no row_ranges, no row-level filter) is exact by
    /// summing lengths; otherwise count the actual matches (`iter().count()`).
    pub fn len(&self) -> usize {
        if self.match_verified && self.row_ranges.is_empty() && !<(D, F)>::has_row_filter() {
            return self
                .arch
                .as_slice()
                .iter()
                .map(|&i| self.world.archetypes[i].len())
                .sum();
        }
        self.iter_raw().count()
    }

    /// Whether the query matches no entity. Stops at the first match.
    pub fn is_empty(&self) -> bool {
        if self.match_verified && self.row_ranges.is_empty() && !<(D, F)>::has_row_filter() {
            return self
                .arch
                .as_slice()
                .iter()
                .all(|&i| self.world.archetypes[i].is_empty());
        }
        self.iter_raw().next().is_none()
    }

    fn for_each_chunk_raw<Func>(&self, mut f: Func)
    where
        D: crate::dense::DenseQuery,
        F: ArchetypeFilter,
        Func: FnMut(&[Entity], <D as crate::dense::DenseQuery>::Slices<'_>),
    {
        // The dense path relies on the ids of the DATA shape `D` (filters are
        // `ArchetypeFilter` and carry no data); `matches_archetype` needs the full
        // `(D, F)` ids, so compute both.
        let mut ids = IdBuf::new();
        D::fill_ids(self.world, &mut ids);
        let mut match_ids = IdBuf::new();
        <(D, F)>::fill_ids(self.world, &mut match_ids);
        let this_run = self.world.current_tick();
        for &arch_idx in self.arch.as_slice() {
            let arch = &self.world.archetypes[arch_idx];
            if arch.is_empty() || (!self.match_verified && !<(D, F)>::matches_archetype(arch, &match_ids)) {
                continue;
            }
            let (row_start, row_end) = self.row_range(arch_idx);
            let end = row_end.min(arch.len());
            let len = end.saturating_sub(row_start);
            if len == 0 {
                continue;
            }
            let slices = unsafe { D::fetch_slices(arch, &ids, row_start, len, this_run) };
            f(&arch.entities[row_start..end], slices);
        }
    }

    /// Dense (chunk) iteration: the callback receives the entities slice and whole
    /// archetype column SLICES — no per-row `fetch_item`. Available only to
    /// non-filtering shapes ([`DenseQuery`](crate::DenseQuery)); `Changed<T>` does not compile.
    /// Read-only shape; write — [`for_each_chunk_mut`](Self::for_each_chunk_mut).
    pub fn for_each_chunk<Func>(&self, f: Func)
    where
        D: crate::dense::DenseQuery + ReadOnlyWorldQuery,
        F: ArchetypeFilter,
        Func: FnMut(&[Entity], <D as crate::dense::DenseQuery>::Slices<'_>),
    {
        self.for_each_chunk_raw(f);
    }

    /// Dense iteration with mutable slices (`&mut [T]`) for write shapes;
    /// `&mut self` proves exclusivity.
    pub fn for_each_chunk_mut<Func>(&mut self, f: Func)
    where
        D: crate::dense::DenseQuery,
        F: ArchetypeFilter,
        Func: FnMut(&[Entity], <D as crate::dense::DenseQuery>::Slices<'_>),
    {
        self.for_each_chunk_raw(f);
    }

    fn par_for_each_chunk_raw<Func>(&self, f: Func)
    where
        D: crate::dense::DenseQuery + Send,
        F: ArchetypeFilter,
        Func: Fn(&[Entity], <D as crate::dense::DenseQuery>::Slices<'_>) + Send + Sync,
    {
        use rayon::prelude::*;
        let num_threads = rayon::current_num_threads();
        let mut ids = IdBuf::new();
        D::fill_ids(self.world, &mut ids);
        let mut match_ids = IdBuf::new();
        <(D, F)>::fill_ids(self.world, &mut match_ids);

        let world = self.world;
        let row_ranges = self.row_ranges;
        let match_verified = self.match_verified;
        let rr = |arch_idx: usize| -> (usize, usize) {
            row_ranges
                .iter()
                .find_map(|&(a, s, e)| if a == arch_idx { Some((s, e)) } else { None })
                .unwrap_or((0, usize::MAX))
        };
        let chunks = compute_par_chunks(
            self.arch
                .as_slice()
                .iter()
                .copied()
                .filter(|&arch_idx| !world.archetypes[arch_idx].is_empty())
                .filter(|&arch_idx| {
                    match_verified || <(D, F)>::matches_archetype(&world.archetypes[arch_idx], &match_ids)
                })
                .map(|arch_idx| {
                    let s = rr(arch_idx);
                    let effective_len =
                        s.1.min(world.archetypes[arch_idx].len()).saturating_sub(s.0);
                    (arch_idx, effective_len)
                }),
            num_threads,
            world.chunk_config(),
        );

        let this_run = world.current_tick();
        chunks.par_iter().for_each(|&(arch_idx, start, end)| {
            let (r_start, r_end) = rr(arch_idx);
            let clamped_start = r_start + start;
            let clamped_end = (r_start + end).min(r_end);
            if clamped_start >= clamped_end {
                return;
            }
            let arch = &world.archetypes[arch_idx];
            let len = clamped_end - clamped_start;
            let slices = unsafe { D::fetch_slices(arch, &ids, clamped_start, len, this_run) };
            f(&arch.entities[clamped_start..clamped_end], slices);
        });
    }

    /// Parallel dense iteration: the same chunk ranges as
    /// [`par_for_each`](Self::par_for_each), but the callback receives slices.
    pub fn par_for_each_chunk<Func>(&self, f: Func)
    where
        D: crate::dense::DenseQuery + ReadOnlyWorldQuery + Send,
        F: ArchetypeFilter,
        Func: Fn(&[Entity], <D as crate::dense::DenseQuery>::Slices<'_>) + Send + Sync,
    {
        self.par_for_each_chunk_raw(f);
    }

    /// Parallel dense iteration with mutable slices for write shapes; `&mut self`
    /// proves exclusivity.
    pub fn par_for_each_chunk_mut<Func>(&mut self, f: Func)
    where
        D: crate::dense::DenseQuery + Send,
        F: ArchetypeFilter,
        Func: Fn(&[Entity], <D as crate::dense::DenseQuery>::Slices<'_>) + Send + Sync,
    {
        self.par_for_each_chunk_raw(f);
    }
}

// ── Iterators ──────────────────────────────────────────────────

/// Lazy iterator for [`Query`]. `fetch_state` runs lazily — only when moving to a
/// new archetype. Tied to the `&self`/`&mut self` borrow (lifetime `'q`):
/// read-only on `&self`, write on `&mut self`.
pub struct QueryIter<'q, D: WorldQuery, F: WorldQuery = ()> {
    world: &'q World,
    arch_indices: &'q [usize],
    ids: &'q [ComponentId],
    last_run: Tick,
    row_ranges: &'q [(usize, usize, usize)],
    match_verified: bool,

    arch_pos: usize,
    row: usize,
    row_end: usize,
    state: Option<<(D, F) as WorldQuery>::State>,
    _phantom: std::marker::PhantomData<fn() -> (D, F)>,
}

impl<'q, D: WorldQuery, F: WorldQuery> Iterator for QueryIter<'q, D, F> {
    /// Iteration yields ONLY `D::Item` (Bevy 1:1); entity — via the query
    /// shape (`Query<(Entity, &A)>`).
    type Item = D::Item<'q>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            while self.row >= self.row_end {
                if !self.advance_archetype() {
                    return None;
                }
            }
            let row = self.row;
            self.row += 1;

            let state = self.state.as_mut().unwrap();
            if <(D, F)>::has_row_filter() {
                if let Some((item, _)) = unsafe { <(D, F)>::fetch_item::<false>(state, row) } {
                    return Some(item);
                }
            } else {
                let (item, _) = unsafe { <(D, F)>::fetch_item_unchecked::<false>(state, row) };
                return Some(item);
            }
        }
    }
}

impl<'q, D: WorldQuery, F: WorldQuery> QueryIter<'q, D, F> {
    /// Set up the next non-empty matching archetype (from `arch_pos`).
    fn advance_archetype(&mut self) -> bool {
        while self.arch_pos < self.arch_indices.len() {
            let arch_idx = self.arch_indices[self.arch_pos];
            self.arch_pos += 1;

            let arch = &self.world.archetypes[arch_idx];
            if arch.is_empty() {
                continue;
            }
            if !self.match_verified && !<(D, F)>::matches_archetype(arch, self.ids) {
                continue;
            }
            // PE-C2: the tick aggregates prove no row can pass — skip wholesale.
            if <(D, F)>::has_row_filter() && <(D, F)>::skip_archetype(arch, self.ids, self.last_run) {
                continue;
            }

            let (r_start, r_end) = self
                .row_ranges
                .iter()
                .find_map(|&(a, s, e)| if a == arch_idx { Some((s, e)) } else { None })
                .unwrap_or((0, usize::MAX));
            let end = r_end.min(arch.len());
            if end <= r_start {
                continue;
            }

            self.state = Some(unsafe {
                <(D, F)>::fetch_state(arch, self.ids, self.last_run, self.world.current_tick())
            });
            self.row = r_start;
            self.row_end = end;
            return true;
        }
        false
    }
}

/// Exactly one query match (1:1 Bevy `Single`): a plain-fn system parameter;
/// the scheduler SKIPS the system in frames with 0 or >1 matches (skip semantics,
/// not a panic). `Option<Single<D, F>>` is `None` on zero matches, skipped only on
/// >1.
///
/// ```ignore
/// fn update(camera: Single<(&mut DistanceFog, &mut LocalTransform), With<Camera>>) {
///     let (mut fog, mut tf) = camera.into_inner();
/// }
/// ```
pub struct Single<'w, D: WorldQuery, F: WorldQuery = ()> {
    pub(crate) entity: Entity,
    pub(crate) item: D::Item<'w>,
    pub(crate) _filter: std::marker::PhantomData<F>,
}

impl<'w, D: WorldQuery, F: WorldQuery> Single<'w, D, F> {
    /// Entity of the single match.
    pub fn entity(&self) -> Entity {
        self.entity
    }

    /// Take the item (for tuple destructuring: `let (a, b) = s.into_inner()`).
    pub fn into_inner(self) -> D::Item<'w> {
        self.item
    }
}

impl<'w, D: WorldQuery, F: WorldQuery> std::ops::Deref for Single<'w, D, F> {
    type Target = D::Item<'w>;
    fn deref(&self) -> &Self::Target {
        &self.item
    }
}

impl<'w, D: WorldQuery, F: WorldQuery> std::ops::DerefMut for Single<'w, D, F> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.item
    }
}

/// Error from [`Query::single`] (Bevy parity).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuerySingleError {
    /// No entity matches the query.
    NoEntities,
    /// More than one entity matches the query.
    MultipleEntities,
}

impl std::fmt::Display for QuerySingleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoEntities => write!(f, "Query::single: no matching entity"),
            Self::MultipleEntities => write!(f, "Query::single: more than one matching entity"),
        }
    }
}

impl std::error::Error for QuerySingleError {}

/// `for item in &query` — Bevy 1:1: yields `D::Item`; entity — via the query
/// shape. Read-only shapes (like [`Query::iter`]); write — `&mut query`.
impl<'q, 'w, 's, D, F> IntoIterator for &'q Query<'w, 's, D, F>
where
    D: ReadOnlyWorldQuery,
    F: ReadOnlyWorldQuery,
{
    type Item = D::Item<'q>;
    type IntoIter = QueryIter<'q, D, F>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// `for mut item in &mut query` — write shapes yield `Mut<T>`; the exclusive
/// `&mut` borrow proves the query is not shared (S1).
impl<'q, 'w, 's, D: WorldQuery, F: WorldQuery> IntoIterator for &'q mut Query<'w, 's, D, F> {
    type Item = D::Item<'q>;
    type IntoIter = QueryIter<'q, D, F>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}


// ── Dynamic query (QueryBuilder / DynQuery / DynItem) ──────────
//
// Runtime-composed queries for consumers that don't know component types at
// compile time: the editor inspector, scripting bindings and agent IPC.
//
// The READ path ([`QueryBuilder`] → [`DynQuery`]) is safe over a shared
// `&World` — structural changes cannot happen while the borrow is live. The
// WRITE path ([`QueryBuilderMut`] → [`DynQueryMut`]) mirrors the typed
// borrow model (B1(v)): it is constructed from `&mut World`, so the exclusive
// borrow proves the yielded `&mut T` cannot alias anything.

/// Error produced by [`QueryBuilder::build`] / [`QueryBuilderMut::build`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DynQueryError {
    /// A component name passed to `*_name` is not registered in the world's
    /// component registry. Names are matched against the full
    /// `std::any::type_name` of the component (the same resolution as
    /// [`World::component_id_by_name`]).
    UnknownComponent(String),
    /// The (read) builder contains `write`/`write_id`/`write_name` terms.
    /// Dynamic write access needs exclusive world access to be sound — use
    /// [`World::query_builder_mut`] instead of [`World::query_builder`].
    WriteNotSupported,
    /// A write builder requests mutable access to the same component id more
    /// than once (`(&mut T, &mut T)`), which would alias one row's data.
    /// Mirrors the typed query's self-alias rejection.
    AliasedWrite(ComponentId),
}

impl std::fmt::Display for DynQueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownComponent(name) => {
                write!(f, "dynamic query: unknown component name '{name}'")
            }
            Self::WriteNotSupported => write!(
                f,
                "dynamic query: write access requires exclusive world access; \
                 use World::query_builder_mut (not query_builder)"
            ),
            Self::AliasedWrite(id) => write!(
                f,
                "dynamic query: component id {id:?} is written more than once — \
                 that would alias one row's data (write each component at most once)"
            ),
        }
    }
}

impl std::error::Error for DynQueryError {}

/// One relation term of a dynamic query (S8). Relations are not
/// archetype-structural, so these are applied as a per-entity post-filter over
/// the archetype-matched set (see [`DynTerms::relations`]).
#[derive(Clone, Copy)]
struct RelationFilter {
    kind_idx: u32,
    /// `Some(target)` = relation to that exact target; `None` = any target.
    target: Option<Entity>,
    /// `true` = the entity must NOT have the relation (absence filter).
    negate: bool,
}

/// S8: a per-row change-detection term — component `id` must have been changed
/// (or added) since the query's `last_run` baseline. The component's presence is
/// also required (the id is added to `withs`), so this is a filter over the
/// archetype-matched set, applied per row like [`RelationFilter`]. Mirrors the
/// typed `Changed<T>`/`Added<T>` filters at runtime, for the dynamic path
/// (editor change-polling, reactive scripting) a typed query cannot express.
#[derive(Clone, Copy)]
struct ChangeTerm {
    id: ComponentId,
    /// `false` = changed (change tick); `true` = added (added tick).
    added: bool,
}

/// Resolved terms of a dynamic query — shared by the read and write builders.
#[derive(Default)]
struct DynTerms {
    reads: Vec<ComponentId>,
    writes: Vec<ComponentId>,
    withs: Vec<ComponentId>,
    excludes: Vec<ComponentId>,
    /// First unresolved component name — surfaced as an error at build time.
    unknown: Option<String>,
    /// Relation terms (S8) — a per-entity post-filter (relations live in the
    /// subject index, not the archetype).
    relations: Vec<RelationFilter>,
    /// A REQUIRED relation term whose kind was never registered can never match
    /// any entity ⇒ the whole query is empty. Set at builder time; makes
    /// [`matching_archetype_ids`](DynTerms::matching_archetype_ids) return none.
    relation_impossible: bool,
    /// S8: per-row change-detection terms (Changed/Added).
    change_terms: Vec<ChangeTerm>,
    /// S8: the change-detection baseline. `None` ⇒ default to the world's
    /// `last_run_tick()` at build time ("changed since the previous run").
    since: Option<Tick>,
}

impl DynTerms {
    #[inline]
    fn id_of<T: Component>(world: &World) -> ComponentId {
        world.registry.get_id::<T>().unwrap_or(ComponentId::INVALID)
    }

    #[inline]
    fn resolve_name(&mut self, world: &World, name: &str) -> Option<ComponentId> {
        let id = world.component_id_by_name(name);
        if id.is_none() && self.unknown.is_none() {
            self.unknown = Some(name.to_string());
        }
        id
    }

    /// An archetype matches iff it has every read/write/with component and
    /// none of the excludes.
    #[inline]
    fn matches_arch(&self, arch: &Archetype) -> bool {
        self.reads.iter().all(|id| arch.has_component(*id))
            && self.writes.iter().all(|id| arch.has_component(*id))
            && self.withs.iter().all(|id| arch.has_component(*id))
            && self.excludes.iter().all(|id| !arch.has_component(*id))
    }

    fn matching_archetype_ids(&self, world: &World) -> Vec<usize> {
        if self.unknown.is_some() || self.relation_impossible {
            return Vec::new();
        }
        world
            .archetypes
            .iter()
            .enumerate()
            .filter(|(_, arch)| self.matches_arch(arch))
            .map(|(i, _)| i)
            .collect()
    }

    /// Whether `entity` satisfies every relation term (per-entity post-filter,
    /// S8). Empty term list ⇒ trivially true (no per-entity cost).
    #[inline]
    fn entity_passes_relations(relations: &[RelationFilter], world: &World, entity: Entity) -> bool {
        relations.iter().all(|t| {
            world.subject_has_relation_idx(entity, t.kind_idx, t.target) != t.negate
        })
    }

    /// S8: whether row `row` of `arch` satisfies every change-detection term
    /// (per-row post-filter). Empty term list ⇒ trivially true (no per-row cost).
    /// A term's component missing from `arch` fails the term (the row was matched
    /// on other terms) — but `push_change` adds the id to `withs`, so a matched
    /// archetype always has it; the `column_index` guard is defensive.
    #[inline]
    fn row_passes_change(terms: &[ChangeTerm], last_run: Tick, arch: &Archetype, row: usize) -> bool {
        terms.iter().all(|t| {
            let Some(col_idx) = arch.column_index(t.id) else {
                return false;
            };
            let col = &arch.columns[col_idx];
            let tick = if t.added { col.get_added_tick(row) } else { col.get_tick(row) };
            tick.is_newer_than(last_run)
        })
    }

    /// PE-C2 archetype-level pre-filter for the change terms: `false` ⇒ the
    /// column tick aggregates prove NO row of `arch` can pass EVERY term, so
    /// the archetype may be skipped without a row scan. Terms are conjunctive:
    /// one term whose aggregate is not newer than `last_run` rules out the
    /// whole archetype. Empty term list ⇒ trivially passes (no cost).
    #[inline]
    fn arch_may_pass_change(terms: &[ChangeTerm], last_run: Tick, arch: &Archetype) -> bool {
        terms.iter().all(|t| match arch.column_index(t.id) {
            Some(col_idx) => {
                let col = &arch.columns[col_idx];
                let agg = if t.added { col.max_added_tick() } else { col.max_change_tick() };
                agg.is_newer_than(last_run)
            }
            None => false,
        })
    }

    /// Record a change-detection term (Changed/Added) and require the component
    /// present (added to `withs`). An unregistered id collapses to `INVALID`
    /// (matches nothing) — the same convention as the typed path.
    fn push_change(&mut self, id: ComponentId, added: bool) {
        self.withs.push(id);
        self.change_terms.push(ChangeTerm { id, added });
    }

    /// Record a relation term, resolving the kind read-only. An unregistered
    /// kind on a REQUIRED term makes the query empty; on an ABSENCE term it is
    /// trivially satisfied (dropped).
    fn push_relation<R: crate::relations::RelationKind>(
        &mut self,
        world: &World,
        target: Option<Entity>,
        negate: bool,
    ) {
        match world.relation_kind_idx::<R>() {
            Some(kind_idx) => self.relations.push(RelationFilter { kind_idx, target, negate }),
            None if !negate => self.relation_impossible = true,
            None => {}
        }
    }

    /// C2 for the dynamic write path: a write id must not repeat. Unregistered
    /// ids collapse to `INVALID` and match nothing, so a duplicate `INVALID`
    /// can never actually alias — skip it.
    fn check_write_alias(&self) -> Result<(), DynQueryError> {
        for i in 0..self.writes.len() {
            let id = self.writes[i];
            if id == ComponentId::INVALID {
                continue;
            }
            if self.writes[i + 1..].contains(&id) {
                return Err(DynQueryError::AliasedWrite(id));
            }
        }
        Ok(())
    }
}

/// Builder for a runtime-composed (dynamic) READ query.
///
/// Components can be selected statically (`read::<T>()`), by
/// [`ComponentId`] (`read_id`) or by full type name (`read_name`). Unknown
/// names are reported loudly by [`build`](Self::build); a *typed* term whose
/// component was never registered simply matches nothing (no entity can have
/// it) — this is encoded with the [`ComponentId::INVALID`] sentinel, the same
/// convention the typed query path uses.
///
/// For mutation use [`QueryBuilderMut`] ([`World::query_builder_mut`]).
pub struct QueryBuilder<'w> {
    world: &'w World,
    terms: DynTerms,
}

impl<'w> QueryBuilder<'w> {
    /// A builder with no terms, over `world`. The same as
    /// [`World::query_builder`](crate::World::query_builder).
    pub fn new(world: &'w World) -> Self {
        Self {
            world,
            terms: DynTerms::default(),
        }
    }

    /// Read access to `T`. An unregistered `T` makes the query match nothing
    /// (nothing can have a never-registered component).
    pub fn read<T: Component>(mut self) -> Self {
        self.terms.reads.push(DynTerms::id_of::<T>(self.world));
        self
    }

    /// Read access to the component with the given runtime id.
    pub fn read_id(mut self, id: ComponentId) -> Self {
        self.terms.reads.push(id);
        self
    }

    /// Read access to the component with the given full type name.
    /// An unknown name is a loud [`DynQueryError::UnknownComponent`] at build.
    pub fn read_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world, name) {
            self.terms.reads.push(id);
        }
        self
    }

    /// Write access to `T`. Recorded for archetype matching, but
    /// [`build`](Self::build) rejects write terms — see
    /// [`DynQueryError::WriteNotSupported`]. Use [`QueryBuilderMut`] to mutate.
    pub fn write<T: Component>(mut self) -> Self {
        self.terms.writes.push(DynTerms::id_of::<T>(self.world));
        self
    }

    /// Write access by runtime id (matching only; `build` rejects writes).
    pub fn write_id(mut self, id: ComponentId) -> Self {
        self.terms.writes.push(id);
        self
    }

    /// Presence filter: archetype must contain `T` (no data access).
    pub fn with<T: Component>(mut self) -> Self {
        self.terms.withs.push(DynTerms::id_of::<T>(self.world));
        self
    }

    /// Presence filter by runtime id.
    pub fn with_id(mut self, id: ComponentId) -> Self {
        self.terms.withs.push(id);
        self
    }

    /// Presence filter by full type name (unknown name is loud at build).
    pub fn with_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world, name) {
            self.terms.withs.push(id);
        }
        self
    }

    /// Absence filter: archetype must NOT contain `T`. An unregistered `T` is
    /// vacuously absent, so the term is trivially satisfied.
    pub fn exclude<T: Component>(mut self) -> Self {
        self.terms.excludes.push(DynTerms::id_of::<T>(self.world));
        self
    }

    /// Absence filter by runtime id.
    pub fn exclude_id(mut self, id: ComponentId) -> Self {
        self.terms.excludes.push(id);
        self
    }

    /// Absence filter by full type name (unknown name is loud at build).
    pub fn exclude_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world, name) {
            self.terms.excludes.push(id);
        }
        self
    }

    /// Relation term (S8): the entity must have relation `R` to `target`.
    ///
    /// Relations are matched per entity (they live in the subject index, not
    /// the archetype), so this is a post-filter over the archetype-matched set.
    /// A relation kind never used in this world matches nothing — the query is
    /// empty. This is a dynamic-query superpower our relations enable and a
    /// typed query cannot express at runtime (editor / scripting / IPC).
    pub fn with_relation<R: crate::relations::RelationKind>(mut self, _kind: R, target: Entity) -> Self {
        self.terms.push_relation::<R>(self.world, Some(target), false);
        self
    }

    /// Relation term: the entity must have relation `R` to ANY target
    /// (wildcard presence, e.g. "has a parent").
    pub fn with_any_relation<R: crate::relations::RelationKind>(mut self, _kind: R) -> Self {
        self.terms.push_relation::<R>(self.world, None, false);
        self
    }

    /// Absence relation term: the entity must NOT have relation `R` to `target`.
    pub fn without_relation<R: crate::relations::RelationKind>(mut self, _kind: R, target: Entity) -> Self {
        self.terms.push_relation::<R>(self.world, Some(target), true);
        self
    }

    /// S8: change filter — the entity's `T` must have CHANGED since the baseline
    /// ([`since`](Self::since), default the previous run). Requires `T` present.
    pub fn changed<T: Component>(mut self) -> Self {
        self.terms.push_change(DynTerms::id_of::<T>(self.world), false);
        self
    }

    /// S8: change filter by runtime id.
    pub fn changed_id(mut self, id: ComponentId) -> Self {
        self.terms.push_change(id, false);
        self
    }

    /// S8: change filter by full type name (unknown name is loud at build).
    pub fn changed_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world, name) {
            self.terms.push_change(id, false);
        }
        self
    }

    /// S8: added filter — `T` must have been ADDED (added tick) since the
    /// baseline. Requires `T` present.
    pub fn added<T: Component>(mut self) -> Self {
        self.terms.push_change(DynTerms::id_of::<T>(self.world), true);
        self
    }

    /// S8: added filter by runtime id.
    pub fn added_id(mut self, id: ComponentId) -> Self {
        self.terms.push_change(id, true);
        self
    }

    /// S8: added filter by full type name (unknown name is loud at build).
    pub fn added_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world, name) {
            self.terms.push_change(id, true);
        }
        self
    }

    /// S8: set the change-detection baseline. Changed/Added terms match a
    /// component whose tick is newer than `last_run`. Defaults to the world's
    /// `last_run_tick()` (changed since the previous run) when unset.
    pub fn since(mut self, last_run: Tick) -> Self {
        self.terms.since = Some(last_run);
        self
    }

    /// Indices into `world.archetypes()` of the archetypes matching the
    /// builder's COMPONENT terms. Relation terms (a per-entity post-filter) are
    /// NOT applied here — iterate the built query for the full result. If a name
    /// failed to resolve the result is empty (loud error path is
    /// [`build`](Self::build)).
    pub fn matching_archetype_ids(&self) -> Vec<usize> {
        self.terms.matching_archetype_ids(self.world)
    }

    /// Build the read-only dynamic query.
    ///
    /// Errors loudly on unresolved component names and on write terms
    /// (no silent narrowing of what the caller asked for).
    pub fn build(self) -> Result<DynQuery<'w>, DynQueryError> {
        if let Some(name) = self.terms.unknown {
            return Err(DynQueryError::UnknownComponent(name));
        }
        if !self.terms.writes.is_empty() {
            return Err(DynQueryError::WriteNotSupported);
        }
        let arch_ids = self.terms.matching_archetype_ids(self.world);
        let last_run = self.terms.since.unwrap_or_else(|| self.world.last_run_tick());
        Ok(DynQuery {
            world: self.world,
            reads: self.terms.reads,
            arch_ids,
            relations: self.terms.relations,
            change_terms: self.terms.change_terms,
            change_since: last_run,
        })
    }
}

/// Builder for a runtime-composed (dynamic) WRITE query.
///
/// Same term vocabulary as [`QueryBuilder`]. Two ways to construct it:
/// - [`new`](Self::new) from `&mut World` — exclusivity proven by the borrow
///   checker (the safe path).
/// - [`from_declared_cell`](Self::from_declared_cell) from `&World` — for a
///   runtime-declared system (scripting / agent-IPC) whose write access the
///   SCHEDULER validated; exclusivity of the written columns is guaranteed by
///   the declared access + conflict serialization, not by `&mut World`.
///
/// Either way the resulting [`DynQueryMut`] hands out `&mut T` through the
/// world's interior-mutable columns (never a live `&mut World`), so both paths
/// share one implementation. `write_*` terms request mutable access; the same
/// component may not be written twice ([`DynQueryError::AliasedWrite`]).
pub struct QueryBuilderMut<'w> {
    /// Held as a cell (not `&mut World`) so the shared-`&World` construction path
    /// never forms a `&mut World`. Term-building reads it as `&World`; `build`
    /// hands the cell straight to `DynQueryMut` (which mutates only columns).
    world: UnsafeWorldCell<'w>,
    terms: DynTerms,
}

impl<'w> QueryBuilderMut<'w> {
    /// A builder with no terms, borrowing `world` exclusively. The same as
    /// [`World::query_builder_mut`].
    pub fn new(world: &'w mut World) -> Self {
        Self {
            world: world.as_unsafe_world_cell(),
            terms: DynTerms::default(),
        }
    }

    /// Build a WRITE query from a SHARED `&World` for a runtime-declared system
    /// whose access the scheduler has validated. See [`QueryBuilderMut`].
    ///
    /// # Safety
    /// The caller MUST have declared every component it will `write_*` to the
    /// scheduler, which MUST have serialized this system against every
    /// conflicting one — so no other actor concurrently accesses the written
    /// columns. This is the same disjoint-access contract a worker's SubWorld
    /// relies on; unlike [`new`](Self::new) it is NOT enforced by `&mut World`,
    /// so an under-declared write here is a data race.
    ///
    /// `#[doc(hidden)]`: an internal escape for the dynamic-runner layer (mirrors
    /// [`Query::new_unchecked`]), not blessed public API.
    #[doc(hidden)]
    pub unsafe fn from_declared_cell(world: &'w World) -> Self {
        Self {
            world: world.as_unsafe_world_cell_readonly(),
            terms: DynTerms::default(),
        }
    }

    /// Shared view of the world for term-building. The cell is `Copy`, so the
    /// returned `&World` is tied to the cell's `'w`, not to `&self` — leaving the
    /// builder's own fields free to be mutated alongside it.
    ///
    /// SAFETY: only ever vends a SHARED view; no `&mut World` is derived from the
    /// cell during building (the mutable column access happens later, in
    /// [`DynQueryMut`], through interior mutability).
    #[inline]
    fn world_view(&self) -> &'w World {
        unsafe { self.world.world() }
    }

    /// Read access to `T`.
    pub fn read<T: Component>(mut self) -> Self {
        self.terms.reads.push(DynTerms::id_of::<T>(self.world_view()));
        self
    }

    /// Read access by runtime id.
    pub fn read_id(mut self, id: ComponentId) -> Self {
        self.terms.reads.push(id);
        self
    }

    /// Read access by full type name (unknown name is loud at build).
    pub fn read_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world_view(), name) {
            self.terms.reads.push(id);
        }
        self
    }

    /// Mutable access to `T`.
    pub fn write<T: Component>(mut self) -> Self {
        self.terms.writes.push(DynTerms::id_of::<T>(self.world_view()));
        self
    }

    /// Mutable access by runtime id.
    pub fn write_id(mut self, id: ComponentId) -> Self {
        self.terms.writes.push(id);
        self
    }

    /// Mutable access by full type name (unknown name is loud at build).
    pub fn write_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world_view(), name) {
            self.terms.writes.push(id);
        }
        self
    }

    /// Presence filter: archetype must contain `T`.
    pub fn with<T: Component>(mut self) -> Self {
        self.terms.withs.push(DynTerms::id_of::<T>(self.world_view()));
        self
    }

    /// Presence filter by runtime id.
    pub fn with_id(mut self, id: ComponentId) -> Self {
        self.terms.withs.push(id);
        self
    }

    /// Presence filter by full type name.
    pub fn with_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world_view(), name) {
            self.terms.withs.push(id);
        }
        self
    }

    /// Absence filter: archetype must NOT contain `T`.
    pub fn exclude<T: Component>(mut self) -> Self {
        self.terms.excludes.push(DynTerms::id_of::<T>(self.world_view()));
        self
    }

    /// Absence filter by runtime id.
    pub fn exclude_id(mut self, id: ComponentId) -> Self {
        self.terms.excludes.push(id);
        self
    }

    /// Absence filter by full type name.
    pub fn exclude_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world_view(), name) {
            self.terms.excludes.push(id);
        }
        self
    }

    /// Relation term (S8): the entity must have relation `R` to `target`. See
    /// [`QueryBuilder::with_relation`] — same per-entity semantics on the write
    /// path.
    pub fn with_relation<R: crate::relations::RelationKind>(mut self, _kind: R, target: Entity) -> Self {
        self.terms.push_relation::<R>(self.world_view(), Some(target), false);
        self
    }

    /// Relation term: the entity must have relation `R` to ANY target.
    pub fn with_any_relation<R: crate::relations::RelationKind>(mut self, _kind: R) -> Self {
        self.terms.push_relation::<R>(self.world_view(), None, false);
        self
    }

    /// Absence relation term: the entity must NOT have relation `R` to `target`.
    pub fn without_relation<R: crate::relations::RelationKind>(mut self, _kind: R, target: Entity) -> Self {
        self.terms.push_relation::<R>(self.world_view(), Some(target), true);
        self
    }

    /// S8: change filter — the entity's `T` must have CHANGED since the baseline
    /// ([`since`](Self::since)). Requires `T` present. See [`QueryBuilder::changed`].
    pub fn changed<T: Component>(mut self) -> Self {
        self.terms.push_change(DynTerms::id_of::<T>(self.world_view()), false);
        self
    }

    /// S8: change filter by runtime id.
    pub fn changed_id(mut self, id: ComponentId) -> Self {
        self.terms.push_change(id, false);
        self
    }

    /// S8: change filter by full type name (unknown name is loud at build).
    pub fn changed_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world_view(), name) {
            self.terms.push_change(id, false);
        }
        self
    }

    /// S8: added filter — `T` must have been ADDED (added tick) since the baseline.
    pub fn added<T: Component>(mut self) -> Self {
        self.terms.push_change(DynTerms::id_of::<T>(self.world_view()), true);
        self
    }

    /// S8: added filter by runtime id.
    pub fn added_id(mut self, id: ComponentId) -> Self {
        self.terms.push_change(id, true);
        self
    }

    /// S8: added filter by full type name (unknown name is loud at build).
    pub fn added_name(mut self, name: &str) -> Self {
        if let Some(id) = self.terms.resolve_name(self.world_view(), name) {
            self.terms.push_change(id, true);
        }
        self
    }

    /// S8: set the change-detection baseline (default the world's `last_run_tick()`).
    pub fn since(mut self, last_run: Tick) -> Self {
        self.terms.since = Some(last_run);
        self
    }

    /// Build the read/write dynamic query.
    ///
    /// Errors loudly on unresolved names and on a component written twice
    /// (two writes of one component would alias one row's data). Hands the world cell straight to the query.
    pub fn build(self) -> Result<DynQueryMut<'w>, DynQueryError> {
        if let Some(name) = self.terms.unknown {
            return Err(DynQueryError::UnknownComponent(name));
        }
        self.terms.check_write_alias()?;
        let world = self.world_view();
        let arch_ids = self.terms.matching_archetype_ids(world);
        let last_run = self.terms.since.unwrap_or_else(|| world.last_run_tick());
        Ok(DynQueryMut {
            world: self.world,
            reads: self.terms.reads,
            writes: self.terms.writes,
            arch_ids,
            relations: self.terms.relations,
            change_terms: self.terms.change_terms,
            change_since: last_run,
        })
    }
}

/// A built read-only dynamic query. Iterate with [`iter`](Self::iter) or do a
/// point lookup with [`get`](Self::get); items are untyped [`DynItem`]s.
pub struct DynQuery<'w> {
    world: &'w World,
    reads: Vec<ComponentId>,
    /// Matched archetype indices, ascending (see `matching_archetype_ids`).
    arch_ids: Vec<usize>,
    /// Relation terms (S8) — per-entity post-filter over the archetype set.
    relations: Vec<RelationFilter>,
    /// S8: change-detection terms (Changed/Added) — per-row post-filter.
    change_terms: Vec<ChangeTerm>,
    /// S8: the change-detection baseline for `change_terms`.
    change_since: Tick,
}

impl<'w> DynQuery<'w> {
    /// Component ids the builder requested read access to, in call order.
    pub fn reads(&self) -> &[ComponentId] {
        &self.reads
    }

    /// Indices into `world.archetypes()` matched by this query (COMPONENT terms
    /// only; relation terms are a per-entity filter applied during iteration).
    pub fn archetype_ids(&self) -> &[usize] {
        &self.arch_ids
    }

    /// Number of matching entities. Without relation terms this is the sum of
    /// matched archetype lengths (O(archetypes)); with relation terms it counts
    /// the post-filtered entities (O(candidates)).
    pub fn count(&self) -> usize {
        if self.relations.is_empty() && self.change_terms.is_empty() {
            let archs = self.world.archetypes();
            self.arch_ids.iter().map(|&i| archs[i].len()).sum()
        } else {
            self.iter().count()
        }
    }

    /// Whether no entity matches. Stops at the first match.
    pub fn is_empty(&self) -> bool {
        if self.relations.is_empty() && self.change_terms.is_empty() {
            self.arch_ids.iter().all(|&i| self.world.archetypes()[i].is_empty())
        } else {
            self.iter().next().is_none()
        }
    }

    /// Iterate all matching entities (archetype terms + relation and
    /// change-detection post-filters).
    pub fn iter(&self) -> DynIter<'_, 'w> {
        DynIter {
            world: self.world,
            arch_ids: &self.arch_ids,
            relations: &self.relations,
            change_terms: &self.change_terms,
            change_since: self.change_since,
            arch_cursor: 0,
            row: 0,
        }
    }

    /// Point lookup: the item for `entity`, or `None` if the entity is dead,
    /// its archetype does not match, or it fails a relation / change term.
    pub fn get(&self, entity: Entity) -> Option<DynItem<'w>> {
        let loc = self.world.entity_allocator().get_location(entity)?;
        let arch_idx = loc.archetype_id.as_usize();
        // arch_ids is ascending by construction.
        self.arch_ids.binary_search(&arch_idx).ok()?;
        if !DynTerms::entity_passes_relations(&self.relations, self.world, entity) {
            return None;
        }
        let arch = &self.world.archetypes()[arch_idx];
        let row = loc.row as usize;
        if !DynTerms::row_passes_change(&self.change_terms, self.change_since, arch, row) {
            return None;
        }
        Some(DynItem {
            entity,
            arch,
            row,
            registry: self.world.registry(),
            world: self.world,
        })
    }
}

impl std::fmt::Debug for DynQuery<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynQuery")
            .field("reads", &self.reads)
            .field("arch_ids", &self.arch_ids)
            .finish_non_exhaustive()
    }
}

impl<'q, 'w> IntoIterator for &'q DynQuery<'w> {
    type Item = DynItem<'w>;
    type IntoIter = DynIter<'q, 'w>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Iterator over the entities matched by a [`DynQuery`].
pub struct DynIter<'q, 'w> {
    world: &'w World,
    arch_ids: &'q [usize],
    /// Relation terms (S8) — entities failing them are skipped.
    relations: &'q [RelationFilter],
    /// Change-detection terms (S8) — rows failing them are skipped.
    change_terms: &'q [ChangeTerm],
    change_since: Tick,
    arch_cursor: usize,
    row: usize,
}

impl<'q, 'w> Iterator for DynIter<'q, 'w> {
    type Item = DynItem<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let &arch_idx = self.arch_ids.get(self.arch_cursor)?;
            let arch = &self.world.archetypes()[arch_idx];
            // PE-C2: on entering an archetype, the tick aggregates may prove no
            // row passes the change terms — skip the whole archetype.
            if self.row == 0
                && !self.change_terms.is_empty()
                && !DynTerms::arch_may_pass_change(self.change_terms, self.change_since, arch)
            {
                self.arch_cursor += 1;
                continue;
            }
            if self.row < arch.len() {
                let row = self.row;
                self.row += 1;
                let entity = arch.entities()[row];
                // Relation post-filter (S8): skip entities that fail a term.
                if !DynTerms::entity_passes_relations(self.relations, self.world, entity) {
                    continue;
                }
                // Change-detection post-filter (S8): skip rows not changed/added.
                if !DynTerms::row_passes_change(self.change_terms, self.change_since, arch, row) {
                    continue;
                }
                return Some(DynItem {
                    entity,
                    arch,
                    row,
                    registry: self.world.registry(),
                    world: self.world,
                });
            }
            self.arch_cursor += 1;
            self.row = 0;
        }
    }
}

/// One entity yielded by a dynamic query: `{entity, archetype, row}` plus
/// untyped/typed component access.
pub struct DynItem<'w> {
    entity: Entity,
    arch: &'w Archetype,
    row: usize,
    registry: &'w crate::component::ComponentRegistry,
    /// For a type mismatch's `anomaly!` (the world's `ErrorHandler`).
    world: &'w World,
}

impl std::fmt::Debug for DynItem<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynItem")
            .field("entity", &self.entity)
            .field("row", &self.row)
            .finish_non_exhaustive()
    }
}

impl<'w> DynItem<'w> {
    /// The entity.
    #[inline]
    pub fn entity(&self) -> Entity {
        self.entity
    }

    /// The archetype that holds the entity.
    #[inline]
    pub fn archetype(&self) -> &'w Archetype {
        self.arch
    }

    /// The entity's row in its archetype.
    #[inline]
    pub fn row(&self) -> usize {
        self.row
    }

    /// Untyped pointer to this entity's component `id`, or `None` if the
    /// archetype has no such component.
    ///
    /// The pointer is valid while the underlying `&World` borrow is live (no
    /// structural change can occur) and must be interpreted as the component
    /// type registered under `id`. For zero-sized components the pointer is a
    /// dangling aligned sentinel and must not be read through.
    #[inline]
    pub fn get_ptr(&self, id: ComponentId) -> Option<*const u8> {
        let col_idx = self.arch.column_index(id)?;
        // SAFETY: `row < arch.len()` by construction (iterator bound /
        // entity location), and all columns share the archetype's length.
        Some(unsafe { self.arch.columns_raw()[col_idx].get_raw_ptr(self.row) })
    }

    /// Typed view of this entity's component `id`.
    ///
    /// Returns `None` if the archetype has no such component. A mismatch
    /// between `T` and the type registered under `id` is a caller bug: it is reported
    /// through the world's [`ErrorHandler`](crate::ErrorHandler) before returning `None`.
    pub fn get<T: Component>(&self, id: ComponentId) -> Option<&'w T> {
        let col_idx = self.arch.column_index(id)?;
        let info = self.registry.get_info(id)?;
        if info.type_id != std::any::TypeId::of::<T>() {
            crate::anomaly!(
                self.world,
                crate::Severity::Error,
                "DynItem::get",
                Some(self.entity),
                Some(info.name),
                "asked as `{}`, but component id {:?} is this type - type mismatch, returning None",
                std::any::type_name::<T>(),
                id,
            );
            return None;
        }
        // SAFETY: `row < arch.len()` by construction; the registry confirms
        // the column under `id` stores `T`; the shared `&World` borrow keeps
        // the storage alive and structurally unchanged for 'w.
        Some(unsafe { self.arch.columns_raw()[col_idx].get::<T>(self.row) })
    }

    /// Whether ANY of this entity's components was mutated or newly added strictly
    /// after `last_run` — the whole-entity change probe.
    ///
    /// Complements the per-component `changed`/`added` query terms (which select
    /// entities by ONE named component's tick): this answers the component-agnostic
    /// question "did anything on this entity change", which a reflection consumer —
    /// e.g. an editor inspector gating value-tree re-serialization — needs across an
    /// entity's whole (statically-unknown) component set. Because insertion stamps
    /// both the change and added ticks (see `Column::push`), the change tick alone
    /// covers additions as well as mutations. O(components on the entity).
    ///
    /// A structural change that only REMOVES a component leaves the survivors' ticks
    /// untouched, so it is not observable here — a consumer that must react to
    /// removals also compares the entity's archetype identity
    /// (`World::entity_archetype_index`).
    #[inline]
    pub fn changed_since(&self, last_run: Tick) -> bool {
        self.arch
            .columns_raw()
            .iter()
            .any(|col| col.get_tick(self.row).is_newer_than(last_run))
    }
}

/// A built read/write dynamic query (see [`QueryBuilderMut`]). Holds the
/// world's exclusive access through an [`UnsafeWorldCell`]; iterate with
/// [`for_each_mut`](Self::for_each_mut) or point-look up with
/// [`get_mut`](Self::get_mut). Items are [`DynItemMut`]s and are vended one at
/// a time (a lending pattern), so mutable component access never aliases.
pub struct DynQueryMut<'w> {
    world: UnsafeWorldCell<'w>,
    reads: Vec<ComponentId>,
    writes: Vec<ComponentId>,
    /// Matched archetype indices, ascending.
    arch_ids: Vec<usize>,
    /// Relation terms (S8) — per-entity post-filter over the archetype set.
    relations: Vec<RelationFilter>,
    /// S8: change-detection terms (Changed/Added) — per-row post-filter.
    change_terms: Vec<ChangeTerm>,
    /// S8: the change-detection baseline for `change_terms`.
    change_since: Tick,
}

impl std::fmt::Debug for DynQueryMut<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynQueryMut")
            .field("reads", &self.reads)
            .field("writes", &self.writes)
            .field("arch_ids", &self.arch_ids)
            .finish_non_exhaustive()
    }
}

impl<'w> DynQueryMut<'w> {
    /// Component ids requested for read access, in call order.
    pub fn reads(&self) -> &[ComponentId] {
        &self.reads
    }

    /// Component ids requested for mutable access, in call order.
    pub fn writes(&self) -> &[ComponentId] {
        &self.writes
    }

    /// Indices into `world.archetypes()` matched by this query.
    pub fn archetype_ids(&self) -> &[usize] {
        &self.arch_ids
    }

    /// Number of matching entities. With relation terms this counts the
    /// post-filtered set (O(candidates)); without, it sums archetype lengths.
    pub fn count(&self) -> usize {
        // SAFETY: read-only metadata view; no mutable view is live here.
        let world = unsafe { self.world.world() };
        let archs = world.archetypes();
        if self.relations.is_empty() && self.change_terms.is_empty() {
            return self.arch_ids.iter().map(|&i| archs[i].len()).sum();
        }
        let mut n = 0;
        for &i in &self.arch_ids {
            let arch = &archs[i];
            // PE-C2: skip archetypes the tick aggregates already rule out.
            if !self.change_terms.is_empty()
                && !DynTerms::arch_may_pass_change(&self.change_terms, self.change_since, arch)
            {
                continue;
            }
            for row in 0..arch.len() {
                let e = arch.entities()[row];
                if DynTerms::entity_passes_relations(&self.relations, world, e)
                    && DynTerms::row_passes_change(&self.change_terms, self.change_since, arch, row)
                {
                    n += 1;
                }
            }
        }
        n
    }

    /// Whether no entity matches. Counts all matches when the query has relation or change
    /// terms.
    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// Visit every matching entity with a mutable item. The item is scoped to
    /// the call, so `&mut T` obtained from it can never alias another row.
    pub fn for_each_mut(&mut self, mut f: impl FnMut(DynItemMut<'_>)) {
        // SAFETY: `self` is borrowed exclusively for the call, and the
        // `UnsafeWorldCell` was created from `&mut World` — so this is the only
        // live view of the world. Items borrow it for the closure call only.
        let world = unsafe { self.world.world() };
        let this_run = world.current_tick();
        let registry = world.registry();
        let writes: &[ComponentId] = &self.writes;
        for &arch_idx in &self.arch_ids {
            let arch = &world.archetypes()[arch_idx];
            // PE-C2: skip archetypes the tick aggregates already rule out.
            if !self.change_terms.is_empty()
                && !DynTerms::arch_may_pass_change(&self.change_terms, self.change_since, arch)
            {
                continue;
            }
            for row in 0..arch.len() {
                let entity = arch.entities()[row];
                // Relation post-filter (S8): skip entities that fail a term.
                if !DynTerms::entity_passes_relations(&self.relations, world, entity) {
                    continue;
                }
                // Change-detection post-filter (S8): skip rows not changed/added.
                if !DynTerms::row_passes_change(&self.change_terms, self.change_since, arch, row) {
                    continue;
                }
                f(DynItemMut {
                    entity,
                    arch,
                    row,
                    registry,
                    this_run,
                    writes,
                    world,
                });
            }
        }
    }

    /// Point lookup: a mutable item for `entity`, or `None` if the entity is
    /// dead, its archetype does not match, or it fails a relation term.
    pub fn get_mut(&mut self, entity: Entity) -> Option<DynItemMut<'_>> {
        // SAFETY: exclusive borrow of `self` + `&mut World`-derived cell ⇒ sole
        // live view; the returned item borrows it for its own lifetime only.
        let world = unsafe { self.world.world() };
        let loc = world.entity_allocator().get_location(entity)?;
        let arch_idx = loc.archetype_id.as_usize();
        self.arch_ids.binary_search(&arch_idx).ok()?;
        if !DynTerms::entity_passes_relations(&self.relations, world, entity) {
            return None;
        }
        let arch = &world.archetypes()[arch_idx];
        let row = loc.row as usize;
        if !DynTerms::row_passes_change(&self.change_terms, self.change_since, arch, row) {
            return None;
        }
        Some(DynItemMut {
            entity,
            arch,
            row,
            registry: world.registry(),
            this_run: world.current_tick(),
            writes: &self.writes,
            world,
        })
    }
}

/// One entity yielded by a dynamic WRITE query. Provides the same read access
/// as [`DynItem`] plus mutable access (`get_mut` / `get_mut_ptr`), which marks
/// the component changed. Mutable accessors take `&mut self`, so only one
/// `&mut T` is live at a time.
pub struct DynItemMut<'a> {
    entity: Entity,
    arch: &'a Archetype,
    row: usize,
    registry: &'a crate::component::ComponentRegistry,
    this_run: Tick,
    /// S7: the query's DECLARED write ids. `get_mut`/`get_mut_ptr` refuse any id
    /// not in this set, so the write declaration is enforced, not decorative.
    writes: &'a [ComponentId],
    /// For the S7 refusal path's `anomaly!` (the world's `ErrorHandler`).
    world: &'a World,
}

impl std::fmt::Debug for DynItemMut<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynItemMut")
            .field("entity", &self.entity)
            .field("row", &self.row)
            .finish_non_exhaustive()
    }
}

impl<'a> DynItemMut<'a> {
    /// The entity.
    #[inline]
    pub fn entity(&self) -> Entity {
        self.entity
    }

    /// The archetype that holds the entity.
    #[inline]
    pub fn archetype(&self) -> &'a Archetype {
        self.arch
    }

    /// The entity's row in its archetype.
    #[inline]
    pub fn row(&self) -> usize {
        self.row
    }

    /// Shared untyped pointer to component `id` (does not mark changed). See
    /// [`DynItem::get_ptr`] for the pointer-validity contract.
    #[inline]
    pub fn get_ptr(&self, id: ComponentId) -> Option<*const u8> {
        let col_idx = self.arch.column_index(id)?;
        // SAFETY: `row < arch.len()`; columns share the archetype's length.
        Some(unsafe { self.arch.columns_raw()[col_idx].get_raw_ptr(self.row) })
    }

    /// Shared typed view of component `id` (does not mark changed). A type
    /// mismatch is reported through the world's `ErrorHandler`, and gives `None`.
    pub fn get<T: Component>(&self, id: ComponentId) -> Option<&T> {
        let col_idx = self.arch.column_index(id)?;
        let info = self.registry.get_info(id)?;
        if info.type_id != std::any::TypeId::of::<T>() {
            crate::anomaly!(
                self.world,
                crate::Severity::Error,
                "DynItemMut::get",
                Some(self.entity),
                Some(info.name),
                "asked as `{}`, but component id {:?} is this type - type mismatch, returning None",
                std::any::type_name::<T>(),
                id,
            );
            return None;
        }
        // SAFETY: registry confirms the column stores `T`; `row` in bounds.
        Some(unsafe { self.arch.columns_raw()[col_idx].get::<T>(self.row) })
    }

    /// Mutable untyped pointer to component `id`, marking it changed. `None`
    /// if the archetype lacks it. Borrows the item mutably, so at most one
    /// mutable accessor is live at a time. For ZSTs the pointer is a dangling
    /// aligned sentinel and must not be written through.
    #[inline]
    pub fn get_mut_ptr(&mut self, id: ComponentId) -> Option<*mut u8> {
        if !self.writes.contains(&id) {
            self.refuse_undeclared_write("DynItemMut::get_mut_ptr", id);
            return None;
        }
        let col_idx = self.arch.column_index(id)?;
        let col = &self.arch.columns_raw()[col_idx];
        // SAFETY: `row < arch.len()`; the query holds the world's exclusive
        // access, and `&mut self` means no other view of this row is live, so
        // both the change-tick write and the returned `*mut` are sound.
        unsafe {
            col.set_change_tick(self.row, self.this_run);
            Some(col.get_ptr(self.row))
        }
    }

    /// S7: report an attempt to mutate a component the query did not declare as a
    /// write. The declaration drives archetype matching AND the parallel access
    /// model, so an undeclared `&mut` (e.g. from scripting / agent-IPC over a
    /// dynamic query) would be a live-write the scheduler cannot see — refuse it
    /// loudly (§0.2a) rather than hand out the pointer.
    #[cold]
    fn refuse_undeclared_write(&self, op: &'static str, id: ComponentId) {
        crate::anomaly!(
            self.world,
            crate::Severity::Warn,
            op,
            Some(self.entity),
            self.registry.get_info(id).map(|i| i.name),
            "component id {id:?} is not in the query's declared writes \
             — mutation refused (declare it via write/write_id/write_name)"
        );
    }

    /// Mutable typed view of component `id`, marking it changed. A type mismatch
    /// is reported through the world's `ErrorHandler`, and gives `None`.
    pub fn get_mut<T: Component>(&mut self, id: ComponentId) -> Option<&mut T> {
        if !self.writes.contains(&id) {
            self.refuse_undeclared_write("DynItemMut::get_mut", id);
            return None;
        }
        let col_idx = self.arch.column_index(id)?;
        let info = self.registry.get_info(id)?;
        if info.type_id != std::any::TypeId::of::<T>() {
            crate::anomaly!(
                self.world,
                crate::Severity::Error,
                "DynItemMut::get_mut",
                Some(self.entity),
                Some(info.name),
                "asked as `{}`, but component id {:?} is this type - type mismatch, returning None",
                std::any::type_name::<T>(),
                id,
            );
            return None;
        }
        let col = &self.arch.columns_raw()[col_idx];
        // SAFETY: registry confirms the column stores `T`; `row` in bounds;
        // `&mut self` + the query's exclusive world access ⇒ no other live
        // reference to this row.
        unsafe {
            col.set_change_tick(self.row, self.this_run);
            Some(&mut *(col.get_ptr(self.row) as *mut T))
        }
    }
}

// ── Tests ──────────────────────────────────────────────────────

#[cfg(test)]
mod query_filter_tests {
    use super::*;
    use crate::component::Component;
    use crate::world::World;

    #[derive(Debug, PartialEq)]
    struct Hp(u32);
    impl Component for Hp {}
    #[derive(Debug, PartialEq)]
    struct Mana(u32);
    impl Component for Mana {}
    struct Boss;
    impl Component for Boss {}

    /// Bevy form `Query<Data, Filter>`: the filter is not yielded.
    #[test]
    fn query_data_filter_form() {
        let mut world = World::new();
        let boss = world.spawn((Hp(100), Mana(50), Boss));
        let _mob = world.spawn((Hp(10), Mana(5)));

        // With a filter (With<Boss>,): the item is data only; entity — via an
        // explicit query shape (P1).
        let q = Query::<(Entity, &Hp, &Mana), (With<Boss>,)>::new(&world);
        let got: Vec<(Entity, &Hp, &Mana)> = q.iter().collect();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, boss);
        assert_eq!(*got[0].1, Hp(100));
        drop(q);

        // A single filter without a tuple works too.
        let n = Query::<&Hp, With<Boss>>::new(&world).iter().count();
        assert_eq!(n, 1);

        // Changed in the filter: after advance — empty, after mutation — 1 again.
        world.advance_change_tick();
        let lr = world.last_run_tick();
        let n = Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr)
            .iter()
            .count();
        assert_eq!(n, 0);
        world.get_mut::<Hp>(boss).unwrap().0 += 1;
        let n = Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr)
            .iter()
            .count();
        assert_eq!(n, 1);
    }

    /// `for item in &q` / `&mut q` — IntoIterator over iter() (D2-2/P1): the item
    /// without a forced entity (Bevy 1:1); entity — via the query shape.
    #[test]
    fn query_for_loop_iteration() {
        let mut world = World::new();
        world.spawn((Hp(1),));
        world.spawn((Hp(2),));

        let q = Query::<&Hp>::new(&world);
        let mut sum = 0;
        for hp in &q {
            sum += hp.0;
        }
        assert_eq!(sum, 3);

        let mut q = Query::<&mut Hp>::new_mut(&mut world);
        for mut hp in &mut q {
            hp.0 *= 10;
        }
        let total: u32 = Query::<&Hp>::new(&world).iter().map(|hp| hp.0).sum();
        assert_eq!(total, 30);

        // Entity — via an explicit shape, as in Bevy:
        let q = Query::<(Entity, &Hp)>::new(&world);
        let pairs: Vec<(Entity, &Hp)> = q.iter().collect();
        assert_eq!(pairs.len(), 2);
        assert!(pairs.iter().all(|(e, _)| world.is_alive(*e)));
    }

    /// A2 regression: mutating through `Query<&mut T>` stamps the row's
    /// change-tick via a `*mut Tick` whose provenance is the `TickCell`
    /// interior — a write through a *shared* `&Column`. Under the pre-fix
    /// `Vec<Tick>` layout that write was undefined behavior (Miri Tree Borrows
    /// rejects a write to non-interior-mutable memory reached from `&self`).
    /// Covers both the per-item hot path (`Mut::deref_mut` → `ticks_ptr`) and
    /// the dense chunk path (`stamp_range`); the `Changed<T>` asserts confirm
    /// the stamp actually lands. Run under
    /// `cargo +nightly miri test -Zmiri-tree-borrows` to validate soundness.
    #[test]
    fn a2_write_stamps_change_tick_soundly() {
        let mut world = World::new();
        let e = world.spawn((Hp(1),));
        let f = world.spawn((Hp(2),));
        world.advance_change_tick();
        let lr = world.last_run_tick();

        // Nothing changed since the advance.
        assert_eq!(
            Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr)
                .iter()
                .count(),
            0
        );

        // Per-item Write path: `Mut::deref_mut` writes the tick through the
        // shared `&Column` via `ticks_ptr()`.
        {
            let mut q = Query::<&mut Hp>::new_mut(&mut world);
            for mut hp in &mut q {
                hp.0 += 100;
            }
        }
        assert_eq!(world.get::<Hp>(e), Some(&Hp(101)));
        assert_eq!(
            Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr)
                .iter()
                .count(),
            2
        );

        // Dense chunk path: `&mut T::fetch_slices` calls `stamp_range` over
        // the same cell buffer.
        world.advance_change_tick();
        let lr2 = world.last_run_tick();
        {
            let mut q = Query::<&mut Hp>::new_mut(&mut world);
            q.for_each_chunk_mut(|_entities, hps: &mut [Hp]| {
                for hp in hps {
                    hp.0 += 1;
                }
            });
        }
        assert_eq!(world.get::<Hp>(e), Some(&Hp(102)));
        assert_eq!(world.get::<Hp>(f), Some(&Hp(103)));
        assert_eq!(
            Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr2)
                .iter()
                .count(),
            2
        );
    }

    /// C2 regression: a query that borrows one component's data mutably more
    /// than once — or both mutably and immutably — panics at construction. Such
    /// a shape would hand out aliasing references to a single row on every
    /// iteration (safe-code UB). Distinct components, repeated shared reads, and
    /// filters (`With`/`Changed`) over a written component are all legal and must
    /// NOT panic.
    #[test]
    fn c2_rejects_self_aliasing_query_shapes() {
        let mut world = World::new();
        world.spawn((Hp(1), Mana(2)));

        // Aliasing shapes must panic.
        let ww = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = Query::<(&mut Hp, &mut Hp)>::new_mut(&mut world);
        }));
        assert!(ww.is_err(), "write+write of same component must panic");

        let rw = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = Query::<(&Hp, &mut Hp)>::new_mut(&mut world);
        }));
        assert!(rw.is_err(), "read+write of same component must panic");

        let refmut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = Query::<(&mut Hp, &mut Hp)>::new_mut(&mut world);
        }));
        assert!(refmut.is_err(), "&mut + &mut of same component must panic");

        let maybe_alias = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = Query::<(&mut Hp, MaybeWrite<Hp>)>::new_mut(&mut world);
        }));
        assert!(maybe_alias.is_err(), "write + optional write of same component must panic");

        // Legal shapes must NOT panic (construction runs the check).
        let _ = Query::<(&Hp, &Hp)>::new(&world); // shared + shared
        let _ = Query::<(&mut Hp, &mut Mana)>::new_mut(&mut world); // distinct components
        let _ = Query::<(&mut Hp,), (With<Hp>,)>::new_mut(&mut world); // filter over written comp
        let _ = Query::<&mut Hp, Changed<Hp>>::new_mut(&mut world); // Changed filter is not a data borrow
        let _ = Query::<(&mut Hp, Maybe<Mana>)>::new_mut(&mut world); // write + optional distinct
    }

    /// A12: `len`/`is_empty` must honor per-row filters (and row ranges), not
    /// just sum full archetype lengths. A `Changed<T>` query over unchanged rows
    /// has length 0, not the archetype size.
    #[test]
    fn a12_len_honors_row_filters() {
        let mut world = World::new();
        let e1 = world.spawn((Hp(1),));
        let _e2 = world.spawn((Hp(2),));
        world.advance_change_tick();
        let lr = world.last_run_tick();

        // Nothing changed since the advance → the Changed query is empty.
        let q = Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr);
        assert_eq!(q.len(), 0, "no rows changed — len must be 0, not the archetype size");
        assert!(q.is_empty());
        drop(q);

        // Change exactly one row → len == 1.
        world.get_mut::<Hp>(e1).unwrap().0 += 10;
        let q = Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr);
        assert_eq!(q.len(), 1);
        assert!(!q.is_empty());
        assert_eq!(q.iter().count(), 1, "len must agree with the actual iteration");
        drop(q);

        // Control: the unfiltered query still counts every row via the fast path.
        assert_eq!(Query::<&Hp>::new(&world).len(), 2);
    }

    /// `single()` — Bevy parity: 0 → NoEntities, 1 → Ok, 2+ → MultipleEntities.
    #[test]
    fn query_single() {
        let mut world = World::new();
        assert_eq!(
            Query::<&Hp>::new(&world).single().unwrap_err(),
            QuerySingleError::NoEntities
        );

        let e = world.spawn((Hp(42),));
        // Entity when needed — via the query shape (P1).
        let q = Query::<(Entity, &Hp)>::new(&world);
        let (got_e, hp) = q.single().unwrap();
        assert_eq!((got_e, hp.0), (e, 42));
        drop(q);

        // single_mut: mutation through Mut<T>.
        let mut q = Query::<&mut Hp>::new_mut(&mut world);
        let mut hp = q.single_mut().unwrap();
        hp.0 = 7;
        drop(q);
        assert_eq!(world.get::<Hp>(e), Some(&Hp(7)));

        world.spawn((Hp(1),));
        assert_eq!(
            Query::<&Hp>::new(&world).single().unwrap_err(),
            QuerySingleError::MultipleEntities
        );
    }

    /// `get(entity)` — random access within a query (P3, Bevy parity):
    /// O(1) by location, filters (archetype- and per-row) are applied.
    #[test]
    fn query_get_by_entity() {
        let mut world = World::new();
        let boss = world.spawn((Hp(100), Boss));
        let mob = world.spawn((Hp(10),));

        let q = Query::<&Hp, With<Boss>>::new(&world);
        assert_eq!(q.get(boss), Some(&Hp(100)));
        assert_eq!(q.get(mob), None, "does not match the With<Boss> filter");
        drop(q);

        // Per-row filter: Changed is applied in get() too.
        world.advance_change_tick();
        let lr = world.last_run_tick();
        world.get_mut::<Hp>(mob).unwrap().0 += 1;
        let q = Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr);
        assert_eq!(q.get(mob), Some(&Hp(11)));
        assert_eq!(q.get(boss), None, "boss did not change");
        drop(q);

        // get_mut: mutation through Mut<T>.
        let mut q = Query::<&mut Hp>::new_mut(&mut world);
        q.get_mut(boss).unwrap().0 = 1;
        drop(q);
        assert_eq!(world.get::<Hp>(boss), Some(&Hp(1)));
    }

    /// An archetype filter is compatible with dense iteration; data comes only
    /// from the filtered archetypes.
    #[test]
    fn query_filter_with_chunks() {
        let mut world = World::new();
        world.spawn((Hp(1), Boss));
        world.spawn((Hp(2),));

        let mut sum = 0;
        Query::<&Hp, With<Boss>>::new(&world).for_each_chunk(|_, hp| {
            sum += hp.iter().map(|h| h.0).sum::<u32>();
        });
        assert_eq!(sum, 1, "for_each_chunk respects the archetype filter");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::World;

    use crate::component::Component;

    struct A;
    impl Component for A {}
    struct B;
    impl Component for B {}

    #[test]
    fn without_exclude_mask_works() {
        let mut world = World::new();

        // Spawn an entity with only A
        let e1 = world.spawn((A,));
        // Spawn an entity with A and B
        let _e2 = world.spawn((A, B));
        // Spawn an entity with only B
        let e3 = world.spawn((B,));

        // Query<&A, Without<B>> must return only e1
        let query: Query<'_, '_, (Entity, &A, Without<B>)> = Query::new(&world);
        let results: Vec<_> = query.iter().map(|(e, _, _)| e).collect();
        assert_eq!(
            results,
            vec![e1],
            "Without<B> must exclude entities with B"
        );

        // Query<&B, Without<A>> must return only e3
        let query: Query<'_, '_, (Entity, &B, Without<A>)> = Query::new(&world);
        let results: Vec<_> = query.iter().map(|(e, _, _)| e).collect();
        assert_eq!(
            results,
            vec![e3],
            "Without<A> must exclude entities with A"
        );

        // Query<Without<A>, Without<B>> — empty result (all have at least one component)
        let query: Query<'_, '_, (Without<A>, Without<B>)> = Query::new(&world);
        assert!(query.is_empty(), "Without A and B nothing should remain");
    }

    #[test]
    fn without_with_large_world() {
        let mut world = World::new();

        // Spawn many entities with (A) and many with (A, B)
        let mut only_a = Vec::new();
        let mut with_b = Vec::new();

        for _ in 0..50 {
            only_a.push(world.spawn((A,)));
        }
        for _ in 0..50 {
            with_b.push(world.spawn((A, B)));
        }

        // Query<&A, Without<B>> — must get only entities with A and without B
        let query: Query<'_, '_, (Entity, &A, Without<B>)> = Query::new(&world);
        let results: Vec<_> = query.iter().map(|(e, _, _)| e).collect();

        assert_eq!(results.len(), 50, "There must be 50 entities with A and without B");
        for e in &results {
            assert!(only_a.contains(e), "The entity must be from only_a");
            assert!(!with_b.contains(e), "The entity must not be from with_b");
        }
    }

    #[derive(Debug)]
    struct Pos {
        x: f32,
    }
    impl Component for Pos {}

    /// C1: mutation through `Query<&mut T>` must make `Changed<T>` reliable
    /// (previously the change-tick was set only in `World::get_mut`).
    #[test]
    fn write_query_marks_changed() {
        let mut world = World::new();
        let target = world.spawn((Pos { x: 0.0 },));
        let _other = world.spawn((Pos { x: 100.0 },));

        // Baseline: the tick against which we measure "changes".
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        // Mutate ONLY target through Query<&mut Pos>.
        {
            let mut q: Query<'_, '_, &mut Pos> = Query::new_mut(&mut world);
            q.for_each_mut(|e, mut p| {
                if e == target {
                    p.x += 1.0;
                }
            });
        }

        // Changed<Pos> relative to last_run must return exactly target.
        let changed: Vec<_> =
            Query::<(Entity, crate::query::Changed<Pos>, &Pos)>::new_with_tick(&world, last_run)
                .iter()
                .map(|(e, _, _)| e)
                .collect();
        assert_eq!(
            changed,
            vec![target],
            "mutation through Query<&mut T> must mark Changed<T>"
        );
    }

    // ── PE-C2: per-column tick aggregates + archetype skip (CORE_ECONOMY) ──

    #[derive(Debug, PartialEq)]
    struct Val(i32);
    impl Component for Val {}
    #[derive(Debug)]
    struct Aux(i32);
    impl Component for Aux {}

    /// The skip must be invisible to semantics: the hot archetype still yields
    /// its changed rows while a static sibling archetype is ruled out by its
    /// aggregate (white-box assert on the upper bound).
    #[test]
    fn changed_skips_static_archetypes_but_finds_hot_rows() {
        let mut world = World::new();
        let hot = world.spawn((Val(0),));
        let cold = world.spawn((Val(1), Aux(0)));
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        world.get_mut::<Val>(hot).unwrap().0 += 1;

        let changed: Vec<_> =
            Query::<(Entity, Changed<Val>, &Val)>::new_with_tick(&world, last_run)
                .iter()
                .map(|(e, _, _)| e)
                .collect();
        assert_eq!(changed, vec![hot], "only the mutated row is Changed");

        // White-box: the static archetype's aggregate proves the skip fired.
        let loc = world.entity_location(cold).unwrap();
        let arch = &world.archetypes()[loc.archetype_id.as_usize()];
        let val_id = world.component_id_by_name(std::any::type_name::<Val>()).unwrap();
        let col = &arch.columns[arch.column_index(val_id).unwrap()];
        assert!(
            !col.max_change_tick().is_newer_than(last_run),
            "the static column's aggregate must not be newer than last_run"
        );
    }

    /// PE-C2 false-negative regress: a mutated row MOVED into another archetype
    /// (insert of a neighboring component) carries its fresh tick — the
    /// destination column aggregate must rise with it, or the change would
    /// vanish behind the archetype skip.
    #[test]
    fn archetype_move_keeps_changed_visible_through_skip() {
        let mut world = World::new();
        let e = world.spawn((Val(0),));
        // Season the DESTINATION archetype {Val, Aux} before the baseline, so
        // its aggregate is old news by the time the row moves in.
        let _seed = world.spawn((Val(9), Aux(9)));
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        // Mutate, then move the row into {Val, Aux} the same frame.
        world.get_mut::<Val>(e).unwrap().0 = 42;
        world.insert(e, Aux(1));

        let changed: Vec<_> =
            Query::<(Entity, Changed<Val>, &Val)>::new_with_tick(&world, last_run)
                .iter()
                .map(|(e, _, _)| e)
                .collect();
        assert_eq!(
            changed,
            vec![e],
            "a moved fresh-ticked row must survive the archetype skip"
        );
    }

    /// `Added<T>` uses its own aggregate: an old archetype is skipped, a fresh
    /// spawn is found.
    #[test]
    fn added_aggregate_skips_old_finds_fresh() {
        let mut world = World::new();
        let _old = world.spawn((Val(0),));
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        let fresh = world.spawn((Val(1), Aux(0)));

        let added: Vec<_> = Query::<(Entity, Added<Val>)>::new_with_tick(&world, last_run)
            .iter()
            .map(|(e, _)| e)
            .collect();
        assert_eq!(added, vec![fresh]);
    }

    /// `Or` skips only when EVERY matching branch skips: with only `Aux` hot,
    /// the `Changed<Val>` branch alone must not rule the archetype out.
    #[test]
    fn or_changed_does_not_skip_when_one_branch_is_hot() {
        let mut world = World::new();
        let e = world.spawn((Val(0), Aux(0)));
        let _static_sibling = world.spawn((Val(5),));
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        world.get_mut::<Aux>(e).unwrap().0 += 1;

        let hits: Vec<_> = Query::<(
            Entity,
            &Val,
            Or<(Changed<Val>, Changed<Aux>)>,
        )>::new_with_tick(&world, last_run)
            .iter()
            .map(|(e, _, _)| e)
            .collect();
        assert_eq!(hits, vec![e], "the hot Aux branch must keep the archetype");
    }

    // ── BENCH-REGRESS-0824: the aggregate is settled by the flush, not per row ──

    /// Column aggregate of `Val` in the archetype `e` lives in, as an upper
    /// bound the PE-C2 skip reads.
    fn val_aggregate(world: &World, e: Entity) -> Tick {
        let loc = world.entity_location(e).unwrap();
        let arch = &world.archetypes()[loc.archetype_id.as_usize()];
        let val_id = world.component_id_by_name(std::any::type_name::<Val>()).unwrap();
        arch.columns[arch.column_index(val_id).unwrap()].max_change_tick()
    }

    /// The PRECISION half of the trade. A write-shaped iteration that stamps
    /// nothing (`set_if_neq` with equal values) must leave the archetype
    /// skippable: settling the aggregate at the end of the archetype must ask
    /// whether a row was stamped, not whether the column was handed out. A
    /// conservative "raise when a write query touches the archetype" passes
    /// every other test in this file and fails exactly here.
    #[test]
    fn a_write_iteration_that_stamps_nothing_leaves_the_archetype_skippable() {
        let mut world = World::new();
        let e = world.spawn((Val(7),));
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        {
            let mut q: Query<'_, '_, &mut Val> = Query::new_mut(&mut world);
            q.for_each_mut(|_, mut v| {
                // Same value → no stamp, by set_if_neq's contract.
                v.set_if_neq(Val(7));
            });
        }

        assert!(
            !val_aggregate(&world, e).is_newer_than(last_run),
            "an iteration that stamped no row must not raise the column aggregate"
        );
        let changed: Vec<Entity> = Query::<(Entity, Changed<Val>)>::new_with_tick(&world, last_run)
            .iter()
            .map(|(e, _)| e)
            .collect();
        assert!(changed.is_empty(), "nothing was written, nothing is Changed");
    }

    /// The other half: one stamped row out of many, through the closure driver,
    /// must raise the aggregate — otherwise the skip swallows it forever.
    #[test]
    fn one_stamped_row_among_many_survives_the_deferred_settle() {
        let mut world = World::new();
        let ids: Vec<Entity> = (0..64).map(|i| world.spawn((Val(i),))).collect();
        let hot = ids[63];
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        {
            let mut q: Query<'_, '_, &mut Val> = Query::new_mut(&mut world);
            q.for_each_mut(|e, mut v| {
                if e == hot {
                    v.0 += 1;
                }
            });
        }

        assert!(
            val_aggregate(&world, hot).is_newer_than(last_run),
            "a stamped row must leave the aggregate above last_run"
        );
        let changed: Vec<Entity> = Query::<(Entity, Changed<Val>)>::new_with_tick(&world, last_run)
            .iter()
            .map(|(e, _)| e)
            .collect();
        assert_eq!(changed, vec![hot]);
    }

    /// The parallel driver settles per LEAF, and the leaves share nothing: every
    /// stamped row must still be visible after the split.
    #[test]
    fn par_iteration_settles_the_aggregate_for_every_leaf() {
        let mut world = World::new();
        let ids: Vec<Entity> = (0..4096).map(|i| world.spawn((Val(i),))).collect();
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        {
            let mut q: Query<'_, '_, &mut Val> = Query::new_mut(&mut world);
            q.par_for_each_mut(|_, mut v| {
                v.0 += 1;
            });
        }

        assert!(val_aggregate(&world, ids[0]).is_newer_than(last_run));
        let changed = Query::<(Entity, Changed<Val>)>::new_with_tick(&world, last_run)
            .iter()
            .count();
        assert_eq!(changed, ids.len(), "every parallel-written row stays Changed");
    }

    /// The settle is a DESTRUCTOR because a closure can leave the loop by
    /// unwinding: rows stamped before the panic are already changed, and an
    /// aggregate that never rose would hide them behind the skip for good.
    #[test]
    fn a_panic_mid_archetype_still_settles_the_aggregate() {
        let mut world = World::new();
        let ids: Vec<Entity> = (0..8).map(|i| world.spawn((Val(i),))).collect();
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut q: Query<'_, '_, (Entity, &mut Val)> = Query::new_mut(&mut world);
            q.for_each_mut(|e, (_, mut v)| {
                if e == ids[4] {
                    panic!("closure gives up mid-archetype");
                }
                v.0 += 1;
            });
        }));
        assert!(caught.is_err(), "the closure was supposed to panic");

        assert!(
            val_aggregate(&world, ids[0]).is_newer_than(last_run),
            "rows stamped before the unwind must leave the aggregate raised"
        );
        let changed = Query::<(Entity, Changed<Val>)>::new_with_tick(&world, last_run)
            .iter()
            .count();
        assert_eq!(changed, 4, "exactly the rows stamped before the panic");
    }

    /// C3: Bevy-like `&T` / `&mut T` syntax in queries.
    #[test]
    fn bevy_ref_syntax_query() {
        let mut world = World::new();
        let e = world.spawn((Pos { x: 1.0 },));

        // Read through &Pos, mutate through &mut Pos — as in Bevy.
        Query::<(&Pos,)>::new(&world).for_each(|_, (p,)| {
            assert_eq!(p.x, 1.0);
        });
        Query::<&mut Pos>::new_mut(&mut world).for_each_mut(|_, mut p| {
            p.x += 10.0;
        });
        assert_eq!(world.get::<Pos>(e).unwrap().x, 11.0);

        // &mut stamps the change-tick (like Write) — Changed is reliable.
        world.tick();
        let lr = world.current_tick();
        world.tick();
        Query::<&mut Pos>::new_mut(&mut world).for_each_mut(|_, mut p| {
            p.x += 1.0;
        });
        let changed = Query::<crate::query::Changed<Pos>>::new_with_tick(&world, lr)
            .iter()
            .count();
        assert_eq!(changed, 1, "&mut T must mark Changed like &mut T");
    }

    /// A pure read through `&mut T` without `DerefMut` must NOT mark it changed
    /// (the stamp happens only on a mutable dereference).
    #[test]
    fn write_query_read_only_no_change() {
        let mut world = World::new();
        let _e = world.spawn((Pos { x: 5.0 },));

        world.tick();
        let last_run = world.current_tick();
        world.tick();

        {
            let mut q: Query<'_, '_, &mut Pos> = Query::new_mut(&mut world);
            let mut sink = 0.0;
            q.for_each_mut(|_, p| {
                // Only Deref (read) — no DerefMut.
                sink += p.x;
            });
            std::hint::black_box(sink);
        }

        let changed_count = Query::<crate::query::Changed<Pos>>::new_with_tick(&world, last_run)
            .iter()
            .count();
        assert_eq!(changed_count, 0, "reading through &mut T must not mark Changed");
    }

    #[test]
    fn without_alone_query() {
        let mut world = World::new();

        let _e1 = world.spawn((A,));
        let e2 = world.spawn((B,));
        let _e3 = world.spawn((A, B));

        // Pure Without<A> — all entities without A
        let query: Query<'_, '_, (Entity, Without<A>)> = Query::new(&world);
        let results: Vec<_> = query.iter().map(|(e, _)| e).collect();
        assert_eq!(
            results,
            vec![e2],
            "Without<A> must return entities without A"
        );
    }

    #[test]
    fn maybe_optional_component_simple() {
        let mut world = World::new();
        // Every entity has both A and B — a single archetype
        world.spawn((A, B));
        world.spawn((A, B));

        let query: Query<'_, '_, (&A, Maybe<B>)> = Query::new(&world);
        let count = query.iter().count();
        assert_eq!(count, 2, "There must be 2 entities with A");
    }

    #[test]
    fn maybe_optional_component_mixed_archetypes() {
        let mut world = World::new();
        // Two archetypes: [A,B] and [A]
        world.spawn((A, B));
        world.spawn((A,));
        world.spawn((B,));

        let query: Query<'_, '_, (&A, Maybe<B>)> = Query::new(&world);
        let results: Vec<_> = query.iter().map(|(_, b)| b.is_some()).collect();

        assert_eq!(results.len(), 2, "There must be 2 entities with A");
        // e1 has A+B → b.is_some() == true
        // e2 has A → b.is_some() == false
        assert!(results[0] != results[1], "One must have B, the other not");
    }

    #[test]
    fn maybe_write_optional_mut() {
        let mut world = World::new();

        world.spawn((A, B));
        world.spawn((A,));

        // Optional write: those that have B — double them
        let mut query: Query<'_, '_, (&A, MaybeWrite<B>)> = Query::new_mut(&mut world);
        let results: Vec<_> = query
            .iter_mut()
            .map(|(_, b_opt)| b_opt.is_some())
            .collect();

        assert_eq!(results.len(), 2);
        let has_b_count = results.iter().filter(|b| **b).count();
        assert_eq!(has_b_count, 1, "Only one entity has B");
    }

    #[test]
    fn maybe_with_unregistered_component() {
        let mut world = World::new();
        // Register only A — B is not used
        world.spawn((A,));

        // Query<Maybe<B>> — B was never registered
        let query: Query<'_, '_, Maybe<B>> = Query::new(&world);
        // Must return the entity, but B will be None
        let results: Vec<_> = query.iter().collect();
        assert_eq!(results.len(), 1, "The entity without B must be returned");
        assert!(results[0].is_none(), "B must be None");
    }

    /// W2 regression: (Maybe<X>, &A) with an UNregistered X used to shift
    /// the ids — &A read the wrong segment and the query was falsely empty.
    /// The INVALID sentinel preserves the alignment.
    #[test]
    fn maybe_unregistered_does_not_misalign_following_ids() {
        struct NeverRegistered;
        impl Component for NeverRegistered {}

        let mut world = World::new();
        world.spawn((A,));
        world.spawn((A, B));

        let query: Query<'_, '_, (Maybe<NeverRegistered>, &A)> = Query::new(&world);
        assert_eq!(
            query.iter().count(),
            2,
            "an unregistered Maybe must not empty the query"
        );
    }

    // ── Or<> (W2-5) ────────────────────────────────────────────

    #[test]
    fn or_changed_matches_either_branch() {
        let mut world = World::new();
        let ea = world.spawn((Pos { x: 0.0 }, A));
        let eb = world.spawn((Pos { x: 0.0 }, B));
        let _ec = world.spawn((Pos { x: 0.0 },));

        #[derive(Debug)]
        struct Marker2(f32);
        impl Component for Marker2 {}
        let em = world.spawn((Pos { x: 0.0 }, Marker2(0.0)));

        world.tick();
        let last_run = world.current_tick();
        world.tick();

        // Mutate Pos on ea and Marker2 on em — catch Or<(Changed<Pos>, Changed<Marker2>)>.
        if let Some(mut p) = world.get_mut::<Pos>(ea) {
            p.x = 1.0;
        }
        if let Some(mut m) = world.get_mut::<Marker2>(em) {
            m.0 = 1.0;
        }

        let hits: Vec<_> = Query::<(
            Entity,
            &Pos,
            Or<(Changed<Pos>, Changed<Marker2>)>,
        )>::new_with_tick(&world, last_run)
        .iter()
        .map(|(e, _, _)| e)
        .collect();

        assert!(hits.contains(&ea), "the Changed<Pos> branch");
        assert!(hits.contains(&em), "the Changed<Marker2> branch");
        assert!(!hits.contains(&eb), "B did not change");
        assert_eq!(hits.len(), 2);
    }

    /// A13: `World::get_mut` hands out a `Mut<T>` that stamps the change-tick
    /// LAZILY — read-only access does NOT mark the component `Changed`, only an
    /// actual mutation does. Before the fix `get_mut` stamped eagerly, so merely
    /// touching a component produced a false `Changed<T>`.
    #[test]
    fn a13_get_mut_is_lazy_about_change_detection() {
        let mut world = World::new();
        let e_read = world.spawn((Pos { x: 5.0 },));
        let e_write = world.spawn((Pos { x: 5.0 },));

        world.tick();
        let last_run = world.current_tick();
        world.tick();

        // Read-only: obtain the Mut and Deref-read it, but never DerefMut.
        if let Some(m) = world.get_mut::<Pos>(e_read) {
            assert_eq!(m.x, 5.0); // Deref (read) — must NOT mark Changed
        }
        // Mutating: DerefMut stamps the change-tick.
        if let Some(mut m) = world.get_mut::<Pos>(e_write) {
            m.x = 9.0;
        }

        let changed: Vec<_> = Query::<(Entity, &Pos, Changed<Pos>)>::new_with_tick(
            &world, last_run,
        )
        .iter()
        .map(|(e, _, _)| e)
        .collect();

        assert!(
            changed.contains(&e_write),
            "a mutated component must be Changed"
        );
        assert!(
            !changed.contains(&e_read),
            "read-only get_mut must NOT mark Changed (A13)"
        );
    }

    /// `Mut::set_if_neq`: an equal value stamps NOTHING (the per-frame status
    /// writer stays honest — IDLE_POWER: a static frame must read as clean);
    /// a differing value writes and stamps.
    #[test]
    fn set_if_neq_stamps_only_on_difference() {
        #[derive(PartialEq)]
        struct Label(String);
        impl Component for Label {}

        let mut world = World::new();
        let e_same = world.spawn((Label("idle".into()),));
        let e_diff = world.spawn((Label("idle".into()),));
        world.tick();
        let last_run = world.current_tick();
        world.tick();

        assert!(!world
            .get_mut::<Label>(e_same)
            .expect("alive")
            .set_if_neq(Label("idle".into())));
        assert!(world
            .get_mut::<Label>(e_diff)
            .expect("alive")
            .set_if_neq(Label("busy".into())));

        let changed: Vec<_> =
            Query::<(Entity, &Label, Changed<Label>)>::new_with_tick(&world, last_run)
                .iter()
                .map(|(e, _, _)| e)
                .collect();
        assert!(changed.contains(&e_diff), "a real write must be Changed");
        assert!(
            !changed.contains(&e_same),
            "an equal set_if_neq must NOT mark Changed"
        );
    }

    #[test]
    fn or_with_matches_archetype_union() {
        let mut world = World::new();
        let ea = world.spawn((Pos { x: 0.0 }, A));
        let eb = world.spawn((Pos { x: 0.0 }, B));
        let none = world.spawn((Pos { x: 0.0 },));

        let hits: Vec<_> = Query::<(Entity, &Pos, Or<(With<A>, With<B>)>)>::new(&world)
            .iter()
            .map(|(e, _, _)| e)
            .collect();
        assert!(hits.contains(&ea) && hits.contains(&eb));
        assert!(!hits.contains(&none));
    }

    /// An Or branch with an unregistered component is dead, but does NOT empty
    /// the query — the other branch still works (and does not crash on
    /// fetch_state).
    #[test]
    fn or_with_unregistered_branch_is_dead_not_fatal() {
        struct NeverRegistered;
        impl Component for NeverRegistered {}

        let mut world = World::new();
        let ea = world.spawn((Pos { x: 0.0 }, A));
        let _e = world.spawn((Pos { x: 0.0 },));

        let hits: Vec<_> =
            Query::<(Entity, &Pos, Or<(With<NeverRegistered>, With<A>)>)>::new(&world)
                .iter()
                .map(|(e, _, _)| e)
                .collect();
        assert_eq!(hits, vec![ea]);
    }

    /// Or in CachedQuery: `(Or<(With<A>,)>, With<B>)` and `Or<(With<A>, With<B>)>`
    /// have the same ids but different semantics — the group markers in the cache
    /// key must separate them into different entries.
    #[test]
    fn or_cache_key_distinguishes_grouping() {
        let mut world = World::new();
        let _only_a = world.spawn((A,));
        let both = world.spawn((A, B));

        // (Or<(With<A>,)>, With<B>) ≡ With<A> AND With<B> → only both
        let strict: Vec<_> = world
            .query::<(Entity, Or<(With<A>,)>, With<B>)>()
            .iter()
            .map(|(e, _, _)| e)
            .collect();
        assert_eq!(strict, vec![both]);

        // Or<(With<A>, With<B>)> → both entities
        let union_count = world.query::<Or<(With<A>, With<B>)>>().iter().count();
        assert_eq!(union_count, 2);
    }

    #[test]
    fn maybe_tuple_integration() {
        let mut world = World::new();

        #[derive(Debug, PartialEq)]
        struct C(u32);
        impl Component for C {}
        #[derive(Debug, PartialEq)]
        struct D(u32);
        impl Component for D {}

        let _e1 = world.spawn((A, C(1)));
        let _e2 = world.spawn((B, D(2)));

        // (Maybe<A>, Maybe<C>) — every entity
        let query: Query<'_, '_, (Maybe<A>, Maybe<C>)> = Query::new(&world);
        let results: Vec<_> = query
            .iter()
            .map(|(a, c)| (a.is_some(), c.is_some()))
            .collect();

        // There must be 2 entities
        assert_eq!(results.len(), 2);
        // e1: A=Some, C=Some
        assert!(results[0].0 && results[0].1);
        // e2: A=None, C=None
        assert!(!results[1].0 && !results[1].1);
    }
}

// ── Dynamic query tests ────────────────────────────────────────

#[cfg(test)]
mod dyn_query_tests {
    use super::*;
    use crate::component::Component;
    use crate::world::World;

    #[derive(Debug, PartialEq)]
    struct Hp(u32);
    impl Component for Hp {}
    #[derive(Debug, PartialEq)]
    struct Mana(u32);
    impl Component for Mana {}
    struct Boss;
    impl Component for Boss {}
    /// Never spawned/registered in these tests.
    struct Ghost;
    impl Component for Ghost {}

    fn type_name<T>() -> &'static str {
        std::any::type_name::<T>()
    }

    #[test]
    fn dyn_read_by_name_iter_typed_and_untyped() {
        let mut world = World::new();
        let a = world.spawn((Hp(100), Mana(50)));
        let b = world.spawn((Hp(10),));
        let _c = world.spawn((Mana(5),));

        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
        let q = world
            .query_builder()
            .read_name(type_name::<Hp>())
            .build()
            .unwrap();
        assert_eq!(q.reads(), &[hp_id]);
        assert_eq!(q.count(), 2);

        let mut seen: Vec<(Entity, u32)> = q
            .iter()
            .map(|item| (item.entity(), item.get::<Hp>(hp_id).unwrap().0))
            .collect();
        seen.sort_by_key(|(_, hp)| *hp);
        assert_eq!(seen, vec![(b, 10), (a, 100)]);

        // Untyped pointer access sees the same bytes.
        let item = q.get(a).unwrap();
        let ptr = item.get_ptr(hp_id).unwrap();
        // SAFETY: hp_id is registered as Hp; the shared &World borrow is live.
        let via_ptr = unsafe { &*(ptr as *const Hp) };
        assert_eq!(via_ptr, &Hp(100));
    }

    #[test]
    fn dyn_unknown_name_is_loud() {
        let world = World::new();
        let err = world
            .query_builder()
            .read_name("does::not::Exist")
            .build()
            .unwrap_err();
        assert_eq!(err, DynQueryError::UnknownComponent("does::not::Exist".into()));
        // The non-Result matching path degrades to "matches nothing".
        assert!(world
            .query_builder()
            .read_name("does::not::Exist")
            .matching_archetype_ids()
            .is_empty());
    }

    /// Regression: an unregistered *typed* term used to be silently DROPPED,
    /// making the query match MORE than requested. It must match nothing.
    #[test]
    fn dyn_unregistered_typed_read_matches_nothing() {
        let mut world = World::new();
        world.spawn((Hp(1),));

        let q = world.query_builder().read::<Hp>().read::<Ghost>();
        assert!(q.matching_archetype_ids().is_empty());
        assert_eq!(q.build().unwrap().count(), 0);

        // Excluding an unregistered component is vacuously satisfied.
        let q = world.query_builder().read::<Hp>().exclude::<Ghost>();
        assert_eq!(q.build().unwrap().count(), 1);
    }

    #[test]
    fn dyn_with_and_exclude_filters() {
        let mut world = World::new();
        let boss = world.spawn((Hp(100), Mana(50), Boss));
        let mob = world.spawn((Hp(10), Mana(5)));

        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();

        let q = world
            .query_builder()
            .read_id(hp_id)
            .with::<Boss>()
            .build()
            .unwrap();
        let seen: Vec<Entity> = q.iter().map(|i| i.entity()).collect();
        assert_eq!(seen, vec![boss]);

        let q = world
            .query_builder()
            .read_id(hp_id)
            .exclude::<Boss>()
            .build()
            .unwrap();
        let seen: Vec<Entity> = q.iter().map(|i| i.entity()).collect();
        assert_eq!(seen, vec![mob]);
    }

    #[test]
    fn dyn_point_get_respects_filter_and_liveness() {
        let mut world = World::new();
        let boss = world.spawn((Hp(100), Boss));
        let mob = world.spawn((Hp(10),));
        let dead = world.spawn((Hp(1), Boss));
        world.despawn(dead);

        let q = world
            .query_builder()
            .read::<Hp>()
            .with::<Boss>()
            .build()
            .unwrap();
        assert!(q.get(boss).is_some());
        assert!(q.get(mob).is_none()); // archetype not matched
        assert!(q.get(dead).is_none()); // dead entity

        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
        assert_eq!(q.get(boss).unwrap().get::<Hp>(hp_id).unwrap().0, 100);
    }

    #[test]
    fn dyn_write_build_is_rejected() {
        let mut world = World::new();
        world.spawn((Hp(1),));
        let err = world.query_builder().write::<Hp>().build().unwrap_err();
        assert_eq!(err, DynQueryError::WriteNotSupported);
        // Matching-only usage keeps working for write terms.
        assert_eq!(
            world.query_builder().write::<Hp>().matching_archetype_ids().len(),
            1
        );
    }

    #[test]
    fn dyn_typed_get_type_mismatch_returns_none() {
        let mut world = World::new();
        world.set_error_mode(crate::ErrorMode::Silent);
        let e = world.spawn((Hp(1), Mana(2)));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
        let mana_id = world.component_id_by_name(type_name::<Mana>()).unwrap();

        let q = world.query_builder().read_id(hp_id).build().unwrap();
        let item = q.get(e).unwrap();
        // Wrong T for the id — None, never a reinterpreted value, and an error reported through
        // the world's handler (a caller bug: counted, and a panic in strict mode).
        assert!(item.get::<Mana>(hp_id).is_none());
        assert_eq!(world.error_handler().counts().error, 1);
        // Component present on the archetype but not requested: still readable
        // (read path over shared &World — access is per-archetype, like Bevy's
        // FilteredEntityRef it is bounded by what the entity actually has).
        assert_eq!(item.get::<Mana>(mana_id).unwrap().0, 2);
        // Component id the archetype lacks → None.
        let boss_arch_missing = world.query_builder().read_id(hp_id).build().unwrap();
        let item = boss_arch_missing.get(e).unwrap();
        assert!(item.get_ptr(ComponentId::INVALID).is_none());
    }

    #[test]
    fn dyn_zst_component_typed_get() {
        let mut world = World::new();
        let e = world.spawn((Hp(1), Boss));
        let boss_id = world.component_id_by_name(type_name::<Boss>()).unwrap();

        let q = world.query_builder().with_id(boss_id).read::<Hp>().build().unwrap();
        let item = q.get(e).unwrap();
        // ZST: typed get works (dangling aligned pointer is fine for a ZST ref).
        assert!(item.get::<Boss>(boss_id).is_some());
        // Untyped pointer exists but is a sentinel — callers must not read it.
        assert!(item.get_ptr(boss_id).is_some());
    }

    #[test]
    fn dyn_iter_spans_multiple_archetypes() {
        let mut world = World::new();
        world.spawn((Hp(1),));
        world.spawn((Hp(2), Mana(1)));
        world.spawn((Hp(3), Boss));
        world.spawn((Mana(9),));

        let q = world.query_builder().read::<Hp>().build().unwrap();
        assert!(q.archetype_ids().len() >= 3);
        assert_eq!(q.count(), 3);
        let sum: u32 = (&q)
            .into_iter()
            .map(|i| {
                let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
                i.get::<Hp>(hp_id).unwrap().0
            })
            .sum();
        assert_eq!(sum, 6);
        assert!(!q.is_empty());
    }

    /// S8: relation terms on the dynamic query — a per-entity post-filter that a
    /// typed query cannot express at runtime.
    #[test]
    fn dyn_query_relation_terms() {
        use crate::relations::{ChildOf, RelationKind};

        let mut world = World::new();
        let p1 = world.spawn((Hp(1),));
        let p2 = world.spawn((Hp(2),));
        let a = world.spawn((Hp(10),));
        let b = world.spawn((Hp(11),));
        let c = world.spawn((Hp(12),));
        let d = world.spawn((Hp(13),)); // no parent
        world.add_relation(a, ChildOf, p1);
        world.add_relation(b, ChildOf, p1);
        world.add_relation(c, ChildOf, p2);

        // with_relation: Hp entities that are ChildOf p1 → {a, b}.
        let q = world
            .query_builder()
            .read::<Hp>()
            .with_relation(ChildOf, p1)
            .build()
            .unwrap();
        let ids: std::collections::HashSet<_> = q.iter().map(|i| i.entity()).collect();
        assert_eq!(ids, std::collections::HashSet::from([a, b]));
        assert_eq!(q.count(), 2);
        assert!(!q.is_empty());

        // with_any_relation: Hp entities with ANY ChildOf → {a, b, c}.
        let q = world
            .query_builder()
            .read::<Hp>()
            .with_any_relation(ChildOf)
            .build()
            .unwrap();
        assert_eq!(q.count(), 3);

        // without_relation: Hp entities NOT ChildOf p1 → p1, p2, c, d.
        let q = world
            .query_builder()
            .read::<Hp>()
            .without_relation(ChildOf, p1)
            .build()
            .unwrap();
        let got: std::collections::HashSet<_> = q.iter().map(|i| i.entity()).collect();
        assert!(!got.contains(&a) && !got.contains(&b));
        assert!(got.contains(&c) && got.contains(&d) && got.contains(&p1) && got.contains(&p2));

        // get(): point lookup honors the relation term.
        let q = world
            .query_builder()
            .read::<Hp>()
            .with_relation(ChildOf, p1)
            .build()
            .unwrap();
        assert!(q.get(a).is_some());
        assert!(q.get(c).is_none(), "c is ChildOf p2, not p1");

        // A never-used relation kind: a REQUIRED term matches nothing…
        #[derive(Clone, Copy)]
        struct Likes;
        impl RelationKind for Likes {}
        let q = world
            .query_builder()
            .read::<Hp>()
            .with_any_relation(Likes)
            .build()
            .unwrap();
        assert_eq!(q.count(), 0, "never-used kind matches nothing");
        // …while an ABSENCE term is trivially satisfied (all 6 Hp entities).
        let q = world
            .query_builder()
            .read::<Hp>()
            .without_relation(Likes, p1)
            .build()
            .unwrap();
        assert_eq!(q.count(), 6);

        // Write path: with_relation filters `for_each_mut`.
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
        let mut q = world
            .query_builder_mut()
            .write::<Hp>()
            .with_relation(ChildOf, p1)
            .build()
            .unwrap();
        assert_eq!(q.count(), 2);
        q.for_each_mut(|mut item| {
            item.get_mut::<Hp>(hp_id).unwrap().0 += 100;
        });
        assert_eq!(world.get::<Hp>(a), Some(&Hp(110)));
        assert_eq!(world.get::<Hp>(b), Some(&Hp(111)));
        assert_eq!(world.get::<Hp>(c), Some(&Hp(12)), "c untouched (ChildOf p2)");
    }

    // ── Dynamic WRITE path ──────────────────────────────────────

    #[test]
    fn dyn_write_for_each_mut_typed_and_untyped() {
        let mut world = World::new();
        let a = world.spawn((Hp(100), Mana(50)));
        let b = world.spawn((Hp(10),));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();

        let mut q = world
            .query_builder_mut()
            .write_name(type_name::<Hp>())
            .build()
            .unwrap();
        assert_eq!(q.writes(), &[hp_id]);
        assert_eq!(q.count(), 2);

        // Typed mutation.
        q.for_each_mut(|mut item| {
            item.get_mut::<Hp>(hp_id).unwrap().0 += 1;
        });
        assert_eq!(world.get::<Hp>(a), Some(&Hp(101)));
        assert_eq!(world.get::<Hp>(b), Some(&Hp(11)));

        // Untyped mutation through the raw pointer.
        let mut q = world.query_builder_mut().write_id(hp_id).build().unwrap();
        q.for_each_mut(|mut item| {
            let ptr = item.get_mut_ptr(hp_id).unwrap();
            // SAFETY: hp_id is registered as Hp; exclusive access via the query.
            unsafe {
                (*(ptr as *mut Hp)).0 += 1000;
            }
        });
        assert_eq!(world.get::<Hp>(a), Some(&Hp(1101)));
    }

    /// S7: a mutable accessor refuses any component the query did NOT declare as
    /// a write — the write declaration is enforced, not decorative. A
    /// read-declared component cannot be obtained mutably (typed or untyped),
    /// while shared read of it still works.
    #[test]
    fn dyn_write_gate_refuses_undeclared_write() {
        let mut world = World::new();
        let a = world.spawn((Hp(100), Mana(50)));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
        let mana_id = world.component_id_by_name(type_name::<Mana>()).unwrap();

        let mut q = world
            .query_builder_mut()
            .write::<Hp>()
            .read::<Mana>()
            .build()
            .unwrap();

        q.for_each_mut(|mut item| {
            // Declared write: allowed.
            item.get_mut::<Hp>(hp_id).unwrap().0 += 1;
            // Read-declared (not a write): refused — typed and untyped.
            assert!(
                item.get_mut::<Mana>(mana_id).is_none(),
                "read-declared Mana must not be writable"
            );
            assert!(
                item.get_mut_ptr(mana_id).is_none(),
                "read-declared Mana must not yield a mut ptr"
            );
            // Shared read of Mana still works.
            assert_eq!(item.get::<Mana>(mana_id).map(|m| m.0), Some(50));
        });

        assert_eq!(world.get::<Hp>(a), Some(&Hp(101)));
        assert_eq!(
            world.get::<Mana>(a),
            Some(&Mana(50)),
            "Mana untouched — undeclared write refused"
        );
    }

    /// B3a: a WRITE query built from a SHARED `&World` via
    /// `query_builder_mut_declared` (the runtime-declared / scripting path) writes
    /// its declared component through interior mutability — WITHOUT ever forming a
    /// `&mut World` — and the S7 gate still refuses an undeclared write. This is
    /// the primitive that makes a phase-B NonSend script system sound while the
    /// parallel stage holds only `&World`.
    #[test]
    fn dyn_write_from_declared_cell_writes_and_gates() {
        let mut world = World::new();
        let a = world.spawn((Hp(100), Mana(50)));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
        let mana_id = world.component_id_by_name(type_name::<Mana>()).unwrap();

        // A SHARED borrow only — as a concurrent parallel stage would hold.
        let world_ref: &World = &world;
        // SAFETY: this is the sole accessor of Hp in this test; the contract that
        // the scheduler would otherwise enforce is trivially met here.
        let mut q = unsafe { world_ref.query_builder_mut_declared() }
            .write_id(hp_id)
            .read_id(mana_id)
            .build()
            .unwrap();
        assert_eq!(q.writes(), &[hp_id]);

        q.for_each_mut(|mut item| {
            // Declared write applied through the interior-mutable column.
            item.get_mut::<Hp>(hp_id).unwrap().0 += 5;
            // Shared read of the read-declared component still works.
            assert_eq!(item.get::<Mana>(mana_id).map(|m| m.0), Some(50));
            // S7: an undeclared write is refused even on the shared-cell path.
            assert!(
                item.get_mut_ptr(mana_id).is_none(),
                "read-declared Mana must not yield a mut ptr on the declared-cell path"
            );
        });

        assert_eq!(
            world.get::<Hp>(a),
            Some(&Hp(105)),
            "declared write via the shared-&World cell persisted"
        );
        assert_eq!(world.get::<Mana>(a), Some(&Mana(50)), "undeclared write refused");
    }

    #[test]
    fn dyn_write_marks_changed() {
        let mut world = World::new();
        let e = world.spawn((Hp(1),));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();

        world.advance_change_tick();
        let lr = world.last_run_tick();
        world.advance_change_tick();

        // Nothing changed since `lr` yet.
        assert_eq!(
            Query::<&Hp, Changed<Hp>>::new_with_tick(&world, lr).iter().count(),
            0
        );

        world
            .query_builder_mut()
            .write_id(hp_id)
            .build()
            .unwrap()
            .for_each_mut(|mut item| {
                item.get_mut::<Hp>(hp_id).unwrap().0 = 42;
            });

        // The dynamic write stamped the change tick.
        let changed: Vec<Entity> = Query::<Entity, Changed<Hp>>::new_with_tick(&world, lr)
            .iter()
            .collect();
        assert_eq!(changed, vec![e]);
        assert_eq!(world.get::<Hp>(e), Some(&Hp(42)));
    }

    /// S8: a dynamic `Changed` filter matches only rows whose component changed
    /// since the baseline — parity with the typed `Changed<T>` filter, but
    /// expressible at runtime (editor change-polling / reactive scripting).
    #[test]
    fn dyn_changed_filter_matches_typed() {
        let mut world = World::new();
        let a = world.spawn((Hp(1),));
        let _b = world.spawn((Hp(2),));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();

        world.advance_change_tick();
        let lr = world.last_run_tick();
        world.advance_change_tick();

        // Nothing changed since `lr`.
        let q = world.query_builder().changed::<Hp>().since(lr).build().unwrap();
        assert_eq!(q.count(), 0);

        // Mutate `a` via the dynamic write path (stamps the change tick).
        world
            .query_builder_mut()
            .write_id(hp_id)
            .build()
            .unwrap()
            .get_mut(a)
            .unwrap()
            .get_mut::<Hp>(hp_id)
            .unwrap()
            .0 = 99;

        let q = world.query_builder().changed::<Hp>().since(lr).build().unwrap();
        let hits: Vec<Entity> = q.iter().map(|it| it.entity()).collect();
        assert_eq!(hits, vec![a], "only the changed entity matches");
        assert_eq!(q.count(), 1);
        // Same set as the typed filter.
        let typed: Vec<Entity> =
            Query::<Entity, Changed<Hp>>::new_with_tick(&world, lr).iter().collect();
        assert_eq!(hits, typed, "dynamic Changed == typed Changed");
    }

    /// S8: a dynamic `Added` filter matches rows whose component was ADDED since
    /// the baseline (added tick), not mere mutation.
    #[test]
    fn dyn_added_filter() {
        let mut world = World::new();
        let old = world.spawn((Hp(1),));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();

        world.advance_change_tick();
        let lr = world.last_run_tick();
        world.advance_change_tick();

        // A freshly spawned entity has Hp ADDED after `lr`.
        let fresh = world.spawn((Hp(2),));
        let q = world.query_builder().added::<Hp>().since(lr).build().unwrap();
        assert_eq!(q.iter().map(|it| it.entity()).collect::<Vec<_>>(), vec![fresh]);

        // Mutating the OLD entity marks Changed, NOT Added — the filter ignores it.
        world
            .query_builder_mut()
            .write_id(hp_id)
            .build()
            .unwrap()
            .get_mut(old)
            .unwrap()
            .get_mut::<Hp>(hp_id)
            .unwrap()
            .0 = 5;
        let q = world.query_builder().added::<Hp>().since(lr).build().unwrap();
        assert_eq!(
            q.iter().map(|it| it.entity()).collect::<Vec<_>>(),
            vec![fresh],
            "mutation is not an add"
        );
    }

    /// S8: `DynItem::changed_since` is the whole-entity value probe (any component
    /// mutated/added since a baseline), and `World::entity_archetype_index` is the
    /// stable structural identity that catches the removals the tick probe cannot —
    /// together the primitives an editor inspector uses to cache its value tree.
    #[test]
    fn dyn_item_changed_since_and_archetype_index() {
        let mut world = World::new();
        let e = world.spawn((Hp(1), Mana(10)));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();

        world.advance_change_tick();
        let base = world.current_tick(); // the reader's baseline
        world.advance_change_tick();

        // Nothing on the entity changed strictly after `base`.
        let item = world.query_builder().build().unwrap().get(e).unwrap();
        assert!(!item.changed_since(base), "no component changed since the baseline");

        // Mutate one component through the dynamic write path (stamps its change tick).
        world
            .query_builder_mut()
            .write_id(hp_id)
            .build()
            .unwrap()
            .get_mut(e)
            .unwrap()
            .get_mut::<Hp>(hp_id)
            .unwrap()
            .0 = 99;
        let item = world.query_builder().build().unwrap().get(e).unwrap();
        assert!(item.changed_since(base), "the whole-entity probe sees the mutation");

        // Removing a component is a structural move — a new (append-only) archetype index,
        // which the value probe alone cannot observe (survivors keep their ticks).
        let before = world.entity_archetype_index(e).unwrap();
        assert!(world.remove::<Mana>(e));
        let after = world.entity_archetype_index(e).unwrap();
        assert_ne!(before, after, "losing a component moves the archetype");

        // A dead entity has no archetype index.
        assert!(world.despawn(e));
        assert_eq!(world.entity_archetype_index(e), None);
    }

    #[test]
    fn dyn_write_aliased_is_loud() {
        let mut world = World::new();
        world.spawn((Hp(1),));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
        let err = world
            .query_builder_mut()
            .write_id(hp_id)
            .write_id(hp_id)
            .build()
            .unwrap_err();
        assert_eq!(err, DynQueryError::AliasedWrite(hp_id));
    }

    #[test]
    fn dyn_write_unknown_name_is_loud() {
        let mut world = World::new();
        world.spawn((Hp(1),));
        let err = world
            .query_builder_mut()
            .write_name("nope::Nope")
            .build()
            .unwrap_err();
        assert_eq!(err, DynQueryError::UnknownComponent("nope::Nope".into()));
    }

    #[test]
    fn dyn_write_read_build_rejects_write_terms() {
        let mut world = World::new();
        world.spawn((Hp(1),));
        // The READ builder still rejects write terms (points at query_builder_mut).
        let err = world.query_builder().write::<Hp>().build().unwrap_err();
        assert_eq!(err, DynQueryError::WriteNotSupported);
    }

    #[test]
    fn dyn_write_get_mut_point_lookup_and_filter() {
        let mut world = World::new();
        let boss = world.spawn((Hp(100), Boss));
        let mob = world.spawn((Hp(10),));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();

        let mut q = world
            .query_builder_mut()
            .write_id(hp_id)
            .with::<Boss>()
            .build()
            .unwrap();
        // Point-mutate the boss; the mob is filtered out.
        q.get_mut(boss).unwrap().get_mut::<Hp>(hp_id).unwrap().0 = 7;
        assert!(q.get_mut(mob).is_none());
        assert_eq!(world.get::<Hp>(boss), Some(&Hp(7)));
        assert_eq!(world.get::<Hp>(mob), Some(&Hp(10)));
    }

    #[test]
    fn dyn_write_mixed_read_and_write_terms() {
        let mut world = World::new();
        let e = world.spawn((Hp(3), Mana(10)));
        let hp_id = world.component_id_by_name(type_name::<Hp>()).unwrap();
        let mana_id = world.component_id_by_name(type_name::<Mana>()).unwrap();

        let mut q = world
            .query_builder_mut()
            .read_id(hp_id)
            .write_id(mana_id)
            .build()
            .unwrap();
        q.for_each_mut(|mut item| {
            // Read Hp, scale Mana by it. Sequential accessors (one &mut at a time).
            let hp = item.get::<Hp>(hp_id).unwrap().0;
            item.get_mut::<Mana>(mana_id).unwrap().0 *= hp;
        });
        assert_eq!(world.get::<Mana>(e), Some(&Mana(30)));
    }

    /// S1 part 2 (concurrency vector): write iteration is confined to the
    /// `&mut self` accessors (`iter_mut`/`for_each_mut`/`par_for_each_mut`),
    /// while `&self` iteration (`iter`/`for_each`) is bound to
    /// `ReadOnlyWorldQuery`. This keeps a shared `&Query`/`&CachedQuery` (both
    /// `Sync`) from handing out `Mut<T>` to two scoped threads at once. The
    /// read/write split must stay behavior-preserving: same rows visited, same
    /// mutations applied.
    #[test]
    fn s1_read_write_accessor_split() {
        let mut world = World::new();
        for i in 0u32..8 {
            world.spawn((Hp(i),));
        }

        // Exclusive `&mut self` write iteration mutates every row.
        Query::<&mut Hp>::new_mut(&mut world).for_each_mut(|_, mut hp| hp.0 += 100);
        // `iter_mut` yields `Mut<T>` too (bump a second time via the iterator).
        for mut hp in Query::<&mut Hp>::new_mut(&mut world).iter_mut() {
            hp.0 += 1000;
        }

        // Read-only `&self` iteration observes the writes; sum is stable.
        let sum: u32 = Query::<&Hp>::new(&world).iter().map(|hp| hp.0).sum();
        // Σ i + 8*(100+1000) = 28 + 8800.
        assert_eq!(sum, 28 + 8800);

        let mut via_for_each = 0u32;
        Query::<&Hp>::new(&world).for_each(|_, hp| via_for_each += hp.0);
        assert_eq!(via_for_each, sum);
    }
}

/// Per-block change-tick bounds: a `Changed<T>` scan skips 256-row blocks whose bound proves no
/// row changed. The bounds may only ever err on the high side, so the test of the whole mechanism
/// is that the scan answers EXACTLY what a row-by-row reading of the ticks answers, under every
/// road that writes a row tick or moves a row.
#[cfg(test)]
mod block_ticks {
    use super::*;
    use crate::component::Component;
    use crate::world::{ChunkConfig, World};
    use std::sync::Mutex;

    #[derive(Clone, Copy, Debug)]
    struct Val(u32);
    impl Component for Val {}

    /// Zero-sized: inserting and removing it moves rows between archetypes.
    #[derive(Clone, Copy, Debug)]
    struct Mark;
    impl Component for Mark {}

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn one_in(&mut self, n: u64) -> bool {
            self.next().is_multiple_of(n)
        }
    }

    /// The reference: the entities whose `Val` tick is newer than `last_run`, read row by row.
    fn changed_by_rows(world: &World, last_run: Tick) -> Vec<Entity> {
        let id = world.component_id::<Val>().unwrap();
        let mut out = Vec::new();
        for arch in &world.archetypes {
            let Some(c) = arch.column_index(id) else { continue };
            let col = &arch.columns[c];
            for (row, &entity) in arch.entities.iter().enumerate() {
                if col.get_tick(row).is_newer_than(last_run) {
                    out.push(entity);
                }
            }
        }
        out.sort_by_key(|e| (e.index, e.generation));
        out
    }

    fn changed_by_query(world: &World, last_run: Tick) -> Vec<Entity> {
        let mut out = Vec::new();
        Query::<Entity, Changed<Val>>::new_with_tick(world, last_run).for_each(|e, _| out.push(e));
        out.sort_by_key(|e| (e.index, e.generation));
        out
    }

    fn changed_by_par_query(world: &World, last_run: Tick) -> Vec<Entity> {
        let out = Mutex::new(Vec::new());
        Query::<Entity, Changed<Val>>::new_with_tick(world, last_run)
            .par_for_each(|e, _| out.lock().unwrap().push(e));
        let mut out = out.into_inner().unwrap();
        out.sort_by_key(|e| (e.index, e.generation));
        out
    }

    fn assert_every_bound(world: &World) {
        let id = world.component_id::<Val>().unwrap();
        for arch in &world.archetypes {
            if let Some(c) = arch.column_index(id) {
                arch.columns[c].assert_block_bounds();
            }
        }
    }

    /// Parallel leaves of 37..100 rows: they straddle block boundaries, so two leaves settle one
    /// block, and every leaf is smaller than a block.
    fn small_leaves(world: &mut World) {
        world.set_chunk_config(ChunkConfig {
            min_entities_per_thread: 1,
            dynamic_min_chunk: 37,
            max_chunk_size: 100,
            auto_serial_fallback: false,
            ..ChunkConfig::default()
        });
    }

    #[test]
    fn a_changed_scan_answers_what_the_row_ticks_answer_under_every_write_road() {
        let mut world = World::new();
        small_leaves(&mut world);
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        // Under Miri a small world: three blocks and a few rounds still cross every road, and the
        // parallel leaves still straddle blocks (the races Miri is there to see).
        let (rows, rounds) = if cfg!(miri) { (600, 6) } else { (3000, 80) };
        let mut alive: Vec<Entity> = (0..rows).map(|i| world.spawn((Val(i),))).collect();
        let mut history: Vec<Tick> = Vec::new();

        for round in 0..rounds {
            history.push(world.current_tick());
            world.tick();
            // A handful of the roads below per round, each with its own odds, so rounds differ
            // in which rows moved and which were written.
            if rng.one_in(3) {
                for _ in 0..rng.below(40) {
                    let i = rng.below(alive.len());
                    world.despawn(alive.swap_remove(i));
                }
            }
            if rng.one_in(3) {
                for _ in 0..rng.below(300) {
                    alive.push(world.spawn((Val(7),)));
                }
            }
            if rng.one_in(3) {
                for _ in 0..rng.below(60) {
                    let e = alive[rng.below(alive.len())];
                    if rng.one_in(2) {
                        world.insert(e, Mark);
                    } else {
                        world.remove::<Mark>(e);
                    }
                }
            }
            if rng.one_in(2) {
                for _ in 0..rng.below(20) {
                    let e = alive[rng.below(alive.len())];
                    world.get_mut::<Val>(e).unwrap().0 += 1;
                }
            }
            // Sequential scoped writes, sparse: most blocks stay untouched.
            if rng.one_in(2) {
                let stride = 50 + rng.below(700);
                Query::<(Entity, &mut Val)>::new_mut(&mut world).for_each_mut(|e, (_, mut v)| {
                    if (e.index as usize).is_multiple_of(stride) {
                        v.0 += 1;
                    }
                });
            }
            // Parallel scoped writes, sparse, in leaves that straddle blocks.
            if rng.one_in(2) {
                let stride = 50 + rng.below(700);
                Query::<(Entity, &mut Val)>::new_mut(&mut world).par_for_each_mut(|e, (_, mut v)| {
                    if (e.index as usize) % stride == 1 {
                        v.0 += 1;
                    }
                });
            }
            // The form the parallel catch-up exists for: a write shape filtered by `Changed` of
            // the very column it writes, in parallel leaves.
            if rng.one_in(2) && history.len() > 2 {
                let since = history[history.len() - 2];
                Query::<&mut Val, Changed<Val>>::new_mut_with_tick(&mut world, since)
                    .par_for_each_mut(|_, mut v| v.0 = v.0.wrapping_add(1));
            }
            // Unscoped writes: items that outlive their state raise their block on the stamp.
            if rng.one_in(3) {
                let skip = rng.below(500);
                for mut v in Query::<&mut Val>::new_mut(&mut world).iter_mut().skip(skip).step_by(997) {
                    v.0 += 1;
                }
            }
            // A re-insert over a live component replaces it in place (`Column::write_at`).
            if rng.one_in(3) {
                for _ in 0..rng.below(20) {
                    let e = alive[rng.below(alive.len())];
                    world.insert(e, Val(99));
                }
            }
            // Dynamic writes stamp through `Column::set_change_tick` (scripting, the editor).
            if rng.one_in(3) {
                let id = world.component_id::<Val>().unwrap();
                let stride = 200 + rng.below(900);
                let mut q = world.query_builder_mut().write::<Val>().build().unwrap();
                q.for_each_mut(|mut item| {
                    if item.entity().index as usize % stride == 2 {
                        item.get_mut::<Val>(id).unwrap().0 += 1;
                    }
                });
            }
            // Snapshot restore writes through `World::insert_dyn`: an entity spawned empty gets the
            // component appended (above the watermark), a resolved one (apply-back) gets it replaced
            // in place (`Column::replace_at`, below the mark as often as not).
            if rng.one_in(3) {
                let id = world.component_id::<Val>().unwrap();
                let tick = world.current_tick();
                for _ in 0..rng.below(300) {
                    let e = world.spawn(());
                    world.insert_dyn(e, id, 5u32.to_ne_bytes().to_vec(), tick);
                    alive.push(e);
                }
                for _ in 0..rng.below(20) {
                    let e = alive[rng.below(alive.len())];
                    world.insert_dyn(e, id, 6u32.to_ne_bytes().to_vec(), tick);
                }
            }
            // Dense write slices stamp the whole handed-out range (`Column::stamp_range`).
            if rng.one_in(8) {
                Query::<&mut Val>::new_mut(&mut world).for_each_chunk_mut(|_, vals| {
                    if let Some(v) = vals.first_mut() {
                        v.0 += 1;
                    }
                });
            }
            if rng.one_in(10) {
                world.check_change_ticks();
            }

            assert_every_bound(&world);
            for &since in history.iter().rev().take(4) {
                let expected = changed_by_rows(&world, since);
                assert_eq!(
                    changed_by_query(&world, since),
                    expected,
                    "round {round}: for_each since {since:?}"
                );
                assert_eq!(
                    changed_by_par_query(&world, since),
                    expected,
                    "round {round}: par_for_each since {since:?}"
                );
                assert_every_bound(&world);
            }
        }
    }

    /// The reference for `Added<Val>`: the entities whose added tick is newer than `last_run`.
    fn added_by_rows(world: &World, last_run: Tick) -> Vec<Entity> {
        let id = world.component_id::<Val>().unwrap();
        let mut out = Vec::new();
        for arch in &world.archetypes {
            let Some(c) = arch.column_index(id) else { continue };
            let col = &arch.columns[c];
            for (row, &entity) in arch.entities.iter().enumerate() {
                if col.get_added_tick(row).is_newer_than(last_run) {
                    out.push(entity);
                }
            }
        }
        out.sort_by_key(|e| (e.index, e.generation));
        out
    }

    fn added_by_query(world: &World, last_run: Tick) -> Vec<Entity> {
        let mut out = Vec::new();
        Query::<Entity, Added<Val>>::new_with_tick(world, last_run).for_each(|e, _| out.push(e));
        out.sort_by_key(|e| (e.index, e.generation));
        out
    }

    fn added_by_par_query(world: &World, last_run: Tick) -> Vec<Entity> {
        let out = Mutex::new(Vec::new());
        Query::<Entity, Added<Val>>::new_with_tick(world, last_run)
            .par_for_each(|e, _| out.lock().unwrap().push(e));
        let mut out = out.into_inner().unwrap();
        out.sort_by_key(|e| (e.index, e.generation));
        out
    }

    /// `Added<T>` skips blocks by the added-tick bounds, which share the watermark and the
    /// catch-up with the change-tick bounds. Every road that appends a row (spawn, insert of a new
    /// component, an archetype move-in) or moves one (despawn, remove) runs here; so do the
    /// writes, which must not disturb the added bounds, the component leaving and coming back (a
    /// new added tick), and the parallel `(&mut T, Added<T>)` form, whose catch-up must run in the
    /// driver, before the leaves write.
    #[test]
    fn an_added_scan_answers_what_the_row_ticks_answer() {
        let mut world = World::new();
        small_leaves(&mut world);
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        // Under Miri a small world: three blocks and a few rounds still cross every road, and the
        // parallel leaves still straddle blocks (the races Miri is there to see).
        let (rows, rounds) = if cfg!(miri) { (600, 6) } else { (3000, 80) };
        let mut alive: Vec<Entity> = (0..rows).map(|i| world.spawn((Val(i),))).collect();
        let mut history: Vec<Tick> = Vec::new();

        for round in 0..rounds {
            history.push(world.current_tick());
            world.tick();
            if rng.one_in(3) {
                for _ in 0..rng.below(40) {
                    let i = rng.below(alive.len());
                    world.despawn(alive.swap_remove(i));
                }
            }
            if rng.one_in(3) {
                for _ in 0..rng.below(300) {
                    alive.push(world.spawn((Val(7),)));
                }
            }
            if rng.one_in(3) {
                for _ in 0..rng.below(60) {
                    let e = alive[rng.below(alive.len())];
                    if rng.one_in(2) {
                        world.insert(e, Mark);
                    } else {
                        world.remove::<Mark>(e);
                    }
                }
            }
            if rng.one_in(2) {
                for _ in 0..rng.below(80) {
                    let e = alive[rng.below(alive.len())];
                    if world.get::<Val>(e).is_some() {
                        world.remove::<Val>(e);
                    } else {
                        world.insert(e, Val(3));
                    }
                }
            }
            if rng.one_in(2) {
                let stride = 50 + rng.below(700);
                Query::<(Entity, &mut Val)>::new_mut(&mut world).par_for_each_mut(|e, (_, mut v)| {
                    if (e.index as usize) % stride == 1 {
                        v.0 += 1;
                    }
                });
            }
            if rng.one_in(2) && history.len() > 2 {
                let since = history[history.len() - 2];
                Query::<&mut Val, Added<Val>>::new_mut_with_tick(&mut world, since)
                    .par_for_each_mut(|_, mut v| v.0 = v.0.wrapping_add(1));
            }
            // Snapshot restore writes through `World::insert_dyn`: an entity spawned empty gets the
            // component appended (above the watermark), a resolved one (apply-back) gets it replaced
            // in place (`Column::replace_at`, below the mark as often as not).
            if rng.one_in(3) {
                let id = world.component_id::<Val>().unwrap();
                let tick = world.current_tick();
                for _ in 0..rng.below(300) {
                    let e = world.spawn(());
                    world.insert_dyn(e, id, 5u32.to_ne_bytes().to_vec(), tick);
                    alive.push(e);
                }
                for _ in 0..rng.below(20) {
                    let e = alive[rng.below(alive.len())];
                    world.insert_dyn(e, id, 6u32.to_ne_bytes().to_vec(), tick);
                }
            }
            if rng.one_in(10) {
                world.check_change_ticks();
            }

            assert_every_bound(&world);
            for &since in history.iter().rev().take(4) {
                let expected = added_by_rows(&world, since);
                assert_eq!(added_by_query(&world, since), expected, "round {round}: for_each since {since:?}");
                assert_eq!(
                    added_by_par_query(&world, since),
                    expected,
                    "round {round}: par_for_each since {since:?}"
                );
                assert_every_bound(&world);
            }
        }
    }

    /// The W2-3 age clamp pulls old row ticks up into the window; it must pull the block bounds of
    /// both arrays up alike, or a clamped row would be newer than its block's bound.
    #[test]
    fn the_age_clamp_keeps_both_bounds_above_their_rows() {
        let mut world = World::new();
        world.spawn_many(700, |i| (Val(i as u32),));
        let since = world.current_tick();
        world.tick();
        let id = world.component_id::<Val>().unwrap();
        // Caught up by hand: a query with nothing new skips the archetype by its aggregate and
        // never reaches the bounds.
        for arch in &world.archetypes {
            if let Some(c) = arch.column_index(id) {
                arch.columns[c].catch_up_blocks();
                assert!(arch.columns[c].exact_block_count() > 0);
            }
        }
        let far = Tick(Tick::MAX_CHANGE_AGE.wrapping_mul(2));
        for arch in &mut world.archetypes {
            if let Some(c) = arch.column_index(id) {
                arch.columns[c].check_change_ticks(far);
            }
        }
        assert_every_bound(&world);
        let _ = since;
    }

    /// A block above the watermark (rows appended since the last catch-up) has no exact bound yet:
    /// `Added<T>` must let it pass whatever its stale bound says. The drivers always catch up first,
    /// so this is asked of the state directly, before any catch-up.
    #[test]
    fn a_block_above_the_watermark_always_may_pass() {
        let mut world = World::new();
        world.spawn_many(300, |i| (Val(i as u32),));
        let id = world.component_id::<Val>().unwrap();
        let find = |w: &World| w.archetypes.iter().position(|a| a.column_index(id).is_some() && !a.is_empty()).unwrap();
        let a = find(&world);
        world.archetypes[a].columns[world.archetypes[a].column_index(id).unwrap()].catch_up_blocks();
        let since = world.current_tick();
        world.tick();
        world.spawn_many(500, |i| (Val(i as u32),));
        let arch = &world.archetypes[a];
        let ids = [id];
        let state = unsafe { <Added<Val> as WorldQuery>::fetch_state(arch, &ids, since, world.current_tick()) };
        // Block 2 (rows 512..767) lies wholly above the watermark (300), and its bound was never
        // folded.
        assert!(unsafe { <Added<Val> as WorldQuery>::block_may_pass(&state, 2) });
    }

    /// The skip is taken: a frame that added one row among many leaves every other block
    /// provably empty, and the query still finds the row.
    #[test]
    fn one_added_row_leaves_every_other_block_skippable() {
        let mut world = World::new();
        world.spawn_many(4096, |i| (Val(i as u32),));
        let since = world.current_tick();
        world.tick();
        let new = world.spawn((Val(9),));
        assert_eq!(added_by_query(&world, since), vec![new]);
        let id = world.component_id::<Val>().unwrap();
        let arch = world.archetypes.iter().find(|a| a.column_index(id).is_some() && !a.is_empty()).unwrap();
        let col = &arch.columns[arch.column_index(id).unwrap()];
        let exact = col.exact_added_block_count();
        assert_eq!(exact, crate::archetype::blocks_for(arch.len()), "the query caught every block up");
        let passing = (0..exact).filter(|&b| col.block_added_ticks[b].get().is_newer_than(since)).count();
        assert_eq!(passing, 1, "only the block of the new row may pass");
    }

    #[test]
    fn an_iteration_that_writes_nothing_leaves_every_block_skippable() {
        let mut world = World::new();
        small_leaves(&mut world);
        for i in 0..2000 {
            world.spawn((Val(i),));
        }
        world.tick();
        let before = world.current_tick();
        world.tick();
        Query::<&mut Val>::new_mut(&mut world).for_each_mut(|_, v| {
            let _ = v.0;
        });
        Query::<&mut Val>::new_mut(&mut world).par_for_each_mut(|_, v| {
            let _ = v.0;
        });
        assert!(changed_by_query(&world, before).is_empty());

        let id = world.component_id::<Val>().unwrap();
        let arch = world
            .archetypes
            .iter()
            .find(|a| a.column_index(id).is_some() && !a.is_empty())
            .unwrap();
        let col = &arch.columns[arch.column_index(id).unwrap()];
        // The column aggregate already rules the archetype out (the scan above never reached
        // the blocks); the blocks must say the same once they are caught up.
        assert!(!col.max_change_tick().is_newer_than(before), "the aggregate was raised by a read");
        col.catch_up_blocks();
        assert_eq!(col.exact_block_count(), crate::archetype::blocks_for(col.len));
        for block in 0..col.exact_block_count() {
            assert!(!col.block_may_pass(block, before), "block {block} was raised by a read");
        }
    }

    #[test]
    fn a_write_raises_only_the_block_of_its_row() {
        let mut world = World::new();
        small_leaves(&mut world);
        let all: Vec<Entity> = (0..2000).map(|i| world.spawn((Val(i),))).collect();
        world.tick();
        let before = world.current_tick();
        world.tick();
        let target = all[1300];
        Query::<(Entity, &mut Val)>::new_mut(&mut world).par_for_each_mut(|e, (_, mut v)| {
            if e == target {
                v.0 += 1;
            }
        });
        assert_eq!(changed_by_query(&world, before), vec![target]);

        let id = world.component_id::<Val>().unwrap();
        let loc = world.entities.get_location(target).unwrap();
        let arch = &world.archetypes[loc.archetype_id.0 as usize];
        let col = &arch.columns[arch.column_index(id).unwrap()];
        let target_block = loc.row as usize >> crate::archetype::TICK_BLOCK_SHIFT;
        for block in 0..col.exact_block_count() {
            assert_eq!(
                col.block_may_pass(block, before),
                block == target_block,
                "block {block} (the write is in block {target_block})"
            );
        }
    }
}

/// `par_for_each` cuts its rows by a policy (guided self-scheduling on three workers or more, the
/// halving split on two or under `APEX_PAR_LEAVES=split`): on every pool and every policy each row
/// of a write shape is reached exactly once, and a `Changed` reader after it sees every row.
#[cfg(test)]
mod par_leaves {
    use super::*;
    use crate::component::Component;
    use crate::par_utils::{set_leaf_policy, LeafPolicy};
    use crate::world::World;

    #[derive(Clone, Copy, Debug)]
    struct Hits(u32);
    impl Component for Hits {}
    #[derive(Clone, Copy, Debug)]
    struct A;
    impl Component for A {}
    #[derive(Clone, Copy, Debug)]
    struct B;
    impl Component for B {}

    #[test]
    fn every_row_is_reached_once_on_every_pool_and_policy() {
        let mut world = World::new();
        world.spawn_many(5, |_| (Hits(0),));
        world.spawn_many(3001, |_| (Hits(0), A));
        world.spawn_many(700, |_| (Hits(0), B));
        world.spawn_many(1, |_| (Hits(0), A, B));
        let rows = 5 + 3001 + 700 + 1;
        let mut rounds = 0u32;
        for policy in [LeafPolicy::Split, LeafPolicy::Guided] {
            for threads in [2, 3, 5, 12] {
                let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
                set_leaf_policy(policy);
                world.tick();
                let before = world.current_tick();
                pool.install(|| {
                    world.query_mut::<(&mut Hits,)>().par_for_each_mut(|_, (mut h,)| h.0 += 1);
                });
                rounds += 1;
                let mut seen = 0usize;
                world.query::<(&Hits,)>().for_each(|_, (h,)| {
                    assert_eq!(h.0, rounds, "{policy:?} x{threads}: a row was missed or run twice");
                    seen += 1;
                });
                assert_eq!(seen, rows);
                let mut changed = 0usize;
                Query::<Entity, Changed<Hits>>::new_with_tick(&world, Tick(before.0 - 1))
                    .for_each(|_, _| changed += 1);
                assert_eq!(changed, rows, "{policy:?} x{threads}: a written row is not Changed");
            }
        }
        set_leaf_policy(LeafPolicy::Guided);
    }

    /// Row index, so a row knows whether the probe (the first 16 rows) may be running it.
    #[derive(Clone, Copy, Debug)]
    struct Row(u32);
    impl Component for Row {}

    /// How many threads ran rows of one `par_for_each_mut` on a 4-thread pool. Every row costs
    /// 20 us (heavy enough for the probe to go parallel after one row); a row past the probe's 16
    /// waits (up to 0.5 s, once per run) for a second thread to show up - so a parallel run reports
    /// two or more and a serial one exactly one, without a race on timing.
    fn threads_that_ran(rows: usize, wake_ns_per_worker: u64) -> usize {
        let mut world = World::new();
        world.set_chunk_config(crate::world::ChunkConfig {
            par_wake_ns_per_worker: wake_ns_per_worker,
            ..crate::world::ChunkConfig::default()
        });
        world.spawn_many(rows, |i| (Hits(0), Row(i as u32)));
        let seen = std::sync::Mutex::new(std::collections::HashSet::new());
        let gave_up = std::sync::atomic::AtomicBool::new(false);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        pool.install(|| {
            world.query_mut::<(&mut Hits, &Row)>().par_for_each_mut(|_, (mut h, row)| {
                seen.lock().unwrap().insert(std::thread::current().id());
                let t0 = std::time::Instant::now();
                while t0.elapsed().as_micros() < 20 {
                    std::hint::spin_loop();
                }
                while row.0 >= 16
                    && seen.lock().unwrap().len() < 2
                    && !gave_up.load(std::sync::atomic::Ordering::Relaxed)
                {
                    if t0.elapsed().as_millis() >= 500 {
                        gave_up.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    std::thread::yield_now();
                }
                h.0 += 1;
            });
        });
        world.query::<(&Hits,)>().for_each(|_, (h,)| assert_eq!(h.0, 1, "every row once"));
        seen.into_inner().unwrap().len()
    }

    /// 40 rows would run inline by their count (under 16 per worker); the probe finds each row
    /// heavy (it waits) and sends the rest to the pool in small leaves. With the probe off
    /// (`par_wake_ns_per_worker = 0`) the count decides, as before.
    #[test]
    fn few_heavy_rows_go_to_the_pool_and_the_probe_can_be_switched_off() {
        assert!(threads_that_ran(40, 1) >= 2, "few heavy rows stayed on one thread");
        assert_eq!(threads_that_ran(40, 0), 1, "with the probe off, 40 rows run inline");
    }

    /// A row count past one chunk goes to the pool untimed, whatever the probe's threshold says.
    #[test]
    fn a_row_count_past_one_chunk_is_not_probed() {
        assert!(threads_that_ran(4000, u64::MAX / 64) >= 2, "a large query was probed into serial");
    }
}
