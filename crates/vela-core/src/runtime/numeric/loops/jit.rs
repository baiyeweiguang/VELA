//! Bind generated code to the exact register file and trip count checked at
//! admission. Only this owner can advance it. The caller charges every batch.
use super::{Instruction, LoopPlan};

#[cfg(all(
    any(target_arch = "x86_64", target_arch = "aarch64"),
    any(target_os = "linux", target_os = "macos"),
    target_pointer_width = "64",
    target_endian = "little"
))]
mod native;

#[cfg(not(all(
    any(target_arch = "x86_64", target_arch = "aarch64"),
    any(target_os = "linux", target_os = "macos"),
    target_pointer_width = "64",
    target_endian = "little"
)))]
mod native {
    #[derive(Clone)]
    pub(super) enum Kernel {}
    pub(super) enum Map {}
    impl Map {
        pub(super) fn bind(_: &std::sync::Arc<[super::Operation]>, _: &Site) -> Option<Map> {
            None
        }
        pub(super) fn matches(&self, _: &std::sync::Arc<[super::Operation]>) -> bool {
            match *self {}
        }
        pub(super) fn run(&self, _: &mut super::Frame) {
            match *self {}
        }
    }
    #[derive(Debug, Default)]
    pub(in crate::runtime::numeric::loops) struct Site;
    pub(super) fn bind(
        _: &[super::Instruction],
        _: &[f64; 256],
        _: usize,
        _: Option<&Site>,
    ) -> Option<Kernel> {
        None
    }
    impl Kernel {
        pub(super) fn prepare(&self) {
            match *self {}
        }
        pub(super) unsafe fn run(&self, _: &mut [f64; 256], _: u32) {
            match *self {}
        }
    }
    pub(super) fn function(_: &[super::Instruction]) -> Option<Kernel> {
        None
    }
}

pub(super) use native::Site;
pub(super) struct Body<'a> {
    plan: &'a mut LoopPlan,
    remaining: usize,
    kernel: Option<native::Kernel>,
    // One instruction-pipeline synchronization per binding on AArch64.
    _local: std::marker::PhantomData<*const ()>,
}

impl<'a> Body<'a> {
    pub(super) fn bind(plan: &'a mut LoopPlan, replay: bool) -> Self {
        Self::at(plan, replay, None)
    }
    pub(super) fn at(plan: &'a mut LoopPlan, replay: bool, site: Option<&Site>) -> Self {
        let remaining = plan.count - 1;
        let kernel = if replay && plan.stride == 1. {
            native::bind(&plan.code, &plan.values, remaining, site)
        } else {
            None
        };
        Self {
            plan,
            remaining,
            kernel,
            _local: std::marker::PhantomData,
        }
    }

    pub(super) fn native(&self) -> bool {
        self.kernel.is_some()
    }

    pub(super) fn plan(&self) -> &LoopPlan {
        self.plan
    }

    pub(super) fn run(&mut self, n: usize) {
        assert!(n <= self.remaining);
        self.remaining -= n;
        if let Some(kernel) = &self.kernel {
            // SAFETY: bind proved the invariants of this exact register file
            // and tape. Exclusive ownership and the remaining count keep the
            // proof valid across batches.
            unsafe { kernel.run(&mut self.plan.values, u32::try_from(n).unwrap()) };
            return;
        }
        for _ in 0..n {
            self.plan.step();
        }
    }
}

/// Straight-line function execution shares the loop backend. Slot zero is
/// read-only for functions; undo the native loop counter's final increment.
#[derive(Clone)]
pub(in crate::runtime::numeric) struct Function(native::Kernel);

impl std::fmt::Debug for Function {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Function")
    }
}
impl Function {
    pub(super) fn compile(code: &[Instruction]) -> Option<Self> {
        native::function(code).map(Self)
    }

    pub(super) fn run(&self, values: &mut [f64; 256]) {
        let first = values[0];
        self.0.prepare();
        // SAFETY: the immutable kernel is independent of captured inputs,
        // executes one step, and only addresses slots of this exclusive array.
        unsafe { self.0.run(values, 1) };
        values[0] = first;
    }
}

use crate::runtime::numeric::map::{Frame, Operation, LANES};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

/// Measure work on demand. A request holds a strong code handle only while
/// it has a live column scratchpad. Frozen programs and feedback retain none.
#[derive(Default)]
pub(in crate::runtime) struct MapSite {
    heat: AtomicUsize,
    hint: Site,
}
// Remember denied admission only for this exact batch, like a native binding.
pub(in crate::runtime) struct Map(Result<native::Map, Arc<[Operation]>>);

impl MapSite {
    pub(in crate::runtime) fn select(&self, ops: &Arc<[Operation]>) -> Option<Map> {
        let work = ops.len() * LANES;
        if self.heat.load(Ordering::Relaxed) < HOT
            && self.heat.fetch_add(work, Ordering::Relaxed) + work < HOT
        {
            return None;
        }
        #[cfg(test)]
        if !crate::runtime::numeric::shared_tests::NATIVE.get() {
            // Exercise the same portable fallback as a denied RX mapping.
            return Some(Map(Err(ops.clone())));
        }
        Some(Map(
            native::Map::bind(ops, &self.hint).ok_or_else(|| ops.clone())
        ))
    }
}
impl Map {
    pub(in crate::runtime) fn matches(&self, ops: &Arc<[Operation]>) -> bool {
        match &self.0 {
            Ok(m) => m.matches(ops),
            Err(batch) => Arc::ptr_eq(ops, batch),
        }
    }
    pub(in crate::runtime) fn run(&self, frame: &mut Frame) -> bool {
        let Ok(native) = &self.0 else { return false };
        native.run(frame);
        true
    }
}
const HOT: usize = 8 * 1024;
