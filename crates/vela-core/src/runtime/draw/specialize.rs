//! Feedback belongs to the engine, never to the frozen program. Specialize
//! straight-line numeric ports after actual interpreter work, not cache hits.
//! A plan has no source offsets or pointers into a particular DrawKernel.
use super::*;
use cache::{Counters, Inputs};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    OnceLock,
};

const WARMUP: usize = 32;
use crate::runtime::numeric::map::{self, Batch, Builder, F64, LANES};

#[derive(Default)]
pub(super) struct Feedback {
    misses: AtomicUsize,
    plan: OnceLock<Option<Batch>>,
}

impl Feedback {
    pub(super) fn active(&self) -> bool {
        matches!(self.plan.get(), Some(Some(_)))
    }

    // A hot, unconditional port can publish a complete page without
    // extracting the same registers through a virtual row on every lane.
    pub(super) fn page(
        &self,
        port: &Port,
        inputs: &Inputs,
        scratch: &mut Scratch,
        counts: &mut Counters,
        material: crate::scene::columns::Material,
        origin: usize,
    ) -> Option<crate::scene::columns::Page> {
        let batch = self.plan.get()?.as_ref()?;
        let index = inputs[scratch.slot].scalar() as i64;
        // The first batch after warmup can straddle a page boundary.
        // Start this stripe at lane zero, retaining the prepared uniforms.
        if scratch.valid.contains(&index) {
            scratch.valid.end = index;
        }
        let (_, work) = scratch.run(batch, inputs, counts)?;
        if scratch.valid.end - index != LANES as i64 {
            return None;
        }
        let args =
            std::array::from_fn(|i| batch.outputs().get(i).map(|&r| scratch.columns.column(r)));
        let page = crate::scene::columns::Page::packed(port.shape, args, material, origin)?;
        counts.math_runs += LANES as u64;
        counts.math_ops += (work + (LANES - 1) * batch.work(false)) as u64;
        counts.packed_pages += 1;
        Some(page)
    }

    pub(super) fn try_run(
        &self,
        port: &Port,
        code: &[Inst],
        inputs: &Inputs,
        scratch: &mut Scratch,
        counters: &mut Counters,
    ) -> Option<Coordinates> {
        if self.plan.get().is_none() && self.misses.fetch_add(1, Ordering::Relaxed) < WARMUP {
            return None;
        }
        let plan = self
            .plan
            .get_or_init(|| {
                let plan = lower(port, code)?;
                counters.math_builds += 1;
                Some(plan)
            })
            .as_ref()?;
        let result = scratch.run(plan, inputs, counters);
        if let Some((args, work)) = result {
            counters.math_runs += 1;
            counters.math_ops += work as u64;
            Some(args)
        } else {
            counters.math_fallbacks += 1;
            None
        }
    }
}

// Lower only the selected port. The dependency graph keeps the original
// operands and source positions for scalar replay, including after edits.
fn lower(port: &Port, code: &[Inst]) -> Option<Batch> {
    fn visit(id: Reg, code: &[Inst], b: &mut Builder, slots: &mut Vec<Reg>) -> Option<F64> {
        if let Some(i) = slots.iter().position(|r| *r == id) {
            return Some(F64(i as u8));
        }
        let inst = &code[id];
        if inst.ty != Type::Scalar {
            return None;
        }
        let output = match inst.op {
            Op::Literal(Value::Scalar(n)) => b.constant(n)?,
            Op::Input(slot) => b.input(slot)?,
            // Never speculate into lazy branches.
            Op::Kernel(Kernel::Select) => return None,
            Op::Kernel(k) => match *inst.args {
                [x] => {
                    let x = visit(x, code, b, slots)?;
                    b.apply(k, &[x])?
                }
                [x, y] => {
                    let x = visit(x, code, b, slots)?;
                    let y = visit(y, code, b, slots)?;
                    b.apply(k, &[x, y])?
                }
                _ => return None,
            },
            _ => return None,
        };
        slots.push(id);
        Some(output)
    }
    let mut slots = Vec::new();
    let mut b = Builder::default();
    let outputs = port
        .args
        .iter()
        .map(|&r| visit(r, code, &mut b, &mut slots))
        .collect::<Option<Vec<_>>>()?;
    let tape = b.finish(128, outputs)?;
    (tape.instructions() >= 4)
        .then(|| Batch::new(tape, |slot| slot as usize >= INDEX).outputs_only())
}

