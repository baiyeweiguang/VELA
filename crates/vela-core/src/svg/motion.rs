use super::*;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::ToPrimitive;
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Clock {
    pub samples: usize,
    pub times: Option<Vec<f64>>,
    pub defaults: Attrs,
}
impl Clock {
    pub fn ticks(&self) -> Vec<f64> {
        self.times.clone().unwrap_or_else(|| {
            (0..=self.samples)
                .map(|i| i as f64 / self.samples as f64)
                .collect()
        })
    }
}
/// A time mark is a decimal instant. Convert only once after resolving relative
/// offsets or sample positions. Ordinary VELA expressions remain binary64.
pub fn seconds(t: f64) -> BigRational {
    let s = decimal(t);
    let (mantissa, exponent) = s
        .split_once('e')
        .map_or((s.as_str(), 0), |(m, e)| (m, e.parse::<i32>().unwrap()));
    let shift = mantissa.split_once('.').map_or(0, |(_, f)| f.len() as i32) - exponent;
    let n = mantissa
        .replace('.', "")
        .parse::<BigInt>()
        .expect("finite seconds");
    let factor = BigInt::from(10u8).pow(shift.unsigned_abs());
    if shift >= 0 {
        BigRational::new(n, factor)
    } else {
        BigRational::from_integer(n * factor)
    }
}
pub(super) fn animation(tag: &str) -> bool {
    matches!(tag, "animate" | "animateTransform" | "animateMotion")
}
pub(super) fn sequence(k: &str, v: &Value, at: usize) -> Result<String> {
    let atom = |x: &Value| match x {
        Value::Num(n) if n.is_finite() => Ok(decimal(*n)),
        Value::Str(s) if !s.trim().is_empty() && !s.contains(';') => Ok(s.clone()),
        _ => Err(attr_error(
            at,
            k,
            &format!("{k} requires finite numbers or nonempty strings without semicolons"),
        )),
    };
    if let Value::Path2D(p) = v {
        if k == "values" {
            return Ok(p.source.clone());
        }
    }
    if let Value::Array(a) = v {
        let row = a.borrow();
        if row.is_empty()
            || matches!(k, "keyTimes" | "keyPoints")
            || k == "points" && row.len() != 2
        {
            return Err(attr_error(at, k, "Invalid vector dimensions"));
        }
        Ok(row.iter().map(atom).collect::<Result<Vec<_>>>()?.join(" "))
    } else {
        atom(v)
    }
}
pub(super) fn key_error(mut e: Error, i: usize, n: usize, k: &str) -> Error {
    e.frame = Some(i);
    e.details.insert("attribute".into(), k.into());
    e.details.insert("keyframe".into(), i.into());
    e.details.insert("keyframe_count".into(), n.into());
    e.message = format!("Keyframe {}/{}: {}", i + 1, n, e.message);
    e
}
pub(super) fn accepts_array(tag: &str, key: &str) -> bool {
    (tag == "!timeline" && key == "keyTimes")
        || (animation(tag)
            && matches!(
                key,
                "from" | "to" | "by" | "values" | "keyTimes" | "keyPoints" | "keySplines"
            ))
        || (matches!(tag, "polyline" | "polygon") && key == "points")
        || matches!(
            key,
            "transform" | "gradientTransform" | "patternTransform" | "stroke-dasharray" | "viewBox"
        )
        || (matches!(tag, "text" | "tspan") && matches!(key, "x" | "y" | "dx" | "dy" | "rotate"))
        || (tag == "feColorMatrix" && key == "values")
        || (tag == "feConvolveMatrix" && matches!(key, "order" | "kernelMatrix"))
}
pub(crate) fn array(tag: &str, k: &str, items: &[Value], at: usize) -> Result<String> {
    let err = |m: &str| attr_error(at, k, m);
    if items.is_empty() {
        return Err(err("Expected a nonempty array"));
    }
    if animation(tag) && matches!(k, "from" | "to" | "by") {
        if items.iter().any(|x| matches!(x, Value::Array(_))) {
            return Err(err(
                "Expected one vector. Use values for multiple keyframes",
            ));
        }
        return items
            .iter()
            .map(|x| sequence(k, x, at))
            .collect::<Result<Vec<_>>>()
            .map(|x| x.join(" "));
    }
    if animation(tag) && matches!(k, "values" | "keyTimes" | "keyPoints" | "keySplines")
        || matches!(tag, "polyline" | "polygon") && k == "points"
    {
        let mut text = String::new();
        for (i, v) in items.iter().enumerate() {
            if i > 0 {
                text.push(if k == "points" { ' ' } else { ';' })
            }
            let item = sequence(k, v, at).map_err(|mut e| {
                if k == "values" {
                    key_error(e, i, items.len(), k)
                } else {
                    e.details.insert("index".into(), i.into());
                    e
                }
            })?;
            text.push_str(&item);
        }
        return Ok(text);
    }
    let affine = matches!(k, "transform" | "gradientTransform" | "patternTransform");
    let lengths = k == "stroke-dasharray"
        || matches!(tag, "text" | "tspan") && matches!(k, "x" | "y" | "dx" | "dy");
    let color = tag == "feColorMatrix" && k == "values";
    if !(affine
        || lengths
        || color
        || k == "viewBox"
        || tag == "feConvolveMatrix" && matches!(k, "order" | "kernelMatrix")
        || matches!(tag, "text" | "tspan") && k == "rotate")
    {
        return Err(err("SVG values must be strings or finite numbers"));
    }
    if affine && items.len() != 6 {
        return Err(err("An affine matrix requires 6 numbers"));
    }
    if k == "viewBox" && items.len() != 4 {
        return Err(err("Expected 4 numbers"));
    }
    let nested = (color || k == "kernelMatrix") && matches!(items[0], Value::Array(_));
    let cols = if nested {
        items[0].items().unwrap().len()
    } else {
        items.len()
    };
    if nested && color && (items.len() != 4 || cols != 5) {
        return Err(err("A color matrix requires 4 rows and 5 columns"));
    }
    let mut data = Vec::new();
    for (i, v) in items.iter().enumerate() {
        let row = if nested {
            v.items().unwrap_or_default()
        } else {
            vec![v.clone()]
        };
        if nested && (row.len() != cols || row.is_empty()) {
            let mut e = err("Matrix rows must be nonempty and the same size");
            e.details.insert("row".into(), i.into());
            return Err(e);
        }
        for (j, x) in row.iter().enumerate() {
            let text = x.text();
            let num = if lengths {
                text.trim()
                    .trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%')
            } else {
                text.trim()
            };
            let n = num.parse::<f64>().unwrap_or(f64::NAN);
            if !matches!(x, Value::Num(_) | Value::Str(_))
                || !n.is_finite()
                || k == "stroke-dasharray" && n < 0.
            {
                let mut e = err(if n.is_finite() && n < 0. {
                    "Dash lengths cannot be negative"
                } else {
                    "Expected a finite number"
                });
                e.details.insert(
                    "index".into(),
                    (if nested { i * cols + j } else { i }).into(),
                );
                if nested {
                    e.details.insert("row".into(), i.into());
                    e.details.insert("column".into(), j.into());
                }
                return Err(e);
            }
            data.push(text)
        }
    }
    let text = data.join(" ");
    Ok(if affine {
        format!("matrix({text})")
    } else {
        text
    })
}

