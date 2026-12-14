//! Idle probe of parallel work (`APEX_IDLE_PROBE=1`, diagnostic).
//!
//! A parallel region - a stage of the scheduler's executor, one `par_for_each` - hands its work
//! out as tasks. The question the probe answers is whether the workers stand idle while the
//! region is still running: a skewed region keeps one or two workers busy at its end while the
//! rest wait, and only then do ordering (longest task first) or chunk shaping (guided
//! self-scheduling) have anything to win.
//!
//! Each task records its span and the worker that ran it; at the end of the region the spans are
//! folded into one [`IdleSample`]:
//!
//! - **efficiency** = busy time of all tasks / (wall time x workers of the pool);
//! - **first-done tail** = (last task end - first task end) / wall - the definition of the
//!   proposal it was written for. With many small tasks the first one ends almost at once, so this
//!   reads near 1 without any idle worker: a worker that finished a task takes the next;
//! - **worker tail** = (last task end - the moment the FIRST worker ran out of tasks) / wall,
//!   counting the pool's workers that ran no task as out of work from the start - the share of
//!   the region during which some worker had nothing left to do.
//!
//! Off by default; the check is one `OnceLock` read per region. On, every task pays two clock
//! reads and a mutex push - numbers taken with the probe on are diagnostic, not frame costs.

use crate::clock::Instant;
use std::sync::{Mutex, OnceLock};

/// Whether the probe is on (`APEX_IDLE_PROBE=1`), read once.
#[inline]
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("APEX_IDLE_PROBE").as_deref() == Ok("1"))
}

/// One parallel region, folded.
#[derive(Clone, Debug)]
pub struct IdleSample {
    /// What ran: `"stage <label>"` for an executor stage, `"par_for_each"` for a query.
    pub label: String,
    /// The number of tasks the region ran.
    pub tasks: usize,
    /// Workers of the pool, and how many of them ran at least one task.
    pub workers: usize,
    /// How many workers of the pool ran at least one task.
    pub workers_used: usize,
    /// Wall time of the region, from its start to its close, in nanoseconds.
    pub wall_ns: u64,
    /// The time all tasks ran, summed over tasks, in nanoseconds.
    pub busy_ns: u64,
    /// The span of the longest task, in nanoseconds.
    pub longest_task_ns: u64,
    /// `busy_ns / (wall_ns x workers)`: 1.0 when every worker of the pool was busy all the time.
    pub efficiency: f64,
    /// `(last task end - first task end) / wall_ns`. Near 1 for any region of many small tasks,
    /// idle workers or not; [`worker_tail`](Self::worker_tail) is the measure of idleness.
    pub first_done_tail: f64,
    /// `(last task end - the moment the first worker ran out of tasks) / wall_ns`: the share of
    /// the region during which some worker had nothing left to do. A worker that ran no task
    /// counts as out of work from the start.
    pub worker_tail: f64,
}

/// The spans of one region in flight.
pub struct IdleProbe {
    t0: Instant,
    label: String,
    /// (start ns, end ns, worker index; `usize::MAX` = a thread outside the pool).
    spans: Mutex<Vec<(u64, u64, usize)>>,
}

impl IdleProbe {
    /// Open a region, or `None` when the probe is off (then nothing else is paid).
    #[inline]
    pub fn start(label: impl FnOnce() -> String) -> Option<Self> {
        enabled().then(|| Self {
            t0: Instant::now(),
            label: label(),
            spans: Mutex::new(Vec::new()),
        })
    }

    /// Run one task of the region and record its span.
    #[inline]
    pub fn task<R>(&self, f: impl FnOnce() -> R) -> R {
        let start = self.t0.elapsed().as_nanos() as u64;
        let r = f();
        let end = self.t0.elapsed().as_nanos() as u64;
        let worker = rayon::current_thread_index().unwrap_or(usize::MAX);
        self.spans.lock().unwrap().push((start, end, worker));
        r
    }

    /// The same span as [`task`](Self::task), held by a guard: recorded when the guard drops -
    /// for a task body that does not return a value or runs inside an `unsafe` block.
    #[inline]
    pub fn task_guard(&self) -> TaskSpan<'_> {
        TaskSpan {
            probe: self,
            start: self.t0.elapsed().as_nanos() as u64,
        }
    }

    /// Close the region: fold its spans into a sample, keep it for [`take_idle_samples`] and log
    /// a summary per label about every two seconds.
    pub fn finish(self) {
        let wall = self.t0.elapsed().as_nanos() as u64;
        let spans = self.spans.into_inner().unwrap();
        let workers = rayon::current_num_threads().max(1);
        if let Some(sample) = fold(self.label, &spans, wall, workers) {
            log_summary(&sample);
            SAMPLES.lock().unwrap().push(sample);
        }
    }
}

