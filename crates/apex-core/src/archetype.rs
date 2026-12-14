use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use std::alloc::{alloc, dealloc, realloc, Layout};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::{
    component::{ComponentId, ComponentInfo, Tick},
    entity::Entity,
};

/// A change/added tick stored behind `UnsafeCell`.
///
/// Change detection writes ticks through a shared `&Column`: the query `Write`
/// / dense hot path (`Mut::deref_mut`, `stamp_range`) and the
/// `set_change_tick` interior-mutation entry point all stamp the current world
/// tick without holding `&mut`. Laundering a `*mut Tick` out of a shared
/// `&[Tick]` and writing through it is undefined behavior — Tree Borrows
/// forbids the write to non-interior-mutable memory. With the cell, the
/// pointer's provenance is the cell interior, so the write is legal (A2). The
/// scheduler serializes mutable access to any given row via `AccessDescriptor`,
/// so the interior mutation never actually races.
///
/// `#[repr(transparent)]` keeps the layout byte-identical to `Tick`, so
/// `ticks_ptr()` can still hand out a single `*const Tick` / `*mut Tick` over
/// the whole buffer for the zero-cost `Changed<T>` / `Added<T>` / `Mut<T>`
/// paths.
#[repr(transparent)]
pub(crate) struct TickCell(UnsafeCell<Tick>);

// SAFETY: `Tick` is `Send + Sync` (a plain `u32`); concurrent mutable access to
// a row's tick is excluded by the scheduler's `AccessDescriptor` discipline, so
// exposing `Sync` (needed because `Column` is `Sync`) never permits a real race.
unsafe impl Sync for TickCell {}

impl TickCell {
    #[inline]
    pub(crate) fn new(tick: Tick) -> Self {
        Self(UnsafeCell::new(tick))
    }

    /// Read the tick (shared). Concurrent writers to this row are excluded by
    /// scheduler access discipline.
    #[inline]
    pub(crate) fn get(&self) -> Tick {
        // SAFETY: `Tick: Copy`; a shared read of the cell interior.
        unsafe { *self.0.get() }
    }

    /// Exclusive mutable access — used where `&mut Column` is held.
    #[inline]
    pub(crate) fn get_mut(&mut self) -> &mut Tick {
        self.0.get_mut()
    }

    /// Interior write through `&self` — the `ResMut::deref_mut` lazy stamp
    /// (RT-1). Concurrent writers are excluded by the same scheduler
    /// `AccessDescriptor` discipline that guards row ticks.
    #[inline]
    pub(crate) fn set(&self, tick: Tick) {
        // SAFETY: exclusive access to the resource (and thus its tick cell) is
        // guaranteed by the scheduler while a `ResMut` is live.
        unsafe { *self.0.get() = tick }
    }
}

/// Per-column upper bound of the row ticks (PE-C2, the CORE_ECONOMY aggregate).
///
/// Invariant: the aggregate is never OLDER (in the wrapping window sense of
/// [`Tick::is_newer_than`]) than any row tick of its column. It only ever
/// rises ([`raise`](Self::raise)); a `swap_remove` does not lower it — a stale
/// too-new aggregate merely costs a scan, never a missed change. With the
/// invariant, `!aggregate.is_newer_than(last_run)` proves NO row can pass a
/// `Changed<T>`/`Added<T>` filter, so a whole archetype is skipped in O(1).
///
/// Atomic because row-split chunks of one system share the column: row ticks
/// are distinct cells, but the aggregate is one location written by every
/// chunk. All concurrent writers stamp the same `this_run` (writers of
/// DIFFERENT ticks are serialized by the scheduler's `AccessDescriptor`
/// discipline), so a relaxed load/compare/store suffices — no CAS.
#[repr(transparent)]
pub(crate) struct TickAggregate(AtomicU32);

/// Rows per change-tick block, as a shift: `Column::block_change_ticks[row >> TICK_BLOCK_SHIFT]`
/// bounds the change ticks of the 256 rows it covers, so a `Changed<T>` scan may skip a whole
/// stretch of a column that only partly changed (the column aggregate skips only a column where
/// nothing changed at all).
pub(crate) const TICK_BLOCK_SHIFT: usize = 8;

/// Copy `size` bytes between non-overlapping rows. Component sizes are few and small, so the
/// common ones are inlined moves instead of a call into `memcpy` per moved column.
///
/// # Safety
/// `src` and `dst` are valid for `size` bytes and do not overlap.
#[inline(always)]
pub(crate) unsafe fn copy_small(src: *const u8, dst: *mut u8, size: usize) {
    use std::ptr::{read_unaligned as rd, write_unaligned as wr};
    match size {
        4 => wr(dst as *mut u32, rd(src as *const u32)),
        8 => wr(dst as *mut u64, rd(src as *const u64)),
        12 => {
            wr(dst as *mut u64, rd(src as *const u64));
            wr(dst.add(8) as *mut u32, rd(src.add(8) as *const u32));
        }
        16 => wr(dst as *mut u128, rd(src as *const u128)),
        _ => std::ptr::copy_nonoverlapping(src, dst, size),
    }
}

/// Fold the change and added ticks of `[mark, len)` into their block bounds in one pass (see
/// `Column::catch_up_blocks`): a block wholly above `mark` is rebuilt from its rows, the block
/// `mark` falls inside keeps its bounds (exact for its rows below the mark) and is raised.
fn fold_into_blocks(
    changed: &[TickCell],
    added: &[TickCell],
    changed_bounds: &[TickAggregate],
    added_bounds: &[TickAggregate],
    mark: usize,
    len: usize,
) {
    let mut row = mark;
    while row < len {
        let b = row >> TICK_BLOCK_SHIFT;
        let end = ((b + 1) << TICK_BLOCK_SHIFT).min(len);
        let mut newest_c = changed[row].get();
        let mut newest_a = added[row].get();
        for (c, a) in changed[row + 1..end].iter().zip(&added[row + 1..end]) {
            let (c, a) = (c.get(), a.get());
            if c.is_newer_than(newest_c) {
                newest_c = c;
            }
            if a.is_newer_than(newest_a) {
                newest_a = a;
            }
        }
        if let (Some(cb), Some(ab)) = (changed_bounds.get(b), added_bounds.get(b)) {
            if b << TICK_BLOCK_SHIFT >= mark {
                cb.set(newest_c);
                ab.set(newest_a);
            } else {
                cb.raise(newest_c);
                ab.raise(newest_a);
            }
        }
        row = end;
    }
}

/// Number of blocks that cover `rows` rows.
#[inline]
pub(crate) const fn blocks_for(rows: usize) -> usize {
    (rows + (1 << TICK_BLOCK_SHIFT) - 1) >> TICK_BLOCK_SHIFT
}

impl TickAggregate {
    #[inline]
    pub(crate) fn new(tick: Tick) -> Self {
        Self(AtomicU32::new(tick.0))
    }

    #[inline]
    pub(crate) fn get(&self) -> Tick {
        Tick(self.0.load(Ordering::Relaxed))
    }

    /// Raise the aggregate to `tick` if `tick` is newer. Safe for ticks that
    /// may be OLDER than the aggregate (archetype moves, restore paths): an
    /// older tick leaves the upper bound untouched. On hot paths the common
    /// case is "already at `this_run`" — one relaxed load and a predicted
    /// branch, no store (and no cross-core store ping-pong between chunks).
    #[inline]
    pub(crate) fn raise(&self, tick: Tick) {
        if tick.is_newer_than(self.get()) {
            self.0.store(tick.0, Ordering::Relaxed);
        }
    }

    /// Overwrite the bound — only for a block bound being rebuilt from all of its rows
    /// ([`Column::catch_up_blocks`]), where the old value bounds nothing that still exists.
    #[inline]
    pub(crate) fn set(&self, tick: Tick) {
        self.0.store(tick.0, Ordering::Relaxed);
    }

    /// Clamp into the `MAX_CHANGE_AGE` window (the same W2-3 pass as row ticks).
    #[inline]
    pub(crate) fn check_against(&mut self, current: Tick) {
        let mut t = Tick(*self.0.get_mut());
        if t.check_against(current) {
            *self.0.get_mut() = t.0;
        }
    }
}