impl Vm {
    pub(crate) fn timeline(&mut self, fields: &[Field], env: &Env, _at: usize) -> Result<Clock> {
        let mut clock = Clock {
            samples: 48,
            ..Default::default()
        };
        let mut marked = false;
        for (k, v, pos) in self.read_fields(fields, env, None, Some("!timeline"))? {
            let err = |m: &str| Error::new(pos, "E_TIMELINE", m);
            let Some(k) = k else {
                if marked {
                    return Err(err("!timeline accepts only one set of time marks"));
                }
                let items = v
                    .items()
                    .filter(|a| (2..=2049).contains(&a.len()))
                    .ok_or_else(|| err("Time marks must be an array of 2 to 2049 entries"))?;
                self.capacity(items.len(), pos, items.len())?;
                let mut prior = 0.;
                let mut marks = vec![];
                for (i, x) in items.iter().enumerate() {
                    let n=x.as_num().filter(|n|n.is_finite()&&*n>=prior).ok_or_else(||err(&format!("Time mark {} must be a finite nonnegative time in seconds. Times must be nondecreasing",i+1)))?;
                    marks.push(seconds(n));
                    prior = n;
                }
                let begin = &marks[0];
                let dur = marks.last().unwrap() - begin;
                if dur == BigRational::from_integer(0.into()) {
                    return Err(err("The last time mark must be greater than the first"));
                }
                clock.times = Some(
                    marks
                        .iter()
                        .map(|t| ((t - begin) / &dur).to_f64().unwrap())
                        .collect(),
                );
                clock
                    .defaults
                    .insert("begin".into(), begin.to_f64().unwrap().to_string());
                clock
                    .defaults
                    .insert("dur".into(), dur.to_f64().unwrap().to_string());
                marked = true;
                continue;
            };
            if marked && matches!(k.as_str(), "begin" | "dur" | "samples" | "keyTimes") {
                return Err(err(&format!("Time marks cannot be combined with {k}")));
            }
            match k.as_str() {
                "keyTimes" => {
                    let text = match &v {
                        Value::Array(a) => array("animate", &k, &a.borrow(), pos)?,
                        Value::Str(s) => s.clone(),
                        _ => {
                            return Err(err(
                                "keyTimes must be an array or a semicolon-separated string",
                            ))
                        }
                    };
                    let times = validation::times(&text, "linear", pos)?;
                    if !(2..=2049).contains(&times.len()) {
                        return Err(err("keyTimes must contain 2 to 2049 time points"));
                    }
                    self.capacity(times.len(), pos, times.len())?;
                    clock.times = Some(times);
                }
                "samples" => {
                    let s = v.text();
                    clock.samples = s
                        .parse::<usize>()
                        .ok()
                        .filter(|n| s.len() <= 4 && (1..=2048).contains(n))
                        .ok_or_else(|| err("samples must be an integer from 1 to 2048"))?;
                }
                "begin" | "dur" | "repeatCount" | "repeatDur" | "fill" | "end" | "restart" => {
                    let text = v.text();
                    validation::timing(&k, &text, pos, "E_TIMELINE")?;
                    clock.defaults.insert(k, text);
                }
                _ => {
                    return Err(err(
                        "!timeline expects named timing attributes, samples or keyTimes",
                    ))
                }
            }
        }
        if let Some(t) = &clock.times {
            clock.samples = t.len() - 1
        }
        Ok(clock)
    }
    pub(super) fn motion(
        &mut self,
        node: &mut Node,
        count: Option<usize>,
        callbacks: Vec<(String, Value, usize)>,
    ) -> Result<()> {
        let Some(clock) = self.clock.clone() else {
            if let Some((k, _, at)) = callbacks.first() {
                return Err(Error::new(
                    *at,
                    "E_TIMELINE",
                    format!("A {k} callback requires !timeline"),
                ));
            }
            return Ok(());
        };
        if animation(node.local()) || node.local() == "set" {
            for (k, v) in &clock.defaults {
                node.attrs.entry(k.clone()).or_insert_with(|| v.clone());
            }
            if let Some(times) = clock
                .times
                .as_ref()
                .filter(|t| Some(t.len()) == count && !node.attrs.contains_key("keyTimes"))
            {
                let paced = node
                    .attrs
                    .get("calcMode")
                    .map_or(node.local() == "animateMotion", |s| s.trim() == "paced");
                if !paced {
                    node.attrs.insert("keyTimes".into(), joined(times));
                }
            }
        }
        for (k, f, at) in callbacks {
            if k == "transform" {
                self.sample_transform(node, f, at, &clock)?;
                continue;
            }
            let mode = node
                .attrs
                .get("calcMode")
                .map(|s| s.trim().to_owned())
                .unwrap_or_else(|| "linear".to_string());
            if mode == "paced" {
                return Err(Error::new(at,"E_TIMELINE","Function sampling requires time-based interpolation. The paced mode is unsupported"));
            }
            if node.local() == "animateMotion" {
                node.attrs
                    .entry("calcMode".to_string())
                    .or_insert_with(|| "linear".into());
            }
            let shared = !node.attrs.contains_key("keyTimes");
            node.sampled_values = k == "values" && shared && clock.times.is_none();
            let times = if let Some(t) = node.attrs.get("keyTimes") {
                validation::times(t, &mode, at)?
            } else {
                let times = clock.ticks();
                if clock.times.is_some() || mode == "discrete" {
                    node.attrs.insert("keyTimes".into(), joined(&times));
                }
                times
            };
            self.capacity(times.len(), at, times.len())?;
            let mut values = String::new();
            let mut length = 0;
            for (i, &t) in times.iter().enumerate() {
                let prev = self.sample.replace((t, i, shared));
                let result = self.call(f.clone(), vec![Value::Num(t), Value::Num(i as f64)], at);
                self.sample = prev;
                let s = result
                    .and_then(|v| {
                        if matches!(v, Value::Path2D(_)) && !path_target(node) {
                            return Err(attr_error(at, "values", "Path2D requires animate d"));
                        }
                        sequence("values", &v, at)
                    })
                    .map_err(|e| {
                        let mut e = key_error(e, i, times.len(), "values");
                        e.details.insert("keyframe_time".into(), t.into());
                        e
                    })?;
                length += s.encode_utf16().count() + usize::from(i > 0);
                if length > self.limits.string {
                    let mut e = key_error(
                        self.exceeded(at, "string", length),
                        i,
                        times.len(),
                        "values",
                    );
                    e.details.insert("keyframe_time".into(), t.into());
                    return Err(e);
                }
                if i > 0 {
                    values.push(';')
                }
                values.push_str(&s);
            }
            node.attrs
                .insert(k, self.svg_value(&Value::Str(values), at)?);
        }
        Ok(())
    }
}
pub(super) fn joined(times: &[f64]) -> String {
    times
        .iter()
        .copied()
        .map(decimal)
        .collect::<Vec<_>>()
        .join(";")
}

pub(super) fn path_target(node: &Node) -> bool {
    node.local() == "animate"
        && node
            .attrs
            .get("attributeName")
            .is_some_and(|s| s.trim() == "d")
}