/// Fold the spans `(start, end, worker)` of one region of `wall` ns on a pool of `workers` into a
/// sample (`None` for an empty region). A span of a thread outside the pool (`usize::MAX`) counts
/// as busy time but belongs to no worker.
fn fold(label: String, spans: &[(u64, u64, usize)], wall: u64, workers: usize) -> Option<IdleSample> {
    if spans.is_empty() || wall == 0 {
        return None;
    }
    let busy: u64 = spans.iter().map(|&(s, e, _)| e - s).sum();
    let longest = spans.iter().map(|&(s, e, _)| e - s).max().unwrap_or(0);
    let first_end = spans.iter().map(|&(_, e, _)| e).min().unwrap_or(0);
    let last_end = spans.iter().map(|&(_, e, _)| e).max().unwrap_or(0);
    // Each pool worker's last task end; a worker that ran nothing is out of work at 0.
    let mut worker_last = vec![0u64; workers];
    let mut used = vec![false; workers];
    for &(_, e, w) in spans {
        if w < workers {
            worker_last[w] = worker_last[w].max(e);
            used[w] = true;
        }
    }
    let first_idle = worker_last.iter().copied().min().unwrap_or(0);
    Some(IdleSample {
        label,
        tasks: spans.len(),
        workers,
        workers_used: used.iter().filter(|&&u| u).count(),
        wall_ns: wall,
        busy_ns: busy,
        longest_task_ns: longest,
        efficiency: busy as f64 / (wall as f64 * workers as f64),
        first_done_tail: (last_end - first_end) as f64 / wall as f64,
        worker_tail: last_end.saturating_sub(first_idle) as f64 / wall as f64,
    })
}

/// One task's span in flight (see [`IdleProbe::task_guard`]).
pub struct TaskSpan<'a> {
    probe: &'a IdleProbe,
    start: u64,
}

impl Drop for TaskSpan<'_> {
    fn drop(&mut self) {
        let end = self.probe.t0.elapsed().as_nanos() as u64;
        let worker = rayon::current_thread_index().unwrap_or(usize::MAX);
        self.probe.spans.lock().unwrap().push((self.start, end, worker));
    }
}

static SAMPLES: Mutex<Vec<IdleSample>> = Mutex::new(Vec::new());

/// Take every sample recorded so far (stands read them after a run).
pub fn take_idle_samples() -> Vec<IdleSample> {
    std::mem::take(&mut *SAMPLES.lock().unwrap())
}

/// About every two seconds, one log line per label: mean efficiency and tails since the last line.
fn log_summary(sample: &IdleSample) {
    // label -> (count, efficiency, first-done tail, worker tail, tasks)
    type Acc = Vec<(String, u32, f64, f64, f64, usize)>;
    static ACC: Mutex<Acc> = Mutex::new(Vec::new());
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut acc = ACC.lock().unwrap();
    match acc.iter_mut().find(|a| a.0 == sample.label) {
        Some(a) => {
            a.1 += 1;
            a.2 += sample.efficiency;
            a.3 += sample.first_done_tail;
            a.4 += sample.worker_tail;
            a.5 += sample.tasks;
        }
        None => acc.push((
            sample.label.clone(),
            1,
            sample.efficiency,
            sample.first_done_tail,
            sample.worker_tail,
            sample.tasks,
        )),
    }
    let mut last = LAST.lock().unwrap();
    if last.is_some_and(|t| t.elapsed().as_secs_f32() < 2.0) {
        return;
    }
    *last = Some(Instant::now());
    for a in acc.iter() {
        let n = a.1.max(1) as f64;
        log::info!(
            "IDLE PROBE {}: {} regions | efficiency {:.2} | first-done tail {:.2} | worker tail {:.2} | tasks {:.1}",
            a.0,
            a.1,
            a.2 / n,
            a.3 / n,
            a.4 / n,
            a.5 as f64 / n
        );
    }
    acc.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fold_reads_efficiency_and_both_tails_off_the_spans() {
        // Two workers over a 100 ns region: worker 0 runs 0..40 and 40..100, worker 1 runs 0..50
        // and then has nothing - idle for the last half.
        let s = fold("t".into(), &[(0, 40, 0), (40, 100, 0), (0, 50, 1)], 100, 2).unwrap();
        assert_eq!(s.busy_ns, 150);
        assert!((s.efficiency - 0.75).abs() < 1e-9);
        assert!((s.first_done_tail - 0.6).abs() < 1e-9, "40 -> 100");
        assert!((s.worker_tail - 0.5).abs() < 1e-9, "worker 1 out of work at 50");
        assert_eq!((s.tasks, s.workers_used, s.longest_task_ns), (3, 2, 60));
    }

    #[test]
    fn a_worker_that_ran_nothing_is_idle_from_the_start() {
        let s = fold("t".into(), &[(0, 80, 0), (0, 80, 1)], 80, 3).unwrap();
        assert!((s.worker_tail - 1.0).abs() < 1e-9);
        assert_eq!(s.workers_used, 2);
    }
}