/// The id of an archetype in one world: its index in [`World::archetypes`](crate::World::archetypes).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ArchetypeId(pub(crate) u32);

impl ArchetypeId {
    /// The archetype with no components, which every world creates first.
    pub const EMPTY: Self = Self(0);

    /// Get the internal index (for access to `world.archetypes()`).
    pub fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// The storage of one component type in one archetype: the values of all its rows, next to each
/// other in memory, with the added and changed tick of every row.
///
/// The values are untyped bytes laid out as the component type; most accessors are `unsafe` and
/// trust the caller to name the right type and a row below the length. Read it through
/// [`Archetype::columns`] and [`ColumnView`] unless you need the raw form.
pub struct Column {
    pub(crate) component_id: ComponentId,
    pub(crate) data: *mut u8,
    pub(crate) item_size: usize,
    item_align: usize,
    drop_fn: unsafe fn(*mut u8),
    /// The type has drop glue (`ComponentInfo::needs_drop`); `false` skips the per-row
    /// `drop_fn` loop of the destructor, whose calls would do nothing.
    needs_drop: bool,
    pub(crate) len: usize,
    pub(crate) capacity: usize,
    /// Per-row tick of the last change (for change detection).
    /// `TickCell` so the change-detection hot path may write through a shared
    /// `&Column` soundly (A2).
    pub(crate) change_ticks: Vec<TickCell>,
    /// Per-block upper bound of `change_ticks`, one entry per 256 rows of CAPACITY (sized where
    /// the capacity grows, so an appended row always has its block and a `Mut` may hold a raw
    /// pointer to it).
    ///
    /// Invariant: for every row `r < blocks_exact`, `block_change_ticks[r >> TICK_BLOCK_SHIFT]`
    /// is not older than `change_ticks[r]`. A too-new bound costs a scan of its block; a too-old
    /// one would hide a change, so every write of a row tick below the watermark raises its block
    /// (`set_change_tick`, `stamp_range`, `write_at`, a non-deferred `Mut`, the scoped settle).
    pub(crate) block_change_ticks: Vec<TickAggregate>,
    /// Watermark: the block bounds are exact for rows `[0, blocks_exact)`. Structural changes
    /// never pay for the bounds - an append lands above the mark, a removal lowers the mark to
    /// its hole - and the rows above the mark are folded in by
    /// [`catch_up_blocks`](Self::catch_up_blocks), which a `Changed<T>` driver runs before it
    /// reads the bounds. Maintenance is O(rows appended or moved), not a cost per structural op.
    /// Atomic because the catch-up runs through `&Column` (readers of one column may run it
    /// concurrently; writers of the column never run beside a reader - access sets).
    blocks_exact: AtomicUsize,
    /// Per-block upper bound of `added_ticks` - the `Added<T>` twin of `block_change_ticks`, sized
    /// with it. Added ticks are only ever APPENDED (spawn, insert of a new component, an archetype
    /// move-in) and never rewritten in place (only clamped by `check_change_ticks`, which clamps
    /// these bounds alike), so no write path maintains them: the shared watermark `blocks_exact`
    /// and the catch-up are all there is.
    pub(crate) block_added_ticks: Vec<TickAggregate>,
    /// Per-row tick of the component's ADDITION to the entity (W3-1, `Added<T>`
    /// filter).
    ///
    /// Semantics: set when a component first appears on an entity (spawn/insert
    /// of a new one) and SURVIVES an archetype move (insert/remove of the
    /// entity's neighboring components does not "refresh" it). Replacing a value
    /// via `insert` over an existing component updates ONLY the change-tick (like
    /// Bevy: a re-insert does not restart `Added<T>`).
    pub(crate) added_ticks: Vec<TickCell>,
    /// Upper bound of `change_ticks` (PE-C2) — lets `Changed<T>` consumers skip
    /// the whole column in O(1) when nothing in it changed since their last run.
    pub(crate) max_change_tick: TickAggregate,
    /// Upper bound of `added_ticks` (PE-C2) — the same skip for `Added<T>`.
    pub(crate) max_added_tick: TickAggregate,
}

unsafe impl Send for Column {}
unsafe impl Sync for Column {}

/// Public view of a column for external crates.
pub struct ColumnView<'a> {
    col: &'a Column,
}

impl<'a> ColumnView<'a> {
    /// The component type the column stores.
    pub fn id(&self) -> ComponentId {
        self.col.component_id
    }
    /// # Safety
    /// `row` must be `< len` of the viewed column. The returned pointer aliases
    /// column storage and is invalidated by any structural change; the caller
    /// must interpret it as the column's component type.
    pub unsafe fn get_raw_ptr(&self, row: usize) -> *const u8 {
        self.col.get_ptr(row)
    }
}

impl Column {
    /// An empty column for the component type `info` describes. It allocates nothing until the
    /// first row.
    pub fn new(info: &ComponentInfo) -> Self {
        Self {
            component_id: info.id,
            data: std::ptr::null_mut(),
            item_size: info.size,
            item_align: info.align,
            drop_fn: info.drop_fn,
            needs_drop: info.needs_drop,
            len: 0,
            capacity: 0,
            change_ticks: Vec::new(),
            block_change_ticks: Vec::new(),
            blocks_exact: AtomicUsize::new(0),
            block_added_ticks: Vec::new(),
            added_ticks: Vec::new(),
            max_change_tick: TickAggregate::new(Tick::ZERO),
            max_added_tick: TickAggregate::new(Tick::ZERO),
        }
    }

    /// Upper bound of this column's per-row change ticks (PE-C2): if it is not
    /// newer than a consumer's `last_run`, NO row of the column passes
    /// `Changed<T>` — the archetype may be skipped without a row scan.
    #[inline]
    pub fn max_change_tick(&self) -> Tick {
        self.max_change_tick.get()
    }

    /// Upper bound of this column's per-row added ticks (PE-C2, `Added<T>`).
    #[inline]
    pub fn max_added_tick(&self) -> Tick {
        self.max_added_tick.get()
    }

    /// Public accessor for the column's component_id.
    #[inline]
    pub fn id(&self) -> ComponentId {
        self.component_id
    }

    /// Size the block bounds to cover the column's CAPACITY. Called where the capacity grows
    /// (`grow`, `reserve`), so appending a row never touches the bounds and every row below `len`
    /// has a block. New blocks start at `ZERO`: they lie above the watermark, where nothing reads
    /// them before the catch-up rebuilds them.
    fn size_blocks(&mut self) {
        let need = blocks_for(self.capacity);
        let have = self.block_change_ticks.len();
        if have < need {
            self.block_change_ticks.reserve_exact(need - have);
            self.block_change_ticks
                .resize_with(need, || TickAggregate::new(Tick::ZERO));
            self.block_added_ticks.reserve_exact(need - have);
            self.block_added_ticks
                .resize_with(need, || TickAggregate::new(Tick::ZERO));
        }
    }

    /// Raise the bound of the block holding `row` (an older tick leaves it as it is).
    #[inline]
    pub(crate) fn raise_block(&self, row: usize, tick: Tick) {
        if let Some(block) = self.block_change_ticks.get(row >> TICK_BLOCK_SHIFT) {
            block.raise(tick);
        }
    }

    /// Base of the block bounds, for iteration states and one-shot `Mut`s.
    #[inline]
    pub(crate) fn blocks_ptr(&self) -> *const TickAggregate {
        self.block_change_ticks.as_ptr()
    }

    /// Pointer to the bound of the block holding `row`, for a `Mut` that raises it on its stamp.
    ///
    /// A real check, not a debug one: the pointer is written through, and the capacity rule that
    /// keeps it in bounds (`size_blocks`) lives far from here. One compare per handed-out state.
    #[inline]
    pub(crate) fn block_ptr_for_row(&self, row: usize) -> *const TickAggregate {
        assert!(
            row >> TICK_BLOCK_SHIFT < self.block_change_ticks.len(),
            "row {row} of a column of {} rows has no tick block ({} blocks)",
            self.len,
            self.block_change_ticks.len()
        );
        // SAFETY: in bounds by the assert above.
        unsafe { self.blocks_ptr().add(row >> TICK_BLOCK_SHIFT) }
    }

