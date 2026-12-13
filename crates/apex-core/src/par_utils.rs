use crate::world::{adaptive_chunk_size, ChunkConfig};
use smallvec::SmallVec;

/// Compute the list of chunks `(arch_idx, start, end)` for parallel iteration.
///
/// Takes an iterator of `(arch_idx, len)` pairs — the archetype index and its entity count.
/// Returns `SmallVec<[(usize, usize, usize); 64]>` where each element is `(arch_idx, start, end)`.
/// Uses a SmallVec with a 64-element inline buffer to avoid heap allocation
/// for typical scenarios (20–30 archetypes, 1–4 chunks per archetype).
///
/// Uses [`adaptive_chunk_size`] to compute the optimal chunk size.
/// This function is shared by `Query::par_for_each*` and `CachedQuery::par_for_each*`.
pub(crate) fn compute_par_chunks<I>(
    archetype_lens: I,
    num_threads: usize,
    config: &ChunkConfig,
) -> SmallVec<[(usize, usize, usize); 64]>
where
    I: IntoIterator<Item = (usize, usize)>,
{
    archetype_lens
        .into_iter()
        .flat_map(|(arch_idx, len)| {
            let chunk_size = adaptive_chunk_size(len, num_threads, config);
            let num_chunks = len.div_ceil(chunk_size);
            (0..num_chunks).map(move |chunk_i| {
                let start = chunk_i * chunk_size;
                let end = (start + chunk_size).min(len);
                (arch_idx, start, end)
            })
        })
        .collect()
}

/// Recursive divide-and-conquer parallel runner — restores the legion-style
/// *adaptive split* `par_for_each` (wave 5, §7). Unlike [`compute_par_chunks`]
/// (which chunks each archetype INDEPENDENTLY, precomputes a chunk list, and
/// drives it through `par_iter`), this splits the COMBINED row space across
/// archetypes: the recursion halves the total remaining rows each step via
/// `rayon::join`, so work load-balances regardless of per-archetype size and the
/// binary `join` tree work-steals more efficiently than a `par_iter` over a
/// collection. Measured (wave-5 A/B, `par_split_ab`/`par_uniform_ab`): ~7%
/// faster on a uniform heavy workload, ~2-3% on a skewed one, never slower.
///
/// `items` is a list of disjoint `(arch_idx, start, end)` row ranges; `threshold`
/// is the leaf size (pass `adaptive_chunk_size`). `process(arch_idx, start, end)`
/// runs one leaf range — the caller supplies the query-specific fetch/iterate
/// body, so this stays agnostic to `Query` vs `CachedQuery` fetch shapes.
///
/// # Safety contract (upheld by callers)
/// Leaves cover pairwise-disjoint row ranges, so any `&mut` component access
/// inside `process` never aliases across the parallel `join` (same contract as
/// the former fixed-chunk path). `process` itself may run `unsafe` fetches; it
/// must only touch the `(arch, [start,end))` rows handed to it.
pub(crate) fn par_split_run_ranges<P>(
    items: &[(usize, usize, usize)],
    threshold: usize,
    process: &P,
) where
    P: Fn(usize, usize, usize) + Sync,
{
    let total: usize = items.iter().map(|&(_, s, e)| e - s).sum();
    if total == 0 {
        return;
    }
    if total <= threshold {
        for &(a, s, e) in items {
            process(a, s, e);
        }
        return;
    }
    // Halve the combined row space; the range straddling the midpoint is cut.
    let half = total / 2;
    let mut left: SmallVec<[(usize, usize, usize); 16]> = SmallVec::new();
    let mut right: SmallVec<[(usize, usize, usize); 16]> = SmallVec::new();
    let mut acc = 0usize;
    for &(a, s, e) in items {
        let len = e - s;
        if acc >= half {
            right.push((a, s, e));
        } else if acc + len <= half {
            left.push((a, s, e));
            acc += len;
        } else {
            let take = half - acc;
            left.push((a, s, s + take));
            right.push((a, s + take, e));
            acc = half;
        }
    }
    rayon::join(
        || par_split_run_ranges(&left, threshold, process),
        || par_split_run_ranges(&right, threshold, process),
    );
}

