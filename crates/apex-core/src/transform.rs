//! TransformPropagation — hierarchical transforms.
//!
//! # Architecture
//!
//! - [`LocalTransform`] — entity position/rotation/scale (local space)
//! - [`GlobalTransform`] — resulting world matrix (recomputed from the hierarchy)
//! - [`propagate_transforms`] — exclusive system performing the hierarchical recompute
//!
//! # DX (after C1/C2)
//!
//! Manual `TransformDirty` is **removed**: dirty-detection goes through
//! `Changed<LocalTransform>` — reliable for mutations both via `Query<Write>` and
//! via `World::get_mut` (C1). Just change `LocalTransform` and the recompute
//! happens automatically, cascading to descendants. Just spawn an
//! entity with a single `LocalTransform` — `GlobalTransform` is created by the
//! **`propagate_transforms` system on its first pass** (not at spawn time; until then
//! `get::<GlobalTransform>` returns `None`). See the doc on [`GlobalTransform`].
//!
//! # Algorithm
//!
//! 1. Collect entities with `Changed<LocalTransform>` (since the previous run).
//! 2. Keep the "dirty-roots" — changed entities without a changed ancestor
//!    (the rest lie inside their subtrees and will be recomputed by the descent).
//! 3. For each dirty-root, descend the whole subtree (DFS), passing the
//!    parent world matrix by value: `Global = parent_global * Local`.
//!    Each node is visited exactly once; there are no stale parent reads by
//!    construction (the parent is always computed before the child).
//!
//! # Usage in the Scheduler
//!
//! ```ignore
//! use apex_core::transform::{LocalTransform, GlobalTransform, TransformPlugin};
//! use apex_scheduler::stage::StageLabel;
//!
//! TransformPlugin::register_components(&mut world);
//!
//! scheduler.add_system_to_stage(
//!     "propagate_transforms",
//!     apex_core::transform::propagate_transforms,
//!     StageLabel::PostUpdate,
//! );
//! ```

use glam::{DVec3, Mat3, Mat4, Quat, Vec3};

use crate::{component::Tick, entity::Entity, relations::ChildOf, world::World};

/// Generational "visit map" keyed by `entity.index`: O(1) mark/contains without
/// hashing and without per-frame clearing (generation comparison; reset on wrap).
/// 21k FxHashSet hash-inserts per frame cost more than the rest of propagate combined.
///
/// Public utility (CR-M4) for the "set of entities per frame" pattern — a replacement
/// for per-frame `FxHashSet<Entity>` in consumers (engine extract: shadow_markers,
/// skins active-set). The key is `entity.index()`; the entity generation is not involved,
/// so it is correct only for short-lived (per-frame) sets.
#[derive(Default)]
pub struct IndexStamp {
    stamps: Vec<u32>,
    generation: u32,
}

impl IndexStamp {
    /// Start a new generation (previous marks are instantly "forgotten").
    pub fn next_generation(&mut self) {
        let (g, wrapped) = self.generation.overflowing_add(1);
        self.generation = g;
        if wrapped || g == 0 {
            // Once every 2^32 frames: generation zero collides with the cells' default — clear them.
            self.stamps.iter_mut().for_each(|s| *s = u32::MAX);
            self.generation = 1;
        }
    }

    /// Mark the index in the current generation.
    #[inline]
    pub fn mark(&mut self, index: u32) {
        let i = index as usize;
        if i >= self.stamps.len() {
            self.stamps.resize(i + 1, self.generation.wrapping_sub(1));
        }
        self.stamps[i] = self.generation;
    }

    /// Whether the index is marked in the current generation.
    #[inline]
    pub fn contains(&self, index: u32) -> bool {
        self.stamps.get(index as usize) == Some(&self.generation)
    }
}

// ── Transform components ─────────────────────────────────────

/// Local transform of an entity (relative to the parent).
///
/// If the entity has no parent (no ChildOf) — this is its world transform.
///
/// # Precision model (large worlds, engine ADR-056 / TD-203)
///
/// `translation` is **f64**: the representable step of an f32 coordinate is
/// `|v|·2⁻²³` (a millimetre-true world ends at ~±16 km), and the loss happens
/// at the WRITE — a 1 cm step authored a thousand km out is swallowed before
/// any system sees it. Rotation and scale stay f32: their precision does not
/// decay with distance from the origin. This is the UE5 LWC split.
#[derive(Debug, Clone, Copy, PartialEq, apex_macros::Component)]
pub struct LocalTransform {
    pub translation: DVec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl LocalTransform {
    /// Identity transform (zero translation, identity rotation, unit scale).
    pub const IDENTITY: Self = Self {
        translation: DVec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub fn from_translation(t: DVec3) -> Self {
        Self {
            translation: t,
            ..Self::IDENTITY
        }
    }

    /// Transform from coordinates (the most frequent constructor, 1:1 Bevy
    /// `Transform::from_xyz` — but f64, see the type's precision model).
    #[inline]
    pub fn from_xyz(x: f64, y: f64, z: f64) -> Self {
        Self::from_translation(DVec3::new(x, y, z))
    }

    /// `from_translation` for an f32 vector (glTF node locals, math results
    /// that are f32 anyway). Exact: f32 → f64 widening is lossless.
    #[inline]
    pub fn from_translation_f32(t: Vec3) -> Self {
        Self::from_translation(t.as_dvec3())
    }

    pub fn from_rotation(r: Quat) -> Self {
        Self {
            rotation: r,
            ..Self::IDENTITY
        }
    }

    pub fn from_scale(s: Vec3) -> Self {
        Self {
            scale: s,
            ..Self::IDENTITY
        }
    }

    // ── Builders (1:1 Bevy Transform) ────────────────────────────

    /// Replace translation (builder).
    #[inline]
    #[must_use]
    pub fn with_translation(mut self, translation: DVec3) -> Self {
        self.translation = translation;
        self
    }

    /// Replace rotation (builder).
    #[inline]
    #[must_use]
    pub fn with_rotation(mut self, rotation: Quat) -> Self {
        self.rotation = rotation;
        self
    }

    /// Replace scale (builder).
    #[inline]
    #[must_use]
    pub fn with_scale(mut self, scale: Vec3) -> Self {
        self.scale = scale;
        self
    }

    /// Rotate so the local forward (−Z) points at `target`,
    /// and the local +Y is aligned to `up` without roll (1:1 Bevy
    /// `Transform::looking_at`).
    ///
    /// ⚠ This is NOT `Quat::from_rotation_arc` — that leaves an arbitrary roll
    /// (the horizon tilts).
    #[inline]
    #[must_use]
    pub fn looking_at(self, target: DVec3, up: Vec3) -> Self {
        // The difference of two far points is small — narrow AFTER subtracting.
        self.looking_to((target - self.translation).as_vec3(), up)
    }

    /// Rotate so the local forward (−Z) points along `direction`
    /// (1:1 Bevy `Transform::looking_to`). See [`Self::looking_at`].
    #[inline]
    #[must_use]
    pub fn looking_to(mut self, direction: Vec3, up: Vec3) -> Self {
        self.rotation = look_to_rotation(direction, up);
        self
    }

    // ── Directions (world axes of the local basis) ──────────────

    /// Local forward: −Z in world coordinates.
    #[inline]
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    /// Local back: +Z in world coordinates.
    #[inline]
    pub fn back(&self) -> Vec3 {
        self.rotation * Vec3::Z
    }

    /// Local right: +X in world coordinates.
    #[inline]
    pub fn right(&self) -> Vec3 {
        self.rotation * Vec3::X
    }

    /// Local left: −X in world coordinates.
    #[inline]
    pub fn left(&self) -> Vec3 {
        self.rotation * Vec3::NEG_X
    }

    /// Local up: +Y in world coordinates.
    #[inline]
    pub fn up(&self) -> Vec3 {
        self.rotation * Vec3::Y
    }

    /// Local down: −Y in world coordinates.
    #[inline]
    pub fn down(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Y
    }

    /// Convert into a 4x4 affine matrix. **Lossy for far-out translations**
    /// (f64 → f32): fine for local-space math (bone chains, node templates,
    /// near-origin fixtures); the propagation itself never uses it — the
    /// translation column stays f64 end to end.
    #[inline]
    pub fn to_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            self.scale,
            self.rotation,
            self.translation.as_vec3(),
        )
    }

    /// The linear (rotation·scale) part — bit-identical to the upper-left 3×3
    /// of [`Self::to_matrix`] (same glam op sequence: quat basis, columns
    /// scaled), which keeps propagation results bit-stable vs the old Mat4
    /// composition.
    #[inline]
    pub fn linear_m3(&self) -> Mat3 {
        let r = Mat3::from_quat(self.rotation);
        Mat3::from_cols(
            r.x_axis * self.scale.x,
            r.y_axis * self.scale.y,
            r.z_axis * self.scale.z,
        )
    }
}

/// Quaternion "look along `direction` with `up` without roll" — the canonical
/// look-rotation (1:1 Bevy `Transform::looking_to`): back = −direction,
/// right = up × back, up' = back × right. Degenerate inputs (zero/NaN
/// direction, up ∥ direction) fall back safely as in Bevy
/// (`any_orthonormal_vector`).
///
/// **Public because a hand-rolled copy of these five lines is a trap, not a
/// convenience.** The naive form (`right = up.cross(back).normalize()`) is
/// DEGENERATE for an aim along `up` — and looking straight down with an up of
/// +Y is the everyday case: an overhead sun, a spot pointed at the floor, a top
/// view. There the cross product is zero, `normalize` divides by it, and the
/// NaN basis rides silently into every matrix derived from the rotation.
/// Callers that need only the rotation (a light, a camera basis, a test
/// fixture) call THIS instead of writing the basis out again;
/// [`LocalTransform::looking_to`] and [`GlobalTransform::looking_at`] are the
/// same function wearing a transform.
#[inline]
#[must_use]
pub fn look_to_rotation(direction: Vec3, up: Vec3) -> Quat {
    let back = -direction.try_normalize().unwrap_or(Vec3::NEG_Z);
    let up = up.try_normalize().unwrap_or(Vec3::Y);
    let right = up
        .cross(back)
        .try_normalize()
        .unwrap_or_else(|| up.any_orthonormal_vector());
    let up = back.cross(right);
    Quat::from_mat3(&Mat3::from_cols(right, up, back))
}

