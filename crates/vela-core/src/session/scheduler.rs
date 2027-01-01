//! Two stages share one bounded pool. Subscribers wait in the table, never in a
//! worker. A successful scene wakes only its requested observations.
use super::{
    memory_error,
    query::{scene_key, Frozen},
    revision::Key,
    Config, Product, Query, Resident, Response, Revision,
};
use crate::raster::{cell_bounds, RenderCache};
use crate::runtime::draw::DrawCache;
use crate::scene::{
    Bindings, CancelToken, Error, Frame, FrameSpec, Instance, Projection, Result, Stats, Time,
};
use indexmap::IndexMap;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    mem::size_of,
    sync::{Arc, Condvar, Mutex, OnceLock, Weak},
    thread::{self, JoinHandle},
    time::Instant,
};

pub(super) type Reply = Box<dyn FnOnce(Result<Response>) + Send>;
type Delivery = (Reply, CancelToken, Result<Response>);
// A partial scene can answer every crop in the same aligned cells. It must
// never satisfy an export, an unrelated viewport or the full-scene key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Stage {
    Plan,
    Full,
    Cells([u32; 2], [u32; 4]),
    Product(Query),
}
type Flight = (Key, u64, Stage);

struct Subscriber {
    input: Key,
    binding: Option<Key>,
    revision: Revision,
    query: Query,
    demand: Option<[u32; 4]>,
    cancel: CancelToken,
    stats: Stats,
    send: Reply,
}

impl Subscriber {
    fn finish(self, result: Result<Product>) -> Delivery {
        let revision = self.revision.id();
        let response = result.map(|product| Response {
            input_sha256: super::revision::hex(self.input),
            revision,
            product,
            stats: self.stats,
        });
        (self.send, self.cancel, response)
    }
}

enum Work {
    Instantiate(
        Revision,
        Bindings,
        crate::Inputs,
        Time,
        Option<FrameSpec>,
        bool,
    ),
    Observe(Arc<Frozen>, Query),
    Project(Frame, Query),
    Audio(Revision, Bindings, crate::Inputs, Time, Time),
}
#[derive(Clone)]
enum Output {
    Plan(Arc<Instance>, usize),
    Scene(Arc<Frozen>),
    Product(Product),
}
impl Output {
    fn weight(&self) -> usize {
        let bytes = match self {
            Self::Plan(_, bytes) => *bytes,
            Self::Scene(scene) => scene.bytes,
            Self::Product(p) => p.weight(),
        };
        bytes.saturating_add(size_of::<Flight>() + size_of::<Output>())
    }
}
struct Job {
    pending: Option<Work>,
    generation: u64,
    queued: Instant,
    reserve: usize,
    subscribers: Vec<Subscriber>,
}

#[derive(Default)]
struct State {
    frontend: VecDeque<Weak<crate::frontend::Lowering>>,
    jobs: HashMap<Flight, Job>,
    ready: VecDeque<Flight>,
    binding: HashSet<Key>,
    next: u64,
    active: usize,
    scratch: usize,
    queued_bytes: usize,
    // Distinct pending observations can pin the same immutable scene.
    queued: HashMap<usize, usize>,
    cache: IndexMap<Flight, (usize, Output)>,
    bytes: usize,
    stop: bool,
}