/// Run `items` in parallel leaves: guided self-scheduling ([`par_guided_run_ranges`]) on three
/// workers or more, the halving split ([`par_split_run_ranges`]) on two. `threshold` is the adaptive
/// chunk size; rows that fit in one chunk run inline either way.
///
/// Measured on `par_leaves_ab` (2/4/8/12 threads): guided is ahead on 4-12 threads wherever the
/// split's power-of-two leaves leave workers idle (1000 heavy rows x1.07-1.38, a heavy 5% tail
/// x1.45-2.7, light 200k x1.1-1.4) and level with it on the rest; on two workers the split already
/// cuts four even leaves, guided gains nothing in any row and pays ~0.3 us of claims on 2k light
/// rows. `APEX_PAR_LEAVES=split` keeps the split on every pool (the A/B control).
pub(crate) fn run_leaves<P>(
    items: &[(usize, usize, usize)],
    threshold: usize,
    workers: usize,
    policy: LeafPolicy,
    process: &P,
) where
    P: Fn(usize, usize, usize) + Sync,
{
    let total: usize = items.iter().map(|&(_, s, e)| e - s).sum();
    if takes_guided(policy, workers, total, threshold) {
        par_guided_run_ranges(items, workers, process)
    } else {
        par_split_run_ranges(items, threshold, process)
    }
}

/// Whether [`run_leaves`] cuts guided: on three workers or more, for rows that do not fit in one
/// chunk, unless the split was asked for.
fn takes_guided(policy: LeafPolicy, workers: usize, total: usize, threshold: usize) -> bool {
    policy == LeafPolicy::Guided && workers > 2 && total > threshold
}

/// Rows of the probe's second batch (the first is one row).
const PROBE_BATCH: usize = 15;

/// **A row count that looks serial is timed before it is trusted.** Rows that fit in one adaptive
/// chunk (fewer than `min_entities_per_thread` per worker, or the 64-row floor) run inline - right
/// for a light closure, wrong for a heavy one: 100 rows of 30 us each are 3 ms of serial work on a
/// 12-thread pool. So the calling thread runs the first row, then a batch of [`PROBE_BATCH`], and
/// hands the rest to `par_rest` once the work - one row alone, or the remaining rows at the
/// batch's rate - reaches `min_work_ns`; otherwise it finishes the rows itself, as before. The
/// probe adds one call and three clock reads to a serial run; it never delays a query the row count
/// already sends to the pool (the probe runs only below that count).
///
/// `process` must accept any sub-range of an item (the contract of the parallel leaves).
pub(crate) fn probe_few_rows<P, R>(items: &[(usize, usize, usize)], min_work_ns: u64, process: &P, par_rest: R)
where
    P: Fn(usize, usize, usize),
    R: FnOnce(&[(usize, usize, usize)]),
{
    let total: usize = items.iter().map(|&(_, s, e)| e - s).sum();
    if total == 0 {
        return;
    }
    let (mut idx, mut pos) = (0usize, items[0].1);
    // Run up to `n` rows from the cursor; returns how many ran.
    let mut run = |n: usize| {
        let mut left = n;
        while left > 0 && idx < items.len() {
            let (a, _, e) = items[idx];
            let take = left.min(e - pos);
            if take > 0 {
                process(a, pos, pos + take);
            }
            pos += take;
            left -= take;
            if pos == e {
                idx += 1;
                if idx < items.len() {
                    pos = items[idx].1;
                }
            }
        }
        n - left
    };
    let clock = crate::clock::Instant::now();
    let mut done = run(1);
    let first = clock.elapsed().as_nanos();
    let parallel = if done == total {
        return;
    } else if first >= min_work_ns as u128 {
        // One row already costs what waking the pool does.
        true
    } else {
        let ran = run(PROBE_BATCH);
        done += ran;
        if done == total {
            return;
        }
        let batch_ns = clock.elapsed().as_nanos() - first;
        batch_ns * (total - done) as u128 / ran.max(1) as u128 >= min_work_ns as u128
    };
    let mut rest: SmallVec<[(usize, usize, usize); 32]> = SmallVec::new();
    rest.push((items[idx].0, pos, items[idx].2));
    rest.extend_from_slice(&items[idx + 1..]);
    if parallel {
        par_rest(&rest);
    } else {
        for &(a, s, e) in &rest {
            if s < e {
                process(a, s, e);
            }
        }
    }
}