    /// `true` when every row below `len` has a block - the precondition of handing out block
    /// pointers for any row of the column.
    #[inline]
    pub(crate) fn blocks_cover_len(&self) -> bool {
        blocks_for(self.len) <= self.block_change_ticks.len()
    }

    /// Fold the rows above the watermark into their block bounds, then move the mark to `len`.
    ///
    /// A block lying wholly above the mark holds no row whose bound is known, so it is rebuilt
    /// from its rows; the block the mark falls inside keeps its old bound (still exact for its
    /// rows below the mark) and is raised. Cost O(rows above the mark), i.e. of the rows appended
    /// or moved since the last catch-up.
    ///
    /// Through `&self`: it reads row ticks and stores to atomics. Readers of one column may run
    /// it at the same time - they compute the same bounds from the same ticks - and no writer of
    /// the column runs beside a reader (a `Changed<T>` filter declares read access to `T`). A
    /// parallel driver runs it ONCE before splitting, never in its leaves, whose writes would
    /// race with the tick reads here.
    pub(crate) fn catch_up_blocks(&self) {
        let len = self.len;
        let mark = self.blocks_exact.load(Ordering::Relaxed);
        if mark >= len {
            return;
        }
        // Both bound arrays - change and added - share the watermark, so a structural change pays
        // one compare-and-store and one catch-up brings both up to date.
        fold_into_blocks(
            &self.change_ticks,
            &self.added_ticks,
            &self.block_change_ticks,
            &self.block_added_ticks,
            mark,
            len,
        );
        self.blocks_exact.store(len, Ordering::Relaxed);
    }

    /// Base of the added-tick block bounds, for `Added<T>` iteration states.
    #[inline]
    pub(crate) fn added_blocks_ptr(&self) -> *const TickAggregate {
        self.block_added_ticks.as_ptr()
    }

    /// [`exact_block_count`](Self::exact_block_count) of the added-tick bounds (same watermark).
    #[inline]
    pub(crate) fn exact_added_block_count(&self) -> usize {
        self.exact_block_count().min(self.block_added_ticks.len())
    }

    /// Number of leading blocks whose bounds are exact for every row they hold.
    #[inline]
    pub(crate) fn exact_block_count(&self) -> usize {
        let mark = self.blocks_exact.load(Ordering::Relaxed);
        let exact = if mark >= self.len {
            blocks_for(self.len)
        } else {
            mark >> TICK_BLOCK_SHIFT
        };
        exact.min(self.block_change_ticks.len())
    }

    /// `false` proves no row of `block` changed after `last_run`. A block past the exact ones
    /// answers `true`, so without a catch-up this is merely slower, never wrong.
    #[inline]
    pub(crate) fn block_may_pass(&self, block: usize, last_run: Tick) -> bool {
        block >= self.exact_block_count()
            || self.block_change_ticks[block].get().is_newer_than(last_run)
    }

    /// A removal moved another row into `row` (or shrank the column past it): the rows from
    /// `row` up are no longer folded into their bounds.
    #[inline]
    fn lower_block_watermark(&mut self, row: usize) {
        let mark = self.blocks_exact.get_mut();
        if row < *mark {
            *mark = row;
        }
    }

    /// Test oracle: every row below the watermark is bounded by its block.
    #[cfg(test)]
    pub(crate) fn assert_block_bounds(&self) {
        let mark = self.blocks_exact.load(Ordering::Relaxed).min(self.len);
        for row in 0..mark {
            let tick = self.change_ticks[row].get();
            let bound = self.block_change_ticks[row >> TICK_BLOCK_SHIFT].get();
            assert!(
                !tick.is_newer_than(bound),
                "row {row}: tick {tick:?} is newer than its block bound {bound:?}"
            );
            let added = self.added_ticks[row].get();
            let added_bound = self.block_added_ticks[row >> TICK_BLOCK_SHIFT].get();
            assert!(
                !added.is_newer_than(added_bound),
                "row {row}: added tick {added:?} is newer than its block bound {added_bound:?}"
            );
        }
    }

    fn layout_for(&self, capacity: usize) -> Layout {
        if self.item_size == 0 {
            Layout::from_size_align(0, 1).unwrap()
        } else {
            let size = self
                .item_size
                .checked_mul(capacity)
                .expect("overflow in layout_for: item_size * capacity");
            Layout::from_size_align(size, self.item_align).unwrap()
        }
    }

    /// # Safety
    /// `row < self.len`, and no other reference to this row's change-tick may be
    /// live (interior mutation through `&self`).
    #[inline]
    pub unsafe fn set_change_tick(&self, row: usize, tick: Tick) {
        debug_assert!(row < self.len);
        // The elements are `TickCell` (interior-mutable), so a `*mut Tick` cast
        // from the buffer base carries cell provenance — writing is legal (A2).
        let ptr = self.change_ticks.as_ptr() as *mut Tick;
        *ptr.add(row) = tick;
        self.max_change_tick.raise(tick);
        self.raise_block(row, tick);
    }

    /// Stamp the change-tick over a RANGE of rows `[start, end)` (W2-0.5).
    ///
    /// Used by dense iteration ([`DenseQuery`](crate::DenseQuery)): the
    /// contract is "a write slice = the whole range changed". The plain loop is
    /// vectorized by the compiler into a fill.
    ///
    /// # Safety
    /// `end <= self.len`; no other reference to these rows' ticks exists.
    #[inline]
    pub unsafe fn stamp_range(&self, start: usize, end: usize, tick: Tick) {
        debug_assert!(end <= self.len);
        // Cell-interior provenance (see `set_change_tick`); the plain loop still
        // lowers to a vectorized fill.
        let ptr = self.change_ticks.as_ptr() as *mut Tick;
        for row in start..end {
            *ptr.add(row) = tick;
        }
        if start < end {
            self.max_change_tick.raise(tick);
            for block in (start >> TICK_BLOCK_SHIFT)..=((end - 1) >> TICK_BLOCK_SHIFT) {
                if let Some(bound) = self.block_change_ticks.get(block) {
                    bound.raise(tick);
                }
            }
        }
    }

    /// # Safety
    /// `row < self.len` (for ZST columns the returned pointer is a non-null
    /// dangling sentinel and must not be dereferenced). The pointer aliases
    /// column storage and is invalidated by `grow`/reallocation.
    pub unsafe fn get_ptr(&self, row: usize) -> *mut u8 {
        if self.item_size == 0 {
            self.item_align as *mut u8
        } else {
            self.data.add(row * self.item_size)
        }
    }

    /// # Safety
    /// Same contract as [`get_ptr`](Self::get_ptr).
    #[inline]
    pub unsafe fn get_raw_ptr(&self, row: usize) -> *const u8 {
        self.get_ptr(row)
    }

    /// # Safety
    /// `row < self.len` and `T` must be the column's component type. Returns a
    /// shared reference — no live exclusive reference to the row may exist.
    #[inline]
    pub unsafe fn get<T>(&self, row: usize) -> &T {
        &*(self.get_ptr(row) as *const T)
    }

    /// # Safety
    /// `row < self.len` and `T` must be the column's component type. Returns an
    /// exclusive reference — no other reference to the row may be live.
    #[inline]
    pub unsafe fn get_mut<T>(&mut self, row: usize) -> &mut T {
        &mut *(self.get_ptr(row) as *mut T)
    }

    /// Append a new element at the end, stamping the change and added ticks.
    ///
    /// `push` is the FRESH-value path (spawn / insert of a new component):
    /// added-tick == change-tick == `tick`. To move a row between archetypes
    /// while preserving ticks see `push_moved_ticks`.
    ///
    /// # Safety
    /// `src` must point to an initialized value of the column's component type
    /// (`item_size` bytes); ownership is moved into the column (the caller must
    /// not drop the source). Ignored for ZST columns.
    pub unsafe fn push(&mut self, src: *const u8, tick: Tick) {
        if self.len >= self.capacity {
            self.grow();
        }
        if self.item_size > 0 {
            let dst = self.data.add(self.len * self.item_size);
            std::ptr::copy_nonoverlapping(src, dst, self.item_size);
        }
        self.change_ticks.push(TickCell::new(tick));
        self.added_ticks.push(TickCell::new(tick));
        self.max_change_tick.raise(tick);
        self.max_added_tick.raise(tick);
        self.len += 1;
    }

