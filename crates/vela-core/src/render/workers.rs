//! Bounded parallel sampling. Commit completed frames in clock order, replaying
//! any inconclusive work against the exact budget on the submitting thread.
use super::frames::{OvalCache, Workspace};
use super::*;
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

pub(super) struct FramePool {
    width: usize,
    threads: OnceLock<Option<ThreadPool>>,
}

impl FramePool {
    pub fn new(width: usize) -> Res<Self> {
        if !(1..=64).contains(&width) {
            return Err(Failure::internal(0, "invalid worker count"));
        }
        Ok(Self {
            width,
            threads: OnceLock::new(),
        })
    }
}

struct Completed {
    frame: Frame,
    steps: Count,
    allocated: Count,
}

struct Batch<'a> {
    scene: &'a Scene,
    start: usize,
    count: usize,
    limits: Limits,
    ovals: &'a OvalCache,
}

impl Batch<'_> {
    fn run(
        &self,
        threads: &ThreadPool,
        workers: &mut [Workspace],
        budget: &mut Budget,
    ) -> Res<Vec<Option<Completed>>> {
        budget.check_cancelled(self.scene.at)?;
        let mut frames: Vec<_> = (0..self.count).map(|_| None).collect();
        let next = &AtomicUsize::new(0);
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        // The scope drains every job before releasing any borrowed inputs.
        // Only the submitting thread polls the cancellation callback.
        threads.in_place_scope(|scope| {
            for work in workers {
                let sender = sender.clone();
                let stop = Arc::clone(&stop);
                scope.spawn(move |_| {
                    while !stop.load(Relaxed) {
                        let j = next.fetch_add(1, Relaxed);
                        if j >= self.count {
                            break;
                        }
                        let cancel = Arc::clone(&stop);
                        let mut local =
                            Budget::new(self.limits, 0, 0, move || cancel.load(Relaxed));
                        if let Ok(frame) =
                            work.render(self.scene, self.start + j, &mut local, Some(self.ovals))
                        {
                            let done = Completed {
                                frame,
                                steps: local.steps,
                                allocated: local.allocated,
                            };
                            if sender.send((j, done)).is_err() {
                                break;
                            }
                        }
                    }
                });
            }
            drop(sender);
            let interval = Duration::from_millis(20);
            let mut deadline = Instant::now() + interval;
            loop {
                match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok((j, done)) => frames[j] = Some(done),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if Instant::now() >= deadline {
                    if let Err(err) = budget.check_cancelled(self.scene.at) {
                        stop.store(true, Relaxed);
                        return Err(err);
                    }
                    deadline = Instant::now() + interval;
                }
            }
            Ok(frames)
        })
    }
}

fn render_tail(
    scene: &Scene,
    budget: &mut Budget,
    threads: &ThreadPool,
    first: &mut Workspace,
    result: &mut Rendered,
    end: usize,
) -> Res<()> {
    let width = threads.current_num_threads();
    let mut workers: Vec<_> = (0..width).map(|_| first.worker()).collect();
    while result.frames.len() < end {
        let start = result.frames.len();
        let count = (end - start).min(width * 4);
        let limits = Limits {
            steps: (budget.limits.steps - budget.steps) / count,
            allocation: (budget.limits.allocation - budget.allocated) / count,
            string: budget.limits.string,
        };
        let batch = Batch {
            scene,
            start,
            count,
            limits,
            ovals: &first.ovals,
        };
        let frames = batch.run(threads, &mut workers, budget)?;
        for (j, done) in frames.into_iter().enumerate() {
            budget.frame = start + j;
            // A cache miss, failure, or unusually costly frame may require a
            // serial retry. A retry can also consume a later frame's share.
            let frame = match done {
                Some(c)
                    if c.steps <= budget.limits.steps - budget.steps
                        && c.allocated <= budget.limits.allocation - budget.allocated =>
                {
                    budget.steps += c.steps;
                    budget.allocated += c.allocated;
                    result.parallel_frames += 1;
                    c.frame
                }
                _ => first.render(scene, start + j, budget, None)?,
            };
            result.frames.push(frame);
        }
    }
    Ok(())
}

pub(super) fn render(
    scene: &Scene,
    budget: &mut Budget,
    pool: Option<&FramePool>,
) -> Res<Rendered> {
    let mut first = Workspace::prepare(scene, budget)?;
    let n = scene
        .orbit
        .as_ref()
        .map_or(0, |clock| clock.rotations.len());
    let closed = n != 0
        && !scene.dynamic
        && scene
            .orbit
            .as_ref()
            .is_some_and(|track| track.angle % 360. == 0.);
    let end = n + 1 - usize::from(closed);
    let mut result = Rendered {
        parallel_frames: 0,
        frames: Vec::with_capacity(end),
        frame_refs: (0..end).collect(),
    };
    if closed {
        result.frame_refs.push(0);
    }

    // Warm caches once and use actual work to avoid parallelizing tiny scenes.
    let steps = budget.steps;
    result.frames.push(first.render(scene, 0, budget, None)?);
    let threads = pool
        .filter(|pool| pool.width > 1 && end >= 3 && budget.steps - steps >= 32000 / (end - 1))
        .and_then(|pool| {
            pool.threads
                .get_or_init(|| {
                    ThreadPoolBuilder::new()
                        .num_threads(pool.width)
                        .build()
                        .ok()
                })
                .as_ref()
        });
    if let Some(threads) = threads {
        render_tail(scene, budget, threads, &mut first, &mut result, end)?;
    } else {
        for i in 1..end {
            result.frames.push(first.render(scene, i, budget, None)?);
        }
    }
    budget.frame = n;
    Ok(result)
}
/// Charge completed and partial frame work to the same VM that captured the scene.
pub(super) fn sample(
    vm: &mut crate::Vm,
    scene: &Scene,
    pool: &FramePool,
) -> crate::Result<Rendered> {
    let limits = Limits {
        steps: vm.limits.steps,
        allocation: vm.limits.allocation,
        string: vm.limits.string,
    };
    let pool = (vm.cancel.is_none() && vm.on_event.is_none()).then_some(pool);
    let mut callback_error = None;
    let mut budget = Budget::new(limits, vm.steps, vm.allocated, || {
        let Some(cancel) = &mut vm.cancel else {
            return false;
        };
        match cancel() {
            Ok(stop) => stop,
            Err(error) => {
                callback_error = Some(error);
                true
            }
        }
    });
    let result = render(scene, &mut budget, pool);
    vm.render_stats.steps += budget.steps - vm.steps;
    vm.render_stats.allocated += budget.allocated - vm.allocated;
    if let Ok(batch) = &result {
        vm.render_stats.parallel_frames += batch.parallel_frames;
    }
    vm.steps = budget.steps;
    vm.allocated = budget.allocated;
    let frame = budget.frame;
    drop(budget);
    if let Some(error) = callback_error {
        return Err(error);
    }
    result.map_err(|err| {
        let mut error = match err.metric {
            Some((name, used)) => vm.exceeded(err.at, name, used),
            None => err.into(),
        };
        error.frame = Some(frame);
        error
    })
}