impl Default for LocalTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// Global (world) transform of an entity.
///
/// # When it appears (important!)
///
/// `GlobalTransform` is **NOT added at spawn time** — just spawn an
/// entity with a single [`LocalTransform`]. The component is created **automatically** by the
/// [`propagate_transforms`] system on its **first pass** after the spawn (for entities that
/// have a `LocalTransform` but not yet a `GlobalTransform`).
///
/// In practice: between `world.spawn((LocalTransform...,))` and the first run of
/// `propagate_transforms` (PostUpdate), `world.get::<GlobalTransform>(e)` returns
/// `None`. After the first pass — `Some(..)` with a correct matrix. Rendering and
/// other consumers read `GlobalTransform` after propagate within the same frame.
///
/// If `GlobalTransform` is needed **immediately** at spawn — add it to the bundle
/// explicitly: `world.spawn((LocalTransform::from_translation(t), GlobalTransform::IDENTITY))`
/// (its value will be recomputed by propagate anyway).
///
/// Recomputed in PostUpdate by the `propagate_transforms` system.
/// Not serialized — reconstructed from the hierarchy + LocalTransform.
///
/// # Representation (engine ADR-056 hybrid, ratified 2026-07-30)
///
/// The linear part (`m3`: rotation·scale·shear — the full upper-left 3×3 of
/// the old `Mat4`, so non-uniform-scaled hierarchies keep their shear) stays
/// **f32**; the translation is **f64**. Same 64 bytes as the old `Mat4`
/// newtype; orientation precision does not decay with distance, translation
/// precision no longer decays either. A full `DMat4` would double both the
/// memory and the propagation cost for no measurable gain.
///
/// Consumers narrow through ONE of two funnels:
/// - [`Self::rebased_mat4`] — exact narrowing into a render/anchor window
///   (subtract the f64 origin FIRST); the engine's extract boundary.
/// - [`Self::to_mat4_lossy`] — the absolute matrix in f32, i.e. exactly the
///   pre-C2 behavior; fine near the origin, quantizes far out (`|v|·2⁻²³`).
#[derive(Debug, Clone, Copy, PartialEq, apex_macros::Component)]
pub struct GlobalTransform {
    /// Rotation·scale·shear — the full linear part, f32.
    pub m3: Mat3,
    /// World translation, f64 (the authoritative half; engine TD-203).
    pub translation: DVec3,
}

impl GlobalTransform {
    pub const IDENTITY: Self = Self {
        m3: Mat3::IDENTITY,
        translation: DVec3::ZERO,
    };

    /// World transform from coordinates (for spawning root entities
    /// that need the matrix immediately — before the first propagate).
    #[inline]
    pub fn from_xyz(x: f64, y: f64, z: f64) -> Self {
        Self {
            m3: Mat3::IDENTITY,
            translation: DVec3::new(x, y, z),
        }
    }

    /// Exact widening from an affine f32 matrix (fixtures, glTF spawn
    /// matrices, math results that were f32 anyway). f32 → f64 is lossless.
    #[inline]
    pub fn from_mat4(m: Mat4) -> Self {
        Self {
            m3: Mat3::from_mat4(m),
            translation: m.w_axis.truncate().as_dvec3(),
        }
    }

    /// World transform "from `eye`, looking at `target`" (the same
    /// roll-free look-rotation as [`LocalTransform::looking_at`]).
    /// Typical case — spawning a light/camera by matrix.
    #[inline]
    pub fn looking_at(eye: DVec3, target: DVec3, up: Vec3) -> Self {
        Self {
            m3: Mat3::from_quat(look_to_rotation((target - eye).as_vec3(), up)),
            translation: eye,
        }
    }

    /// The absolute world matrix, narrowed to f32 — **exactly the pre-C2
    /// value** (the old `Mat4` newtype), including its far-from-origin
    /// quantization. For near-origin/main-thread math that tolerated f32
    /// before; anything crossing to the GPU goes through [`Self::rebased_mat4`].
    #[inline]
    pub fn to_mat4_lossy(&self) -> Mat4 {
        mat4_from_m3_t(self.m3, self.translation.as_vec3())
    }

    /// The window-relative world matrix: the translation is rebased against
    /// `origin` in f64 BEFORE narrowing, the 3×3 passes through bit-for-bit.
    /// This is the single exact f64 → f32 funnel (the engine's extract
    /// boundary; ADR-056 camera-relative rendering).
    #[inline]
    pub fn rebased_mat4(&self, origin: DVec3) -> Mat4 {
        mat4_from_m3_t(self.m3, (self.translation - origin).as_vec3())
    }

    /// World forward (−Z), 1:1 Bevy `GlobalTransform::forward`. See [`TransformDirections`].
    #[inline]
    pub fn forward(&self) -> Vec3 {
        (-self.m3.z_axis).normalize_or_zero()
    }
    /// World back (+Z), 1:1 Bevy `GlobalTransform::back`. See [`TransformDirections`].
    #[inline]
    pub fn back(&self) -> Vec3 {
        self.m3.z_axis.normalize_or_zero()
    }
    /// World right (+X), 1:1 Bevy `GlobalTransform::right`.
    #[inline]
    pub fn right(&self) -> Vec3 {
        self.m3.x_axis.normalize_or_zero()
    }
    /// World left (−X), 1:1 Bevy `GlobalTransform::left`.
    #[inline]
    pub fn left(&self) -> Vec3 {
        (-self.m3.x_axis).normalize_or_zero()
    }
    /// World up (+Y), 1:1 Bevy `GlobalTransform::up`.
    #[inline]
    pub fn up(&self) -> Vec3 {
        self.m3.y_axis.normalize_or_zero()
    }
    /// World down (−Y), 1:1 Bevy `GlobalTransform::down`.
    #[inline]
    pub fn down(&self) -> Vec3 {
        (-self.m3.y_axis).normalize_or_zero()
    }

    /// Compose with a child's local transform: `world = self ∘ local`.
    /// The linear parts multiply in f32 (bit-identical to the old Mat4×Mat4
    /// 3×3 block); the translation accumulates in f64 — the local offset is
    /// rotated/scaled through the parent's linear part widened to f64, so a
    /// kilometre-scale child offset loses nothing either.
    #[inline]
    pub fn mul_local(&self, local: &LocalTransform) -> Self {
        Self {
            m3: self.m3 * local.linear_m3(),
            translation: self.translation + self.m3.as_dmat3() * local.translation,
        }
    }
}

/// Affine 4×4 from a linear 3×3 + translation (glam has no such constructor
/// for `Mat4`; column extension is exact — no arithmetic involved).
#[inline]
fn mat4_from_m3_t(m3: Mat3, t: Vec3) -> Mat4 {
    Mat4::from_cols(
        m3.x_axis.extend(0.0),
        m3.y_axis.extend(0.0),
        m3.z_axis.extend(0.0),
        t.extend(1.0),
    )
}

/// Semantic accessors for world directions of a transform matrix (local→world),
/// 1:1 Bevy `Transform`/`GlobalTransform`: **forward = local −Z**, back = +Z, right = +X,
/// left = −X, up = +Y, down = −Y (each normalized).
///
/// **Use these instead of "raw" `±matrix.z_axis`/`x_axis`/`y_axis`.** Raw column access
/// is easy to get sign-wrong: for example, the view-matrix basis of a spot-light must be built from
/// `back()` (+Z), not from forward (−Z) — a sign mix-up mirrored the spotlight's shadow map
/// (it self-shadowed its own volumetric cone). Named directions make the sign impossible
/// to confuse (see `apex-engine/plans/TECH_DEBT.md`, fix 2026-06-15).
pub trait TransformDirections {
    /// Local −Z in world space (where the object "looks").
    fn forward(&self) -> Vec3;
    /// Local +Z in world space.
    fn back(&self) -> Vec3;
    /// Local +X in world space.
    fn right(&self) -> Vec3;
    /// Local −X in world space.
    fn left(&self) -> Vec3;
    /// Local +Y in world space.
    fn up(&self) -> Vec3;
    /// Local −Y in world space.
    fn down(&self) -> Vec3;
}

impl TransformDirections for Mat4 {
    #[inline]
    fn forward(&self) -> Vec3 {
        (-self.z_axis.truncate()).normalize_or_zero()
    }
    #[inline]
    fn back(&self) -> Vec3 {
        self.z_axis.truncate().normalize_or_zero()
    }
    #[inline]
    fn right(&self) -> Vec3 {
        self.x_axis.truncate().normalize_or_zero()
    }
    #[inline]
    fn left(&self) -> Vec3 {
        (-self.x_axis.truncate()).normalize_or_zero()
    }
    #[inline]
    fn up(&self) -> Vec3 {
        self.y_axis.truncate().normalize_or_zero()
    }
    #[inline]
    fn down(&self) -> Vec3 {
        (-self.y_axis.truncate()).normalize_or_zero()
    }
}

impl From<&LocalTransform> for GlobalTransform {
    /// World transform of a root entity == its local TRS (no parent).
    #[inline]
    fn from(local: &LocalTransform) -> Self {
        Self {
            m3: local.linear_m3(),
            translation: local.translation,
        }
    }
}

impl Default for GlobalTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

// ── Propagation system ─────────────────────────────────────────

/// Scratch buffers + change-detection state for [`propagate_transforms`].
/// Reused every frame, avoiding Vec allocations on the hot path.
#[derive(Default)]
pub struct TransformScratch {
    /// Tick of the previous propagate run — base for `Changed<LocalTransform>`.
    pub(crate) last_run: Tick,
    /// List of dirty entities from the query (step 1)
    pub(crate) dirty_entities: Vec<Entity>,
    /// O(1) dirty check by entity.index (generational stamp instead of a hash-set)
    pub(crate) dirty: IndexStamp,
    /// DFS descent stack over subtrees: (entity, PARENT world transform).
    pub(crate) stack: Vec<(Entity, GlobalTransform)>,
}