impl State {
    fn next_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
    fn cached(&mut self, key: &Flight) -> Option<Output> {
        let index = self.cache.get_index_of(key)?;
        let last = self.cache.len() - 1;
        self.cache.move_index(index, last);
        Some(self.cache[last].1.clone())
    }
    fn publish(&mut self, key: Flight, out: Output, size: usize, limit: usize) {
        if size > limit {
            return;
        }
        while self.bytes > limit - size {
            let (_, (weight, _)) = self.cache.shift_remove_index(0).unwrap();
            self.bytes -= weight;
        }
        self.bytes += size;
        self.cache.insert(key, (size, out));
    }
    // Give short observations a bounded head start. Once the oldest job
    // has aged, drain enough active work to admit it, even under continuous
    // arrivals of tiny previews that would fit in the remaining budget.
    fn next_ready(&self, room: usize) -> Option<usize> {
        // A different time or crop may need the same bound program. Keep
        // followers queued so other bindings can use the remaining workers.
        let mut eligible = self
            .ready
            .iter()
            .enumerate()
            .filter_map(|(i, key)| {
                let job = &self.jobs[key];
                if !matches!(key.2, Stage::Product(_))
                    && job.subscribers[0]
                        .binding
                        .is_some_and(|k| self.binding.contains(&k))
                {
                    return None;
                }
                Some((i, key, job))
            })
            .peekable();
        let &(first, _, oldest) = eligible.peek()?;
        if oldest.queued.elapsed().as_millis() >= 10 {
            return (oldest.reserve <= room).then_some(first);
        }
        eligible
            .take(32)
            .filter_map(|(i, key, job)| {
                let cost = job.reserve;
                (cost <= room).then_some(((!matches!(key.2, Stage::Product(_)), cost), i))
            })
            .min()
            .map(|(_, i)| i)
    }
    fn schedule(&mut self, key: Flight, work: Work, sub: Subscriber, reserve: usize) {
        let generation = self.next_id();
        self.ready.push_back(key.clone());
        let previous = self.jobs.insert(
            key,
            Job {
                pending: Some(work),
                generation,
                reserve,
                subscribers: vec![sub],
                queued: Instant::now(),
            },
        );
        debug_assert!(previous.is_none());
    }

    fn done(&mut self, sub: Subscriber, result: Result<Product>, finished: &mut Vec<Delivery>) {
        self.active -= 1;
        finished.push(sub.finish(result));
    }

    fn project(
        &mut self,
        id: (Key, u64),
        mut sub: Subscriber,
        frame: &Frame,
        config: &Config,
        finished: &mut Vec<Delivery>,
    ) {
        let key = (id.0, id.1, Stage::Product(sub.query.clone()));
        if let Some(job) = self.jobs.get_mut(&key) {
            sub.stats.add("product_joined", 1);
            job.subscribers.push(sub);
            return;
        }
        let reserve = sub.query.scratch_bytes(false);
        self.enqueue(
            key,
            Work::Project(frame.clone(), sub.query.clone()),
            sub,
            reserve,
            config,
            finished,
        );
    }

    fn enqueue(
        &mut self,
        key: Flight,
        work: Work,
        sub: Subscriber,
        reserve: usize,
        config: &Config,
        finished: &mut Vec<Delivery>,
    ) {
        let (pointer, bytes) = work.lease().unwrap();
        let cost = if self.queued.contains_key(&pointer) {
            0
        } else {
            bytes
        };
        if reserve > config.scratch_bytes || cost > config.scratch_bytes - self.queued_bytes {
            self.done(
                sub,
                Err(memory_error(
                    "Scene, layers or pending observations exceed worker budget",
                )),
                finished,
            );
            return;
        }
        self.queued_bytes += cost;
        *self.queued.entry(pointer).or_default() += 1;
        self.schedule(key, work, sub, reserve);
    }