/// How `par_for_each` cuts its rows into leaves: `APEX_PAR_LEAVES=split` or [`set_leaf_policy`]
/// selects the halving split for an A/B against the default.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LeafPolicy {
    /// Halve the combined rows until a leaf is at most the adaptive chunk size.
    Split = 1,
    /// Guided self-scheduling on three workers or more (the default).
    Guided = 2,
}

static LEAF_POLICY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

#[doc(hidden)]
pub fn set_leaf_policy(policy: LeafPolicy) {
    LEAF_POLICY.store(policy as u8, std::sync::atomic::Ordering::Relaxed);
}

#[doc(hidden)]
pub fn leaf_policy() -> LeafPolicy {
    use std::sync::atomic::Ordering;
    let mut v = LEAF_POLICY.load(Ordering::Relaxed);
    if v == 0 {
        v = match std::env::var("APEX_PAR_LEAVES").as_deref() {
            Ok("split") => LeafPolicy::Split as u8,
            _ => LeafPolicy::Guided as u8,
        };
        LEAF_POLICY.store(v, Ordering::Relaxed);
    }
    if v == LeafPolicy::Split as u8 {
        LeafPolicy::Split
    } else {
        LeafPolicy::Guided
    }
}

/// Smallest chunk the guided cut hands out: 8 rows keep two leaves of one column off one cache
/// line for any component of 8 bytes or more.
const GUIDED_FLOOR: usize = 8;

/// The tail chunks shrink to `1 / FLOOR_SHARE_DIV` of a worker's even share of the rows, not to the
/// row floor: with the bare 8-row floor light work lost 10-16% to claims on 12 threads; a floor of
/// an eighth of a share kept every heavy-row gain.
const FLOOR_SHARE_DIV: usize = 8;

/// The claim counter on a cache line of its own: the cut lists every worker reads must not move
/// with each claim.
#[repr(align(128))]
struct PaddedCounter(std::sync::atomic::AtomicUsize);

/// Chunk lengths, front to back, of a guided cut of `total` rows over `workers`: each chunk is
/// `remaining / workers`, never below the floor.
fn guided_cuts(total: usize, workers: usize) -> SmallVec<[usize; 128]> {
    let p = workers.max(1);
    let floor = total.div_ceil(FLOOR_SHARE_DIV * p).max(GUIDED_FLOOR);
    let mut cuts = SmallVec::new();
    let mut remaining = total;
    while remaining > 0 {
        let c = remaining.div_ceil(p).max(floor).min(remaining);
        cuts.push(c);
        remaining -= c;
    }
    cuts
}

/// Guided self-scheduling (Polychronopoulos & Kuck, 1987): the rows are cut into chunks that shrink
/// toward the end, and `workers` claimers take the next chunk off one atomic counter until none is
/// left. A worker that runs long simply claims fewer chunks, so the tail is the last, smallest
/// chunk instead of a whole leaf of a fixed split.
///
/// Same contract as [`par_split_run_ranges`]: the chunks are pairwise disjoint row ranges, and a
/// chunk that straddles two items is handed to `process` as one call per item.
pub(crate) fn par_guided_run_ranges<P>(
    items: &[(usize, usize, usize)],
    workers: usize,
    process: &P,
) where
    P: Fn(usize, usize, usize) + Sync,
{
    let total: usize = items.iter().map(|&(_, s, e)| e - s).sum();
    if total == 0 {
        return;
    }
    let cuts = guided_cuts(total, workers);
    // Chunk `i` covers the combined rows `[ends[i] - cuts[i], ends[i])`.
    let mut ends: SmallVec<[usize; 128]> = SmallVec::with_capacity(cuts.len());
    let mut acc = 0usize;
    for &c in &cuts {
        acc += c;
        ends.push(acc);
    }
    // Combined row at which each item starts.
    let mut starts: SmallVec<[usize; 32]> = SmallVec::with_capacity(items.len());
    let mut acc = 0usize;
    for &(_, s, e) in items {
        starts.push(acc);
        acc += e - s;
    }
    let next = PaddedCounter(std::sync::atomic::AtomicUsize::new(0));
    let run_chunk = |i: usize| {
        let hi = ends[i];
        let lo = hi - cuts[i];
        // The item holding `lo`: the last one starting at or before it.
        let mut k = starts.partition_point(|&s| s <= lo) - 1;
        let mut at = lo;
        while at < hi {
            let (a, s, e) = items[k];
            let item_lo = starts[k];
            let from = s + (at - item_lo);
            let to = e.min(s + (hi - item_lo));
            if from < to {
                process(a, from, to);
            }
            at = item_lo + (e - s);
            k += 1;
        }
    };
    let drain = || loop {
        let i = next.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if i >= cuts.len() {
            break;
        }
        run_chunk(i);
    };
    fan_out(workers.min(cuts.len()).max(1), &drain);
}