/// Exclusive system: recomputes `GlobalTransform` for every entity
/// whose `LocalTransform` **changed** since the previous run (`Changed<LocalTransform>`),
/// and all of their descendants. Manual `TransformDirty` is no longer needed — after C1,
/// `Changed<LocalTransform>` is reliable on all mutation paths (`Query<Write>` and
/// `World::get_mut`). Runs in PostUpdate.
///
/// # Algorithm (subtrees from dirty-roots)
///
/// 1. Collect entities with `Changed<LocalTransform>` (since the previous `last_run`).
/// 2. Keep the **dirty-roots** — changed entities that have NO changed
///    ancestor (the rest are inside their subtrees). The walk-up stops at the first
///    dirty ancestor, so in typical scenes this is 1–2 lookups per entity.
/// 3. From each dirty-root — an iterative DFS over the whole subtree, passing the
///    parent world matrix **by value**: `Global = parent_global * Local`;
///    if a `GlobalTransform` does not exist yet — auto-initialize it (DX: spawn with a single
///    `LocalTransform` is enough). Each node is visited exactly once and
///    strictly after its parent — there are no stale reads of the parent matrix by construction
///    (the previous version recomputed dirty nodes under a clean intermediate ancestor
///    twice: first with the old matrix, then again by cascade).
///
/// Cost — O(|union of dirty subtrees|): a static scene with a single
/// mover visits only its subtree; a fully animated one — every node
/// once. The `ChildOf` hierarchy is assumed acyclic (as everywhere in the core).
///
/// # Change-detection
///
/// The base is `scratch.last_run`; at the end `world.current_tick()` is written. Requires
/// per-frame tick advancement (`world.tick()` before `run()`; automatic in C7).
///
/// # Diagnostics
///
/// `APEX_PROP_TRACE=1` — logs the phases (changed-query / descent, number of dirty/visits).
///
/// # Resources
///
/// Uses [`TransformScratch`] to reuse buffers between frames.
///
/// Defensive bound on the ChildOf ancestor walk. `add_relation` rejects
/// cycle-forming edges, so a real hierarchy never approaches this; it only stops
/// a pathological/corrupt cycle from hanging the frame.
const MAX_PROPAGATE_DEPTH: usize = 1 << 20;

/// A node without a `LocalTransform` stops the cascade, and nothing below it is recomputed from
/// it. But an entity below it whose own `LocalTransform` changed this frame was classified by the
/// seed step as "covered by a dirty ancestor" (the ancestor walk does not know the cascade will
/// stop), so it is in no seed and no descent reaches it: its `GlobalTransform` would silently keep
/// last frame's value.
///
/// This walks the subtree under `blocked` and pushes every FIRST-reached changed entity onto `out`
/// as a seed, paired with its parent's stored world matrix - exactly the pair the seed step builds
/// for a changed entity under a clean parent (a missing `GlobalTransform` reads as identity there
/// too). That parent is valid: the walk only goes through unchanged nodes below a stopped cascade,
/// none of which this run recomputes. The rescued entity's own descent covers everything under it,
/// so the walk does not go past it. The subtree belongs to the descent that met `blocked`, so on
/// the parallel road it is read and pushed by one task only.
///
/// Runs only when a descent actually meets a node without a transform: a regular hierarchy pays
/// nothing.
#[cold]
#[inline(never)]
fn rescue_below_blocked(
    world: &World,
    child_of_idx: Option<u32>,
    gt_id: Option<crate::component::ComponentId>,
    dirty: &IndexStamp,
    blocked: Entity,
    out: &mut Vec<(Entity, GlobalTransform)>,
) {
    let Some(kind_idx) = child_of_idx else {
        return;
    };
    let mut scan: Vec<Entity> = vec![blocked];
    while let Some(parent) = scan.pop() {
        let mut parent_global: Option<GlobalTransform> = None;
        for &child in world.target_index.subjects(kind_idx, parent.index) {
            if dirty.contains(child.index) {
                let global = *parent_global.get_or_insert_with(|| {
                    gt_id
                        .and_then(|id| world.get_by_id::<GlobalTransform>(parent, id))
                        .copied()
                        .unwrap_or(GlobalTransform::IDENTITY)
                });
                out.push((child, global));
            } else {
                scan.push(child);
            }
        }
    }
}

