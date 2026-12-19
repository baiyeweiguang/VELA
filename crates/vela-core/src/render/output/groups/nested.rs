//! One extra level, only for neighboring groups already profitable on their own.
use super::*;
use crate::builtins::decimal;

pub(super) struct Group {
    pub index: usize,
    pub motion: Motion,
    pub slack: f64,
}

struct Orbit {
    outer: Vec<f64>,
    spin: Vec<f64>,
    center: [f64; 2],
}

fn rotate([x, y]: [f64; 2], angle: f64) -> [f64; 2] {
    let (s, c) = crate::math::sincos(angle.to_radians());
    [c * x - s * y, s * x + c * y]
}

// The first nontrivial angular step often rules out an orbit before
// projecting an entire parent track. A match is only a hint.
fn first_step(scene: &Scene, source: usize) -> Option<f64> {
    let matrices = &scene.transforms[scene.motions[scene.shapes[source].motion?].track];
    let (camera, lens) = scene.pose(0);
    let [right, up, _] = camera_axes(&camera).ok()?;
    let project = |m: &Matrix| {
        let v = sub(m[3], camera.eye);
        [lens.fx * dot(right, v), -lens.fy * dot(up, v)]
    };
    let [x, y] = project(&matrices[0]);
    let [a, b] = project(matrices.get(1)?);
    Some(paths::round_decimal(
        (x * b - y * a).atan2(x * a + y * b).to_degrees(),
        7,
    ))
}

impl Group {
    fn orbit(&self, scene: &Scene, style: &ShapeStyle, source: usize) -> Option<Orbit> {
        let Movement::Similarity(sim) = &self.motion.movement else {
            return None;
        };
        if sim.scales() {
            return None;
        }
        let matrices = &scene.transforms[scene.motions[scene.shapes[source].motion?].track];
        let (camera, lens) = scene.pose(0);
        let [right, up, _] = camera_axes(&camera).ok()?;
        let project = |v| [lens.fx * dot(right, v), -lens.fy * dot(up, v)];
        let [x, y] = project(sub(matrices[0][3], camera.eye));
        let [cx, cy] = sim.pivot;
        let center = [cx + x, cy + y].map(|v| paths::round_decimal(v, 6));
        let p = [center[0] - cx, center[1] - cy];
        let radius = p[0].hypot(p[1]);
        if !radius.is_finite() || radius < 1e-6 {
            return None;
        }
        // Prefer the authored parent. Without one, try just the angular
        // displacement of the first local origin. Never search pairs of paths.
        let parent = style.parent_track.and_then(|id| {
            let track = &scene.transforms[id];
            if track.len() != matrices.len() {
                return None;
            }
            Similarity::project(scene, track, project)
                .filter(|s| !s.scales() && s.poses.iter().all(|v| v.delta == [0., 0.]))
        });
        let mut outer = Vec::with_capacity(matrices.len());
        let mut spin = Vec::with_capacity(matrices.len());
        let mut previous = 0.;
        let mut prev_total = 0.;
        let mut error: f64 = 0.;
        let mut bend: f64 = 0.;
        for (i, pose) in sim.poses.iter().enumerate() {
            let angle = if let Some(parent) = &parent {
                parent.poses[i].degrees
            } else {
                let [a, b] = project(sub(matrices[i][3], camera.eye));
                let raw =
                    paths::round_decimal((x * b - y * a).atan2(x * a + y * b).to_degrees(), 9);
                raw + 360. * ((previous - raw) / 360.).round_ties_even()
            };
            if !angle.is_finite() || (angle - previous).abs() >= 180. {
                return None;
            }
            // R(outer) * rotate_about(p,spin) has translation
            // R(outer)p - R(total)p. Bound its deviation from the old
            // linear translation both at keys and between keys.
            let [a, b] = rotate(p, angle);
            let [u, v] = rotate(p, pose.degrees);
            let diff = (a - u - pose.delta[0]).hypot(b - v - pose.delta[1]);
            if !diff.is_finite() {
                return None;
            }
            error = error.max(diff);
            if self.motion.linear {
                bend = bend.max(
                    radius
                        * ((angle - previous).to_radians().powi(2)
                            + (pose.degrees - prev_total).to_radians().powi(2))
                        / 8.,
                );
            }
            if error + bend > self.slack {
                return None;
            }
            previous = angle;
            prev_total = pose.degrees;
            outer.push(angle);
            spin.push(pose.degrees - angle);
        }
        if outer.iter().all(|&a| a == 0.) || spin.iter().all(|&a| a == 0.) {
            return None;
        }
        Some(Orbit {
            outer,
            spin,
            center,
        })
    }

