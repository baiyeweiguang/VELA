//! Factor adjacent mesh paths in final paint order. The visibility kernel
//! still sees the entire scene. Only the encoding of its results changes.
use super::*;
use crate::render::encoding::{LocalContour, Offset};
use std::collections::HashMap;

mod nested;
mod similarity;
use similarity::Similarity;

#[derive(PartialEq)]
enum Movement {
    Translation(Vec<Offset>),
    Similarity(Similarity),
}

#[derive(PartialEq)]
struct Motion {
    movement: Movement,
    stamps: Vec<String>,
    timing: Attrs,
    linear: bool,
}

// Compare just the first interval before parsing a whole sequence of
// contours. Classify using the full basis so an initial hold or translation
// followed by a rotation uses exactly the same rounding as the final pass.
fn movement(scene: &Scene, matrices: &[Matrix], limit: usize) -> Option<Movement> {
    let changes_basis = matrices.iter().any(|m| m[..3] != matrices[0][..3]);
    let matrices = &matrices[..limit.min(matrices.len())];
    let (camera, lens) = scene.pose(0);
    if !lens.ortho {
        return None;
    }
    let [right, up, _] = camera_axes(&camera).ok()?;
    let project = |v| [lens.fx * dot(right, v), -lens.fy * dot(up, v)];
    let movement = if changes_basis {
        Movement::Similarity(Similarity::project(scene, matrices, project)?)
    } else {
        let scale = 10f64.powi(scene.digits);
        let mut offsets = Vec::with_capacity(matrices.len());
        for (i, matrix) in matrices.iter().enumerate() {
            if scene.pose(i) != (camera, lens) {
                return None;
            }
            let delta = sub(matrix[3], matrices[0][3]);
            let xy = project(delta);
            if xy
                .iter()
                .any(|x| !(x * scale).is_finite() || (x * scale).abs() > (1u64 << 53) as f64)
            {
                return None;
            }
            offsets.push(xy.map(|x| (x * scale).round_ties_even() as i128));
        }
        if offsets.iter().all(|p| *p == [0, 0]) {
            return None;
        }
        Movement::Translation(offsets)
    };
    Some(movement)
}

// An extra match can only trigger verification. The final pass still checks
// every sample and every paint boundary, including panels and generated nodes.
pub(super) fn neighbors(vm: &mut Vm, scene: &Scene, tracks: &[Track]) -> Result<Vec<bool>> {
    vm.charge(
        scene.at,
        tracks.len() * 12,
        scene.shapes.len() + tracks.len() * 192,
    )?;
    let mut possible = vec![false; scene.shapes.len()];
    let mut previous: [Option<(usize, Option<Movement>)>; 4] = Default::default();
    for track in tracks {
        let i = track.key.shape;
        let shape = &scene.shapes[i];
        let Some(id) = shape.motion else { continue };
        if shape.kind != Kind::Mesh {
            continue;
        }
        let matrices = &scene.transforms[scene.motions[id].track];
        if matrices.len() != track.values.len() || matrices.len() < 2 {
            continue;
        }
        let hint = movement(scene, matrices, 2);
        let last = &mut previous[paint_layer(track)];
        if let Some((j, other)) = last {
            if hint == *other {
                possible[*j] = true;
                possible[i] = true;
            }
        }
        *last = Some((i, hint));
    }
    Ok(possible)
}

impl Motion {
    fn projected(scene: &Scene, track: &Track) -> Option<Self> {
        let clock = track.clock.as_ref()?;
        let shape = &scene.shapes[track.key.shape];
        let matrices = &scene.transforms[scene.motions[shape.motion?].track];
        // Refined tracks may no longer correspond to the authored poses.
        if matrices.len() != track.values.len() || clock.times.windows(2).any(|p| p[0] >= p[1]) {
            return None;
        }
        let movement = movement(scene, matrices, matrices.len())?;
        let stamps = (0..matrices.len())
            .map(|i| {
                if track.linear && clock.times.is_empty() {
                    crate::builtins::decimal(clock.time(i))
                } else {
                    clock.stamp(i)
                }
            })
            .collect();
        Some(Self {
            movement,
            stamps,
            timing: clock.attributes(true),
            linear: track.linear,
        })
    }
}

fn geometry(n: &Node) -> bool {
    n.attrs
        .get("attributeName")
        .is_some_and(|v| v == "transform" || v == "d")
}

fn key_count(n: &Node) -> usize {
    n.attrs["values"].bytes().filter(|&b| b == b';').count() + 1
}

fn size(n: &Node) -> usize {
    3 + n.name.len()
        + n.attrs
            .iter()
            .map(|(k, v)| k.len() + 4 + v.len())
            .sum::<usize>()
}

struct Run {
    slack: f64,
    motion: Motion,
    start: usize,
    replacements: Vec<Option<Node>>,
}