pub fn propagate_transforms(world: &mut World) {
    // Take the scratch buffer out of the resources (or create a new one on the first call).
    // remove_resource moves the value into a local variable, releasing
    // the borrow of world — this lets us call world.get()/world.insert()
    // without a borrow-checker conflict.
    let mut scratch = world
        .remove_resource::<TransformScratch>()
        .unwrap_or_default();

    let last_run = scratch.last_run;
    // The window this run reads is closed as it is read (ADR-016): a transform written after this
    // pass - by an editor edit between frames, by a later system of the same stage - is stamped
    // strictly newer than `this_run` and is seen by the next pass instead of never.
    let this_run = world.increment_change_tick();

    // Clear all buffers (capacity is preserved — allocations are reused)
    scratch.dirty_entities.clear();
    scratch.dirty.next_generation();
    scratch.stack.clear();

    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let trace = *TRACE.get_or_init(|| std::env::var("APEX_PROP_TRACE").is_ok_and(|v| v == "1"));
    let t0 = crate::clock::Instant::now();

    // 1. Collect entities with a changed LocalTransform (since the previous run) and mark them in
    //    the stamp map. The semantics are exactly `Query<Changed<LocalTransform>>` (the same
    //    `is_newer_than`), but via a direct linear scan of the archetypes' tick columns: generic
    //    query iteration cost ~35ns/row (fetch_item indirection + closure),
    //    here — a tight loop over `Vec<Tick>` (parity pinned by the test
    //    `direct_tick_scan_matches_changed_query`).
    {
        let TransformScratch {
            dirty_entities,
            dirty,
            ..
        } = &mut scratch;
        if let Some(lt_id) = world.registry.get_id::<LocalTransform>() {
            for arch in &world.archetypes {
                let Some(col_idx) = arch.column_index(lt_id) else {
                    continue;
                };
                let col = &arch.columns[col_idx];
                // PE-C1: the column tick aggregate (PE-C2) rules out untouched
                // archetypes in O(1) — a static scene skips the row scan
                // entirely instead of reading every transform's tick per frame.
                if !col.max_change_tick().is_newer_than(last_run) {
                    continue;
                }
                // The block bounds (256 rows each) rule out the untouched stretches of a column
                // that changed only in part: a frame that moved a handful of nodes reads the
                // bounds and a handful of blocks, not every transform's tick.
                col.catch_up_blocks();
                let rows = arch.entities.len();
                let mut row = 0;
                while row < rows {
                    let block = row >> crate::archetype::TICK_BLOCK_SHIFT;
                    let block_end = ((block + 1) << crate::archetype::TICK_BLOCK_SHIFT).min(rows);
                    if col.block_may_pass(block, last_run) {
                        for (tick, &entity) in col.change_ticks[row..block_end]
                            .iter()
                            .zip(&arch.entities[row..block_end])
                        {
                            if tick.get().is_newer_than(last_run) {
                                dirty_entities.push(entity);
                                dirty.mark(entity.index);
                            }
                        }
                    }
                    row = block_end;
                }
            }
        }
    }
    let t1 = crate::clock::Instant::now();

    if scratch.dirty_entities.is_empty() {
        // Nothing changed — commit the tick and return.
        scratch.last_run = this_run;
        world.insert_resource(scratch);
        return;
    }

    let mut visits = 0usize;
    let gt_id = world.registry.get_id::<GlobalTransform>();
    // Pre-taken lookups for every per-entity step below: `World::get::<T>` re-derives the
    // `ComponentId` by `TypeId` hash on each call, and the generic relation accessors do the same
    // for the kind index. Both answers are constant for the whole run.
    let lt_id = world.component_id::<LocalTransform>();
    let child_of_idx = world.relations.get_idx::<ChildOf>();
    // Auto-creation of GlobalTransform (entity with a single LocalTransform): empty on the hot path
    // (required components); the structural insert happens at the end, not during the parallel descent.
    let mut missing: Vec<(Entity, GlobalTransform)> = Vec::new();
    let dirty_total = scratch.dirty_entities.len();

    // 2. ONE pass over the dirty set that classifies and resolves each entity at once:
    //    - no parent and no children  -> **simple**: its world matrix IS its local one, written
    //      right here, and it never reaches the seed/descent machinery at all;
    //    - a dirty ancestor exists    -> skipped (that ancestor's descent recomputes it);
    //    - otherwise                  -> a seed for the descent, carrying its (clean) parent matrix.
    //
    //    **The simple road, checked against the reference BEFORE choosing the form.** Bevy splits
    //    the same population off into `sync_simple_transforms` (`Without<ChildOf>, Without<Children>`
    //    -> `*global = GlobalTransform::from(*transform)`, a parallel query, no frontier at all) and
    //    only the rest goes through `propagate_parent_transforms`. Ours was a dirty-list + a seed
    //    vector + a DFS for everybody, and on a moving mass EVERY entity is simple: 100k roots were
    //    materialised into a `Vec<(Entity, GlobalTransform)>` (72 B per row, ~7 MB written per
    //    frame), drained into a second such vector, then walked as 100k one-node "subtrees". The
    //    bookkeeping cost an order of magnitude more than the transforms themselves.
    //
    //    **Why the classification is fused into the seed and is not a pass of its own.** It WAS a
    //    separate pass first, and the probe (`apex-bench --bin propagate_shapes`) priced that
    //    immediately: the flat mass went 7.10 -> 0.62 ms, but a 10k-node chain went 0.255 -> 0.408 ms
    //    (+60 %), because every node paid a parent lookup for the classification and then paid it
    //    AGAIN in the seed. One walk of the relation index answers both questions, so the hierarchy
    //    pays nothing for the mass's road.
    const PAR_MIN_DIRTY: usize = 4096;
    {
        let TransformScratch {
            dirty_entities,
            dirty,
            stack,
            ..
        } = &mut scratch;
        let dirty: &IndexStamp = dirty;
        // The `ChildOf` kind index is the one hoisted above (`World::target_of` is generic over the
        // relation kind and would re-derive it by `TypeId` hash on every call - twice per entity
        // here: its own parent, then the walk-up). `None` means no `ChildOf` was ever registered in
        // this world, so nothing has a parent and every dirty entity is its own root.
        let parent_of = |world: &World, entity: Entity| -> Option<Entity> {
            let kind_idx = child_of_idx?;
            if !world.is_alive(entity) {
                return None;
            }
            world
                .subject_index
                .first_with_kind(entity.index, kind_idx)
                .map(|p| p.target)
        };
        // One dirty entity: writes its own result (simple) or returns a seed for the descent.
        // Takes `&World` and writes through `write_global_parallel` on BOTH the parallel and the
        // sequential road - one road, one semantics: a row is written by exactly one thread and
        // there are no structural changes in this phase (`missing` is deferred to the end).
        let resolve = |world: &World,
                       entity: Entity,
                       visits: &mut usize,
                       missing: &mut Vec<(Entity, GlobalTransform)>|
         -> Option<(Entity, GlobalTransform)> {
            if !world.is_alive(entity) {
                return None;
            }
            let parent = parent_of(world, entity);
            if parent.is_none() {
                let has_children = child_of_idx
                    .is_some_and(|k| !world.target_index.subjects(k, entity.index).is_empty());
                if !has_children {
                    let local = lt_id.and_then(|id| world.get_by_id::<LocalTransform>(entity, id))?;
                    // A parentless node's parent matrix is identity - the very expression the
                    // descent would evaluate for it, so the result is bit-identical to the old path.
                    let global = GlobalTransform::IDENTITY.mul_local(local);
                    *visits += 1;
                    if !write_global_parallel(world, gt_id, entity, global, this_run) {
                        missing.push((entity, global));
                    }
                    return None;
                }
                return Some((entity, GlobalTransform::IDENTITY));
            }
            let mut ancestor = parent;
            let mut depth = 0usize;
            while let Some(p) = ancestor {
                if dirty.contains(p.index) {
                    return None; // covered by a dirty ancestor - recomputed by its descent
                }
                ancestor = parent_of(world, p);
                depth += 1;
                if depth > MAX_PROPAGATE_DEPTH {
                    // Defensive: a ChildOf cycle would loop here forever.
                    // `add_relation` now rejects cycle-forming edges, so this is
                    // unreachable in practice - treat the chain as a clean root
                    // rather than hanging the frame.
                    log::error!(
                        "propagate_transforms: ChildOf ancestor chain for {entity} exceeds depth limit — possible cycle"
                    );
                    break;
                }
            }
            // The parent is clean - its world matrix is valid from previous frames; a missing
            // `GlobalTransform` is treated as identity (previous semantics).
            let parent_global = parent
                .and_then(|p| world.get::<GlobalTransform>(p))
                .copied()
                .unwrap_or(GlobalTransform::IDENTITY);
            Some((entity, parent_global))
        };
        if dirty_entities.len() >= PAR_MIN_DIRTY {
            use rayon::prelude::*;
            let world_ref: &World = world;
            let (par_visits, mut seeds, mut par_missing) = dirty_entities
                .par_iter()
                .fold(
                    || {
                        (
                            0usize,
                            Vec::<(Entity, GlobalTransform)>::new(),
                            Vec::<(Entity, GlobalTransform)>::new(),
                        )
                    },
                    |(mut n, mut seeds, mut miss), &entity| {
                        if let Some(seed) = resolve(world_ref, entity, &mut n, &mut miss) {
                            seeds.push(seed);
                        }
                        (n, seeds, miss)
                    },
                )
                .reduce(
                    || (0usize, Vec::new(), Vec::new()),
                    |mut a, mut b| {
                        a.0 += b.0;
                        a.1.append(&mut b.1);
                        a.2.append(&mut b.2);
                        a
                    },
                );
            visits += par_visits;
            stack.append(&mut seeds);
            missing.append(&mut par_missing);
        } else {
            let world_ref: &World = world;
            for &entity in dirty_entities.iter() {
                if let Some(seed) = resolve(world_ref, entity, &mut visits, &mut missing) {
                    stack.push(seed);
                }
            }
        }
    }

    if scratch.stack.is_empty() {
        // Everything dirty was simple - no hierarchy work at all this frame.
        for (entity, global) in missing {
            world.insert(entity, global);
        }
        if trace {
            log::info!(
                "PROP_TRACE: total {:.2}ms | changed-query {:.2} | simple-only | dirty {dirty_total} \
                 simple {visits}",
                t0.elapsed().as_secs_f64() * 1000.0,
                (t1 - t0).as_secs_f64() * 1000.0,
            );
        }
        scratch.last_run = this_run;
        world.insert_resource(scratch);
        return;
    }

    let seeds = scratch.stack.len();
    let t2 = crate::clock::Instant::now();

    // 3. Descent. Two modes with identical semantics:
    //    — few roots / small subtrees → sequential in-place DFS;
    //    — many independent roots (typical: a crowd of animated characters) →
    //      phase A: parallel matrix computation over disjoint subtrees
    //      (read-only &World — Sync, as in parallel queries), phase B:
    //      sequential writes (get_mut/insert require &mut World).
    //      The subtrees are disjoint by construction (an entity has one parent, roots are not
    //      nested within each other), so the writes do not conflict and the order of phase B
    //      does not matter.
    //    Strategy: **widen-then-descend**. Parallelism over ROOTS is efficient (thread-local stack,
    //    no materialization of levels), but degrades when there are few roots and the subtrees are
    //    huge (ring → 10k foxes → 260k nodes: 56 roots). So FIRST we widen the frontier of roots with
    //    cheap sequential levels until it becomes wide (56 → 10000 foxes — we process only
    //    56 nodes), THEN — a parallel descent over the independent subtrees of the wide frontier. If
    //    the frontier is already wide (10000 animated character-roots) — the widening is skipped; if
    //    the tree is narrow and does not widen (a chain) — we bail out and descend as is.
    let mut frontier: Vec<(Entity, GlobalTransform)> = scratch.stack.drain(..).collect();

    // ── Widen phase: sequentially process the top (narrow) levels until the frontier becomes
    //    wide enough for good parallelism over subtrees. ──
    const WIDE_ENOUGH: usize = 1024;
    loop {
        if frontier.len() >= WIDE_ENOUGH || frontier.is_empty() {
            break;
        }
        let prev_len = frontier.len();
        let mut next: Vec<(Entity, GlobalTransform)> = Vec::new();
        for &(entity, pg) in &frontier {
            if !world.is_alive(entity) {
                continue;
            }
            // An entity without a LocalTransform stops the descent (the cascade goes only through
            // nodes with a transform); the changed entities below it become seeds of their own.
            let local = match world.get::<LocalTransform>(entity) {
                Some(l) => *l,
                None => {
                    rescue_below_blocked(
                        world,
                        child_of_idx,
                        gt_id,
                        &scratch.dirty,
                        entity,
                        &mut next,
                    );
                    continue;
                }
            };
            let global = pg.mul_local(&local);
            visits += 1;
            if let Some(mut gt) = world.get_mut::<GlobalTransform>(entity) {
                *gt = global;
            } else {
                missing.push((entity, global));
            }
            for child in world.targets_of(ChildOf, entity) {
                next.push((child, global));
            }
        }
        let grew = next.len() > prev_len;
        frontier = next;
        if !grew {
            // The level does not widen (a narrow/chained tree) — no point in widening further.
            break;
        }
    }

    // ── Attribution ladder (`APEX_PROP_LADDER=1`, diagnostic) ──────────────────────────────────
    // The descent is a single lap over several per-node steps, and a lap says only "how much", never
    // "of what". This pre-pass re-walks the SAME root frontier in the SAME parallel form, each pass
    // adding one more of the steps the real descent performs, so the cost lands on a named step
    // instead of on a guess. It pays by its OWN clock (the lesson of the extract ladder): the passes
    // run BEFORE the descent and print separately — the descent's lap never contains them, and a
    // ladder run is diagnostic, not comparable with a clean frame.
    {
        static LADDER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let ladder = *LADDER.get_or_init(|| std::env::var("APEX_PROP_LADDER").is_ok_and(|v| v == "1"));
        if ladder && frontier.len() >= 64 {
            use rayon::prelude::*;
            use std::hint::black_box;
            let world_ref: &World = world;
            let n = frontier.len();
            let lap = |f: &dyn Fn() -> usize| -> (f64, usize) {
                let t = crate::clock::Instant::now();
                let sink = f();
                (t.elapsed().as_secs_f64() * 1000.0, sink)
            };
            let (t_iter, _) = lap(&|| {
                frontier
                    .par_iter()
                    .map(|&(e, _)| black_box(e.index as usize))
                    .sum()
            });
            let (t_alive, _) = lap(&|| {
                frontier
                    .par_iter()
                    .filter(|&&(e, _)| black_box(world_ref.is_alive(e)))
                    .count()
            });
            let (t_local, _) = lap(&|| {
                frontier
                    .par_iter()
                    .filter(|&&(e, _)| {
                        world_ref.is_alive(e) && black_box(world_ref.get::<LocalTransform>(e)).is_some()
                    })
                    .count()
            });
            // The real descent allocates a fresh DFS stack per root (`Vec::with_capacity(64)`) —
            // priced here as its own step, because on a flat frontier that is one allocation per
            // entity and nothing in the lap above shows it.
            let (t_stack, _) = lap(&|| {
                frontier
                    .par_iter()
                    .map(|&(e, pg)| {
                        if !world_ref.is_alive(e) {
                            return 0;
                        }
                        let Some(local) = world_ref.get::<LocalTransform>(e) else {
                            return 0;
                        };
                        let mut stack: Vec<(Entity, GlobalTransform)> = Vec::with_capacity(64);
                        stack.push((e, pg.mul_local(local)));
                        black_box(stack.len())
                    })
                    .sum()
            });
            let (t_write, _) = lap(&|| {
                frontier
                    .par_iter()
                    .map(|&(e, pg)| {
                        if !world_ref.is_alive(e) {
                            return 0;
                        }
                        let Some(local) = world_ref.get::<LocalTransform>(e) else {
                            return 0;
                        };
                        let mut stack: Vec<(Entity, GlobalTransform)> = Vec::with_capacity(64);
                        let global = pg.mul_local(local);
                        stack.push((e, global));
                        black_box(write_global_parallel(world_ref, gt_id, e, global, this_run)) as usize
                    })
                    .sum()
            });
            let (t_children, _) = lap(&|| {
                frontier
                    .par_iter()
                    .map(|&(e, pg)| {
                        if !world_ref.is_alive(e) {
                            return 0;
                        }
                        let Some(local) = world_ref.get::<LocalTransform>(e) else {
                            return 0;
                        };
                        let mut stack: Vec<(Entity, GlobalTransform)> = Vec::with_capacity(64);
                        let global = pg.mul_local(local);
                        write_global_parallel(world_ref, gt_id, e, global, this_run);
                        for child in world_ref.targets_of(ChildOf, e) {
                            stack.push((child, global));
                        }
                        black_box(stack.len())
                    })
                    .sum()
            });
            // The real closure reports its visit count into ONE shared atomic, once per root — on a
            // flat frontier that is one read-modify-write per entity on a single cache line, and no
            // per-node step above can show it.
            let counter = std::sync::atomic::AtomicUsize::new(0);
            let (t_atomic, _) = lap(&|| {
                frontier
                    .par_iter()
                    .map(|&(e, pg)| {
                        if !world_ref.is_alive(e) {
                            return 0;
                        }
                        let Some(local) = world_ref.get::<LocalTransform>(e) else {
                            return 0;
                        };
                        let mut stack: Vec<(Entity, GlobalTransform)> = Vec::with_capacity(64);
                        let global = pg.mul_local(local);
                        write_global_parallel(world_ref, gt_id, e, global, this_run);
                        for child in world_ref.targets_of(ChildOf, e) {
                            stack.push((child, global));
                        }
                        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        black_box(stack.len())
                    })
                    .sum()
            });
            // Printed to stderr, not through `log`: a probe binary has no logger installed, and a
            // ladder that can only be read where a logger happens to exist is not an instrument.
            eprintln!(
                "PROP_LADDER (roots={n}, cumulative ms): iterate {t_iter:.3} | +is_alive {t_alive:.3} \
                 | +local {t_local:.3} | +stack_alloc {t_stack:.3} | +write {t_write:.3} \
                 | +children {t_children:.3} | +atomic {t_atomic:.3}"
            );
        }
    }

    // ── Descend phase: parallel descent over the independent subtrees of the wide frontier. ──
    const PAR_MIN_ROOTS: usize = 64;
    if frontier.len() >= PAR_MIN_ROOTS {
        use rayon::prelude::*;
        // Writes go DIRECTLY from the parallel descent via (archetype, row) pointers — the same
        // contract as parallel Write-queries (a row is written by exactly one thread): subtrees are
        // disjoint, an entity is visited once; there are no structural changes in this phase (missing is deferred).
        let roots = frontier;
        let dirty_ref: &IndexStamp = &scratch.dirty;
        let missing_par: std::sync::Mutex<Vec<(Entity, GlobalTransform)>> =
            std::sync::Mutex::new(Vec::new());
        let world_ref: &World = world;
        // The visit count is reduced PER TASK and summed at the end — not written into one shared
        // atomic per root. On a wide flat frontier the per-root `fetch_add` was ~2 ms/frame at 100k
        // roots (measured by the `APEX_PROP_LADDER` ladder): a read-modify-write on a single cache
        // line, contended by every worker thread, for a number nobody reads until the descent ends.
        // The DFS stack is likewise per TASK (`map_init`), not per root: a childless root needs no
        // heap at all, and a deep subtree still gets one buffer that grows once and is reused.
        let visits_par: usize = roots
            .par_iter()
            .map_init(
                || Vec::<(Entity, GlobalTransform)>::with_capacity(64),
                |stack, &(root, parent_global)| {
                    stack.clear();
                    stack.push((root, parent_global));
                    let mut local_missing: Vec<(Entity, GlobalTransform)> = Vec::new();
                    let mut n = 0usize;
                    while let Some((entity, pg)) = stack.pop() {
                        if !world_ref.is_alive(entity) {
                            continue;
                        }
                        let local = match lt_id
                            .and_then(|id| world_ref.get_by_id::<LocalTransform>(entity, id))
                        {
                            Some(l) => *l,
                            None => {
                                rescue_below_blocked(
                                    world_ref,
                                    child_of_idx,
                                    gt_id,
                                    dirty_ref,
                                    entity,
                                    stack,
                                );
                                continue;
                            }
                        };
                        let global = pg.mul_local(&local);
                        n += 1;
                        if !write_global_parallel(world_ref, gt_id, entity, global, this_run) {
                            local_missing.push((entity, global));
                        }
                        if let Some(kind_idx) = child_of_idx {
                            for &child in world_ref.target_index.subjects(kind_idx, entity.index) {
                                stack.push((child, global));
                            }
                        }
                    }
                    if !local_missing.is_empty() {
                        missing_par.lock().unwrap().extend(local_missing);
                    }
                    n
                },
            )
            .sum();
        visits += visits_par;
        missing.extend(missing_par.into_inner().unwrap());
    } else {
        // Sequential DFS of the remainder (narrow frontier): each node exactly once, after its parent.
        let mut stack = frontier;
        while let Some((entity, parent_global)) = stack.pop() {
            if !world.is_alive(entity) {
                continue;
            }
            let local = match world.get::<LocalTransform>(entity) {
                Some(l) => *l,
                None => {
                    rescue_below_blocked(
                        world,
                        child_of_idx,
                        gt_id,
                        &scratch.dirty,
                        entity,
                        &mut stack,
                    );
                    continue;
                }
            };
            let global = parent_global.mul_local(&local);
            visits += 1;
            if let Some(mut gt) = world.get_mut::<GlobalTransform>(entity) {
                *gt = global;
            } else {
                missing.push((entity, global));
            }
            for child in world.targets_of(ChildOf, entity) {
                stack.push((child, global));
            }
        }
    }

    // Auto-initialize missing GlobalTransforms (each entity is visited exactly once).
    for (entity, global) in missing {
        world.insert(entity, global);
    }

    if trace {
        log::info!(
            "PROP_TRACE: total {:.2}ms | changed-query {:.2} | seed-roots {:.2} | descend {:.2} \
             | dirty {} roots {} visits {}",
            t0.elapsed().as_secs_f64() * 1000.0,
            (t1 - t0).as_secs_f64() * 1000.0,
            (t2 - t1).as_secs_f64() * 1000.0,
            t2.elapsed().as_secs_f64() * 1000.0,
            scratch.dirty_entities.len(),
            seeds,
            visits
        );
    }

    // Commit this run's tick and return the scratch for reuse.
    scratch.last_run = this_run;
    world.insert_resource(scratch);
}

