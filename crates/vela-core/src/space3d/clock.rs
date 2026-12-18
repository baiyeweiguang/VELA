//! Authored orbit and timeline clocks. Dynamic callbacks run only at authored
//! samples, even if the visibility scheduler later inserts intermediate poses.

use super::*;

#[derive(Debug, Clone, Default)]
pub(crate) struct Orbit {
    pub angle: f64,
    pub duration: String,
    pub repeat: String,
    pub samples: usize,
    pub timing: Attrs,
    pub preserve_cuts: bool,
    pub aligned_uniform: bool,
    pub times: Vec<f64>,
    pub at: usize,
}

impl Orbit {
    pub fn time(&self, i: usize) -> f64 {
        self.times
            .get(i)
            .copied()
            .unwrap_or_else(|| i as f64 / self.samples as f64)
    }
    pub fn degrees(&self, i: usize) -> f64 {
        if self.times.is_empty() {
            self.angle * i as f64 / self.samples as f64
        } else {
            self.angle * self.time(i)
        }
    }
    pub fn stamp(&self, i: usize) -> String {
        if self.times.is_empty() {
            render::paths::fmt(self.time(i), 6)
        } else {
            crate::builtins::decimal(self.time(i))
        }
    }
    pub fn attributes(&self, optimized: bool) -> Attrs {
        if !self.timing.is_empty() {
            return self.timing.clone();
        }
        let mut attrs = Attrs::new();
        attrs.insert("dur".into(), self.duration.clone());
        attrs.insert("repeatCount".into(), self.repeat.clone());
        if !optimized || self.repeat != "indefinite" {
            attrs.insert("fill".into(), "freeze".into());
        }
        attrs
    }
    pub fn expanded(&self, mut times: Vec<f64>) -> Self {
        if self.times.is_empty() {
            for t in &mut times {
                *t = render::paths::round_decimal(*t, 6);
            }
        }
        Self {
            samples: times.len() - 1,
            times,
            preserve_cuts: true,
            aligned_uniform: false,
            ..self.clone()
        }
    }
    pub fn aligned(&self, times: Vec<f64>) -> Self {
        if !self.times.is_empty() || !self.timing.is_empty() || self.repeat != "indefinite" {
            return if times.len() == self.samples + 1 {
                self.clone()
            } else {
                self.expanded(times)
            };
        }
        let seconds = duration(&self.duration).unwrap_or(0.);
        let guard = if seconds > 0. {
            (1e-6 / seconds + 2f64.powi(-24)).min(0.0001 / self.samples as f64)
        } else {
            0.
        };
        let uniform = times.len() == self.samples + 1
            && times.iter().enumerate().all(|(i, &t)| t == self.time(i));
        let times: Vec<_> = times
            .into_iter()
            .map(|t| {
                let tick = t * seconds * 1e6;
                let shift = if tick != tick.trunc() && t > 0. && t < 1. {
                    guard
                } else {
                    0.
                };
                render::paths::round_decimal(t - shift, 9)
            })
            .collect();
        Self {
            samples: times.len() - 1,
            times,
            preserve_cuts: true,
            aligned_uniform: uniform,
            ..self.clone()
        }
    }
}