/// Run `body` on `n` rayon tasks through a `join` tree (no allocation per task). A half that no
/// worker steals runs after its sibling on the same thread, where a drained counter makes it return
/// at once.
fn fan_out<B: Fn() + Sync>(n: usize, body: &B) {
    if n <= 1 {
        body();
        return;
    }
    let left = n / 2;
    rayon::join(|| fan_out(left, body), || fan_out(n - left, body));
}

#[cfg(test)]
mod probe_tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};

    /// Every row of every item runs exactly once, whichever way the probe decides: finished inside
    /// the probe, serial after it, or parallel for the rest.
    #[test]
    fn every_row_runs_once_whichever_way_the_probe_decides() {
        let layouts: Vec<Vec<(usize, usize, usize)>> = vec![
            vec![(0, 0, 1)],
            vec![(0, 0, 16)],
            vec![(0, 0, 17)],
            vec![(0, 0, 190)],
            vec![(0, 3, 7), (1, 0, 1), (2, 10, 60), (3, 0, 2)],
            (0..60).map(|a| (a, 0, 1 + a % 3)).collect(),
        ];
        for items in &layouts {
            for &min_work in &[1u64, 200, 20_000, u64::MAX / 8] {
                let hits: Vec<Vec<AtomicU8>> = (0..60).map(|_| (0..200).map(|_| AtomicU8::new(0)).collect()).collect();
                let process = |a: usize, s: usize, e: usize| {
                    for r in s..e {
                        std::hint::black_box(r);
                        hits[a][r].fetch_add(1, Ordering::Relaxed);
                    }
                };
                probe_few_rows(items, min_work, &process, |rest| par_split_run_ranges(rest, 8, &process));
                for &(a, s, e) in items {
                    for r in 0..200 {
                        let want = (r >= s && r < e) as u8;
                        assert_eq!(hits[a][r].load(Ordering::Relaxed), want, "arch {a} row {r} min_work {min_work}");
                    }
                }
            }
        }
    }

    /// The verdict follows the work: one heavy row sends the rest to the pool at once, a light
    /// batch keeps it on the calling thread, and a medium batch decides by its rate.
    #[test]
    fn heavy_rows_go_parallel_and_light_rows_stay() {
        let items = [(0usize, 0usize, 150usize)];
        let verdict = |min_work: u64, row_ns: u64| {
            let mut par = None;
            let rows_run = std::cell::Cell::new(0usize);
            probe_few_rows(
                &items,
                min_work,
                &|_, s, e| {
                    rows_run.set(rows_run.get() + (e - s));
                    let t = std::time::Instant::now();
                    while (t.elapsed().as_nanos() as u64) < row_ns * (e - s) as u64 {
                        std::hint::spin_loop();
                    }
                },
                |rest| par = Some(rest.iter().map(|&(_, s, e)| e - s).sum::<usize>()),
            );
            (par, rows_run.get())
        };
        assert_eq!(verdict(50_000, 100_000), (Some(149), 1), "a 100 us row goes parallel after itself");
        // A 10 ms threshold: only a preemption of over 1 ms inside the 15-row batch could misjudge.
        assert_eq!(verdict(10_000_000, 0), (None, 150), "150 empty rows stay serial");
        assert_eq!(verdict(50_000, 2_000), (Some(134), 16), "2 us rows decide by the batch: 268 us of work");
    }
}

#[cfg(test)]
mod leaf_policy_tests {
    use super::*;
    use std::sync::Mutex;