/// Direct write of `GlobalTransform` via (archetype, row) from the parallel descent.
/// Returns `false` if the entity does NOT have the component yet (a deferred insert is needed);
/// dead/invalid rows are silently ignored (`true`) — like an is_alive filter.
///
/// Safety contract (the same as parallel Write-queries): the caller
/// guarantees that (a) each entity is written by at most one thread and
/// (b) there are no structural changes to the world during the phase (spawn/despawn/insert/remove).
fn write_global_parallel(
    world: &World,
    gt_id: Option<crate::component::ComponentId>,
    entity: Entity,
    global: GlobalTransform,
    tick: Tick,
) -> bool {
    let Some(cid) = gt_id else {
        // The component is not registered yet (the very first frame) → deferred insert.
        return false;
    };
    let Some(loc) = world.entities.get_location(entity) else {
        return true;
    };
    let arch = &world.archetypes[loc.archetype_id.as_usize()];
    let Some(col_idx) = arch.column_index(cid) else {
        return false;
    };
    let col = &arch.columns[col_idx];
    let row = loc.row as usize;
    if row >= col.len {
        return true;
    }
    // SAFETY: the row is valid (row < len); exclusive access to the row and the absence of structural
    // changes are the caller's contract (see doc). GlobalTransform: Copy, no Drop — the pointer
    // cast is layout-agnostic (the column was created for THIS GlobalTransform type; the C2
    // Mat4 → { Mat3, DVec3 } re-shape keeps size 64 B / raises align to 8, both properties of
    // the registered component, so the column stride/align already match).
    unsafe {
        *(col.get_ptr(row) as *mut GlobalTransform) = global;
        col.set_change_tick(row, tick);
    }
    true
}

// ── Plugin ───────────────────────────────────────────────────────

/// Plugin for registering Transform components.
///
/// Registers [`LocalTransform`], [`GlobalTransform`] and [`TransformDirty`].
///
/// # Adding the system
///
/// The `propagate_transforms` system is added to the Scheduler manually:
///
/// ```ignore
/// use apex_scheduler::stage::StageLabel;
///
/// scheduler.add_system_to_stage(
///     "propagate_transforms",
///     apex_core::transform::propagate_transforms,
///     StageLabel::PostUpdate,
/// );
/// ```
pub struct TransformPlugin;