    /// Move row `from_row` of `self` to the end of `dst` (the same component), keeping BOTH ticks -
    /// an archetype move updates neither `Changed<T>` nor `Added<T>` (W3-1) - and swap-remove it
    /// here without a drop (its ownership moved).
    ///
    /// # Safety
    /// `from_row < self.len`, `dst` holds the same component type, `to_row == dst.len`.
    #[inline]
    pub(crate) unsafe fn move_row_to(&mut self, from_row: usize, dst: &mut Column, to_row: usize) {
        debug_assert_eq!(self.component_id, dst.component_id);
        debug_assert_eq!(to_row, dst.len);
        // Grown for a zero-sized type too: its capacity sizes the tick blocks.
        if dst.len >= dst.capacity {
            dst.grow();
        }
        if self.item_size > 0 {
            copy_small(self.get_ptr(from_row), dst.get_ptr(to_row), self.item_size);
        }
        let changed = self.change_ticks.get_unchecked(from_row).get();
        let added = self.added_ticks.get_unchecked(from_row).get();
        dst.push_moved_ticks(changed, added);
        self.swap_remove_no_drop(from_row);
    }

    /// Append the ticks of a MOVED row (archetype move): the data has already
    /// been copied by the caller, both ticks are preserved as-is — moving an
    /// entity between archetypes does not "refresh" either `Changed<T>` or
    /// `Added<T>`.
    ///
    /// # Safety
    /// The data for row `len` is already written; called exactly once per row.
    #[inline]
    pub(crate) unsafe fn push_moved_ticks(&mut self, changed: Tick, added: Tick) {
        self.change_ticks.push(TickCell::new(changed));
        self.added_ticks.push(TickCell::new(added));
        // A moved row carries its ORIGINAL ticks, which may be newer than
        // anything this column has seen — the destination aggregate must rise,
        // or a freshly-changed row would vanish from `Changed<T>` behind an
        // archetype skip (the PE-C2 false-negative case).
        self.max_change_tick.raise(changed);
        self.max_added_tick.raise(added);
        self.len += 1;
    }

    /// Write a typed value into the column at the given row and increment `len`.
    ///
    /// Used by the [`#[derive(Bundle)]`](apex_macros::Bundle) derive macro to
    /// write components into an archetype.
    ///
    /// # Safety
    /// The caller guarantees that `T` matches `self.component_id`, and that
    /// `row == self.len` (writes are always at the end of the column).
    #[inline]
    pub unsafe fn write_typed_at<T>(&mut self, value: T, row: usize, tick: Tick) {
        debug_assert!(
            row == self.len,
            "write_typed_at: row {} != len {}",
            row,
            self.len
        );
        self.push(&value as *const T as *const u8, tick);
        std::mem::forget(value);
    }

    /// Write an element into an already existing row and update the tick.
    ///
    /// Does NOT drop the previous value — for rows whose contents were already
    /// moved out (move) or are trivial. To overwrite a LIVE value use
    /// [`replace_at`](Self::replace_at), otherwise Drop types leak.
    ///
    /// # Safety
    /// `row < self.len`; `src` points to an initialized value of the column's
    /// component type (`item_size` bytes), whose ownership is moved in. The row's
    /// previous value is NOT dropped — the caller must ensure it was already
    /// moved out or is trivially droppable.
    pub unsafe fn write_at(&mut self, row: usize, src: *const u8, tick: Tick) {
        if self.item_size > 0 {
            std::ptr::copy_nonoverlapping(src, self.get_ptr(row), self.item_size);
        }
        if row < self.change_ticks.len() {
            self.change_ticks[row] = TickCell::new(tick);
            self.max_change_tick.raise(tick);
            self.raise_block(row, tick);
        }
    }

    /// Replace a row's LIVE value: drop the old, write the new, stamp the tick.
    ///
    /// Closes the leak of `insert` over an existing component (W2-1): the old
    /// value of a Drop type (String, Vec, Arc…) was previously silently lost.
    ///
    /// # Safety
    /// `row < self.len`; the row currently holds a live, initialized value of
    /// the column's component type (it is dropped here); `src` points to an
    /// initialized replacement value of that type, moved in.
    pub unsafe fn replace_at(&mut self, row: usize, src: *const u8, tick: Tick) {
        debug_assert!(row < self.len);
        (self.drop_fn)(self.get_ptr(row));
        self.write_at(row, src, tick);
    }

    /// Clamp old change/added ticks to the `Tick::MAX_CHANGE_AGE` window (W2-3).
    pub(crate) fn check_change_ticks(&mut self, current: Tick) {
        for t in &mut self.change_ticks {
            t.get_mut().check_against(current);
        }
        for t in &mut self.added_ticks {
            t.get_mut().check_against(current);
        }
        self.max_change_tick.check_against(current);
        self.max_added_tick.check_against(current);
        // The same clamp keeps a block bound not older than its rows: a row old enough to be
        // clamped is clamped to the same floor its (newer or equal) bound is.
        for bound in &mut self.block_change_ticks {
            bound.check_against(current);
        }
        for bound in &mut self.block_added_ticks {
            bound.check_against(current);
        }
    }

    /// # Safety
    /// `row < self.len`. The removed value is dropped exactly once.
    pub unsafe fn swap_remove_and_drop(&mut self, row: usize) {
        debug_assert!(row < self.len);
        let last = self.len - 1;
        if !self.needs_drop {
            // Plain data: nothing to drop, so no panic-safety order is needed - the last row's
            // bytes simply fill the hole (a small inline copy instead of a runtime-size byte swap
            // and an indirect call to a no-op drop).
            if row != last && self.item_size > 0 {
                copy_small(self.get_ptr(last), self.get_ptr(row), self.item_size);
            }
            self.change_ticks.swap_remove(row);
            self.added_ticks.swap_remove(row);
            self.lower_block_watermark(row);
            self.len -= 1;
            return;
        }
        // Panic-safety (A8): move the value being removed into the LAST slot and
        // shrink `len`/ticks BEFORE dropping it, so the value lives outside the
        // live range `[0, len)` when its `Drop` runs. If that `Drop` panics
        // mid-unwind, `Drop for Column` (which only walks `[0, len)`) will not
        // drop the slot a second time — the old order (drop-then-shrink) left a
        // dropped value inside the live range → double-drop / double-panic-abort.
        if row != last && self.item_size > 0 {
            // Swap the two rows' bytes: the ex-last value fills the hole at
            // `row`, the removed value lands at `last`.
            std::ptr::swap_nonoverlapping(self.get_ptr(row), self.get_ptr(last), self.item_size);
        }
        self.change_ticks.swap(row, last);
        self.added_ticks.swap(row, last);
        self.change_ticks.pop();
        self.added_ticks.pop();
        self.lower_block_watermark(row);
        self.len -= 1;
        // `last == old len - 1 == new len`, i.e. outside the live range now.
        (self.drop_fn)(self.get_ptr(last));
    }

    /// # Safety
    /// `row < self.len`. The removed value is NOT dropped — its ownership is
    /// considered moved out and the caller is responsible for it.
    pub unsafe fn swap_remove_no_drop(&mut self, row: usize) {
        debug_assert!(row < self.len);
        let last = self.len - 1;
        if row != last && self.item_size > 0 {
            let remove_ptr = self.get_ptr(row);
            std::ptr::copy_nonoverlapping(self.get_ptr(last), remove_ptr, self.item_size);
        }
        if row != last {
            self.change_ticks.swap(row, last);
            self.added_ticks.swap(row, last);
        }
        self.change_ticks.pop();
        self.added_ticks.pop();
        self.lower_block_watermark(row);
        self.len -= 1;
    }

