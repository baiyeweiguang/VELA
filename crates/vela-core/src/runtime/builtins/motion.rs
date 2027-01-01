//! Local clocks and value tracks. SVG tracks use the same scalar interpolation.
use super::*;
use num_traits::ToPrimitive;
use vela_stdlib::motion::{ease, easing_curve, lerp, mix_color};

fn finite(v: &Value, at: usize, label: &str) -> Result<f64> {
    v.as_num()
        .filter(|n| n.is_finite())
        .ok_or_else(|| type_error(at, format!("{label} must be a finite number")))
}

fn options(value: &Value, allowed: &[&str], at: usize, name: &str) -> Result<()> {
    let Object(fields) = value else {
        return Err(type_error(at, format!("{name} expects an options object")));
    };
    if let Some(key) = fields
        .borrow()
        .keys()
        .find(|k| !allowed.contains(&k.as_str()))
    {
        return Err(type_error(at, format!("Unknown {name} option '{key}'")));
    }
    Ok(())
}

pub(super) fn timeline(vm: &mut Execution, args: &[Value], at: usize) -> Result<Value> {
    let [source, opts] = args else {
        return Err(type_error(
            at,
            "Expected timeline(source, duration) or timeline(source, options)",
        ));
    };
    let source = finite(source, at, "timeline source")?;
    let (begin, duration, looping) = if let Num(d) = opts {
        (0., *d, false)
    } else {
        options(opts, &["begin", "duration", "loop"], at, "timeline")?;
        let begin = match opts.field("begin") {
            Undefined => 0.,
            v => finite(&v, at, "timeline begin")?,
        };
        let looping = match opts.field("loop") {
            Undefined => false,
            Bool(b) => b,
            _ => return Err(type_error(at, "timeline loop must be a boolean")),
        };
        (
            begin,
            finite(&opts.field("duration"), at, "timeline duration")?,
            looping,
        )
    };
    if duration <= 0. || !duration.is_finite() {
        return Err(Error::new(
            at,
            "E_TIMELINE",
            "timeline duration must be positive and finite",
        ));
    }
    vm.budget.capacity(4, at, 4)?;
    // Use the same decimal clock as sound and SVG tracks. For example,
    // 0.3 belongs to cycle 2 when the start and duration are both 0.1.
    let (time, progress, iteration, active) = if source < begin {
        (0., 0., 0., false)
    } else {
        use crate::time::seconds;
        let period = seconds(duration);
        let elapsed = seconds(source) - seconds(begin);
        if !looping && elapsed >= period {
            (duration, 1., 0., false)
        } else {
            let cycles = elapsed / &period;
            let iteration = cycles
                .to_integer()
                .to_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| type_error(at, "timeline iteration exceeds numeric range"))?;
            let phase = cycles.fract();
            let progress = phase.to_f64().unwrap();
            let t = (phase * period).to_f64().unwrap();
            (t, progress, iteration, true)
        }
    };
    let clock = Value::object(IndexMap::from([
        ("time".into(), Num(time)),
        ("progress".into(), Num(progress)),
        ("iteration".into(), Num(iteration)),
        ("active".into(), Bool(active)),
    ]));
    vm.freeze_input(&clock);
    Ok(clock)
}

enum Interpolation {
    Discrete,
    Linear,
    Spline([f64; 4]),
    Custom(Value),
}

impl Interpolation {
    fn read(vm: &mut Execution, opts: &Value, at: usize) -> Result<Self> {
        if matches!(opts, Undefined) {
            return Ok(Self::Linear);
        }
        options(opts, &["mode", "easing"], at, "keyframes")?;
        let easing = opts.field("easing");
        match opts.field("mode") {
            Undefined => (),
            Str(s) if s == "linear" => (),
            Str(s) if s == "discrete" => {
                if !matches!(easing, Undefined) {
                    return Err(type_error(at, "Discrete keyframes cannot have easing"));
                }
                return Ok(Self::Discrete);
            }
            _ => {
                return Err(type_error(
                    at,
                    "Expected keyframes mode 'linear' or 'discrete'",
                ))
            }
        }
        Ok(match easing {
            Undefined => Self::Linear,
            Str(s) if s == "linear" => Self::Linear,
            Str(s) => Self::Spline(
                easing_curve(&s)
                    .ok_or_else(|| type_error(at, format!("Unknown keyframes easing '{s}'")))?,
            ),
            Array(controls) => {
                let controls = controls.borrow();
                if controls.len() != 4 {
                    return Err(type_error(at, "Expected easing controls [x1,y1,x2,y2]"));
                }
                let mut values = [0.; 4];
                for (i, v) in controls.iter().enumerate() {
                    values[i] = finite(v, at, "Bezier control")?;
                    if i % 2 == 0 && !(0.0..=1.0).contains(&values[i]) {
                        return Err(type_error(at, "Bezier x1 and x2 must be in [0,1]"));
                    }
                }
                Self::Spline(values)
            }
            f if f.callable() => {
                for u in [0., 1.] {
                    let out = vm.call(f.clone(), vec![Num(u)], at)?;
                    if out.as_num() != Some(u) {
                        return Err(type_error(
                            at,
                            format!("Expected easing({u}) to return {u}"),
                        ));
                    }
                }
                Self::Custom(f)
            }
            _ => {
                return Err(type_error(
                    at,
                    "Expected an easing name, [x1,y1,x2,y2] or a function",
                ))
            }
        })
    }