fn duration(text: &str) -> Option<f64> {
    static DURATION: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^([0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:ms|s)?$").unwrap());
    let m = DURATION.captures(text)?;
    let x = m[1].parse::<f64>().ok()?;
    (x > 0. && x <= 1e24).then(|| if text.ends_with("ms") { x / 1000. } else { x })
}

fn key_times(vm: &mut Vm, value: &Value, at: usize) -> Result<Vec<f64>> {
    let size = match value {
        Value::Array(a) => a.borrow().len(),
        Value::Str(s) => s.matches(';').count() + usize::from(!s.trim_end().ends_with(';')),
        _ => {
            return Err(Error::new(
                at,
                "E_TIMELINE",
                "keyTimes must be an array or a semicolon-separated string",
            ))
        }
    };
    if !(2..=2049).contains(&size) {
        return Err(Error::new(
            at,
            "E_TIMELINE",
            "keyTimes must contain 2 to 2049 time points",
        ));
    }
    vm.capacity(size, at, size)?;
    let text = if let Value::Array(a) = value {
        let text = crate::svg::array_value("animate", "keyTimes", &a.borrow(), at)?;
        vm.svg_value(&Value::Str(text), at)?
    } else {
        vm.svg_value(value, at)?
    };
    crate::svg::validation::times(&text, "linear", at)
}

pub(super) fn configure(
    vm: &mut Vm,
    active: &Active,
    angle: f64,
    f: &mut Fields,
    at: usize,
) -> Result<()> {
    let mut shared = vm
        .clock
        .as_ref()
        .map(|c| c.defaults.clone())
        .unwrap_or_default();
    if let Some(v) = f.pop("dur") {
        let text = match v {
            Value::Num(seconds) => Some(seconds.to_string()),
            Value::Str(text) => Some(text),
            _ => None,
        }
        .filter(|text| duration(text).is_some())
        .ok_or_else(|| {
            invalid(
                f.pos("dur", at),
                "!orbit dur requires positive seconds or a duration in s or ms",
            )
        })?;
        shared.insert("dur".into(), text);
    }
    let duration = shared
        .entry("dur".into())
        .or_insert_with(|| "8s".into())
        .clone();
    if matches!(duration.as_str(), "indefinite" | "media") {
        return Err(invalid(at, "3D sampling requires a finite dur"));
    }
    let times = if let Some(v) = f.pop("keyTimes") {
        key_times(vm, &v, f.pos("keyTimes", at))?
    } else if f.attrs.contains_key("samples") {
        vec![]
    } else {
        vm.clock
            .as_ref()
            .and_then(|c| c.times.clone())
            .unwrap_or_default()
    };
    let n = vm.clock.as_ref().map_or(48, |c| c.samples);
    let samples = count(
        &f.pop("samples").unwrap_or(Value::Num(n as f64)),
        if vm.clock.is_some() { 1 } else { 2 },
        2048,
        f.pos("samples", at),
    )?;
    let samples = if times.is_empty() {
        samples
    } else {
        times.len() - 1
    };
    if let Some(v) = f.pop("repeatCount") {
        let repeat = if v.as_str() == Some("indefinite") {
            "indefinite".into()
        } else {
            count(&v, 1, 1_000_000, f.pos("repeatCount", at))?.to_string()
        };
        shared.insert("repeatCount".into(), repeat);
    }
    let repeat = shared
        .get("repeatCount")
        .cloned()
        .unwrap_or_else(|| "indefinite".into());
    let clock = Orbit {
        angle,
        duration,
        samples,
        repeat,
        times,
        at,
        timing: if vm.clock.is_some() {
            shared
        } else {
            Attrs::new()
        },
        ..Default::default()
    };
    let mut c = active.borrow_mut();
    if c.scene.dynamic
        && c.clock.as_ref().is_some_and(|old| {
            old.samples != samples || (0..=samples).any(|i| old.time(i) != clock.time(i))
        })
    {
        return Err(invalid(
            f.pos("keyTimes", f.pos("samples", at)),
            "The 3D sampling times are already fixed. Move !orbit before the first dynamic setting",
        ));
    }
    c.clock = Some(clock);
    Ok(())
}

pub(super) fn sample<T>(
    vm: &mut Vm,
    active: &Active,
    at: usize,
    field: &str,
    mut compute: impl FnMut(&mut Vm, usize, &[Value]) -> Result<T>,
) -> Result<Vec<T>> {
    if active.borrow().clock.is_none() {
        if vm.clock.is_none() {
            return Err(Error::new(
                at,
                "E_TIMELINE",
                "Sampling a 3D function requires an enclosing !timeline or an earlier !orbit",
            ));
        }
        configure(vm, active, 0., &mut Fields::default(), at)?;
    }
    active.borrow_mut().scene.dynamic = true;
    let n = active.borrow().clock.as_ref().unwrap().samples + 1;
    vm.capacity(n, at, n)?;
    vm.charge(at, 0, n * 576)?;
    let mut values = Vec::with_capacity(n);
    for i in 0..n {
        let t = active.borrow().clock.as_ref().unwrap().time(i);
        active.borrow_mut().sample_index = Some(i);
        let value = compute(vm, i, &[Value::Num(t), Value::Num(i as f64)]);
        active.borrow_mut().sample_index = None;
        values.push(value.map_err(|mut err| {
            err.frame = Some(i);
            err.details.insert("attribute".into(), field.into());
            err.details.insert("keyframe".into(), i.into());
            err.details.insert("keyframe_count".into(), n.into());
            err.details.insert("keyframe_time".into(), t.into());
            err.message = format!(
                "3D sample for {field}, frame {}/{n}: {}",
                i + 1,
                err.message
            );
            err
        })?);
    }
    Ok(values)
}