    fn covered(items: &[(usize, usize, usize)], workers: usize) -> Vec<(usize, usize)> {
        let seen = Mutex::new(Vec::new());
        par_guided_run_ranges(items, workers, &|a, s, e| {
            assert!(s < e, "an empty piece was handed out");
            let mut g = seen.lock().unwrap();
            for r in s..e {
                g.push((a, r));
            }
        });
        let mut v = seen.into_inner().unwrap();
        v.sort_unstable();
        v
    }

    #[test]
    fn every_row_of_every_item_is_run_exactly_once() {
        let shapes: &[&[(usize, usize, usize)]] = &[
            &[(0, 0, 1000)],
            &[(3, 10, 11)],
            &[(0, 0, 5), (1, 0, 3000), (2, 7, 9), (4, 100, 6000)],
            &[(0, 0, 7), (1, 0, 7), (2, 0, 7), (3, 0, 7)],
            &[(5, 200, 201), (6, 0, 64), (7, 3, 131)],
        ];
        for items in shapes {
            let mut want = Vec::new();
            for &(a, s, e) in *items {
                for r in s..e {
                    want.push((a, r));
                }
            }
            want.sort_unstable();
            for workers in [1, 2, 3, 12, 64] {
                assert_eq!(covered(items, workers), want, "x{workers} on {items:?}");
            }
        }
    }

    #[test]
    fn guided_is_taken_on_three_workers_or_more_for_rows_past_one_chunk() {
        use LeafPolicy::{Guided, Split};
        assert!(takes_guided(Guided, 3, 1000, 64));
        assert!(takes_guided(Guided, 12, 1000, 64));
        assert!(!takes_guided(Guided, 2, 1000, 64), "two workers keep the split");
        assert!(!takes_guided(Guided, 1, 1000, 64));
        assert!(!takes_guided(Guided, 12, 64, 64), "one chunk runs inline");
        assert!(!takes_guided(Split, 12, 1000, 64), "APEX_PAR_LEAVES=split");
    }

    /// The wiring: a guided cut hands out a first chunk of `rows / workers`, bigger than the adaptive
    /// threshold, which the halving split never does.
    #[test]
    fn run_leaves_cuts_guided_or_split_as_the_policy_says() {
        let items = [(0usize, 0usize, 1000usize)];
        let largest = |policy| {
            let max = std::sync::atomic::AtomicUsize::new(0);
            run_leaves(&items, 64, 12, policy, &|_, s, e| {
                max.fetch_max(e - s, std::sync::atomic::Ordering::Relaxed);
            });
            max.into_inner()
        };
        assert!(largest(LeafPolicy::Guided) > 64, "the guided cut was not taken");
        assert!(largest(LeafPolicy::Split) <= 64, "the split was not taken");
    }

    /// The chunks are claimed by more than one thread: a chunk waits (up to 2 s) until a second
    /// thread has claimed one too, which a single claimer never does.
    #[test]
    fn the_chunks_are_claimed_by_several_threads() {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        let seen = Mutex::new(std::collections::HashSet::new());
        pool.install(|| {
            par_guided_run_ranges(&[(0, 0, 4000)], 4, &|_, _, _| {
                seen.lock().unwrap().insert(std::thread::current().id());
                let t0 = std::time::Instant::now();
                while seen.lock().unwrap().len() < 2 && t0.elapsed().as_secs() < 2 {
                    std::thread::yield_now();
                }
            });
        });
        assert!(seen.into_inner().unwrap().len() >= 2, "one thread claimed every chunk");
    }

    #[test]
    fn the_cuts_shrink_toward_the_end_and_sum_to_the_rows() {
        for (total, workers) in [(1000, 12), (7000, 4), (1_000_000, 8), (9, 12), (2000, 3)] {
            let cuts = guided_cuts(total, workers);
            assert_eq!(cuts.iter().sum::<usize>(), total);
            assert!(cuts.windows(2).all(|w| w[0] >= w[1]), "{cuts:?}");
            let floor = total.div_ceil(FLOOR_SHARE_DIV * workers).max(GUIDED_FLOOR);
            assert!(cuts[..cuts.len() - 1].iter().all(|&c| c >= floor), "{cuts:?}");
            // The count stays near the split's: about P ln(FLOOR_SHARE_DIV) + P chunks.
            assert!(cuts.len() <= 4 * workers + 4, "{} chunks for {workers} workers", cuts.len());
        }
    }
}