pub(super) struct Scratch {
    columns: map::Scratch,
    slot: usize,
    end: i64,
    valid: std::ops::Range<i64>,
}
impl Scratch {
    pub(super) fn new(slot: usize, end: i64) -> Self {
        Self {
            columns: Default::default(),
            slot,
            end,
            valid: 0..0,
        }
    }
    fn run(
        &mut self,
        batch: &Batch,
        inputs: &Inputs,
        counters: &mut Counters,
    ) -> Option<(Coordinates, usize)> {
        let index = inputs[self.slot].scalar() as i64;
        let first = self.valid.is_empty();
        if first {
            batch.prepare(
                &mut self.columns,
                |s| Some(inputs[s as usize].scalar()),
                true,
            )?;
        }
        if !self.valid.contains(&index) {
            let end = (index + LANES as i64).min(self.end);
            let tier = batch.run(&mut self.columns, |slot| {
                if slot as usize == self.slot {
                    std::array::from_fn(|i| (index + i as i64).min(end - 1) as f64)
                } else {
                    [inputs[slot as usize].scalar(); LANES]
                }
            });
            counters.math_batches += 1;
            counters.native_batches += u64::from(tier == map::Tier::Native);
            let good = batch.finite_prefix(&self.columns);
            if good == 0 {
                return None;
            }
            self.valid = index..end.min(index + good as i64);
        }
        let lane = (index - self.valid.start) as usize;
        let mut args = [0.; 4];
        for (out, &reg) in args.iter_mut().zip(batch.outputs()) {
            *out = self.columns.column(reg)[lane];
        }
        Some((args, batch.work(first)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{tests::program, DrawCache};
    use crate::scene::{Bindings, CancelToken, Stats, Time};
    #[test]
    fn hot_maps_rebind_tail_and_report_hidden_intermediate_error() {
        let source = r#"vela! 0.9; params!(k:ℕ[0,5000]=5000);
        svg! "0 0 100 100" {
            for(let i=0;i<4115;i++){
                const a=i/17+time,b=i%23+2;
                circle! $(1/(1/(k-i))+b*Math.cos(a)) $(b*Math.sin(a)) 1;
            }
        }"#;
        let cache = DrawCache::default();
        let cold = DrawCache::new(0);
        let run = |source: &str, k: f64, cache: &DrawCache, stats: &mut Stats| {
            program(source).instantiate(
                &Bindings::from([("k".into(), k)]),
                Time(1, 4),
                cache,
                &CancelToken::default(),
                stats,
                None,
            )
        };
        let mut stats = Stats::default();
        for k in [5000., 4800.] {
            let scene = run(source, k, &cache, &mut stats).unwrap();
            let reference = run(source, k, &cold, &mut Stats::default()).unwrap();
            assert!(scene == reference);
        }
        assert!(stats.0["math_kernel_runs"] > 7000);
        #[cfg(all(
            any(target_arch = "x86_64", target_arch = "aarch64"),
            any(target_os = "linux", target_os = "macos"),
            target_pointer_width = "64",
            target_endian = "little"
        ))]
        assert!(stats.0["math_native_batches"] > 0);

        let moved = format!("// 🌲\n{source}");
        for k in [7., 2033., 4114.] {
            let err = run(&moved, k, &cache, &mut Stats::default()).unwrap_err();
            assert_eq!(
                err,
                run(&moved, k, &cold, &mut Stats::default()).unwrap_err()
            );
            assert_eq!(
                (err.code.as_str(), err.origin),
                ("E_NUMERIC", moved.find("/(k-i)").unwrap())
            );
        }
    }
}

#[cfg(test)]
#[path = "number_bench.rs"]
mod number_bench;