    /// Both cold admissions and continuations enter here under the same lock
    /// that publishes results. There is no lookup-to-registration race.
    fn route(
        &mut self,
        id: (Key, u64),
        mut sub: Subscriber,
        bindings: Option<(&Bindings, &crate::Inputs)>,
        scene: Option<&Arc<Frozen>>,
        config: &Config,
        finished: &mut Vec<Delivery>,
    ) {
        if sub.cancel.flagged() {
            self.done(
                sub,
                Err(Error::new("E_CANCELLED", "Request cancelled", 0)),
                finished,
            );
            return;
        }
        let product_key = (id.0, id.1, Stage::Product(sub.query.clone()));
        if let Some(Output::Product(product)) = self.cached(&product_key) {
            sub.stats.add("product_hits", 1);
            self.done(sub, Ok(product), finished);
            return;
        }
        if let Some(job) = self.jobs.get_mut(&product_key) {
            sub.stats.add("product_joined", 1);
            job.subscribers.push(sub);
            return;
        }
        if let Query::Wav { at, duration } = sub.query {
            let (b, inputs) = bindings.unwrap();
            let work = Work::Audio(
                sub.revision.clone(),
                b.clone(),
                inputs.clone(),
                at,
                duration,
            );
            let reserve = sub.query.audio_bytes(config.options.sample_rate);
            self.schedule(product_key, work, sub, reserve);
            return;
        }
        let (product_key, query) = match &sub.query {
            Query::Png(spec) | Query::Verify { spec, .. } => {
                let pixels = Query::Frame(spec.clone());
                let key = (id.0, id.1, Stage::Product(pixels.clone()));
                if let Some(Output::Product(Product::Frame(frame))) = self.cached(&key) {
                    sub.stats.add("pixel_hits", 1);
                    self.project(id, sub, &frame, config, finished);
                    return;
                }
                if let Some(job) = self.jobs.get_mut(&key) {
                    sub.stats.add("pixel_joined", 1);
                    job.subscribers.push(sub);
                    return;
                }
                (key, pixels)
            }
            _ => (product_key, sub.query.clone()),
        };
        let full = (id.0, id.1, Stage::Full);
        let demand = sub
            .demand
            .and_then(|cells| sub.query.spec().map(|s| Stage::Cells(s.viewport_px, cells)));
        let build_key = (id.0, id.1, demand.unwrap_or(Stage::Full));
        let scene = match scene {
            Some(scene) => scene.clone(),
            None => match self.cached(&build_key).or_else(|| {
                if sub.demand.is_some() {
                    self.cached(&full)
                } else {
                    None
                }
            }) {
                Some(Output::Scene(scene)) => {
                    sub.stats.add("scene_hits", 1);
                    scene
                }
                _ => {
                    if let Some(job) = self.jobs.get_mut(&build_key) {
                        sub.stats.add("scene_joined", 1);
                        job.subscribers.push(sub);
                    } else {
                        let work = Work::Instantiate(
                            sub.revision.clone(),
                            bindings.unwrap().0.clone(),
                            bindings.unwrap().1.clone(),
                            sub.query.at(),
                            sub.demand.and_then(|_| sub.query.spec().cloned()),
                            matches!(sub.query, Query::Svg(_)),
                        );
                        self.schedule(build_key, work, sub, 0);
                    }
                    return;
                }
            },
        };
        let reserve = scene.reservation(&query, config.reference);
        self.enqueue(
            product_key,
            Work::Observe(scene, query),
            sub,
            reserve,
            config,
            finished,
        );
    }
}

impl Work {
    fn lease(&self) -> Option<(usize, usize)> {
        match self {
            Self::Observe(scene, _) => Some((Arc::as_ptr(scene) as usize, scene.queued_bytes())),
            Self::Project(frame, _) => Some((frame.pixels.as_ptr() as usize, frame.pixels.len())),
            _ => None,
        }
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    config: Config,
    ports: DrawCache,
    audio: Option<crate::audio::AudioBlocks>,
    retained: Option<crate::scene::lower::Ports>,
    tiles: RenderCache,
}

fn dispatch(finished: Vec<Delivery>) {
    for (send, cancel, response) in finished {
        // A host may consult Engine::resident while polling. Delivery always
        // happens after releasing the scheduler lock.
        let check = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cancel.check()))
            .unwrap_or_else(|_| Err(Error::new("E_WORKER", "Cancellation callback panicked", 0)));
        send(check.and(response));
    }
}