impl Run {
    fn finish(self, vm: &mut Vm, out: &mut Vec<Node>, runs: &mut Vec<nested::Group>) -> Result<()> {
        if self.replacements.len() < 2 {
            return Ok(());
        }
        let nodes = &out[self.start..];
        let at = nodes[0].at;
        let motion = &self.motion;
        let series = match &motion.movement {
            Movement::Translation(offsets) => vec![(
                "translate",
                encoding::offset_track(
                    offsets,
                    &motion.stamps,
                    vm.options.projection_digits,
                    motion.linear,
                ),
            )],
            Movement::Similarity(sim) => sim.tracks(&motion.stamps, motion.linear),
        };
        if series.is_empty() {
            return Ok(());
        }
        let mut transforms = Vec::new();
        for (kind, track) in series {
            if track.cost() > vm.limits.string {
                return Ok(());
            }
            let mut child = series_node(
                vm,
                at,
                "animateTransform",
                "transform",
                track,
                &motion.timing,
            )?;
            child.attrs.insert("type".into(), kind.into());
            if !transforms.is_empty() {
                child.attrs.insert("additive".into(), "sum".into());
            }
            transforms.push(child);
        }
        // Only animation children change. Removing the last child also
        // converts the parent path to a self-closing element.
        let old = nodes
            .iter()
            .flat_map(|n| &n.children)
            .filter(|n| geometry(n));
        let new = self.replacements.iter().flatten().chain(&transforms);
        if new.clone().map(size).sum::<usize>() + 7 >= old.clone().map(size).sum::<usize>() {
            return Ok(());
        }
        let keys = vm.svg_stats.entry("output_keys".into()).or_default();
        *keys = keys.saturating_sub(old.map(key_count).sum::<usize>())
            + new.map(key_count).sum::<usize>();
        let mut group = Node::new("g", at);
        group.children = transforms;
        for (mut node, anim) in out.drain(self.start..).zip(self.replacements) {
            group.trace.push(node.trace[0]);
            node.children.retain(|c| !geometry(c));
            node.children.extend(anim);
            group.children.push(node);
        }
        if group.children[1].name == "animateTransform" {
            runs.push(nested::Group {
                index: out.len(),
                motion: self.motion,
                slack: self.slack,
            });
        }
        out.push(group);
        Ok(())
    }
}

// Keep only alternate encodings, not the full sampled scene. Projection
// order is unique before paths are split into paint layers.
#[derive(Default)]
pub(super) struct Candidates(HashMap<usize, (Motion, Option<Node>, f64)>);

impl Candidates {
    pub(super) fn consider(
        &mut self,
        vm: &mut Vm,
        scene: &Scene,
        style: &ShapeStyle,
        node: &Node,
        track: &Track,
    ) -> Result<()> {
        let shape = &scene.shapes[track.key.shape];
        if node.name != "path"
            || shape.kind != Kind::Mesh
            || shape.paint_server
            || style.style.contains_key("id")
            || !plain_mesh(style, node)
            || !node.children.iter().any(geometry)
        {
            return Ok(());
        }
        vm.charge(node.at, track.values.len() * 10, track.values.len() * 256)?;
        let Some(motion) = Motion::projected(scene, track) else {
            return Ok(());
        };
        let mut slack = 0.;
        let contour = match &motion.movement {
            Movement::Translation(offsets) => encoding::local_contours(
                vm,
                node.at,
                &track.values,
                offsets,
                &motion.stamps,
                motion.linear,
            )?,
            Movement::Similarity(sim) => {
                // Scaling a projected outline would also scale its stroke width.
                if (sim.scales() && node.attrs.get("stroke").is_none_or(|s| s != "none"))
                    || !sim.matches(vm, node.at, track, &mut slack)?
                {
                    return Ok(());
                }
                LocalContour::Fixed
            }
        };
        let anim = match contour {
            LocalContour::Unsupported => return Ok(()),
            LocalContour::Fixed => None,
            LocalContour::Changing(series) => {
                if series.cost() > vm.limits.string {
                    return Ok(());
                }
                Some(series_node(
                    vm,
                    node.at,
                    "animate",
                    "d",
                    series,
                    &motion.timing,
                )?)
            }
        };
        self.0.insert(node.projection_order, (motion, anim, slack));
        Ok(())
    }

    pub(super) fn factor(
        &mut self,
        vm: &mut Vm,
        scene: &Scene,
        styles: &[ShapeStyle],
        layer: Vec<Node>,
    ) -> Result<Vec<Node>> {
        if self.0.is_empty() {
            return Ok(layer);
        }
        let mut out = Vec::with_capacity(layer.len());
        let mut runs = Vec::new();
        let mut run: Option<Run> = None;
        for node in layer {
            let local = if node.projected {
                self.0.remove(&node.projection_order)
            } else {
                None
            };
            if run
                .as_ref()
                .is_some_and(|r| local.as_ref().is_none_or(|(m, _, _)| *m != r.motion))
            {
                run.take().unwrap().finish(vm, &mut out, &mut runs)?;
            }
            if let Some((motion, anim, slack)) = local {
                let r = run.get_or_insert_with(|| Run {
                    motion,
                    slack,
                    start: out.len(),
                    replacements: Vec::new(),
                });
                r.slack = r.slack.min(slack);
                r.replacements.push(anim);
            }
            out.push(node);
        }
        if let Some(r) = run {
            r.finish(vm, &mut out, &mut runs)?;
        }
        nested::factor(vm, scene, styles, out, runs)
    }
}