    fn rotation(
        &self,
        vm: &mut Vm,
        at: usize,
        angles: &[f64],
        [x, y]: [f64; 2],
    ) -> Result<Option<Node>> {
        let pivot = format!("{} {}", decimal(x), decimal(y));
        let values = angles
            .iter()
            .map(|&a| format!("{} {pivot}", decimal(a)))
            .collect::<Vec<_>>();
        let series = encoding::holds(&values, &self.motion.stamps, !self.motion.linear);
        if series.cost() > vm.limits.string {
            return Ok(None);
        }
        let mut n = series_node(
            vm,
            at,
            "animateTransform",
            "transform",
            series,
            &self.motion.timing,
        )?;
        n.attrs.insert("type".into(), "rotate".into());
        Ok(Some(n))
    }
}

pub(super) fn factor(
    vm: &mut Vm,
    scene: &Scene,
    styles: &[ShapeStyle],
    nodes: Vec<Node>,
    groups: Vec<Group>,
) -> Result<Vec<Node>> {
    if groups.len() < 2 {
        return Ok(nodes);
    }
    let mut plans = Vec::new();
    for run in groups.chunk_by(|a, b| a.index + 1 == b.index) {
        if run.len() < 2 {
            continue;
        }
        let first = |g: &Group| &nodes[g.index].children[0].attrs;
        let steps: Vec<_> = run
            .iter()
            .map(|g| first_step(scene, nodes[g.index].trace[0]))
            .collect();
        let mut orbits = Vec::with_capacity(run.len());
        for (i, g) in run.iter().enumerate() {
            let node = &nodes[g.index];
            let source = node.trace[0];
            vm.charge(node.at, g.motion.stamps.len() * 4, 128)?;
            // Exact matching includes times, interpolation and repeat attributes.
            let same_step = (i > 0 && steps[i - 1] == steps[i])
                || (i + 1 < run.len() && steps[i + 1] == steps[i]);
            if !same_step
                || (i > 0 && first(&run[i - 1]) == first(g))
                || (i + 1 < run.len() && first(&run[i + 1]) == first(g))
            {
                orbits.push(None);
            } else {
                vm.charge(
                    node.at,
                    g.motion.stamps.len() * 24,
                    g.motion.stamps.len() * 80,
                )?;
                orbits.push(g.orbit(scene, &styles[source], source));
            }
        }
        let mut i = 0;
        while i < run.len() {
            let g = &run[i];
            let mut j = i + 1;
            while j < run.len()
                && match (&orbits[i], &orbits[j]) {
                    (None, None) => first(g) == first(&run[j]),
                    (Some(a), Some(b)) => {
                        a.outer == b.outer
                            && g.motion.stamps == run[j].motion.stamps
                            && g.motion.linear == run[j].motion.linear
                            && g.motion.timing == run[j].motion.timing
                    }
                    _ => false,
                }
            {
                j += 1
            }
            if j - i >= 2 {
                let start = g.index;
                let at = nodes[start].at;
                let mut inner = Vec::new();
                let outer = if let Some(orbit) = &orbits[i] {
                    let Movement::Similarity(sim) = &g.motion.movement else {
                        unreachable!()
                    };
                    for (item, o) in run[i..j].iter().zip(orbits[i..j].iter().flatten()) {
                        vm.charge(
                            at,
                            item.motion.stamps.len() * 4,
                            item.motion.stamps.len() * 256,
                        )?;
                        if let Some(n) =
                            item.rotation(vm, nodes[item.index].at, &o.spin, o.center)?
                        {
                            inner.push(n)
                        }
                    }
                    if inner.len() != j - i {
                        i = j;
                        continue;
                    }
                    g.rotation(vm, at, &orbit.outer, sim.pivot)?
                } else {
                    Some(nodes[start].children[0].clone())
                };
                if let Some(parent) = outer {
                    let count = if inner.is_empty() { 1 } else { 2 };
                    let old = nodes[start..start + j - i]
                        .iter()
                        .flat_map(|n| &n.children[..count]);
                    let new = inner.iter().chain([&parent]);
                    if new.clone().map(size).sum::<usize>() + 7
                        < old.clone().map(size).sum::<usize>()
                    {
                        let keys = vm.svg_stats.entry("output_keys".into()).or_default();
                        *keys = keys.saturating_sub(old.map(key_count).sum::<usize>())
                            + new.map(key_count).sum::<usize>();
                        plans.push((start, j - i, parent, inner));
                    }
                }
            }
            i = j;
        }
    }
    if plans.is_empty() {
        return Ok(nodes);
    }
    let mut out = Vec::with_capacity(nodes.len());
    let mut iter = nodes.into_iter();
    let mut pos = 0;
    for (start, len, parent, inner) in plans {
        out.extend(iter.by_ref().take(start - pos));
        let mut wrapper = Node::new("g", parent.at);
        wrapper.children.push(parent);
        let mut spins = inner.into_iter();
        for mut child in iter.by_ref().take(len) {
            child.children.remove(0);
            if let Some(spin) = spins.next() {
                child.children[0] = spin;
            } else {
                child.children[0].attrs.shift_remove("additive");
            }
            wrapper.trace.push(child.trace[0]);
            wrapper.children.push(child);
        }
        out.push(wrapper);
        pos = start + len;
    }
    out.extend(iter);
    Ok(out)
}
