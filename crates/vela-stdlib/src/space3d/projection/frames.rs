use super::cache::Projection;
use super::*;
use crate::binding::Host;
use std::sync::Arc;

/// Charge completed and partial work to the VM that captured this pose.
pub fn project<H: Host>(vm: &mut H, scene: &Scene) -> crate::Result<Arc<Frame>> {
    cache::visibility(vm, scene, project_uncached)
}

fn project_uncached<H: Host>(vm: &mut H, scene: &Scene) -> crate::Result<Frame> {
    vm.counters().scenes += 1;
    let limits = Limits {
        steps: vm.budget().limits.steps,
        allocation: vm.budget().limits.allocation,
        string: vm.budget().limits.string,
    };
    let ports = vm.ports().cloned();
    let mut callback_error = None;
    let mut budget = Budget::new(limits, vm.budget().steps, vm.budget().allocated, || {
        let Some(cancel) = &mut vm.budget().cancel else {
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
    let mut projection = Projection::new(ports.as_ref());
    let result = crate::space3d::visible(scene, &mut budget, &mut projection);
    let (steps, allocated) = (budget.steps, budget.allocated);
    drop(budget);
    projection.report(vm.stats());
    vm.counters().steps += steps - vm.budget().steps;
    vm.counters().allocated += allocated - vm.budget().allocated;
    vm.counters().frames += usize::from(result.is_ok());
    vm.budget().steps = steps;
    vm.budget().allocated = allocated;
    if let Some(error) = callback_error {
        return Err(error);
    }
    result.map_err(|err| match err.metric {
        Some((name, used)) => vm.budget().exceeded(err.at, name, used),
        None => err.into(),
    })
}
