//! The safe readers of a system's context read only what the system declared (CTX-READS).
//!
//! The scheduler runs systems side by side by what they DECLARE. A body that receives the raw
//! `SystemContext` - a hand-written `AutoSystem`, a `par`/`par_access` closure, a dynamic system -
//! could read any type through `ctx.resource::<T>()` or `ctx.query::<Q>()`, and an undeclared read
//! ran beside a system writing it: a data race reached from safe code. Now every such read is
//! checked against the declared access and panics naming the system and the type. A `system!`
//! reaches its context only through a `Ctx` parameter, which declares the whole world: it runs
//! alone, and is refused beside a parameter that writes. Relations are read through `Related<R>`,
//! which needs no context.

use apex_core::access::AccessDescriptor;
use apex_core::ContextReads;
use apex_core::prelude::*;
use apex_scheduler::prelude::*;
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

#[derive(Component)]
struct Pos(f32);
#[derive(Component)]
struct Vel(f32);
struct Score(u32);

fn world() -> World {
    let mut w = World::new();
    w.insert_resource(Score(0));
    // The parallel path on a fresh scheduler: a small stage would otherwise run sequentially.
    w.set_chunk_config(apex_core::world::ChunkConfig {
        auto_disable_stage_parallel: false,
        stage_parallel_min_entities: 0,
        ..Default::default()
    });
    for i in 0..8 {
        w.spawn((Pos(i as f32), Vel(0.0)));
    }
    w
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .expect("a text panic")
}

/// What one run of a scheduler with the systems `add` registers panics with, if it does.
fn run_once(add: impl FnOnce(&mut Scheduler)) -> Option<String> {
    let mut w = world();
    let mut s = Scheduler::new();
    add(&mut s);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.run(&mut w)))
        .err()
        .map(panic_text)
}

fn refusal(add: impl FnOnce(&mut Scheduler)) -> String {
    let mut s = Scheduler::new();
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| add(&mut s)))
        .expect_err("the system must be refused when it is registered");
    panic_text(payload)
}

fn assert_undeclared(text: Option<String>, system: &str, ty: &str) {
    let text = text.unwrap_or_else(|| panic!("`{system}` read an undeclared `{ty}` without a panic"));
    let expected = format!("system `{system}` reads `{ty}` through its context without declaring it");
    assert!(text.contains(&expected), "unexpected panic: {text}");
}

// ── hand-written AutoSystem ───────────────────────────────────────────

struct ReadsUndeclaredResource;
impl AutoSystem for ReadsUndeclaredResource {
    type Query = &'static Vel;
    type Resources = ();
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        black_box(ctx.resource::<Score>().0);
    }
}

struct ReadsUndeclaredComponent;
impl AutoSystem for ReadsUndeclaredComponent {
    type Query = &'static Pos;
    type Resources = ();
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        ctx.query::<&Vel>().for_each(|_, v| {
            black_box(v.0);
        });
    }
}

struct TriesAnUndeclaredResource;
impl AutoSystem for TriesAnUndeclaredResource {
    type Query = ();
    type Resources = ();
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        // Absent or not, an undeclared read is undeclared.
        black_box(ctx.try_resource::<String>().is_some());
    }
}

/// Reads what it declares - `Score` as a resource, `Pos` and `Vel` through the query - and a
/// filter it does not declare: `With`/`Without` read no data.
struct ReadsWhatItDeclared;
impl AutoSystem for ReadsWhatItDeclared {
    type Query = (&'static Pos, &'static Vel);
    type Resources = ResRead<Score>;
    type Events = ();
    fn run(&mut self, ctx: SystemContext<'_>) {
        black_box(ctx.resource::<Score>().0);
        ctx.query::<(&Pos, Changed<Vel>, Without<Ship>)>().for_each(|_, (p, _, _)| {
            black_box(p.0);
        });
        black_box(ctx.entity_count());
    }
}

/// Declares the whole world: reads anything, and the scheduler runs it alone.
struct ReadsTheWholeWorld;
impl AutoSystem for ReadsTheWholeWorld {
    type Query = ();
    type Resources = ();
    type Events = ();
    const NEEDS_WHOLE_WORLD: bool = true;
    fn run(&mut self, ctx: SystemContext<'_>) {
        black_box(ctx.resource::<Score>().0);
        ctx.query::<&Vel>().for_each(|_, v| {
            black_box(v.0);
        });
    }
}

#[test]
fn a_hand_written_system_reads_only_what_it_declared() {
    assert_undeclared(
        run_once(|s| {
            s.add_systems(StageLabel::Update, sys("res_reader", ReadsUndeclaredResource));
        }),
        "res_reader",
        "Score",
    );
    assert_undeclared(
        run_once(|s| {
            s.add_systems(StageLabel::Update, sys("vel_reader", ReadsUndeclaredComponent));
        }),
        "vel_reader",
        "Vel",
    );
    assert_undeclared(
        run_once(|s| {
            s.add_systems(StageLabel::Update, sys("string_reader", TriesAnUndeclaredResource));
        }),
        "string_reader",
        "String",
    );
    assert_eq!(
        run_once(|s| {
            s.add_systems(
                StageLabel::Update,
                (sys("declared", ReadsWhatItDeclared), sys("whole", ReadsTheWholeWorld)),
            );
        }),
        None
    );
}