// The first observation binds at its own time. Only successful programs
// can be reused across times. Always wake followers on errors or unwinding.
struct Binding<'a> {
    shared: &'a Shared,
    key: Key,
}
impl Drop for Binding<'_> {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().binding.remove(&self.key);
        self.shared.changed.notify_all();
    }
}
impl Shared {
    /// A late subscriber may join a running job until the last cancellation is
    /// observed. Thereafter it gets a fresh generation, never a cancelled one.
    fn abandoned(&self, key: &Flight, generation: u64) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(job) = state
            .jobs
            .get(key)
            .filter(|job| job.generation == generation)
        else {
            return true;
        };
        if job.subscribers.iter().any(|s| !s.cancel.flagged()) {
            let tokens = job
                .subscribers
                .iter()
                .filter(|s| !s.cancel.flagged())
                .map(|s| s.cancel.clone())
                .collect::<Vec<_>>();
            drop(state);
            if tokens.iter().any(|t| !t.is_cancelled()) {
                return false;
            }
            state = self.state.lock().unwrap();
            let Some(job) = state
                .jobs
                .get(key)
                .filter(|job| job.generation == generation)
            else {
                return true;
            };
            if job.subscribers.iter().any(|s| !s.cancel.flagged()) {
                return false;
            }
        }
        let job = state.jobs.remove(key).unwrap();
        let mut finished = Vec::new();
        for sub in job.subscribers {
            state.done(
                sub,
                Err(Error::new("E_CANCELLED", "Request cancelled", 0)),
                &mut finished,
            );
        }
        drop(state);
        dispatch(finished);
        true
    }

    fn execute(
        &self,
        work: Work,
        plan: Option<Arc<Instance>>,
        permit: Option<Binding<'_>>,
        cancel: &CancelToken,
        stats: &mut Stats,
    ) -> Result<Output> {
        cancel.check()?;
        let start = Instant::now();
        let output = match work {
            Work::Instantiate(rev, bindings, inputs, at, view, vector_export) => {
                stats.add("scene_producers", 1);
                let executable = rev.executable();
                if view.is_some() {
                    stats.add("region_producers", 1);
                }
                let plan = if let Some(plan) = plan {
                    stats.add("binding_hits", 1);
                    plan
                } else {
                    let (plan, bytes) = executable.bind(
                        &bindings,
                        inputs,
                        at,
                        cancel,
                        self.retained.clone(),
                        vector_export,
                        stats,
                    )?;
                    stats.add("visual_programs", 1);
                    if let Some(permit) = permit {
                        let out = Output::Plan(plan.clone(), bytes);
                        let weight = out.weight();
                        self.state.lock().unwrap().publish(
                            (permit.key, 0, Stage::Plan),
                            out,
                            weight,
                            self.config.cache_bytes,
                        );
                    }
                    plan
                };
                let view = view.and_then(|s| s.roi_px.map(|roi| (Some(s.viewport_px), roi)));
                let projection = if vector_export {
                    plan.project_svg(at, &self.ports, cancel, stats)?
                } else {
                    Projection::Full(plan.at(at, &self.ports, cancel, stats, view)?)
                };
                let (scene, svg) = match projection {
                    Projection::Full(pose) => {
                        pose.scene.validate()?;
                        (pose.scene, pose.svg)
                    }
                    // The checked fields cannot change the storage layout.
                    // Charge the original scene, but only publish current bytes.
                    Projection::Snapshot(svg) => {
                        (plan.template.as_ref().unwrap().scene.clone(), Some(svg))
                    }
                };
                stats.add("instantiate_us", start.elapsed().as_micros() as u64);
                let mut frozen = Frozen::new(
                    scene,
                    if view.is_none() && self.config.reuse {
                        self.config.cache_bytes
                    } else {
                        0
                    },
                );
                if let Some(bytes) = svg {
                    frozen.set_svg(bytes);
                }
                Output::Scene(Arc::new(frozen))
            }
            Work::Audio(rev, b, inputs, at, duration) => {
                stats.add("product_producers", 1);
                let bytes = rev.executable().wav(
                    &b,
                    inputs,
                    (at, duration),
                    self.audio.clone(),
                    cancel,
                    stats,
                )?;
                stats.add("audio_us", start.elapsed().as_micros() as u64);
                Output::Product(Product::Wav(bytes))
            }
            Work::Project(frame, query) => {
                stats.add("product_producers", 1);
                let product = query.project(&frame, cancel)?;
                stats.add("projection_us", start.elapsed().as_micros() as u64);
                Output::Product(product)
            }
            Work::Observe(scene, query) => {
                if matches!(query, Query::Frame(_)) {
                    stats.add("pixel_producers", 1);
                }
                stats.add("product_producers", 1);
                let cache = (!self.config.reference).then_some(&self.tiles);
                let product = query.observe(&scene, cache, cancel, stats)?;
                stats.add("observe_us", start.elapsed().as_micros() as u64);
                Output::Product(product)
            }
        };
        cancel.check()?;
        Ok(output)
    }

    fn run(self: Arc<Self>) {
        'worker: loop {
            let mut stats = Stats::default();
            let ((key, generation, work, reserve, first), plan, permit) = {
                let mut state = self.state.lock().unwrap();
                loop {
                    if state.stop && state.jobs.is_empty() {
                        return;
                    }
                    let room = self.config.scratch_bytes - state.scratch;
                    if let Some(index) = state.next_ready(room) {
                        let key = state.ready.remove(index).unwrap();
                        let job = state.jobs.get_mut(&key).unwrap();
                        let work = job.pending.take().unwrap();
                        stats.add("queue_us", job.queued.elapsed().as_micros() as u64);
                        let binding = job.subscribers[0].binding;
                        let next = (
                            key,
                            job.generation,
                            work,
                            job.reserve,
                            job.subscribers[0].cancel.clone(),
                        );
                        if let Some((pointer, bytes)) = next.2.lease() {
                            let count = state.queued.get_mut(&pointer).unwrap();
                            *count -= 1;
                            if *count == 0 {
                                state.queued.remove(&pointer);
                                state.queued_bytes -= bytes;
                            }
                        }
                        state.scratch += next.3;
                        if let Some(key) =
                            binding.filter(|_| matches!(next.2, Work::Instantiate(..)))
                        {
                            if let Some(Output::Plan(plan, _)) =
                                state.cached(&(key, 0, Stage::Plan))
                            {
                                break (next, Some(plan), None);
                            }
                            state.binding.insert(key);
                            break (next, None, Some(Binding { shared: &self, key }));
                        }
                        break (next, None, None);
                    }
                    if let Some(job) = state.frontend.pop_front() {
                        drop(state);
                        if let Some(job) = job.upgrade() {
                            let _ = job.run();
                        }
                        continue 'worker;
                    }
                    state = self.changed.wait(state).unwrap();
                }
            };
            let shared = self.clone();
            let lookup = key.clone();
            let token = CancelToken::new(move || {
                first.is_cancelled() && shared.abandoned(&lookup, generation)
            });
            // The persistent raster front owns the last column frame. A
            // second LRU lease here would force a full copy on every update,
            // even after the caller dropped its only snapshot. Concurrent
            // subscribers still share the single in-flight product.
            let front = matches!(&work, Work::Observe(s, Query::Frame(spec))
                if s.streamed() && spec.roi_px.is_none());
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.execute(work, plan, permit, &token, &mut stats)
            }))
            .unwrap_or_else(|_| Err(Error::new("E_WORKER", "Scene worker panicked", 0)));
            let bytes = if self.config.reuse {
                outcome.as_ref().map_or(0, Output::weight)
            } else {
                0
            };

            let mut finished = Vec::new();
            {
                let mut state = self.state.lock().unwrap();
                state.scratch -= reserve;
                if state
                    .jobs
                    .get(&key)
                    .is_some_and(|job| job.generation == generation)
                {
                    let mut job = state.jobs.remove(&key).unwrap();
                    // Only one subscriber owns this stage's work counters.
                    let live = job.subscribers.iter_mut().find(|s| !s.cancel.flagged());
                    if let Some(producer) = live {
                        for (name, n) in stats.0 {
                            producer.stats.add(&name, n);
                        }
                        if self.config.reuse && !front {
                            if let Ok(output) = &outcome {
                                state.publish(
                                    key.clone(),
                                    output.clone(),
                                    bytes,
                                    self.config.cache_bytes,
                                );
                            }
                        }
                    }
                    for sub in job.subscribers {
                        match &outcome {
                            Ok(Output::Plan(..)) => unreachable!(),
                            Ok(Output::Scene(s)) => state.route(
                                (key.0, key.1),
                                sub,
                                None,
                                Some(s),
                                &self.config,
                                &mut finished,
                            ),
                            Ok(Output::Product(Product::Frame(frame)))
                                if !matches!(sub.query, Query::Frame(_)) =>
                            {
                                if sub.cancel.flagged() {
                                    state.done(
                                        sub,
                                        Err(Error::new("E_CANCELLED", "Request cancelled", 0)),
                                        &mut finished,
                                    );
                                } else {
                                    state.project(
                                        (key.0, key.1),
                                        sub,
                                        frame,
                                        &self.config,
                                        &mut finished,
                                    )
                                }
                            }
                            Ok(Output::Product(product)) => {
                                state.done(sub, Ok(product.clone()), &mut finished)
                            }
                            Err(err) => state.done(sub, Err(err.clone()), &mut finished),
                        }
                    }
                }
            }
            self.changed.notify_all();
            dispatch(finished);
        }
    }
}

