//! Resolve sampled transforms into supported SVG component animations.
//! A fixed command list preserves authored turns. Matrix input requires
//! a continuous decomposition so rotations don't jump at +/- 180 degrees.
use super::*;
use crate::builtins::Matrix;
type Row = Vec<(String, Vec<f64>)>;
fn degrees(rad: f64) -> f64 {
    format!("{:.12e}", rad.to_degrees()).parse().unwrap()
}
fn angle(y: f64, x: f64, previous: f64) -> f64 {
    if y == 0. && x == 0. {
        return previous;
    }
    let a = degrees(y.atan2(x));
    a + 360. * ((previous - a) / 360.).round_ties_even()
}
fn snap(x: f64) -> f64 {
    let mag = x.abs();
    let ulp = f64::from_bits(mag.to_bits() + 1) - mag;
    if (x - x.round_ties_even()).abs() <= 4. * ulp {
        x.round_ties_even()
    } else {
        x
    }
}
fn decompose(frames: &[[f64; 6]]) -> Vec<Row> {
    let (mut turn, mut delta, mut last_x, mut last_y) = (0., 0., 1., 1.);
    let mut rows = Vec::new();
    for &[a, b, c, d, e, f] in frames {
        let mut sx = a.hypot(b);
        let (mut next, mut shear, mut sy) = if sx != 0. {
            let (x, y) = (a / sx, b / sx);
            let shear = x * c + y * d;
            let h = c.hypot(d);
            let ulp = f64::from_bits(h.to_bits() + 1) - h;
            (
                angle(b, a, turn),
                if shear.abs() <= 4. * ulp { 0. } else { shear },
                x * d - y * c,
            )
        } else {
            (angle(-c, d, turn), 0., c.hypot(d))
        };
        if shear.abs() > 100. * sy.abs() {
            let (mut plus, mut minus) = (0., 0.);
            return frames
                .iter()
                .map(|&[a, b, c, d, e, f]| {
                    let (x, y, u, v) = (
                        a / 2. + d / 2.,
                        b / 2. - c / 2.,
                        a / 2. - d / 2.,
                        b / 2. + c / 2.,
                    );
                    plus = angle(y, x, plus);
                    minus = angle(v, u, minus);
                    let (p, q) = (x.hypot(y), u.hypot(v));
                    vec![
                        ("translate".into(), vec![e, f]),
                        ("rotate".into(), vec![(plus + minus) / 2.]),
                        ("scale".into(), vec![p + q, p - q]),
                        ("rotate".into(), vec![(plus - minus) / 2.]),
                    ]
                })
                .collect();
        }
        let reflected = (last_x < 0.) != (last_y < 0.);
        let flip = if sx == 0. || sy == 0. || last_x == 0. || last_y == 0. || (sy < 0.) != reflected
        {
            (next - turn).abs() > 90.
        } else {
            last_x < 0.
        };
        if flip {
            sx = -sx;
            sy = -sy;
            shear = -shear;
            next += if next <= turn { 180. } else { -180. };
        }
        if (next - turn).abs() == 180. && delta != 0. {
            next = turn + 180f64.copysign(delta)
        }
        delta = next - turn;
        turn = next;
        last_x = sx;
        last_y = sy;
        let skew = if shear == 0. {
            0.
        } else {
            degrees((shear / sy).atan())
        };
        rows.push(vec![
            ("translate".into(), vec![e, f]),
            ("rotate".into(), vec![turn]),
            ("skewX".into(), vec![skew]),
            ("scale".into(), vec![snap(sx), snap(sy)]),
        ]);
    }
    rows
}
fn frame(v: Value, at: usize) -> Result<(Matrix, Row)> {
    match v {
        Value::Str(s) => {
            let commands = Matrix::commands(&s, at)?;
            let m = Matrix::compose(&commands, at)?;
            if commands.len() <= 4 && commands.iter().all(|(k, _)| k != "matrix") {
                Ok((m, commands))
            } else {
                Ok((m, vec![]))
            }
        }
        Value::Matrix(m) => Ok(((*m).clone(), vec![])),
        Value::Array(a) => {
            let numbers = a
                .borrow()
                .iter()
                .map(|x| x.as_num().unwrap_or(f64::NAN))
                .collect::<Vec<_>>();
            Ok((Matrix::from_array(&numbers, at)?, vec![]))
        }
        _ => Err(attr_error(
            at,
            "transform",
            "Expected a matrix, a transform string or a six-number array",
        )),
    }
}
impl Vm {
    pub(super) fn sample_transform(
        &mut self,
        node: &mut Node,
        f: Value,
        at: usize,
        clock: &Clock,
    ) -> Result<()> {
        let mut timing = clock.defaults.clone();
        let dur = timing.entry("dur".into()).or_insert_with(|| "8s".into());
        if matches!(dur.trim(), "media" | "indefinite") {
            return Err(Error::new(
                at,
                "E_TIMELINE",
                "Sampling transform requires a finite dur",
            ));
        }
        let ticks = clock.ticks();
        self.capacity(ticks.len(), at, ticks.len())?;
        self.charge(at, 0, ticks.len() * 1536)?;
        if let Some(times) = &clock.times {
            timing.insert("keyTimes".into(), motion::joined(times));
        }
        let mut rows = Vec::new();
        let mut frames = Vec::new();
        for (i, t) in ticks.iter().copied().enumerate() {
            let prev = self.sample.replace((t, i, true));
            let result = self.call(f.clone(), vec![Value::Num(t), Value::Num(i as f64)], at);
            self.sample = prev;
            let (matrix, commands, components) = result
                .and_then(|v| {
                    let (m, commands) = frame(v, at).map_err(|mut e| {
                        e.code = "E_SVG_VALUE".into();
                        e
                    })?;
                    let components = m.affine2d(at)?;
                    Ok((m, commands, components))
                })
                .map_err(|e| {
                    let mut e = motion::key_error(e, i, ticks.len(), "transform");
                    e.details.insert("keyframe_time".into(), t.into());
                    e
                })?;
            if i == 0 {
                node.attrs.insert("transform".into(), matrix.svg(at)?);
            }
            frames.push(components);
            rows.push(commands);
        }
        if rows[0].is_empty()
            || rows.iter().any(|r| {
                r.len() != rows[0].len()
                    || r.iter()
                        .zip(&rows[0])
                        .any(|(a, b)| a.0 != b.0 || a.1.len() != b.1.len())
            })
        {
            rows = decompose(&frames)
        }
        if rows.iter().all(|row| row == &rows[0]) {
            return Ok(());
        }
        let tag = format!(
            "{}animateTransform",
            &node.name[..node.name.len() - node.local().len()]
        );
        for (j, (kind, _)) in rows[0].iter().enumerate() {
            let identity = if kind == "scale" { 1. } else { 0. };
            if rows
                .iter()
                .all(|row| row[j].1.iter().all(|n| *n == identity))
            {
                continue;
            }
            let mut child = Node::new(&tag, at);
            child
                .attrs
                .insert("attributeName".into(), "transform".into());
            child.attrs.insert("type".into(), kind.clone());
            if !node.children.is_empty() {
                child.attrs.insert("additive".into(), "sum".into());
            }
            let values = rows
                .iter()
                .map(|r| {
                    r[j].1
                        .iter()
                        .copied()
                        .map(decimal)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect::<Vec<_>>()
                .join(";");
            child.attrs.insert("values".into(), values);
            child.attrs.extend(timing.clone());
            node.children.push(child);
        }
        Ok(())
    }
    pub(crate) fn transform_query(
        &mut self,
        name: &str,
        args: Vec<Value>,
        at: usize,
    ) -> Result<Value> {
        if !args.is_empty() {
            return Err(Error::new(
                at,
                "E_TYPE",
                "Current transform queries take no arguments",
            ));
        }
        if !self.canvas_active {
            return Err(Error::new(
                at,
                "E_TYPE",
                "Query the current transform inside an svg canvas",
            ));
        }
        self.charge(at, 16, 768)?;
        let mut result = Matrix::default();
        for index in (0..self.parents.len()).rev() {
            self.charge(at, 16, 768)?;
            let node = &self.parents[index];
            if let Some(text) = node
                .attrs
                .get("transform")
                .filter(|_| node.namespace == SVG)
            {
                let offset = node.offsets.get("transform").copied().unwrap_or(node.at);
                let parse = || {
                    Matrix::parse(text, offset).map_err(|mut e| {
                        e.code = "E_SVG_VALUE".into();
                        e
                    })
                };
                let mut cost = text.chars().count();
                let m = if let Some((t, i, shared)) =
                    self.sample.filter(|_| !node.children.is_empty())
                {
                    let mut list = Vec::new();
                    for track in node
                        .children
                        .iter()
                        .take_while(|c| c.local() == "animateTransform")
                    {
                        let Some(v) = track.attrs.get("values") else {
                            break;
                        };
                        let rows: Vec<_> = v.split(';').collect();
                        let times: Vec<f64> = if let Some(s) = track.attrs.get("keyTimes") {
                            s.split(';').filter_map(|n| n.parse().ok()).collect()
                        } else {
                            (0..rows.len())
                                .map(|j| j as f64 / (rows.len() - 1) as f64)
                                .collect()
                        };
                        if times.len() != rows.len() || times.len() < 2 {
                            break;
                        }
                        let j = if shared && times.get(i) == Some(&t) {
                            i
                        } else {
                            times.partition_point(|x| *x <= t).saturating_sub(1)
                        };
                        let k = (j + 1).min(times.len() - 1);
                        let frac = if t == times[j] || j == k {
                            0.
                        } else {
                            (t - times[j]) / (times[k] - times[j])
                        };
                        let nums = |s: &str| {
                            s.split_whitespace()
                                .filter_map(|n| n.parse::<f64>().ok())
                                .collect::<Vec<_>>()
                        };
                        let data = nums(rows[j])
                            .into_iter()
                            .zip(nums(rows[k]))
                            .map(|(a, b)| (1. - frac) * a + frac * b)
                            .collect();
                        list.push((track.attrs["type"].clone(), data));
                    }
                    if !list.is_empty() {
                        cost = list.len() * 16;
                        Matrix::compose(&list, at)?
                    } else {
                        parse()?
                    }
                } else {
                    parse()?
                };
                self.charge(at, cost, 768)?;
                result = m.mul(&result, at)?;
            }
            if name == "getLocalMatrix" {
                break;
            }
        }
        Ok(Value::Matrix(Rc::new(result)))
    }
}