    pub(crate) fn grow(&mut self) {
        self.grow_storage();
        self.size_blocks();
    }

    fn grow_storage(&mut self) {
        let new_cap = if self.capacity == 0 {
            // Target size of the first allocation: ~256 bytes minimum, but no more
            // than 64 elements. For large components (Mat4=64B, Transform=~48B) — 4
            // elements. For small ones (f32=4B, u8=1B) — 64 elements.
            if self.item_size == 0 {
                64
            } else {
                // 256 bytes / item_size, clamped to [4, 64]
                (256 / self.item_size.max(1)).clamp(4, 64)
            }
        } else {
            self.capacity * 2
        };
        if self.item_size == 0 {
            self.capacity = new_cap;
            return;
        }
        if self.capacity == 0 {
            // First allocation — via alloc (realloc with a null ptr is UB)
            let new_layout = self.layout_for(new_cap);
            self.data = unsafe {
                let ptr = alloc(new_layout);
                assert!(!ptr.is_null(), "allocation failed");
                ptr
            };
        } else {
            // Reallocation — realloc: one syscall instead of alloc+copy+dealloc.
            // `new_size` via `layout_for` — the same checked_mul as in the alloc
            // branch (A11: the neighboring path previously multiplied without an
            // overflow check).
            let old_layout = self.layout_for(self.capacity);
            let new_size = self.layout_for(new_cap).size();
            self.data = unsafe {
                let ptr = realloc(self.data, old_layout, new_size);
                assert!(!ptr.is_null(), "reallocation failed");
                ptr
            };
        }
        self.capacity = new_cap;
    }

    /// Pre-allocate memory for `additional` elements.
    /// Avoids multiple grow() calls during bulk spawns.
    pub(crate) fn reserve(&mut self, additional: usize) {
        self.reserve_storage(additional);
        self.size_blocks();
    }

    fn reserve_storage(&mut self, additional: usize) {
        let needed = self.len + additional;
        if needed <= self.capacity {
            self.change_ticks.reserve(additional);
            self.added_ticks.reserve(additional);
            return;
        }
        let new_cap = needed.next_power_of_two().max(4);
        if self.item_size == 0 {
            self.capacity = new_cap;
            self.change_ticks.reserve(additional);
            self.added_ticks.reserve(additional);
            return;
        }
        if self.capacity == 0 {
            // First allocation — via alloc
            let new_layout = self.layout_for(new_cap);
            self.data = unsafe {
                let ptr = alloc(new_layout);
                assert!(!ptr.is_null(), "allocation failed");
                ptr
            };
        } else {
            // Reallocation — realloc: one syscall instead of alloc+copy+dealloc.
            // `new_size` via `layout_for` — the same checked_mul as in the alloc
            // branch (A11: the neighboring path previously multiplied without an
            // overflow check).
            let old_layout = self.layout_for(self.capacity);
            let new_size = self.layout_for(new_cap).size();
            self.data = unsafe {
                let ptr = realloc(self.data, old_layout, new_size);
                assert!(!ptr.is_null(), "reallocation failed");
                ptr
            };
        }
        self.capacity = new_cap;
        self.change_ticks.reserve(additional);
        self.added_ticks.reserve(additional);
    }

    /// Change tick for row `row`
    #[inline]
    pub fn get_tick(&self, row: usize) -> Tick {
        self.change_ticks
            .get(row)
            .map(|c| c.get())
            .unwrap_or(Tick::ZERO)
    }

    /// Component-added tick for row `row` (W3-1, `Added<T>`).
    #[inline]
    pub fn get_added_tick(&self, row: usize) -> Tick {
        self.added_ticks
            .get(row)
            .map(|c| c.get())
            .unwrap_or(Tick::ZERO)
    }

    /// Pointer to the tick array — for zero-cost `Changed<T>` query.
    /// `TickCell` is `#[repr(transparent)]` over `Tick`, so the base pointer is
    /// a valid `*const Tick` over the whole buffer.
    #[inline]
    pub fn ticks_ptr(&self) -> *const Tick {
        self.change_ticks.as_ptr() as *const Tick
    }

    /// Pointer to the added-ticks array — for zero-cost `Added<T>` query
    #[inline]
    pub fn added_ticks_ptr(&self) -> *const Tick {
        self.added_ticks.as_ptr() as *const Tick
    }

    /// Raw pointer to the data — for chunk-level parallelism
    #[inline]
    pub fn data_ptr(&self) -> *mut u8 {
        self.data
    }

    /// Allocated memory of the column: (data bytes, tick bytes) — for
    /// [`World::archetype_stats`](crate::World::archetype_stats) (W3-5).
    pub(crate) fn allocated_bytes(&self) -> (usize, usize) {
        let data = if self.item_size == 0 {
            0
        } else {
            self.capacity * self.item_size
        };
        let ticks = (self.change_ticks.capacity()
            + self.added_ticks.capacity()
            + self.block_change_ticks.capacity()
            + self.block_added_ticks.capacity())
            * std::mem::size_of::<Tick>();
        (data, ticks)
    }
}

impl Drop for Column {
    fn drop(&mut self) {
        if self.needs_drop {
            for i in 0..self.len {
                unsafe {
                    (self.drop_fn)(self.get_ptr(i));
                }
            }
        }
        if self.capacity > 0 && !self.data.is_null() && self.item_size > 0 {
            unsafe {
                dealloc(self.data, self.layout_for(self.capacity));
            }
        }
    }
}

/// [`Archetype::column_of`] entry of a component the archetype does not have.
const NO_COLUMN: u16 = u16::MAX;

/// All the entities that have exactly the same set of component types, and their components.
///
/// Each component type has its own [`Column`]; an entity is one row across the columns, and its
/// row in [`entities`](Self::entities) is the same row in every column. An archetype that loses
/// all its entities stays allocated and is reused when the set appears again.
pub struct Archetype {
    /// The archetype's id: its index in the world's archetype list.
    pub id: ArchetypeId,
    /// The component types of the archetype, sorted by id.
    pub component_ids: SmallVec<[ComponentId; 8]>,
    /// One column per component type, in the order of [`component_ids`](Self::component_ids).
    pub columns: Vec<Column>,
    /// The entity of every row, in row order.
    pub entities: Vec<Entity>,
    /// `ComponentId.0` -> its column, [`NO_COLUMN`] where the archetype has no such component;
    /// sized to the largest id present + 1, so an id past the end is absent too.
    ///
    /// Direct, because every column access starts here - `get`, `get_mut`, `insert`, a query
    /// entering an archetype. It replaced a linear scan over `component_ids` (and a hash map for
    /// archetypes wider than eight): `changed_iter` -24 %, `get_component` -10 %. The price is
    /// memory: two bytes for every id up to the largest one present - what bevy's tables pay for
    /// the same answer.
    column_of: Box<[u16]>,
    /// The archetype an entity moves to when the component is added: a cache the world fills
    /// on the first such move, so later ones do not search.
    pub add_edges: FxHashMap<ComponentId, ArchetypeId>,
    /// The archetype an entity moves to when the component is removed; the same cache as
    /// [`add_edges`](Self::add_edges).
    pub remove_edges: FxHashMap<ComponentId, ArchetypeId>,
}

impl Archetype {
    /// An empty archetype of the given component types, with one empty column per type.
    ///
    /// `component_infos` must describe the types of `component_ids`, in the same order: the
    /// columns are built from the infos and looked up by the ids, and nothing checks that they
    /// agree.
    ///
    /// # Panics
    ///
    /// If there are 65535 component types or more.
    pub fn new(
        id: ArchetypeId,
        component_ids: SmallVec<[ComponentId; 8]>,
        component_infos: &[&ComponentInfo],
    ) -> Self {
        let columns: Vec<Column> = component_infos.iter().map(|i| Column::new(i)).collect();
        assert!(
            component_ids.len() < NO_COLUMN as usize,
            "an archetype of {} components exceeds the column index range",
            component_ids.len()
        );
        let span = component_ids.iter().map(|c| c.0 as usize + 1).max().unwrap_or(0);
        let mut column_of = vec![NO_COLUMN; span].into_boxed_slice();
        for (i, &cid) in component_ids.iter().enumerate() {
            column_of[cid.0 as usize] = i as u16;
        }
        Self {
            id,
            component_ids,
            columns,
            entities: Vec::new(),
            column_of,
            add_edges: FxHashMap::default(),
            remove_edges: FxHashMap::default(),
        }
    }