pub(crate) struct Pool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}
impl Pool {
    pub(crate) fn new(mut config: Config) -> Self {
        config.workers = config.workers.clamp(1, super::MAX_WORKERS);
        let mut pool = Self::empty(config);
        pool.grow(pool.config().workers)
            .expect("Cannot start scene workers");
        pool
    }
    fn empty(mut config: Config) -> Self {
        config.reuse &= !config.reference;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            audio: config.reuse.then(crate::audio::AudioBlocks::default),
            ports: DrawCache::new(if config.reuse { config.port_entries } else { 0 }),
            retained: (config.reuse && config.port_entries > 0)
                .then(|| crate::scene::lower::Ports::new(config.port_entries)),
            tiles: RenderCache::new(if config.reuse { config.tile_bytes } else { 0 }),
            config,
        });
        Self {
            shared,
            workers: vec![],
        }
    }
    fn grow(&mut self, workers: usize) -> std::io::Result<()> {
        for i in self.workers.len()..workers {
            let shared = self.shared.clone();
            self.workers.push(
                thread::Builder::new()
                    .name(format!("vela-worker-{i}"))
                    .stack_size(8 << 20)
                    .spawn(move || shared.run())?,
            );
        }
        Ok(())
    }
    /// Open/revise borrows idle observation workers. Independent one-shot
    /// callers share a lazy pool, growing only when more slots are requested.
    /// Jobs can always be claimed inline, including on thread creation failure.
    pub(crate) fn schedule(
        pool: &Weak<Self>,
        helpers: usize,
        job: &Arc<crate::frontend::Lowering>,
    ) {
        static STANDALONE: OnceLock<Mutex<Pool>> = OnceLock::new();
        let enqueue = |pool: &Pool| {
            let mut state = pool.shared.state.lock().unwrap();
            if state.frontend.len() < pool.workers.len() {
                state.frontend.push_back(Arc::downgrade(job));
                pool.shared.changed.notify_one();
            }
        };
        if let Some(pool) = pool.upgrade() {
            enqueue(&pool);
        } else {
            let mut pool = STANDALONE
                .get_or_init(|| {
                    Mutex::new(Self::empty(Config {
                        reuse: false,
                        ..Default::default()
                    }))
                })
                .lock()
                .unwrap();
            let _ = pool.grow(helpers);
            enqueue(&pool);
        }
    }
    pub fn config(&self) -> &Config {
        &self.shared.config
    }
    pub fn resident(&self) -> Resident {
        let state = self.shared.state.lock().unwrap();
        Resident {
            cache_bytes: state.bytes,
            tile_bytes: self.shared.tiles.bytes(),
            requests: state.active,
            jobs: state.jobs.len(),
            scratch_bytes: state.scratch,
            queued_scene_bytes: state.queued_bytes,
            ..Default::default()
        }
    }

    pub fn submit(
        &self,
        rev: &Revision,
        bindings: &Bindings,
        query: Query,
        inputs: crate::Inputs,
        cancel: CancelToken,
        send: Reply,
    ) -> Result<()> {
        let config = self.config();
        let merged;
        let bindings = if config.options.params.is_empty() {
            bindings
        } else {
            merged = config
                .options
                .params
                .iter()
                .chain(bindings)
                .map(|(k, v)| (k.clone(), *v))
                .collect::<Bindings>();
            &merged
        };
        let at = if matches!(query, Query::Wav { .. }) || rev.executable().uses_time() {
            query.at().normalized()?
        } else {
            Time::default()
        };
        let query = query.with_time(at);
        if query.audio_bytes(config.options.sample_rate) > config.scratch_bytes {
            return Err(memory_error("Audio window exceeds worker buffer budget"));
        }
        if query.scratch_bytes(config.reference) > config.scratch_bytes {
            return Err(memory_error("Frame exceeds worker buffer budget"));
        }
        // Evidence includes the entire frozen project. Pure work may share a
        // narrower key across edits to files that the entry never reads.
        let inputs = rev.executable().observation(inputs, query.spec());
        let fields = match &query {
            Query::Wav { duration, .. } => {
                serde_json::to_vec(&("wav", duration, config.options.sample_rate, &inputs))
            }
            _ => serde_json::to_vec(&inputs),
        }
        .map_err(|_| Error::new("E_INPUT", "Invalid observation", 0))?;
        if fields.len() > config.source_bytes.max(1024).min(8 << 20) {
            return Err(memory_error("Observation exceeds the input budget"));
        }
        let input = scene_key(rev.key(), bindings, at, &fields);
        let digest = if rev.work_key() == rev.key() {
            input
        } else {
            scene_key(rev.work_key(), bindings, at, &fields)
        };
        // An editable vector projection carries authored resources. Its
        // demand belongs to the work key, never to the evidence digest.
        let vector = matches!(query, Query::Svg(_));
        let export_key = |mut key: Key| {
            if vector {
                use sha2::{Digest, Sha256};
                let mut h = Sha256::new();
                h.update(b"VELA/svg/1");
                h.update(key);
                key = h.finalize().into();
            }
            key
        };
        let digest = export_key(digest);
        let binding = (config.reuse && config.cache_bytes > 0).then(|| {
            if at == Time::default() {
                digest
            } else {
                export_key(scene_key(
                    rev.work_key(),
                    bindings,
                    Time::default(),
                    &fields,
                ))
            }
        });
        let demand = if let Some(spec) = query.spec().filter(|_| config.reuse) {
            spec.roi_px.map(cell_bounds).filter(|[l, t, r, b]| {
                let [w, h] = spec.viewport_px;
                (*l > 0 || *t > 0 || *r < w || *b < h) && rev.executable().may_prune(bindings)
            })
        } else {
            None
        };
        let mut finished = Vec::new();
        {
            let mut state = self.shared.state.lock().unwrap();
            if state.active >= config.max_requests {
                return Err(Error::new(
                    "E_QUEUE_FULL",
                    "Too many pending evaluations",
                    0,
                ));
            }
            state.active += 1;
            let nonce = if config.reuse { 0 } else { state.next_id() };
            let sub = Subscriber {
                input,
                binding,
                demand,
                revision: rev.clone(),
                query,
                cancel,
                stats: Stats::default(),
                send,
            };
            state.route(
                (digest, nonce),
                sub,
                Some((bindings, &inputs)),
                None,
                config,
                &mut finished,
            );
        }
        self.shared.changed.notify_one();
        dispatch(finished);
        Ok(())
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().stop = true;
        self.shared.changed.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Engine, Files};

    #[test]
    fn linker_can_claim_work_without_a_free_worker() {
        let pool = Arc::new(Pool::empty(Config::default()));
        let mut cache = crate::frontend::SourceCache::default();
        cache.pool = Arc::downgrade(&pool);
        let src = crate::Source::new("lib.vela".into(), "vela! 0.9; export const x=1;".into());
        let job = cache.schedule(src, 1);
        assert!(pool.shared.state.lock().unwrap().frontend.is_empty());
        let program = job.join(&mut cache, &mut Stats::default()).unwrap();
        assert_eq!(program.exports, ["x"]);
    }

    #[test]
    fn frame_png_and_verification_share_one_pixel_job() {
        let engine = Engine::new(Config {
            workers: 1,
            ..Config::default()
        });
        let source = r#"vela! 0.9; svg! "0 0 16 16" {rect! 0 0 16 16 fill=red;}"#;
        let rev = engine
            .open("a.vela", Files::from([("a.vela".into(), source.into())]))
            .unwrap();
        let spec = FrameSpec {
            at: Time::default(),
            viewport_px: [16, 16],
            roi_px: Some([2, 2, 8, 8]),
        };
        let run = |q| {
            engine
                .evaluate(&rev, &Bindings::new(), q, &CancelToken::default())
                .unwrap()
        };
        let png = run(Query::Png(spec.clone()));
        assert!(matches!(png.product,Product::Png(ref data) if data.starts_with(b"\x89PNG")));
        assert_eq!(png.stats.0["pixel_producers"], 1);
        let frame = run(Query::Frame(spec.clone()));
        assert!(matches!(frame.product, Product::Frame(_)));
        assert_eq!(frame.stats.0["product_hits"], 1);
        let ok = run(Query::Verify {
            spec,
            rgba: [255, 0, 0, 255],
        });
        assert!(matches!(ok.product, Product::Verified(None)));
        assert_eq!(ok.stats.0["pixel_hits"], 1);
        assert!(!ok.stats.0.contains_key("pixel_producers"));
    }

    #[test]
    fn inspect_does_not_replace_an_available_pixel_surface() {
        let engine = Engine::default();
        let source = r#"vela! 0.9; svg! "0 0 512 64" {
            for(let i=0;i<512;i++){rect! $(8*(i%64)) $(8*Math.floor(i/64)) 6 6;}
        }"#;
        let rev = engine
            .open("a.vela", Files::from([("a.vela".into(), source.into())]))
            .unwrap();
        let spec = |roi_px| FrameSpec {
            viewport_px: [512, 64],
            roi_px,
            at: Time::default(),
        };
        let run = |q| {
            engine
                .evaluate(&rev, &Bindings::new(), q, &CancelToken::default())
                .unwrap()
        };
        let all = run(Query::Frame(spec(None)));
        let inspect = run(Query::Inspect(spec(Some([8, 8, 8, 8]))));
        assert_eq!(inspect.stats.0["spatial_index_builds"], 1);
        let crop = run(Query::Frame(spec(Some([9, 8, 5, 1]))));
        assert_eq!(crop.stats.0["computed_pixels"], 0);
        let (Product::Frame(all), Product::Frame(crop)) = (all.product, crop.product) else {
            panic!()
        };
        let start = (512 * 8 + 9) * 4;
        assert_eq!(crop.pixels.as_ref(), &all.pixels[start..start + 20]);
    }
}
