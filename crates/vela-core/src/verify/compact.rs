//! Propose cheaper linear tracks on a subgrid of the original clock. A
//! float screen only rejects expensive proposals. Acceptance uses exact
//! inequalities on two independently decoded SVGs and rechecks the goals.
use super::{artifact::Scene, evaluate, number::*, proof, Claim, Scope};
use crate::{serialize, Node, Vm};
use num_traits::{ToPrimitive, Zero};
use serde_json::json;
use sha2::{Digest, Sha256};

fn plausible(scene: &Scene, stride: usize, limit: f64) -> bool {
    for c in scene.circles.values().filter(|c| c.duration.is_some()) {
        if !(c.pts.len() - 1).is_multiple_of(stride) {
            return false;
        }
        for j in 0..c.pts.len() - 1 {
            if j % stride == 0 {
                continue;
            }
            let left = j - j % stride;
            let t = (j % stride) as f64 / stride as f64;
            for ((value, a), b) in c.pts[j].iter().zip(&c.pts[left]).zip(&c.pts[left + stride]) {
                let x = |q: &Q| q.to_f64().unwrap_or(f64::NAN);
                if (x(value) - (x(a) * (1. - t) + x(b) * t)).abs() > limit {
                    return false;
                }
            }
        }
    }
    true
}
// Split at the worst interpolated point across all moving centers. Work
// only with emitted keys, so callback execution is completely unchanged.
enum Grid {
    Uniform(usize),
    Adaptive(Vec<usize>),
}
impl Grid {
    fn adaptive(scene: &Scene, n: usize, limit: f64) -> Option<Self> {
        let curves = scene
            .circles
            .values()
            .filter(|c| c.duration.is_some())
            .map(|c| {
                if c.pts.len() != n + 1 {
                    return None;
                }
                c.pts
                    .iter()
                    .map(|[x, y]| Some([x.to_f64()?, y.to_f64()?]))
                    .collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()?;
        let mut work = 500_000usize;
        let mut keep = vec![0, n];
        let mut spans = vec![(0, n)];
        while let Some((l, r)) = spans.pop() {
            let mut worst = limit * limit;
            let mut split = None;
            for i in l + 1..r {
                work = work.checked_sub(curves.len())?;
                let u = (i - l) as f64 / (r - l) as f64;
                for c in &curves {
                    let error = |k: usize| c[i][k] - (c[l][k] + u * (c[r][k] - c[l][k]));
                    let d = error(0).powi(2) + error(1).powi(2);
                    if !d.is_finite() {
                        return None;
                    }
                    if d > worst {
                        worst = d;
                        split = Some(i)
                    }
                }
            }
            if let Some(i) = split {
                keep.push(i);
                spans.extend([(l, i), (i, r)]);
            }
        }
        keep.sort_unstable();
        keep.windows(3)
            .any(|p| p[1] - p[0] != p[2] - p[1])
            .then_some(Self::Adaptive(keep))
    }
    fn contains(&self, i: usize) -> bool {
        match self {
            Self::Uniform(stride) => i.is_multiple_of(*stride),
            Self::Adaptive(keep) => keep.binary_search(&i).is_ok(),
        }
    }
}
fn proposal(nodes: &[Node], grid: &Grid, digits: usize) -> Option<Vec<Node>> {
    let mut candidate = nodes.to_vec();
    let [root] = candidate.as_mut_slice() else {
        return None;
    };
    for c in &mut root.children {
        for a in &mut c.children {
            let source = a.attrs.get_mut("values")?;
            let values = source
                .split(';')
                .enumerate()
                .filter(|(i, _)| grid.contains(*i))
                .map(|(_, s)| s)
                .map(|s| {
                    let v = s.trim().parse::<f64>().ok()?;
                    if !v.is_finite() || v.abs() > 1e12 {
                        return None;
                    }
                    let rounded = format!("{v:.digits$}");
                    let compact = rounded.trim_end_matches('0').trim_end_matches('.');
                    Some(
                        if compact.len() >= s.len() {
                            s
                        } else if compact == "-0" {
                            "0"
                        } else {
                            compact
                        }
                        .to_owned(),
                    )
                })
                .collect::<Option<Vec<_>>>()?;
            *source = values.join(";");
            if let Grid::Adaptive(keep) = grid {
                let n = *keep.last()? as f64;
                let times = keep
                    .iter()
                    .map(|&i| {
                        format!("{:.9}", i as f64 / n)
                            .trim_end_matches('0')
                            .trim_end_matches('.')
                            .to_owned()
                    })
                    .collect::<Vec<_>>()
                    .join(";");
                a.attrs.insert("keyTimes".into(), times);
            }
        }
    }
    Some(candidate)
}

// On the union grid both curves are affine per segment. The squared
// distance is convex and attains its maximum at a knot of one curve.
fn certify(old: &Scene, new: &Scene, limit: &Q) -> Option<(Q, usize, usize)> {
    if old.scale != new.scale || old.circles.len() != new.circles.len() {
        return None;
    }
    let mut max = Q::zero();
    let (mut before, mut after) = (0, 0);
    for (id, c) in &old.circles {
        let d = new.circles.get(id)?;
        if c.r != d.r || c.duration != d.duration {
            return None;
        }
        if c.duration.is_none() {
            if c.pts != d.pts {
                return None;
            }
            continue;
        }
        if d.pts.len() < 2 || d.pts.len() > c.pts.len() {
            return None;
        }
        before += c.pts.len();
        after += d.pts.len();
        for t in c.times.iter().chain(&d.times) {
            let (p, _) = c.sample(t);
            let (q, _) = d.sample(t);
            max = max.max((&p[0] - &q[0]).pow(2) + (&p[1] - &q[1]).pow(2));
        }
    }
    max *= old.scale.pow(2);
    (max <= limit.pow(2)).then_some((max, before, after))
}

impl Vm {
    fn accepts_motion(&mut self, svg: &[u8], claims: &[Claim], fuel: &mut usize) -> bool {
        let data = proof::Media::new(Some(svg), None);
        let evidence = evaluate::Evidence::new(Some(svg), None);
        let mut reports = std::collections::HashMap::new();
        for c in claims {
            let report = proof::check(self, c, &data, &evidence, fuel);
            if report["status"] != "proved" {
                return false;
            }
            reports.insert(report["proof_key"].as_str().unwrap().to_owned(), report);
        }
        self.verification.candidate_proofs = reports;
        true
    }
    pub(crate) fn compact_verified(&mut self, bytes: &mut Vec<u8>) {
        if self.options.optimization != 2 || self.opaque {
            return;
        }
        let goals: Vec<_> = self
            .verification
            .spec
            .claims
            .iter()
            .filter(|c| c.scope == Scope::Artifact && proof::depends_on_svg(c))
            .cloned()
            .collect();
        if goals.is_empty() {
            return;
        }
        let Ok(scene) = Scene::read(bytes) else {
            return;
        };
        let Some(n) = scene
            .circles
            .values()
            .filter(|c| c.duration.is_some())
            .map(|c| c.pts.len() - 1)
            .min()
        else {
            return;
        };
        // Explicit keyframes and author-specified keyTimes are immutable.
        if self
            .nodes
            .iter()
            .flat_map(|r| &r.children)
            .flat_map(|n| &n.children)
            .any(|a| !a.sampled_values || a.attrs.contains_key("keyTimes"))
        {
            return;
        }
        let limit = self.options.visual_error.unwrap_or(0.15);
        if !limit.is_finite() || limit <= 0. {
            return;
        }
        let limit_q = crate::svg::seconds(limit);
        let scale = scene.scale.to_f64().unwrap_or(f64::INFINITY);
        let digits = ((scale / limit).log10().ceil() + 1.).clamp(1., 12.) as usize;
        let mut fuel = self.options.verification_steps;
        let mut attempts = 0;
        let mut original_checked = false;
        let mut strides: Vec<_> = (2..=n)
            .rev()
            .filter(|s| n % s == 0 && plausible(&scene, *s, limit / scale))
            .take(4)
            .collect();
        strides.push(1);
        let adaptive = Grid::adaptive(&scene, n, limit / scale * 0.9);
        for grid in adaptive
            .into_iter()
            .chain(strides.into_iter().map(Grid::Uniform))
        {
            let stride = match &grid {
                Grid::Uniform(k) => json!(k),
                Grid::Adaptive(_) => json!(null),
            };
            let Some(nodes) = proposal(&self.nodes, &grid, digits) else {
                continue;
            };
            let candidate = serialize(&nodes).into_bytes();
            if candidate.len() >= bytes.len() {
                continue;
            }
            if !original_checked {
                if !self.accepts_motion(bytes, &goals, &mut fuel) {
                    return;
                }
                original_checked = true;
            }
            attempts += 1;
            let source_id = format!("{:x}", Sha256::digest(&*bytes));
            let output_id = format!("{:x}", Sha256::digest(&candidate));
            let key = format!(
                "linear-v2/{source_id}/{output_id}/{stride}/{}",
                limit.to_bits()
            );
            let cache = self.options.baseline.is_none() && crate::incremental::enabled(self);
            if cache {
                let prior = crate::incremental::product_get(self, "linear_bound", key.as_bytes())
                    .and_then(|v| serde_json::from_slice::<serde_json::Value>(&v).ok())
                    .filter(|r| {
                        r["source_svg"] == source_id
                            && r["output_svg"] == output_id
                            && r["budget_px"] == limit
                            && r["stride"] == stride
                    });
                if let Some(mut evidence) = prior {
                    if !self.accepts_motion(&candidate, &goals, &mut fuel) {
                        continue;
                    }
                    evidence["cached"] = json!(true);
                    self.verification.optimization = evidence;
                    self.nodes = nodes;
                    *bytes = candidate;
                    return;
                }
            }
            let Ok(updated) = Scene::read(&candidate) else {
                continue;
            };
            let Some((max, original_knots, retained_knots)) = certify(&scene, &updated, &limit_q)
            else {
                continue;
            };
            if !self.accepts_motion(&candidate, &goals, &mut fuel) {
                continue;
            }
            self.verification.optimization = json!({"status":"accepted","method":"linear_union_knots",
                "source_svg":source_id,"output_svg":output_id,"cached":false,
                "before_bytes":bytes.len(),"after_bytes":candidate.len(),"before_knots":original_knots,
                "after_knots":retained_knots,"stride":stride,"attempts":attempts,"budget_px":limit,
                "maximum_squared_error":max.to_string(),"maximum_error_px_approx":max.to_f64().map(f64::sqrt)});
            if cache {
                crate::incremental::product_put(
                    self,
                    "linear_bound",
                    key.as_bytes(),
                    serde_json::to_vec(&self.verification.optimization).unwrap(),
                )
            }
            *bytes = candidate;
            self.nodes = nodes;
            return;
        }
        self.verification.optimization = json!({"status":"retained","attempts":attempts,"before_bytes":bytes.len(),"after_bytes":bytes.len()});
    }
}