// ── closures and dynamic systems ──────────────────────────────────────

#[test]
fn a_closure_reads_only_what_it_declared() {
    assert_undeclared(
        run_once(|s| {
            s.add_systems(
                StageLabel::Update,
                apex_scheduler::par_access("closure", AccessDescriptor::new().read::<Vel>(), |ctx| {
                    black_box(ctx.resource::<Score>().0);
                }),
            );
        }),
        "closure",
        "Score",
    );
    // `par` declares nothing: it may count entities, not read data.
    assert_undeclared(
        run_once(|s| {
            s.add_systems(
                StageLabel::Update,
                apex_scheduler::par("bare", |ctx| {
                    black_box(ctx.entity_count());
                    ctx.query::<&Pos>().for_each(|_, p| {
                        black_box(p.0);
                    });
                }),
            );
        }),
        "bare",
        "Pos",
    );
    assert_eq!(
        run_once(|s| {
            s.add_systems(
                StageLabel::Update,
                apex_scheduler::par_access(
                    "declared",
                    AccessDescriptor::new().read::<Score>().read::<Pos>(),
                    |ctx| {
                        black_box(ctx.resource::<Score>().0);
                        ctx.query::<&Pos>().for_each(|_, p| {
                            black_box(p.0);
                        });
                    },
                ),
            );
        }),
        None
    );
}

#[test]
fn a_dynamic_system_reads_only_what_it_declared() {
    assert_undeclared(
        run_once(|s| {
            s.add_dynamic_system("dynamic", AccessDescriptor::new().read::<Pos>(), |ctx| {
                black_box(ctx.resource::<Score>().0);
            });
        }),
        "dynamic",
        "Score",
    );
    assert_undeclared(
        run_once(|s| {
            s.add_dynamic_nonsend_system("main_thread", AccessDescriptor::new().read::<Pos>(), |ctx| {
                ctx.query::<&Vel>().for_each(|_, v| {
                    black_box(v.0);
                });
            });
        }),
        "main_thread",
        "Vel",
    );
}

// ── `Ctx` in `system!` ────────────────────────────────────────────────

system! {
    fn ctx_first(ctx: Ctx, _vels: (&Vel,)) {
        black_box(ctx.resource::<Score>().0);
    }
}
system! {
    fn ctx_last(_vels: (&Vel,), ctx: Ctx) {
        black_box(ctx.resource::<Score>().0);
    }
}
system! {
    fn ctx_then_whole(ctx: Ctx, __whole: WholeWorld) {
        black_box(ctx.entity_count());
    }
}
system! {
    fn whole_then_ctx(__whole: WholeWorld, ctx: Ctx) {
        black_box(ctx.entity_count());
    }
}
system! {
    fn whole_only(__whole: WholeWorld, vels: (&mut Vel,)) {
        vels.for_each_mut(|_, (mut v,)| v.0 += 1.0);
    }
}
system! {
    fn no_ctx(vels: (&Vel,), score: Res<Score>) {
        black_box(score.0);
        vels.for_each(|_, v| {
            black_box(v.0);
        });
    }
}

fn reads<S: AutoSystem>(_: impl FnOnce() -> S) -> (bool, ContextReads) {
    (S::NEEDS_WHOLE_WORLD, S::CONTEXT_READS)
}

/// Wherever `Ctx` stands among the parameters, the system declares the whole world. As the last
/// parameter it declared nothing: the scheduler ran it beside a writer of what it read.
#[test]
fn ctx_declares_the_whole_world_wherever_it_stands() {
    assert_eq!(reads(ctx_first), (true, ContextReads::Whole));
    assert_eq!(reads(ctx_last), (true, ContextReads::Whole));
    assert_eq!(reads(ctx_then_whole), (true, ContextReads::Whole));
    assert_eq!(reads(whole_then_ctx), (true, ContextReads::Whole));
    // `WholeWorld` alone only keeps the system whole and alone; the body sees no context.
    assert_eq!(reads(whole_only), (true, ContextReads::Never));
    assert_eq!(reads(no_ctx), (false, ContextReads::Never));
}

// The stand behind it: a writer holds its borrow for up to 300 ms while a reader waits for it;
// a reader that sees the writer inside its borrow ran beside it.
struct Gate {
    writing: AtomicBool,
    overlap: AtomicBool,
}
impl Gate {
    const fn new() -> Self {
        Self { writing: AtomicBool::new(false), overlap: AtomicBool::new(false) }
    }
}
fn wait(flag: &AtomicBool, mut spin: impl FnMut()) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(300) {
        if flag.load(SeqCst) {
            return true;
        }
        spin();
    }
    false
}
fn hold(g: &Gate, write: impl FnMut()) {
    g.writing.store(true, SeqCst);
    wait(&g.overlap, write);
    g.writing.store(false, SeqCst);
}
fn read_if_writing(g: &Gate, read: impl FnOnce()) {
    if wait(&g.writing, std::hint::spin_loop) {
        read();
        g.overlap.store(true, SeqCst);
    }
}
fn overlapped(g: &'static Gate, add: impl Fn(&mut Scheduler)) -> bool {
    for _ in 0..3 {
        g.overlap.store(false, SeqCst);
        let mut w = world();
        let mut s = Scheduler::new();
        add(&mut s);
        s.run(&mut w);
        if g.overlap.load(SeqCst) {
            return true;
        }
    }
    false
}

