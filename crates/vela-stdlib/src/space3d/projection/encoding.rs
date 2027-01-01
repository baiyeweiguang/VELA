use crate::binding::Host;
use crate::space3d::encoding;
use crate::Result;
pub(super) fn projected<H: Host>(
    vm: &mut H,
    at: usize,
    line: &super::paths::Polyline,
) -> Result<String> {
    use crate::vector::Verb;
    let digits = vm.options().projection_digits as i32;
    if vm.options().optimization == 0 {
        return Ok(line.svg(digits));
    }
    let size = line.len();
    vm.budget().charge(at, 1 + size / 8, 96 + size * 4)?;
    let vertices = line
        .verbs
        .iter()
        .filter(|v| !matches!(v, Verb::Close))
        .count();
    vm.budget().charge(at, vertices * 4, vertices * 384)?;
    Ok(encoding::projected(line, digits, vertices))
}

pub use crate::binding::authored_static;