    /// The number of entities (rows) in the archetype.
    #[inline]
    pub fn len(&self) -> usize {
        self.entities.len()
    }
    /// Whether the archetype holds no entity.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// The column of `component_id` (columns are built in the order of `component_ids`).
    #[inline]
    pub fn column_index(&self, component_id: ComponentId) -> Option<usize> {
        match self.column_of.get(component_id.0 as usize) {
            Some(&col) if col != NO_COLUMN => Some(col as usize),
            _ => None,
        }
    }

    /// Whether the archetype's set includes the component type.
    #[inline]
    pub fn has_component(&self, component_id: ComponentId) -> bool {
        self.column_index(component_id).is_some()
    }

    /// # Safety
    /// `row < self.len` and `T` must be the component type registered under
    /// `component_id`. Returns a shared reference; no exclusive reference to the
    /// row may be live. `None` if the archetype lacks the component.
    pub unsafe fn get_component<T>(&self, row: usize, component_id: ComponentId) -> Option<&T> {
        let col_idx = self.column_index(component_id)?;
        Some(self.columns[col_idx].get::<T>(row))
    }

    /// # Safety
    /// `row < self.len` and `T` must be the component type registered under
    /// `component_id`. Returns an exclusive reference; no other reference to the
    /// row may be live. `None` if the archetype lacks the component.
    pub unsafe fn get_component_mut<T>(
        &mut self,
        row: usize,
        component_id: ComponentId,
    ) -> Option<&mut T> {
        let col_idx = self.column_index(component_id)?;
        Some(self.columns[col_idx].get_mut::<T>(row))
    }

    /// The change tick of one component in the given row (`None` if the
    /// archetype lacks the component). Manual change detection for dynamic
    /// consumers (RT-1) — compare with `Tick::is_newer_than`.
    pub fn change_tick_of(&self, row: usize, component_id: ComponentId) -> Option<Tick> {
        let col_idx = self.column_index(component_id)?;
        Some(self.columns[col_idx].get_tick(row))
    }

    /// Update the change tick for a component in the given row.
    ///
    /// Uses raw pointers for interior mutation through `&self`, which allows
    /// updating the tick without `&mut self`.
    ///
    /// # Safety
    /// - `row` must be < the column's len
    /// - No other mutable reference to the column may exist
    pub unsafe fn set_change_tick(&self, row: usize, component_id: ComponentId, tick: Tick) {
        if let Some(col_idx) = self.column_index(component_id) {
            self.columns[col_idx].set_change_tick(row, tick);
        }
    }

    /// Reserve a fresh entity row (columns are filled separately). Returns the
    /// new row index.
    ///
    /// # Safety
    /// The caller must initialise every column at the returned row (via
    /// [`write_component`](Self::write_component)) before the row is read, so the
    /// archetype's parallel `entities`/columns stay length-consistent.
    pub unsafe fn allocate_row(&mut self, entity: Entity) -> usize {
        let row = self.entities.len();
        self.entities.push(entity);
        row
    }

    /// # Safety
    /// `src` points to an initialized value of the component type registered
    /// under `component_id`, moved into the column; `row` is either `col.len`
    /// (append) or `< col.len` (overwrite of an already moved-out/trivial slot —
    /// the old value is NOT dropped). No-op if the archetype lacks the component.
    pub unsafe fn write_component(
        &mut self,
        row: usize,
        component_id: ComponentId,
        src: *const u8,
        tick: Tick,
    ) {
        if let Some(col_idx) = self.column_index(component_id) {
            let col = &mut self.columns[col_idx];
            if row >= col.len {
                col.push(src, tick);
            } else {
                col.write_at(row, src, tick);
            }
        }
    }

    /// Write a component: into a new row — push, over a live value — replace
    /// (dropping the old one). Used by the batched `insert_parts` (W2-1).
    ///
    /// # Safety
    /// `src` points to an initialized value of the component type registered
    /// under `component_id`, moved in. For `row < col.len` the existing live
    /// value is dropped and replaced; for `row == col.len` it is appended.
    /// No-op if the archetype lacks the component.
    pub unsafe fn write_or_replace_component(
        &mut self,
        row: usize,
        component_id: ComponentId,
        src: *const u8,
        tick: Tick,
    ) {
        if let Some(col_idx) = self.column_index(component_id) {
            let col = &mut self.columns[col_idx];
            if row >= col.len {
                col.push(src, tick);
            } else {
                col.replace_at(row, src, tick);
            }
        }
    }

    /// Remove `row` from every column (dropping its values) and swap-remove the
    /// entity slot. Returns the entity that was relocated into `row` (the ex-last
    /// row), or `None` if `row` was already last.
    ///
    /// # Safety
    /// `row < self.len` and all columns share that length (row-consistent).
    pub unsafe fn remove_row(&mut self, row: usize) -> Option<Entity> {
        let last = self.entities.len() - 1;
        for col in &mut self.columns {
            col.swap_remove_and_drop(row);
        }
        if row != last {
            self.entities.swap(row, last);
            self.entities.pop();
            Some(self.entities[row])
        } else {
            self.entities.pop();
            None
        }
    }

    /// Public column iterator via ColumnView (safe, no raw).
    pub fn columns(&self) -> impl Iterator<Item = ColumnView<'_>> {
        self.columns.iter().map(|col| ColumnView { col })
    }

    /// All columns of the archetype, in the order of [`component_ids`](Self::component_ids).
    ///
    /// Reading the slice is safe; the `unsafe` accessors of [`Column`] carry their own
    /// contracts (the right component type, a row below the column's length).
    #[inline]
    pub fn columns_raw(&self) -> &[Column] {
        &self.columns
    }

    /// The entity of every row, in row order.
    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }
}

/// Description of a single archetype chunk for chunk-level parallelism.
///
/// A range of rows `[start_row, start_row + len)` of one archetype, with the entities of those
/// rows. It borrows the archetype's entity list and holds no pointer to the columns.
pub struct ArchetypeChunk<'a> {
    /// The entities of the chunk's rows.
    pub entities: &'a [Entity],
    /// The archetype the rows belong to.
    pub arch_id: ArchetypeId,
    /// Index of the start row within the archetype (for column_index lookup)
    pub start_row: usize,
    /// The number of rows in the chunk.
    pub len: usize,
}

/// Split an archetype into fixed-size chunks.
///
/// Returns chunks of `chunk_size` rows in row order; the last may be smaller, and an empty
/// archetype gives none.
///
/// # Panics
///
/// If `chunk_size` is 0.
pub fn archetype_chunks(
    arch: &Archetype,
    chunk_size: usize,
) -> impl Iterator<Item = ArchetypeChunk<'_>> {
    let total = arch.entities.len();
    let num_chunks = total.div_ceil(chunk_size);
    (0..num_chunks).map(move |i| {
        let start = i * chunk_size;
        let end = (start + chunk_size).min(total);
        ArchetypeChunk {
            entities: &arch.entities[start..end],
            arch_id: arch.id,
            start_row: start,
            len: end - start,
        }
    })
}