    fn ratio(&self, vm: &mut Execution, p: f64, at: usize) -> Result<f64> {
        let u = match self {
            Self::Discrete => 0.,
            Self::Linear => p,
            Self::Spline(c) => ease(*c, p),
            Self::Custom(f) => finite(&vm.call(f.clone(), vec![Num(p)], at)?, at, "Easing result")?,
        };
        if !u.is_finite() {
            return Err(type_error(at, "Easing result must be finite"));
        }
        Ok(u)
    }
}

pub(super) fn keyframes(vm: &mut Execution, args: &[Value], at: usize) -> Result<Value> {
    let [coord, Array(rows), ..] = args else {
        return Err(type_error(
            at,
            "Expected keyframes(t, [[time,value],…], options?)",
        ));
    };
    if args.len() > 3 {
        return Err(type_error(at, "keyframes accepts two or three arguments"));
    }
    let t = finite(coord, at, "Keyframe coordinate")?;
    let mode = Interpolation::read(vm, argument(args, 2), at)?;
    let rows = rows.borrow();
    if rows.is_empty() {
        return Err(type_error(at, "Expected at least one keyframe"));
    }
    vm.budget.charge(at, rows.len(), 0)?;
    let mut previous = f64::NEG_INFINITY;
    let mut i: usize = 0;
    // Compare <= to take the final value of a same-time run at its instant.
    // Keep the next row as-is so a run's first value closes the prior span.
    for (n, row) in rows.iter().enumerate() {
        let invalid = || {
            type_error(
                at,
                format!("Expected keyframes[{n}] to be [finite time, value]"),
            )
        };
        let Array(row) = row else {
            return Err(invalid());
        };
        let row = row.borrow();
        let [stamp, value] = &row[..] else {
            return Err(invalid());
        };
        let stamp = stamp
            .as_num()
            .filter(|v| v.is_finite())
            .ok_or_else(invalid)?;
        if stamp < previous {
            return Err(type_error(
                at,
                format!("keyframes[{n}] time must not precede the previous key"),
            ));
        }
        if matches!(value,Num(x) if !x.is_finite()) {
            return Err(type_error(
                at,
                format!("keyframes[{n}] value must be finite"),
            ));
        }
        previous = stamp;
        if stamp <= t {
            i += 1;
        }
    }
    let key = |i: usize| {
        let Array(row) = &rows[i] else { unreachable!() };
        let row = row.borrow();
        (row[0].as_num().unwrap(), row[1].clone())
    };
    let (start, a) = key(i.saturating_sub(1));
    if i == 0 || i == rows.len() || t == start || matches!(mode, Interpolation::Discrete) {
        return Ok(a);
    }
    let (end, b) = key(i);
    drop(rows);
    let span = end - start;
    let p = if span.is_finite() {
        (t - start) / span
    } else {
        (t / 2. - start / 2.) / (end / 2. - start / 2.)
    };
    let ratio = mode.ratio(vm, p, at)?;
    interpolate(vm, a, b, ratio, at)
}

fn interpolate(vm: &mut Execution, a: Value, b: Value, p: f64, at: usize) -> Result<Value> {
    use crate::model::PathData;
    let number = |x, y| {
        let n = lerp(x, y, p);
        if n.is_finite() {
            Ok(Num(n))
        } else {
            Err(type_error(
                at,
                "Keyframe interpolation exceeds numeric range",
            ))
        }
    };
    match (&a, &b) {
        (Num(x), Num(y)) => return number(*x, *y),
        (Array(x), Array(y)) => {
            let (x, y) = (x.borrow(), y.borrow());
            if x.len() == y.len() && x.iter().chain(y.iter()).all(|v| matches!(v, Num(_))) {
                vm.budget.capacity(x.len(), at, x.len())?;
                let items = x
                    .iter()
                    .zip(y.iter())
                    .map(|(x, y)| number(x.as_num().unwrap(), y.as_num().unwrap()))
                    .collect::<Result<Vec<_>>>()?;
                return Ok(Value::array(items));
            }
        }
        (Path2D(x), Path2D(y)) => {
            if let Some(path) = x.interpolate(y, vm, p, at)? {
                return Ok(Path2D(Rc::new(path)));
            }
        }
        (Str(x), Str(y)) => {
            vm.budget.charge(at, 1 + (x.len() + y.len()) / 64, 0)?;
            let color = |s: &str| {
                s.parse::<svgtypes::Color>()
                    .ok()
                    .map(|c| [c.red, c.green, c.blue, c.alpha])
            };
            if let (Some(x), Some(y)) = (color(x), color(y)) {
                let [r, g, b, alpha] = mix_color(x, y, p);
                return vm.string(
                    if alpha == 255 {
                        format!("#{r:02x}{g:02x}{b:02x}")
                    } else {
                        format!("#{r:02x}{g:02x}{b:02x}{alpha:02x}")
                    },
                    at,
                );
            }
            // String values may be paths or ordinary labels such as "M1".
            // Only a valid pair of paths participates in interpolation.
            let mut path = |s: &str, v: &Value| {
                if !s.trim_start().starts_with(['M', 'm']) {
                    return Ok(None);
                }
                match PathData::new(vm, v, at) {
                    Ok(path) => Ok(Some(path)),
                    Err(err) if err.code == "E_SVG_PATH" => Ok(None),
                    Err(err) => Err(err),
                }
            };
            if let Some(x) = path(x, &a)? {
                if let Some(y) = path(y, &b)? {
                    if let Some(path) = x.interpolate(&y, vm, p, at)? {
                        return Ok(Str(path.source));
                    }
                }
            }
        }
        _ => (),
    }
    // Enums, booleans and incompatible shapes retain the current key.
    Ok(a)
}