impl TransformPlugin {
    /// (Optionally) pre-initialize the Transform state in the World.
    ///
    /// **Component registration is no longer needed** — `LocalTransform`/`GlobalTransform`
    /// are marked `#[derive(Component)]` and auto-register on `World::new()`
    /// (linkme). `TransformDirty` and the write-hook are removed (dirty-detection — via
    /// `Changed<LocalTransform>`, C1). This function only pre-creates the `propagate_transforms`
    /// scratch buffer (which is also created lazily on the first run).
    pub fn register_components(world: &mut World) {
        world.insert_resource(TransformScratch::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{Changed, Query};
    use crate::world::World;

    #[test]
    fn local_transform_default_is_identity() {
        let lt = LocalTransform::default();
        assert_eq!(lt.translation, DVec3::ZERO);
        assert_eq!(lt.rotation, Quat::IDENTITY);
        assert_eq!(lt.scale, Vec3::ONE);
    }

    #[test]
    fn looking_at_points_forward_at_target_without_roll() {
        let eye = DVec3::new(3.0, 4.0, 5.0);
        let target = DVec3::new(0.0, 1.0, 0.0);
        let t = LocalTransform::from_translation(eye).looking_at(target, Vec3::Y);

        // forward (−Z) points exactly at target
        let expected = (target - eye).as_vec3().normalize();
        assert!((t.forward() - expected).length() < 1e-6);
        // no roll: right is horizontal (⊥ to world Y)
        assert!(t.right().dot(Vec3::Y).abs() < 1e-6);
        // orthonormality of the basis
        assert!((t.up().dot(t.forward())).abs() < 1e-6);
        assert!((t.rotation.length() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn looking_at_degenerate_inputs_do_not_produce_nan() {
        // direction == 0 (target == eye) and up ∥ direction — must not produce NaN.
        let t =
            LocalTransform::from_xyz(1.0, 2.0, 3.0).looking_at(DVec3::new(1.0, 2.0, 3.0), Vec3::Y);
        assert!(t.rotation.is_finite());
        let t = LocalTransform::IDENTITY.looking_to(Vec3::Y, Vec3::Y);
        assert!(t.rotation.is_finite());
        assert!((t.forward() - Vec3::Y).length() < 1e-6);
        // Straight DOWN with an up of +Y — the everyday aim (overhead sun, spot
        // on the floor, top view), and the one a hand-rolled `up × back` copy
        // turns into NaN. Finiteness alone is too weak a claim here: a basis
        // whose right axis collapsed to zero is finite too, and it destroys
        // every matrix built from it just as thoroughly. Demand the BASIS.
        let down = LocalTransform::from_xyz(0.0, 10.0, 0.0).looking_at(DVec3::ZERO, Vec3::Y);
        assert!(down.rotation.is_finite());
        assert!((down.rotation.length() - 1.0).abs() < 1e-6, "unit quaternion");
        assert!((down.forward() - Vec3::NEG_Y).length() < 1e-6, "aims down");
        let (r, u, f) = (down.right(), down.up(), down.forward());
        for (name, v) in [("right", r), ("up", u), ("forward", f)] {
            assert!((v.length() - 1.0).abs() < 1e-6, "{name} axis is unit, got {v:?}");
        }
        assert!(r.dot(u).abs() < 1e-6 && r.dot(f).abs() < 1e-6 && u.dot(f).abs() < 1e-6);
    }

    #[test]
    fn global_transform_constructors_match_local() {
        let eye = DVec3::new(0.0, 10.0, 5.0);
        let target = DVec3::ZERO;
        let local = LocalTransform::from_translation(eye).looking_at(target, Vec3::Y);
        let global = GlobalTransform::looking_at(eye, target, Vec3::Y);
        let from_local: GlobalTransform = (&local).into();
        // The transforms match (scale=1 in both paths).
        assert!((global.translation - from_local.translation).length() < 1e-9);
        let (da, db) = (global.forward(), from_local.forward());
        assert!((da - db).length() < 1e-6);
        let gt = GlobalTransform::from_xyz(1.0, 2.0, 3.0);
        assert_eq!(gt.translation, DVec3::new(1.0, 2.0, 3.0));
        assert_eq!(gt.m3, Mat3::IDENTITY);
    }

    #[test]
    fn direction_accessors_match_rotation() {
        let t = LocalTransform::from_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        // Rotation of +90° around Y: forward (−Z) → −X.
        assert!((t.forward() - Vec3::NEG_X).length() < 1e-6);
        assert!((t.back() + t.forward()).length() < 1e-6);
        assert!((t.left() + t.right()).length() < 1e-6);
        assert!((t.down() + t.up()).length() < 1e-6);
    }

    #[test]
    fn local_transform_to_matrix() {
        let lt = LocalTransform::from_translation(DVec3::new(1.0, 2.0, 3.0));
        let m = lt.to_matrix();
        // Verify that the 4x4 matrix maps the origin to the translation
        let origin = Vec3::ZERO;
        let transformed = m.transform_point3(origin);
        assert_eq!(transformed, Vec3::new(1.0, 2.0, 3.0));
    }

    #[test]
    fn global_transform_default_is_identity() {
        let gt = GlobalTransform::default();
        assert_eq!(gt.to_mat4_lossy(), Mat4::IDENTITY);
        assert_eq!(gt.rebased_mat4(DVec3::ZERO), Mat4::IDENTITY);
    }

    /// C6: `LocalTransform`/`GlobalTransform` auto-register on `World::new()`
    /// via `#[derive(Component)]` (linkme) — without a manual `register_component`.
    ///
    /// Under Miri (and wasm32) `linkme::distributed_slice` is disabled — components
    /// register lazily on spawn/insert (see `component.rs`, TD-25), so
    /// auto-registration on an empty `World::new()` does not happen. This test checks
    /// exactly the linkme path → we skip it in these configurations.
    #[cfg_attr(any(miri, target_arch = "wasm32"), ignore)]
    #[test]
    fn transform_components_auto_registered() {
        let world = World::new();
        assert!(
            world.registry().get_id::<LocalTransform>().is_some(),
            "LocalTransform must auto-register via derive(Component)"
        );
        assert!(
            world.registry().get_id::<GlobalTransform>().is_some(),
            "GlobalTransform must auto-register via derive(Component)"
        );
    }

    #[test]
    fn propagate_single_entity_auto_init_global() {
        // WITHOUT register_components: derive auto-registers the components,
        // scratch is created lazily in propagate.
        let mut world = World::new();

        // Spawn with a SINGLE LocalTransform — no GlobalTransform, no TransformDirty.
        let entity = world.spawn((LocalTransform::from_translation(DVec3::new(10.0, 0.0, 0.0)),));

        // GlobalTransform does not exist yet.
        assert!(world.get::<GlobalTransform>(entity).is_none());

        propagate_transforms(&mut world);

        // propagate auto-initialized GlobalTransform = LocalTransform.
        let gt = world.get::<GlobalTransform>(entity).unwrap();
        assert_eq!(gt.translation, DVec3::new(10.0, 0.0, 0.0));
    }

    #[test]
    fn propagate_parent_child_chain() {
        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        // Hierarchy parent → child, both with a single LocalTransform (GlobalTransform auto).
        let parent =
            world.spawn((LocalTransform::from_translation(DVec3::new(100.0, 0.0, 0.0)),));
        let child = world.spawn((LocalTransform::from_translation(DVec3::new(10.0, 0.0, 0.0)),));
        world.add_relation(child, ChildOf, parent);

        propagate_transforms(&mut world);

        // child.Global = parent.Global * child.Local = (100 + 10) = 110 on X.
        let child_gt = world.get::<GlobalTransform>(child).unwrap();
        assert_eq!(
            child_gt.translation,
            DVec3::new(110.0, 0.0, 0.0),
            "Child must be at 110.0 on X (100 parent + 10 local)"
        );
        let parent_gt = world.get::<GlobalTransform>(parent).unwrap();
        assert_eq!(parent_gt.translation, DVec3::new(100.0, 0.0, 0.0));
    }

    #[test]
    fn propagate_deep_hierarchy() {
        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        // grandparent → parent → child
        let grandparent = world.spawn((
            LocalTransform::from_translation(DVec3::new(50.0, 0.0, 0.0)),
            GlobalTransform::default(),
        ));

        let parent = world.spawn((LocalTransform::from_translation(DVec3::new(30.0, 0.0, 0.0)),));
        let child = world.spawn((LocalTransform::from_translation(DVec3::new(20.0, 0.0, 0.0)),));

        world.add_relation(parent, ChildOf, grandparent);
        world.add_relation(child, ChildOf, parent);

        propagate_transforms(&mut world);

        // parent = 50 + 30 = 80
        let parent_gt = world.get::<GlobalTransform>(parent).unwrap();
        assert_eq!(
            parent_gt.translation,
            DVec3::new(80.0, 0.0, 0.0),
            "Parent must be at 80.0"
        );

        // child = 80 + 20 = 100
        let child_gt = world.get::<GlobalTransform>(child).unwrap();
        assert_eq!(
            child_gt.translation,
            DVec3::new(100.0, 0.0, 0.0),
            "Child must be at 100.0"
        );
    }

    /// Key C1+C2: mutating `LocalTransform` via `Query<&mut _>` (without
    /// a manual `TransformDirty`) triggers a recompute of `GlobalTransform`.
    #[test]
    fn changed_local_via_write_query_triggers_recompute() {

        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        let e = world.spawn((LocalTransform::from_translation(DVec3::new(1.0, 0.0, 0.0)),));

        // First pass: auto-init GlobalTransform = (1,0,0).
        propagate_transforms(&mut world);
        assert_eq!(
            world.get::<GlobalTransform>(e).unwrap().translation,
            DVec3::new(1.0, 0.0, 0.0)
        );

        // Advance the tick (as a frame does) and mutate via Query<Write> — without
        // any manual marker.
        world.tick();
        {
            let mut q = Query::<&mut LocalTransform>::new_mut(&mut world);
            q.for_each_mut(|_, mut lt| {
                lt.translation = DVec3::new(42.0, 0.0, 0.0);
            });
        }

        propagate_transforms(&mut world);

        // GlobalTransform recomputed without TransformDirty.
        assert_eq!(
            world.get::<GlobalTransform>(e).unwrap().translation,
            DVec3::new(42.0, 0.0, 0.0),
            "Changed<LocalTransform> via Query<Write> must trigger a recompute"
        );
    }

    /// A dirty node under a CLEAN intermediate parent with a dirty grandparent: the descent
    /// from the dirty-root must recompute it exactly once and STRICTLY after
    /// the grandparent (the former toposort ordered it before the ancestor's recompute and
    /// fixed the result with a second cascade pass).
    #[test]
    fn dirty_leaf_under_clean_intermediate_uses_fresh_ancestor_global() {
        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        let gp = world.spawn((LocalTransform::from_translation(DVec3::new(1.0, 0.0, 0.0)),));
        let mid = world.spawn((LocalTransform::from_translation(DVec3::new(10.0, 0.0, 0.0)),));
        let leaf = world.spawn((LocalTransform::from_translation(DVec3::new(100.0, 0.0, 0.0)),));
        world.add_relation(mid, ChildOf, gp);
        world.add_relation(leaf, ChildOf, mid);

        propagate_transforms(&mut world);
        assert_eq!(
            world.get::<GlobalTransform>(leaf).unwrap().translation,
            DVec3::new(111.0, 0.0, 0.0)
        );

        // Change the grandparent and the leaf; the intermediate node stays clean.
        world.tick();
        world.get_mut::<LocalTransform>(gp).unwrap().translation = DVec3::new(2.0, 0.0, 0.0);
        world.get_mut::<LocalTransform>(leaf).unwrap().translation = DVec3::new(200.0, 0.0, 0.0);
        propagate_transforms(&mut world);

        // 2 (gp) + 10 (mid, clean) + 200 (leaf) = 212.
        assert_eq!(
            world.get::<GlobalTransform>(leaf).unwrap().translation,
            DVec3::new(212.0, 0.0, 0.0),
            "the leaf must be computed from the FRESH grandparent matrix through the clean intermediate node"
        );
        // The clean intermediate node is also recomputed (it is in the dirty-root's subtree).
        assert_eq!(
            world.get::<GlobalTransform>(mid).unwrap().translation,
            DVec3::new(12.0, 0.0, 0.0)
        );
    }

    /// **A transform written right after a direct pass reaches its `GlobalTransform`** (ADR-016,
    /// engine TD-565).
    ///
    /// The pass records the tick it read as its base. Before the fix it left the world standing on
    /// that tick, so a spawn made before anyone advanced the clock was stamped with the base itself,
    /// `is_newer_than` compares strictly greater, and the entity never received a world transform -
    /// not on the next pass, not on any: measured in the editor as three driven frames with no
    /// `GlobalTransform`, the picking ray then cast from the origin. The stand ticks nothing of its
    /// own, because what it checks is that nobody has to.
    #[test]
    fn a_transform_written_right_after_a_pass_is_propagated_by_the_next() {
        let mut world = World::new();
        TransformPlugin::register_components(&mut world);
        world.spawn((LocalTransform::from_translation(DVec3::new(1.0, 0.0, 0.0)),));
        propagate_transforms(&mut world);

        // No tick between the pass and the writes: exactly an edit applied between two frames.
        let spawned = world.spawn((LocalTransform::from_translation(DVec3::new(0.0, 2.0, 0.0)),));
        let first = world.spawn((LocalTransform::from_translation(DVec3::new(0.0, 0.0, 3.0)),));
        propagate_transforms(&mut world);
        world.get_mut::<LocalTransform>(first).unwrap().translation.z = 4.0;
        propagate_transforms(&mut world);

        assert_eq!(
            world.get::<GlobalTransform>(spawned).map(|g| g.translation),
            Some(DVec3::new(0.0, 2.0, 0.0)),
            "a spawn on the tick the pass read must still get its world transform"
        );
        assert_eq!(
            world.get::<GlobalTransform>(first).map(|g| g.translation),
            Some(DVec3::new(0.0, 0.0, 4.0)),
            "and a move on the tick the pass read must reach it too"
        );
    }

    /// The direct scan of tick columns (phase 1) must yield exactly the same dirty-set as
    /// the reference `Query<Changed<LocalTransform>>` from the same base.
    #[test]
    fn direct_tick_scan_matches_changed_query() {
        let mut world = World::new();
        TransformPlugin::register_components(&mut world);
        let mut all = Vec::new();
        for i in 0..100 {
            all.push(world.spawn((LocalTransform::from_translation(DVec3::new(
                i as f64, 0.0, 0.0,
            )),)));
        }
        // Half of the entities — with a different composition (a different archetype in the scan).
        for (i, &e) in all.iter().enumerate() {
            if i % 2 == 0 {
                world.insert(e, GlobalTransform::IDENTITY);
            }
        }
        propagate_transforms(&mut world);
        let last_run = world.resource::<TransformScratch>().last_run;

        world.tick();
        for (i, &e) in all.iter().enumerate() {
            if i % 3 == 0 {
                world.get_mut::<LocalTransform>(e).unwrap().translation.y = 5.0;
            }
        }

        // Reference — a generic query from the same base.
        let mut expected: Vec<Entity> = Vec::new();
        {
            let q = Query::<Changed<LocalTransform>>::new_with_tick(&world, last_run);
            q.for_each(|e, _| expected.push(e));
        }

        propagate_transforms(&mut world);
        let mut actual = world.resource::<TransformScratch>().dirty_entities.clone();
        expected.sort_by_key(|e| e.index);
        actual.sort_by_key(|e| e.index);
        assert!(!expected.is_empty());
        assert_eq!(actual, expected, "the direct tick scan must match the Changed query");
    }

    /// The parallel descent branch (≥64 independent dirty-roots): the result is identical
    /// to the sequential one — each child's global = parent.local * child.local.
    #[test]
    fn many_dirty_roots_take_parallel_descent_and_stay_correct() {

        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        let n = 200; // > PAR_MIN_ROOTS
        let mut pairs = Vec::new();
        for i in 0..n {
            let parent =
                world.spawn((LocalTransform::from_translation(DVec3::new(i as f64, 0.0, 0.0)),));
            let child =
                world.spawn((LocalTransform::from_translation(DVec3::new(0.0, 1.0, 0.0)),));
            world.add_relation(child, ChildOf, parent);
            pairs.push((parent, child));
        }
        propagate_transforms(&mut world);

        // All parents are dirty at once → n independent subtrees → the parallel branch.
        world.tick();
        {
            let mut q = Query::<&mut LocalTransform>::new_mut(&mut world);
            q.for_each_mut(|_, mut lt| {
                if lt.translation.y == 0.0 {
                    lt.translation.x += 1000.0;
                }
            });
        }
        propagate_transforms(&mut world);

        for (i, (parent, child)) in pairs.iter().enumerate() {
            assert_eq!(
                world.get::<GlobalTransform>(*parent).unwrap().translation,
                DVec3::new(1000.0 + i as f64, 0.0, 0.0)
            );
            assert_eq!(
                world.get::<GlobalTransform>(*child).unwrap().translation,
                DVec3::new(1000.0 + i as f64, 1.0, 0.0),
                "child {i} must be recomputed from the fresh parent in the parallel branch"
            );
        }
    }

    /// A moving mass of parentless, childless entities takes the "simple" road (no seed vector, no
    /// DFS) — and a hierarchy dirty in the SAME frame still goes through seed + descent. The mix is
    /// the whole point: the simple pass rewrites the dirty list the seed phase then consumes, so an
    /// entity landing on the wrong road would either lose its update or be processed twice.
    ///
    /// Sized above `PAR_MIN_DIRTY` (4096) deliberately — below it the split is not taken at all.
    /// Half the mass is spawned WITHOUT `GlobalTransform`, so the deferred auto-insert (`missing`)
    /// is exercised on the simple road too.
    #[test]
    fn a_mass_of_simple_movers_and_a_hierarchy_are_both_correct_in_one_frame() {
        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        let mass = 5000; // > PAR_MIN_DIRTY
        let mut movers = Vec::with_capacity(mass);
        for i in 0..mass {
            let lt = LocalTransform::from_translation(DVec3::new(i as f64, 0.0, 0.0));
            // Half with a GlobalTransform (the write road), half without (the auto-insert road).
            let e = if i % 2 == 0 {
                world.spawn((lt, GlobalTransform::IDENTITY))
            } else {
                world.spawn((lt,))
            };
            movers.push(e);
        }
        let parent = world.spawn((
            LocalTransform::from_translation(DVec3::new(0.0, 10.0, 0.0)),
            GlobalTransform::IDENTITY,
        ));
        let child = world.spawn((
            LocalTransform::from_translation(DVec3::new(0.0, 1.0, 0.0)),
            GlobalTransform::IDENTITY,
        ));
        world.add_relation(child, ChildOf, parent);
        propagate_transforms(&mut world);

        // One frame in which EVERYTHING is dirty: the mass (simple) and the hierarchy root.
        world.tick();
        for &e in &movers {
            if let Some(mut l) = world.get_mut::<LocalTransform>(e) {
                l.translation.z += 5.0;
            }
        }
        if let Some(mut l) = world.get_mut::<LocalTransform>(parent) {
            l.translation.y += 100.0;
        }
        propagate_transforms(&mut world);

        for (i, &e) in movers.iter().enumerate() {
            assert_eq!(
                world.get::<GlobalTransform>(e).unwrap().translation,
                DVec3::new(i as f64, 0.0, 5.0),
                "mover {i} must be propagated by the simple road"
            );
        }
        assert_eq!(
            world.get::<GlobalTransform>(parent).unwrap().translation,
            DVec3::new(0.0, 110.0, 0.0),
            "the hierarchy root must still be propagated in the same frame as the mass"
        );
        assert_eq!(
            world.get::<GlobalTransform>(child).unwrap().translation,
            DVec3::new(0.0, 111.0, 0.0),
            "the child must be recomputed from its fresh parent — the mass must not starve the descent"
        );
    }

    /// A deep/wide hierarchy with FEW roots (the ring-parent many_foxes case): parallelism
    /// must go by the WIDTH of a level, not by the number of roots. 1 root → 300 children (a wide level >
    /// PAR_MIN_LEVEL → the parallel branch) → each with a grandchild. Moving ONLY the root cascades to 600
    /// descendants; the level's parent is passed to children by value across the level barrier.
    #[test]
    fn deep_wide_hierarchy_few_roots_propagates_in_parallel_levels() {

        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        let root = world.spawn((LocalTransform::from_translation(DVec3::new(10.0, 0.0, 0.0)),));
        let mut grandkids = Vec::new();
        for i in 0..300 {
            let child =
                world.spawn((LocalTransform::from_translation(DVec3::new(0.0, i as f64, 0.0)),));
            world.add_relation(child, ChildOf, root);
            let gk = world.spawn((LocalTransform::from_translation(DVec3::new(0.0, 0.0, 1.0)),));
            world.add_relation(gk, ChildOf, child);
            grandkids.push((i, gk));
        }
        propagate_transforms(&mut world);

        // Move ONLY the root → the recompute cascades to 600 descendants through wide levels.
        world.tick();
        {
            let mut q = Query::<&mut LocalTransform>::new_mut(&mut world);
            q.for_each_mut(|e, mut lt| {
                if e == root {
                    lt.translation.x = 1000.0;
                }
            });
        }
        propagate_transforms(&mut world);

        // Grandchild i: root(1000,0,0) + child(0,i,0) + gk(0,0,1) = (1000, i, 1).
        for (i, gk) in grandkids {
            assert_eq!(
                world.get::<GlobalTransform>(gk).unwrap().translation,
                DVec3::new(1000.0, i as f64, 1.0),
                "grandchild {i} recomputed from the fresh root through the parallel level"
            );
        }
    }

    /// Changing only the parent cascades the recompute to the children.
    #[test]
    fn parent_change_cascades_to_children() {

        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        let parent = world.spawn((LocalTransform::from_translation(DVec3::new(0.0, 0.0, 0.0)),));
        let child = world.spawn((LocalTransform::from_translation(DVec3::new(5.0, 0.0, 0.0)),));
        world.add_relation(child, ChildOf, parent);

        propagate_transforms(&mut world);
        assert_eq!(
            world.get::<GlobalTransform>(child).unwrap().translation,
            DVec3::new(5.0, 0.0, 0.0)
        );

        // Move ONLY the parent.
        world.tick();
        {
            let mut q = Query::<&mut LocalTransform>::new_mut(&mut world);
            q.for_each_mut(|e, mut lt| {
                if e == parent {
                    lt.translation = DVec3::new(100.0, 0.0, 0.0);
                }
            });
        }
        propagate_transforms(&mut world);

        // The child is recomputed by cascade: 100 (parent) + 5 (local) = 105.
        assert_eq!(
            world.get::<GlobalTransform>(child).unwrap().translation,
            DVec3::new(105.0, 0.0, 0.0),
            "changing the parent must cascade a recompute to the child"
        );
    }

    #[test]
    fn transform_directions_match_bevy_signs() {
        // 1:1 Bevy: forward = −Z, back = +Z, right = +X, left = −X, up = +Y, down = −Y. Pins the
        // sign convention so the spot-shadow basis flip (TECH_DEBT 2026-06-15) can't recur silently.
        // Identity transform → world axes line up with local.
        let m = Mat4::IDENTITY;
        assert!((m.forward() - Vec3::NEG_Z).length() < 1e-6);
        assert!((m.back() - Vec3::Z).length() < 1e-6);
        assert!((m.right() - Vec3::X).length() < 1e-6);
        assert!((m.left() - Vec3::NEG_X).length() < 1e-6);
        assert!((m.up() - Vec3::Y).length() < 1e-6);
        assert!((m.down() - Vec3::NEG_Y).length() < 1e-6);

        // forward()/back() are exact opposites; `GlobalTransform` mirrors the same convention and
        // agrees with `LocalTransform` (built from the same rotation) for an arbitrary orientation.
        let lt =
            LocalTransform::from_xyz(1.0, 2.0, 3.0).looking_at(DVec3::new(4.0, 0.0, -1.0), Vec3::Y);
        let gt = GlobalTransform::from_mat4(lt.to_matrix());
        assert!((gt.forward() - lt.forward()).length() < 1e-5, "GlobalTransform.forward == LocalTransform.forward");
        assert!((gt.back() - lt.back()).length() < 1e-5);
        assert!((gt.right() - lt.right()).length() < 1e-5);
        assert!((gt.up() - lt.up()).length() < 1e-5);
        assert!((gt.forward() + gt.back()).length() < 1e-5, "forward = -back");
    }

    /// The C2 authoring gate at the CORE level (engine ADR-056 / TD-203): a
    /// 1 cm authored step a thousand km out survives the write, the
    /// propagation (incl. a deep chain) and the window narrowing. In f32 the
    /// step would be swallowed whole (ulp(10⁶) = 6.25 cm).
    #[test]
    fn f64_translation_survives_centimetre_steps_a_thousand_km_out() {
        let mut world = World::new();
        TransformPlugin::register_components(&mut world);

        let parent =
            world.spawn((LocalTransform::from_translation(DVec3::new(1.0e6, 0.0, 0.0)),));
        let child = world.spawn((LocalTransform::from_translation(DVec3::new(2.0, 0.0, 0.0)),));
        world.add_relation(child, ChildOf, parent);
        propagate_transforms(&mut world);

        // The authored step: += 1 cm on the parent, a thousand km out.
        world.tick();
        world.get_mut::<LocalTransform>(parent).unwrap().translation.x += 0.01;
        propagate_transforms(&mut world);

        let pt = world.get::<GlobalTransform>(parent).unwrap().translation;
        let ct = world.get::<GlobalTransform>(child).unwrap().translation;
        assert_eq!(pt.x, 1.0e6 + 0.01, "the centimetre write must be stored exactly (f64)");
        assert_eq!(ct.x, 1.0e6 + 0.01 + 2.0, "…and propagate exactly through the chain");

        // The window narrowing keeps it: rebased against an anchor near the
        // camera, the centimetre is far above the local f32 ulp.
        let origin = DVec3::new(1.0e6, 0.0, 0.0);
        let before = world.get::<GlobalTransform>(parent).unwrap().rebased_mat4(origin);
        assert!((before.w_axis.x - 0.01).abs() < 1e-6, "1 cm survives the rebased narrowing");
    }

    /// The hybrid `{ Mat3, DVec3 }` composition must match the old Mat4×Mat4
    /// reference bit-for-bit in the linear part (that is what keeps the
    /// engine's goldens byte-identical) and to f32-ulp in the translation.
    #[test]
    fn hybrid_composition_matches_mat4_reference() {
        let parent = LocalTransform {
            translation: DVec3::new(3.5, -2.25, 7.125),
            rotation: Quat::from_euler(glam::EulerRot::YXZ, 0.7, -0.3, 0.15),
            scale: Vec3::new(2.0, 1.0, 0.5), // non-uniform — shear appears downstream
        };
        let child = LocalTransform {
            translation: DVec3::new(-1.5, 4.0, 2.5),
            rotation: Quat::from_euler(glam::EulerRot::YXZ, -0.2, 0.9, 0.4),
            scale: Vec3::new(1.5, 3.0, 1.0),
        };
        let hybrid = GlobalTransform::from(&parent).mul_local(&child);
        let reference = parent.to_matrix() * child.to_matrix();
        assert_eq!(
            hybrid.m3,
            Mat3::from_mat4(reference),
            "the linear part must be bit-identical to the Mat4 reference composition \
             (incl. shear from the non-uniform parent scale)"
        );
        let rt = reference.w_axis.truncate();
        let ht = hybrid.translation.as_vec3();
        assert!(
            (rt - ht).length() < 1e-5,
            "the f64 translation must match the f32 reference within f32 rounding"
        );
    }
}

/// PROPAGATE-BLOCKED: a node without a `LocalTransform` stops the cascade, and an entity below it
/// that changed in the same frame as an ancestor above it must still be recomputed. The descent
/// meets the stopping node on one of three roads, and each road has its own test: the widening of
/// a narrow frontier, the parallel descent of a wide one, and the sequential descent of the rest.
/// Which road a test takes follows from the shape of its world (the widening runs while the
/// frontier grows and stays under 1024 roots, the parallel descent starts at 64 roots).
#[cfg(test)]
mod blocked_cascade {
    use super::*;
    use crate::world::World;

    fn node(world: &mut World, x: f64) -> Entity {
        world.spawn((LocalTransform::from_translation(DVec3::new(x, 0.0, 0.0)),))
    }

    fn frames(world: &mut World, n: usize) {
        for _ in 0..n {
            world.tick();
            propagate_transforms(world);
        }
    }

    fn global_x(world: &World, entity: Entity) -> f64 {
        world.get::<GlobalTransform>(entity).unwrap().translation.x
    }

    fn set_x(world: &mut World, entity: Entity, x: f64) {
        world.get_mut::<LocalTransform>(entity).unwrap().translation.x = x;
    }

    /// R -> M -> X -> C with M's transform taken away. Returns `[r, m, x, c]`, settled: X's world
    /// matrix is the one computed while M still had its transform (1 + 10 + 100 = 111).
    fn chain_with_a_blocked_link(world: &mut World) -> [Entity; 4] {
        let r = node(world, 1.0);
        let m = node(world, 10.0);
        let x = node(world, 100.0);
        let c = node(world, 1000.0);
        world.add_relation(m, ChildOf, r);
        world.add_relation(x, ChildOf, m);
        world.add_relation(c, ChildOf, x);
        frames(world, 2);
        world.remove::<LocalTransform>(m);
        frames(world, 2);
        assert_eq!(global_x(world, x), 111.0);
        [r, m, x, c]
    }

    #[test]
    fn the_sequential_descent_hands_a_changed_entity_below_a_stop_back_as_a_seed() {
        let mut world = World::new();
        let [r, _m, x, c] = chain_with_a_blocked_link(&mut world);

        world.tick();
        set_x(&mut world, r, 2.0);
        set_x(&mut world, c, 2000.0);
        propagate_transforms(&mut world);

        assert_eq!(global_x(&world, r), 2.0);
        // The cascade from R stops at M: X keeps its stored matrix, and C is composed onto it.
        assert_eq!(global_x(&world, x), 111.0);
        assert_eq!(global_x(&world, c), 2111.0, "C's own change was lost under the stop");
    }

    #[test]
    fn the_widening_hands_a_changed_entity_below_a_stop_back_as_a_seed() {
        let mut world = World::new();
        let [r, _m, _x, c] = chain_with_a_blocked_link(&mut world);
        // A second child of R makes the first level grow, so the widening goes on to the next
        // level and meets M there.
        let n = node(&mut world, 5.0);
        world.add_relation(n, ChildOf, r);
        frames(&mut world, 2);

        world.tick();
        set_x(&mut world, r, 2.0);
        set_x(&mut world, c, 2000.0);
        propagate_transforms(&mut world);

        assert_eq!(global_x(&world, n), 7.0);
        assert_eq!(global_x(&world, c), 2111.0, "C's own change was lost under the stop");
    }

    #[test]
    fn the_parallel_descent_hands_a_changed_entity_below_a_stop_back_as_a_seed() {
        let mut world = World::new();
        // 64 chains: the widening turns 64 roots into 64 stopping nodes without growing and hands
        // them to the parallel descent, which meets every stop on its first node.
        let chains: Vec<[Entity; 4]> = (0..64)
            .map(|_| chain_with_a_blocked_link(&mut world))
            .collect();

        world.tick();
        for (i, &[r, _, _, c]) in chains.iter().enumerate() {
            set_x(&mut world, r, 2.0);
            set_x(&mut world, c, 2000.0 + i as f64);
        }
        propagate_transforms(&mut world);

        for (i, &[r, _, x, c]) in chains.iter().enumerate() {
            assert_eq!(global_x(&world, r), 2.0);
            assert_eq!(global_x(&world, x), 111.0);
            assert_eq!(
                global_x(&world, c),
                2111.0 + i as f64,
                "chain {i}: C's own change was lost under the stop"
            );
        }
    }

    #[test]
    fn a_rescued_seed_that_meets_a_second_stop_rescues_below_it_too() {
        let mut world = World::new();
        // R -> M1 -> X -> M2 -> Y -> C, both M without a transform; R, X and C change together.
        let r = node(&mut world, 1.0);
        let m1 = node(&mut world, 10.0);
        let x = node(&mut world, 100.0);
        let m2 = node(&mut world, 1000.0);
        let y = node(&mut world, 10000.0);
        let c = node(&mut world, 100000.0);
        world.add_relation(m1, ChildOf, r);
        world.add_relation(x, ChildOf, m1);
        world.add_relation(m2, ChildOf, x);
        world.add_relation(y, ChildOf, m2);
        world.add_relation(c, ChildOf, y);
        frames(&mut world, 2);
        world.remove::<LocalTransform>(m1);
        world.remove::<LocalTransform>(m2);
        frames(&mut world, 2);
        assert_eq!(global_x(&world, m1), 11.0);
        assert_eq!(global_x(&world, y), 11111.0);

        world.tick();
        set_x(&mut world, r, 2.0);
        set_x(&mut world, x, 200.0);
        set_x(&mut world, c, 200000.0);
        propagate_transforms(&mut world);

        // X sits right under the first stop: composed onto M1's stored matrix.
        assert_eq!(global_x(&world, x), 211.0);
        // Y is unchanged and below the second stop: it keeps its matrix, and C is composed onto it.
        assert_eq!(global_x(&world, y), 11111.0);
        assert_eq!(global_x(&world, c), 211111.0, "C's own change was lost under the second stop");
    }
}
