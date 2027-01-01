//! Sample schedules reuse the scalar register engine.
use super::*;
impl Execution {
    fn wave_plan(&self, wave: &Value) -> Option<Plan> {
        let Value::Function(f) = wave else {
            return None;
        };
        let plan = lower::compile(f, 2, &self.verification)?;
        (plan.writes.is_empty() && self.stack.len() + plan.depth <= self.budget.limits.depth)
            .then_some(plan)
    }

    /// A sample index and local time are the only varying arguments of a
    /// waveform. Key exact scalar captures, including signed zero, and every
    /// inlined helper's source location. Array reads and state writes are not
    /// candidates for reuse, even if their present values happen to match.
    pub(crate) fn wave_key(&self, wave: &Value, frames: usize) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        if crate::cache::enabled(self) && !crate::cache::sampling(self) {
            return None;
        }
        let p = self.wave_plan(wave)?;
        let mut key = Sha256::new();
        key.update(frames.to_le_bytes());
        key.update(p.origins.len().to_le_bytes());
        for (file, at) in p.origins {
            key.update(file.to_le_bytes());
            key.update(at.to_le_bytes());
        }
        for op in p.ops {
            match op {
                Op::Num(n) => {
                    key.update([0]);
                    key.update(n.to_le_bytes());
                }
                Op::Read(owner, name, indices) if indices.is_empty() => {
                    let n = owner.upgrade()?.env.get(&name, 0).ok()?.as_num()?;
                    key.update([1]);
                    key.update(n.to_le_bytes());
                }
                Op::Read(..) => return None,
                Op::Math(f, _) => {
                    key.update([2]);
                    key.update(f.name().as_bytes());
                    key.update([0]);
                }
                Op::Noise(..) => key.update([3]),
                // Operators and register wiring are fixed by each definition.
                _ => {}
            }
        }
        Some(key.finalize().into())
    }
}

/// One register file per scalar callback per sound event. Unlike the general
/// closure cache this plan cannot outlive a change of the event's inputs.
pub struct SamplePlan {
    plan: Plan,
    accelerated: bool,
    storage: usize,
}

impl vela_stdlib::audio::schedule::Kernel<Execution> for SamplePlan {
    /// The caller must establish that *all* callbacks in the graph qualify
    /// before using any plan. A sibling with side effects could change a
    /// captured parameter between two samples.
    fn new(vm: &Execution, wave: &Value) -> Option<Box<Self>> {
        let mut plan = vm.wave_plan(wave)?;
        if plan.vector {
            return None;
        }
        for op in &mut plan.ops {
            match op {
                Op::Read(owner, name, indices) if indices.is_empty() => {
                    *op = Op::Num(owner.upgrade()?.env.get(name, 0).ok()?.as_num()?);
                }
                // These operations have sample-dependent guards.
                Op::Read(..) | Op::Noise(..) => return None,
                _ => {}
            }
        }
        // Keep the established logical charge for scalar registers on all
        // tiers. One bounded column scratchpad is local to the direct event.
        let count = plan.ops.len();
        plan.specialize(vm.options.numeric && !vm.options.steps && vm.budget.cancel.is_none());
        let extra = if matches!(plan.dispatch, loops::Dispatch::Warming(_)) {
            (256 - count) * size_of::<f64>()
        } else {
            0
        };
        Some(Box::new(Self {
            plan,
            accelerated: false,
            storage: 256 + 96 * count + extra,
        }))
    }

    // Platform-independent budget for the plan header, instructions,
    // operands and reusable binary64 registers.
    fn storage(&self) -> usize {
        self.storage
    }

    fn columns(
        &mut self,
        vm: &mut Execution,
        range: std::ops::Range<usize>,
        rate: f64,
        mut write: impl FnMut(usize, f64) -> crate::Result<()>,
    ) -> crate::Result<usize> {
        // The first index went through sample() for depth, costs and shape.
        // Graph siblings never use this route, even if a child has a tape.
        if range.len() < map::LANES {
            return Ok(0);
        }
        let Some((steps, _)) = self.plan.cost else {
            return Ok(0);
        };
        // Only a proven scalar tape with no hooks or cancellation reaches
        // this point. Stop before the first call that needs VM diagnostics.
        let left = vm.budget.limits.steps.saturating_sub(vm.budget.steps);
        let len = range.len().min(left / steps.max(1));
        if len == 0 {
            return Ok(0);
        }
        let Some(tape) = self.plan.tape.take() else {
            return Ok(0);
        };
        let program = map::Batch::new(*tape, |_| true).outputs_only();
        let mut scratch = map::Scratch::default();
        program
            .prepare(&mut scratch, |_| None, false)
            .expect("all waveform inputs vary");
        self.accelerated = true;
        let end = range.start + len;
        for index in (range.start..end).step_by(map::LANES) {
            let count = (end - index).min(map::LANES);
            // Only the admitted range is observable. Pad a partial vector with
            // its last valid input and never charge or deliver its other lanes.
            let tier = program.run(&mut scratch, |slot| {
                std::array::from_fn(|i| {
                    let n = (index + i.min(count - 1)) as f64;
                    if slot == 0 {
                        n / rate
                    } else {
                        n
                    }
                })
            });
            let stats = &mut vm.numeric_engine;
            stats.audio_batches += 1;
            stats.audio_native_batches += usize::from(tier == map::Tier::Native);
            stats.audio_native_fallbacks += usize::from(tier == map::Tier::Fallback);
            let values = &scratch.column(program.outputs()[0])[..count];
            // A failed consumer still paid for the failing callback, never
            // for the rest of the speculative lanes.
            let mut used = count;
            let result = values
                .iter()
                .enumerate()
                .try_for_each(|(i, &x)| write(index + i, x).inspect_err(|_| used = i + 1));
            vm.budget.steps += used * steps;
            vm.numeric_engine.calls += used;
            result?;
        }
        Ok(len)
    }

    fn accelerated(&self) -> bool {
        self.accelerated
    }

    fn sample(
        &mut self,
        vm: &mut Execution,
        wave: &Value,
        s: f64,
        n: usize,
        at: usize,
    ) -> crate::Result<Value> {
        let args = [Value::Num(s), Value::Num(n as f64)];
        let p = &mut self.plan;
        // The first call checks the interpreter's depth and resource limits
        // and pays for one full call frame. Its step cost includes the call.
        let Some((steps, bytes)) = p.cost else {
            let before = (vm.budget.steps, vm.budget.allocated);
            let value = vm.call(wave.clone(), args.into(), at)?;
            p.cost = Some((vm.budget.steps - before.0, vm.budget.allocated - before.1));
            return Ok(value);
        };
        if vm.options.numeric
            && !vm.options.steps
            && vm.budget.cancel.is_none()
            && steps <= vm.budget.limits.steps.saturating_sub(vm.budget.steps)
        {
            if p.evaluate(&args, vm.providers).is_some() {
                let value = p.values[p.out[0]];
                vm.budget.steps += steps;
                vm.numeric_engine.calls += 1;
                self.accelerated = true;
                return Ok(Value::Num(value));
            }
        }
        // Reference execution and exact step-boundary diagnostics use the
        // same logical workspace. Credit is capped by the measured frame,
        // applies only to this pure call and never crosses an event boundary.
        vm.budget.sample_scratch = bytes;
        let result = vm.call(wave.clone(), args.into(), at);
        vm.budget.sample_scratch = 0;
        result
    }
}
