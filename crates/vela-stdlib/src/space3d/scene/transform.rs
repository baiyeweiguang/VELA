use super::*;
pub(super) use crate::space3d::transform::*;
fn transform_value<H: Host>(vm: &mut H, value: &Value<H::T>, at: usize) -> Result<Matrix> {
    const INVALID: &str = "A 3D transform matrix requires 16 numbers in column-major order";
    let data = match value {
        Value::Matrix(m) => {
            vm.budget().charge(at, 16, 320)?;
            H::T::elements(m)
                .try_into()
                .map_err(|_| invalid(at, INVALID))?
        }
        Value::Array(a) => {
            vm.budget().charge(at, 16, 320)?;
            let values = a.borrow();
            if values.len() != 16 {
                return Err(invalid(at, INVALID));
            }
            let mut data = [0.; 16];
            for (d, v) in data.iter_mut().zip(values.iter()) {
                *d = v.as_num().ok_or_else(|| invalid(at, INVALID))?;
            }
            data
        }
        _ => {
            let text = vm.svg_value(value, at)?;
            vm.budget().charge(at, text.chars().count(), 0)?;
            return Ok(parse(&text, at)?);
        }
    };
    Ok(affine(data, at)?)
}

pub(super) fn apply<H: Host>(
    vm: &mut H,
    scope: &mut Scope,
    value: Value<H::T>,
    at: usize,
) -> Result<()> {
    scope.local = transform_value(vm, &value, at)?;
    scope.world = if scope.world == IDENTITY {
        scope.local
    } else {
        vm.budget().charge(at, 12, 576)?;
        product(at, &scope.world, scope.local)?
    };
    Ok(())
}