// ── Tests ────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::{ComponentId, ComponentInfo, Tick};
    use smallvec::SmallVec;

    unsafe fn noop_drop(_ptr: *mut u8) {}

    fn make_info(id: u32) -> ComponentInfo {
        ComponentInfo {
            id: ComponentId(id),
            name: "test",
            type_id: std::any::TypeId::of::<f32>(),
            size: std::mem::size_of::<f32>(),
            align: std::mem::align_of::<f32>(),
            drop_fn: noop_drop,
            needs_drop: true,
            serde: None,
            serde_alt: [None, None],
            map_entities: None,
            legacy_bincode: None,
        }
    }

    // ── Column tests ──────────────────────────────────────────

    #[test]
    fn column_push_and_get() {
        let info = make_info(0);
        let mut col = Column::new(&info);
        assert_eq!(col.len, 0);
        assert_eq!(col.capacity, 0);

        let val: f32 = 42.0;
        unsafe {
            col.push(&val as *const f32 as *const u8, Tick(1));
        }
        assert_eq!(col.len, 1);
        assert!(col.capacity >= 1);
        assert_eq!(col.change_ticks.len(), 1);

        unsafe {
            let stored: &f32 = col.get::<f32>(0);
            assert_eq!(*stored, 42.0);
        }
    }

    #[test]
    fn column_push_many_grows_capacity() {
        let info = make_info(0);
        let mut col = Column::new(&info);
        let n = 200;

        for i in 0..n {
            let val: f32 = i as f32;
            unsafe {
                col.push(&val as *const f32 as *const u8, Tick(i as u32));
            }
        }
        assert_eq!(col.len, n);
        assert!(col.capacity >= n);
        assert_eq!(col.change_ticks.len(), n);

        for i in 0..n {
            unsafe {
                let stored: &f32 = col.get::<f32>(i);
                assert_eq!(*stored, i as f32);
            }
            assert_eq!(col.get_tick(i).0, i as u32);
        }
    }

    /// PE-C2: the per-column aggregates are an upper bound of the row ticks on
    /// every write path, only ever rise, and clamp with the W2-3 window pass.
    #[test]
    fn tick_aggregates_follow_writes_and_clamp() {
        let info = make_info(0);
        let mut col = Column::new(&info);
        assert_eq!(col.max_change_tick(), Tick::ZERO);
        assert_eq!(col.max_added_tick(), Tick::ZERO);

        // push (fresh value): both aggregates rise to the spawn tick.
        let val: f32 = 1.0;
        unsafe { col.push(&val as *const f32 as *const u8, Tick(5)) };
        assert_eq!(col.max_change_tick(), Tick(5));
        assert_eq!(col.max_added_tick(), Tick(5));

        // Interior stamp (the Mut/set_change_tick path): change aggregate rises.
        unsafe { col.set_change_tick(0, Tick(9)) };
        assert_eq!(col.max_change_tick(), Tick(9));
        assert_eq!(col.max_added_tick(), Tick(5), "added is untouched by mutation");

        // An OLDER stamp must not lower the upper bound.
        unsafe { col.set_change_tick(0, Tick(7)) };
        assert_eq!(col.max_change_tick(), Tick(9));

        // A moved row with fresher ticks raises the destination aggregates —
        // the PE-C2 false-negative case.
        let val2: f32 = 2.0;
        unsafe {
            if col.len >= col.capacity {
                col.grow();
            }
            let dst = col.get_ptr(1);
            std::ptr::copy_nonoverlapping(&val2 as *const f32 as *const u8, dst, col.item_size);
            col.push_moved_ticks(Tick(12), Tick(11));
        }
        assert_eq!(col.max_change_tick(), Tick(12));
        assert_eq!(col.max_added_tick(), Tick(11));

        // stamp_range (dense write slice): one raise for the whole range.
        unsafe { col.stamp_range(0, 2, Tick(20)) };
        assert_eq!(col.max_change_tick(), Tick(20));

        // swap_remove does NOT lower the aggregate (conservative upper bound).
        unsafe { col.swap_remove_and_drop(1) };
        assert_eq!(col.max_change_tick(), Tick(20));

        // The W2-3 clamp pulls a stale aggregate into the window like row ticks.
        let current = Tick(Tick::MAX_CHANGE_AGE.wrapping_mul(2));
        col.check_change_ticks(current);
        assert_eq!(col.max_change_tick(), Tick(current.0 - Tick::MAX_CHANGE_AGE));
        assert_eq!(col.max_added_tick(), Tick(current.0 - Tick::MAX_CHANGE_AGE));
    }

    /// A8 regression: if a component's `Drop` panics during
    /// `swap_remove_and_drop`, the removed value must be dropped exactly once
    /// and no live value double-dropped. The fix shrinks `len` before running
    /// the drop, so the panicking slot sits outside the live range and
    /// `Drop for Column` skips it. Pre-fix this dropped the value while it was
    /// still inside `[0, len)`, so column teardown dropped it again (a second
    /// panic during unwind = process abort).
    #[test]
    fn swap_remove_and_drop_panic_no_double_drop() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        static PANIC_ON: AtomicUsize = AtomicUsize::new(usize::MAX);

        unsafe fn counting_panic_drop(ptr: *mut u8) {
            let v = *(ptr as *const u32) as usize;
            DROPS.fetch_add(1, Ordering::SeqCst);
            if v == PANIC_ON.load(Ordering::SeqCst) {
                panic!("drop panicked on {v}");
            }
        }

        DROPS.store(0, Ordering::SeqCst);
        PANIC_ON.store(10, Ordering::SeqCst);

        let info = ComponentInfo {
            id: ComponentId(0),
            name: "panicky",
            type_id: std::any::TypeId::of::<u32>(),
            size: std::mem::size_of::<u32>(),
            align: std::mem::align_of::<u32>(),
            drop_fn: counting_panic_drop,
            needs_drop: true,
            serde: None,
            serde_alt: [None, None],
            map_entities: None,
            legacy_bincode: None,
        };
        let mut col = Column::new(&info);
        for v in [10u32, 20, 30] {
            unsafe { col.push(&v as *const u32 as *const u8, Tick(1)) };
        }

        // Remove row 0 (value 10) — its Drop panics. Contained by catch_unwind.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            col.swap_remove_and_drop(0);
        }));
        assert!(result.is_err(), "the panicking Drop must propagate");

        // Exactly one drop so far: the removed value, dropped once. The hole was
        // filled by the ex-last value (30); nothing else has been dropped.
        assert_eq!(DROPS.load(Ordering::SeqCst), 1);
        assert_eq!(col.len, 2);
        unsafe {
            assert_eq!(*col.get::<u32>(0), 30, "last value filled the hole");
            assert_eq!(*col.get::<u32>(1), 20);
        }

        // Tearing down the column drops only the two live values (20, 30),
        // neither of which is PANIC_ON — so no second drop of value 10.
        PANIC_ON.store(usize::MAX, Ordering::SeqCst);
        drop(col);
        assert_eq!(
            DROPS.load(Ordering::SeqCst),
            3,
            "removed value dropped once + two live values — no double-drop"
        );
    }

    /// A11: the column allocation size must go through `checked_mul`
    /// (`layout_for`) on every path — a huge `item_size` that overflows
    /// `item_size * capacity` must panic loudly, not silently wrap into a
    /// too-small allocation (heap corruption). The realloc path now reuses the
    /// same `layout_for` as the alloc path, so both are covered.
    #[test]
    #[should_panic(expected = "overflow in layout_for")]
    fn column_alloc_size_overflow_panics_loudly() {
        let info = ComponentInfo {
            id: ComponentId(0),
            name: "huge",
            type_id: std::any::TypeId::of::<u8>(),
            size: usize::MAX / 2,
            align: 1,
            drop_fn: noop_drop,
            needs_drop: true,
            serde: None,
            serde_alt: [None, None],
            map_entities: None,
            legacy_bincode: None,
        };
        let mut col = Column::new(&info);
        // new_cap == 4 → item_size * 4 overflows usize → checked_mul panics.
        col.reserve(4);
    }

    #[test]
    fn column_write_at_existing_row() {
        let info = make_info(0);
        let mut col = Column::new(&info);

        unsafe {
            col.push(&(1.0_f32) as *const f32 as *const u8, Tick(1));
            col.push(&(2.0_f32) as *const f32 as *const u8, Tick(1));
        }

        unsafe {
            col.write_at(0, &(99.0_f32) as *const f32 as *const u8, Tick(100));
        }

        unsafe {
            assert_eq!(*col.get::<f32>(0), 99.0);
            assert_eq!(*col.get::<f32>(1), 2.0);
        }
        assert_eq!(col.get_tick(0).0, 100);
    }

    #[test]
    fn column_swap_remove_no_drop() {
        let info = make_info(0);
        let mut col = Column::new(&info);

        for i in 0..5 {
            let val: f32 = i as f32;
            unsafe {
                col.push(&val as *const f32 as *const u8, Tick(i as u32));
            }
        }

        unsafe {
            col.swap_remove_no_drop(1);
        }
        assert_eq!(col.len, 4);
        // The last element (4.0) is moved into the removed slot (1)
        unsafe {
            assert_eq!(*col.get::<f32>(0), 0.0);
            assert_eq!(*col.get::<f32>(1), 4.0);
            assert_eq!(*col.get::<f32>(2), 2.0);
            assert_eq!(*col.get::<f32>(3), 3.0);
        }
    }

    #[test]
    fn column_swap_remove_last_noop() {
        let info = make_info(0);
        let mut col = Column::new(&info);

        unsafe {
            col.push(&(5.0_f32) as *const f32 as *const u8, Tick(1));
        }
        assert_eq!(col.len, 1);

        unsafe {
            col.swap_remove_no_drop(0);
        }
        assert_eq!(col.len, 0);
    }

    #[test]
    fn column_reserve_pre_allocation() {
        let info = make_info(0);
        let mut col = Column::new(&info);
        col.reserve(100);
        assert!(col.capacity >= 100);
        assert_eq!(col.len, 0);
    }

    #[test]
    fn column_change_tick_tracking() {
        let info = make_info(0);
        let mut col = Column::new(&info);

        unsafe {
            col.push(&(1.0_f32) as *const f32 as *const u8, Tick(10));
            col.push(&(2.0_f32) as *const f32 as *const u8, Tick(20));
        }

        assert_eq!(col.get_tick(0).0, 10);
        assert_eq!(col.get_tick(1).0, 20);

        unsafe {
            col.write_at(0, &(3.0_f32) as *const f32 as *const u8, Tick(30));
        }
        assert_eq!(col.get_tick(0).0, 30);
    }

    #[test]
    fn column_zero_sized_type() {
        let info = ComponentInfo {
            id: ComponentId(99),
            name: "zst",
            type_id: std::any::TypeId::of::<()>(),
            size: 0,
            align: 1,
            drop_fn: noop_drop,
            needs_drop: true,
            serde: None,
            serde_alt: [None, None],
            map_entities: None,
            legacy_bincode: None,
        };
        let mut col = Column::new(&info);
        unsafe {
            col.push(
                std::ptr::NonNull::<()>::dangling().as_ptr() as *const u8,
                Tick(1),
            );
        }
        assert_eq!(col.len, 1);
    }

    // ── Archetype tests ───────────────────────────────────────

    fn make_arch(id: u32, component_ids: &[u32]) -> Archetype {
        let ids: SmallVec<[ComponentId; 8]> =
            component_ids.iter().map(|&i| ComponentId(i)).collect();
        let infos: Vec<ComponentInfo> = component_ids.iter().map(|&i| make_info(i)).collect();
        let info_refs: Vec<&ComponentInfo> = infos.iter().collect();
        Archetype::new(ArchetypeId(id), ids, &info_refs)
    }

    fn make_entity(index: u32, generation: u32) -> Entity {
        Entity { index, generation }
    }

    #[test]
    fn column_index_answers_present_absent_and_out_of_range_ids() {
        // Sorted ids with gaps, one wide (more than the eight the old linear scan took).
        let ids = [2u32, 3, 5, 8, 13, 21, 34, 55, 89, 144];
        let arch = make_arch(0, &ids);
        for (col, &id) in ids.iter().enumerate() {
            assert_eq!(arch.column_index(ComponentId(id)), Some(col), "id {id}");
            assert!(arch.has_component(ComponentId(id)));
        }
        // Absent inside the span, below the first id, one past the last, far past, the sentinel.
        for id in [0u32, 1, 4, 9, 143, 145, 10_000, ComponentId::INVALID.0] {
            assert_eq!(arch.column_index(ComponentId(id)), None, "id {id}");
            assert!(!arch.has_component(ComponentId(id)));
        }
        // The empty archetype has no column at all.
        let empty = make_arch(1, &[]);
        assert_eq!(empty.column_index(ComponentId(0)), None);
    }

    #[test]
    fn archetype_allocate_row() {
        let mut arch = make_arch(0, &[0, 1]);
        let entity = make_entity(0, 100);
        let row = unsafe { arch.allocate_row(entity) };
        assert_eq!(row, 0);
        assert_eq!(arch.len(), 1);
    }

    #[test]
    fn archetype_write_and_read_component() {
        let mut arch = make_arch(0, &[0]);
        let entity = make_entity(0, 1);
        unsafe {
            arch.allocate_row(entity);
        }

        let val: f32 = 2.5;
        unsafe {
            arch.write_component(0, ComponentId(0), &val as *const f32 as *const u8, Tick(1));
        }

        unsafe {
            let stored: &f32 = arch.get_component::<f32>(0, ComponentId(0)).unwrap();
            assert_eq!(*stored, 2.5);
        }
    }

    #[test]
    fn archetype_remove_row() {
        let mut arch = make_arch(0, &[0]);
        let e1 = make_entity(0, 1);
        let e2 = make_entity(0, 2);

        unsafe {
            arch.allocate_row(e1);
            arch.write_component(
                0,
                ComponentId(0),
                &(1.0_f32) as *const f32 as *const u8,
                Tick(1),
            );
            arch.allocate_row(e2);
            arch.write_component(
                1,
                ComponentId(0),
                &(2.0_f32) as *const f32 as *const u8,
                Tick(1),
            );
        }
        assert_eq!(arch.len(), 2);

        let swapped = unsafe { arch.remove_row(0) };
        assert_eq!(arch.len(), 1);
        assert_eq!(swapped, Some(e2)); // the last one moved into slot 0
    }

    #[test]
    fn archetype_has_component() {
        let arch = make_arch(0, &[0, 1]);
        assert!(arch.has_component(ComponentId(0)));
        assert!(arch.has_component(ComponentId(1)));
        assert!(!arch.has_component(ComponentId(2)));
    }

    #[test]
    fn archetype_column_index() {
        let arch = make_arch(0, &[0, 1, 2]);
        assert_eq!(arch.column_index(ComponentId(0)), Some(0));
        assert_eq!(arch.column_index(ComponentId(1)), Some(1));
        assert_eq!(arch.column_index(ComponentId(2)), Some(2));
        assert_eq!(arch.column_index(ComponentId(3)), None);
    }

    #[test]
    fn archetype_edges() {
        let mut arch = make_arch(0, &[0]);
        arch.add_edges.insert(ComponentId(1), ArchetypeId(3));
        arch.remove_edges.insert(ComponentId(0), ArchetypeId(7));

        assert_eq!(arch.add_edges.get(&ComponentId(1)), Some(&ArchetypeId(3)));
        assert_eq!(
            arch.remove_edges.get(&ComponentId(0)),
            Some(&ArchetypeId(7))
        );
    }

    // ── ArchetypeChunk tests ──────────────────────────────────

    #[test]
    fn chunk_exact_size() {
        let mut arch = make_arch(0, &[0]);
        for i in 0..10 {
            unsafe {
                arch.allocate_row(make_entity(0, i));
            }
        }
        let chunks: Vec<_> = archetype_chunks(&arch, 5).collect();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].entities.len(), 5);
        assert_eq!(chunks[0].start_row, 0);
        assert_eq!(chunks[1].entities.len(), 5);
        assert_eq!(chunks[1].start_row, 5);
    }

    #[test]
    fn chunk_uneven() {
        let mut arch = make_arch(0, &[0]);
        for i in 0..7 {
            unsafe {
                arch.allocate_row(make_entity(0, i));
            }
        }
        let chunks: Vec<_> = archetype_chunks(&arch, 3).collect();
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].entities.len(), 3);
        assert_eq!(chunks[1].entities.len(), 3);
        assert_eq!(chunks[2].entities.len(), 1);
    }

    #[test]
    fn column_view_access() {
        let arch = make_arch(0, &[0, 1]);
        let views: Vec<_> = arch.columns().collect();
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].id(), ComponentId(0));
        assert_eq!(views[1].id(), ComponentId(1));
    }
}