static CONTROL: Gate = Gate::new();
fn control_writer(_q: Query<&Pos>, mut s: ResMut<Score>) {
    hold(&CONTROL, || s.0 = black_box(s.0.wrapping_add(1)));
}
fn control_reader(q: Query<&Vel>) {
    read_if_writing(&CONTROL, || {
        q.for_each(|_, v| {
            black_box(v.0);
        })
    });
}

static LAST: Gate = Gate::new();
fn last_writer(_q: Query<&Pos>, mut s: ResMut<Score>) {
    hold(&LAST, || s.0 = black_box(s.0.wrapping_add(1)));
}
system! {
    fn last_reader(_vels: (&Vel,), ctx: Ctx) {
        read_if_writing(&LAST, || { black_box(ctx.resource::<Score>().0); });
    }
}

#[test]
fn a_ctx_reader_never_runs_beside_a_writer() {
    // The stand sees side-by-side runs: two systems with disjoint declared access overlap.
    assert!(overlapped(&CONTROL, |s| {
        s.add_systems(StageLabel::Update, (control_writer, control_reader));
    }));
    assert!(!overlapped(&LAST, |s| {
        s.add_systems(StageLabel::Update, (last_writer, last_reader));
    }));
}

system! {
    fn ctx_beside_res_mut(ctx: Ctx, score: ResMut<Score>) {
        score.0 += ctx.entity_count() as u32;
    }
}
system! {
    fn ctx_beside_a_write_query(vels: (&mut Vel,), ctx: Ctx) {
        vels.for_each_mut(|_, (mut v,)| v.0 += ctx.entity_count() as f32);
    }
}
system! {
    fn ctx_beside_reads_and_commands(ctx: Ctx, vels: (&Vel,), score: Res<Score>, cmd: Cmd) {
        black_box((ctx.entity_count(), score.0));
        vels.for_each(|e, _| {
            cmd.entity(e).insert(Pos(0.0));
        });
    }
}

/// The body reads through `Ctx` while a parameter of the same run writes: two live borrows of one
/// value. A `&Score` read through the context saw `ResMut<Score>` change it.
#[test]
fn ctx_beside_a_write_parameter_is_refused() {
    let text = refusal(|s| {
        s.add_systems(StageLabel::Update, ctx_beside_res_mut);
    });
    assert!(
        text.contains("system `ctx_beside_res_mut` cannot be registered: its parameters `ResWrite<Score>` and `Ctx` meet: one reads the whole world through the context, the other writes `Score`"),
        "{text}"
    );
    let text = refusal(|s| {
        s.add_systems(StageLabel::Update, ctx_beside_a_write_query);
    });
    assert!(text.contains("and `Ctx` meet") && text.contains("writes `Vel`"), "{text}");
    let mut s = Scheduler::new();
    s.add_systems(StageLabel::Update, ctx_beside_reads_and_commands);
}

// ── relations without the context ─────────────────────────────────────

#[derive(Default)]
struct Crews(Vec<usize>);
#[derive(Component)]
struct Ship;

system! {
    fn count_crews_macro(ships: (&Ship,), crew: Related<ChildOf>, crews: ResMut<Crews>) {
        crews.0.clear();
        ships.for_each(|ship, _| crews.0.push(crew.targets_of(ship).count()));
    }
}

fn count_crews_fn(ships: Query<Entity, With<Ship>>, crew: Related<ChildOf>, mut crews: ResMut<Crews>) {
    crews.0 = ships.iter().map(|ship| crew.targets_of(ship).count()).collect();
}

static CREW_CHECKS: AtomicUsize = AtomicUsize::new(0);
fn crew_links(sailors: Query<Entity, Without<Ship>>, crew: Related<ChildOf>) {
    for sailor in sailors.iter() {
        let ship = crew.target_of(sailor).expect("every sailor is aboard");
        assert!(crew.has_relation(sailor, ship));
        CREW_CHECKS.fetch_add(1, SeqCst);
    }
}

#[test]
fn relations_are_read_beside_writes_without_the_context() {
    for system in 0..2 {
        let mut w = World::new();
        w.insert_resource(Crews::default());
        let ship = w.spawn(Ship);
        for _ in 0..3 {
            let sailor = w.spawn(Pos(0.0));
            w.entity_mut(sailor).set_parent(ship);
        }
        let mut s = Scheduler::new();
        if system == 0 {
            s.add_systems(StageLabel::Update, (count_crews_macro, crew_links));
        } else {
            s.add_systems(StageLabel::Update, (count_crews_fn, crew_links));
        }
        s.run(&mut w);
        assert_eq!(w.resource::<Crews>().0, vec![3]);
    }
    assert_eq!(CREW_CHECKS.load(SeqCst), 6);
}
