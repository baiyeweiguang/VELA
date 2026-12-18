//! Evaluate a space once into world-space primitives and sampled camera poses.
//! Drawing statements can call back into the VM during collection. A subframe
//! render uses only the resulting frozen arrays and never repeats a callback.

mod cache;
mod camera;
mod clock;
mod exact;
mod faces;
mod materials;
mod mesh;
mod panels;
mod shapes;
mod transform;

use crate::render::{self, Bounds, Camera, Lens, Matrix, Scene, V3};
use crate::syntax::{Block, Field};
use crate::{Attrs, Env, Error, Flow, Node, Result, Value, Vm};
use indexmap::IndexMap;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::LazyLock,
};
use transform::{rotation, IDENTITY};

pub(crate) use camera::{live_project, project_point, viewport};
pub(crate) use clock::Orbit;
pub(crate) use exact::ExactSum;
pub(crate) use faces::face_normal;
pub(crate) use materials::ShadowLight;
pub(crate) use mesh::unpack;
pub(crate) use panels::{panel_nodes, Panel};

const PARAM_RANGE: &str = "3D parameters must be finite numbers with absolute value at most 1e24";
fn invalid(at: usize, message: impl Into<String>) -> Error {
    Error::new(at, "E_3D", message)
}

fn decimal(input: &str, at: usize) -> Result<f64> {
    input
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.abs() <= 1e24)
        .ok_or_else(|| invalid(at, PARAM_RANGE))
}

fn scalar(value: &Value, at: usize) -> Result<f64> {
    match value {
        Value::Num(n) if n.abs() <= 1e24 => Ok(*n),
        Value::Str(s) => decimal(s, at),
        _ => Err(invalid(at, PARAM_RANGE)),
    }
}

fn count(value: &Value, min: usize, max: usize, at: usize) -> Result<usize> {
    let x = scalar(value, at)?;
    if x.trunc() != x || x < min as f64 || x > max as f64 {
        Err(invalid(
            at,
            format!("Expected an integer from {min} to {max}"),
        ))
    } else {
        Ok(x as usize)
    }
}

fn split_xyz(s: &str) -> Vec<&str> {
    static DELIMITER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[\s,]+").unwrap());
    DELIMITER.split(s.trim()).collect()
}

fn parse_components<const N: usize>(fields: &[&str], at: usize) -> Result<[f64; N]> {
    if fields.len() != N {
        return Err(invalid(at, format!("Expected {N} coordinate components")));
    }
    let mut result = [0.; N];
    for (x, s) in result.iter_mut().zip(fields) {
        *x = decimal(s, at)?;
    }
    Ok(result)
}

fn numbers<const N: usize>(values: &[Value], at: usize) -> Result<[f64; N]> {
    if values.len() != N {
        return Err(invalid(at, format!("Expected {N} coordinate components")));
    }
    let mut result = [0.; N];
    for (x, v) in result.iter_mut().zip(values) {
        *x = scalar(v, at)?;
    }
    Ok(result)
}

fn vector<const N: usize>(value: &Value, at: usize) -> Result<[f64; N]> {
    match value {
        Value::Array(a) => numbers(&a.borrow(), at),
        Value::Str(s) => parse_components(&split_xyz(s), at),
        _ => Err(invalid(at, format!("Expected {N} coordinate components"))),
    }
}

#[derive(Clone, Default)]
struct Fields {
    args: Vec<Value>,
    attrs: IndexMap<String, Value>,
    offsets: IndexMap<String, usize>,
}

impl Fields {
    fn put(&mut self, k: &str, v: Value, at: usize) {
        self.attrs.insert(k.into(), v);
        self.offsets.insert(k.into(), at);
    }
    fn pop(&mut self, key: &str) -> Option<Value> {
        self.attrs.shift_remove(key)
    }
    fn pos(&self, key: &str, at: usize) -> usize {
        self.offsets.get(key).copied().unwrap_or(at)
    }
    fn latest(&self, keys: &[&str], at: usize) -> usize {
        keys.iter()
            .filter_map(|k| self.offsets.get(*k))
            .copied()
            .max()
            .unwrap_or(at)
    }
    fn scalar(&mut self, key: &str, default: f64, at: usize) -> Result<f64> {
        self.pop(key)
            .map_or(Ok(default), |v| scalar(&v, self.pos(key, at)))
    }
    fn bind(
        &mut self,
        name: &str,
        signature: &str,
        defaults: Option<&[f64]>,
        at: usize,
    ) -> Result<Vec<Value>> {
        let keys: Vec<_> = signature.split_whitespace().collect();
        if self.args.len() > keys.len() {
            if keys.is_empty() {
                return Err(invalid(
                    at,
                    format!("{name} does not accept positional arguments. Use named attributes"),
                ));
            }
            return Err(invalid(
                at,
                format!(
                    "{name} accepts at most {} positional arguments ({signature}), got {}",
                    keys.len(),
                    self.args.len()
                ),
            ));
        }
        let positional = self.args.len();
        for (k, v) in keys.iter().zip(std::mem::take(&mut self.args)) {
            if self.attrs.contains_key(*k) {
                return Err(Error::new(
                    self.pos(k, at),
                    "E_DUP_ATTR",
                    format!("Attribute {k} conflicts with a positional argument"),
                ));
            }
            self.attrs.insert((*k).into(), v);
        }
        let missing: Vec<_> = keys
            .iter()
            .copied()
            .filter(|k| !self.attrs.contains_key(*k))
            .collect();
        if defaults.is_none() && !missing.is_empty() {
            return Err(invalid(
                at,
                format!("{name} is missing required fields {}", missing.join(" ")),
            ));
        }
        let mut values = Vec::new();
        for (i, k) in keys.iter().enumerate() {
            let pos = self.pos(k, at);
            let mut value = self
                .pop(k)
                .unwrap_or_else(|| Value::Num(defaults.unwrap()[i]));
            if defaults.is_some()
                || (i >= positional
                    && !name.starts_with('!')
                    && !matches!(name, "mesh" | "polygon" | "polyline"))
            {
                let n = scalar(&value, pos)?;
                if n <= 0. {
                    match *k {
                        "width" | "height" => {
                            return Err(invalid(pos, "Rectangle width and height must be positive"))
                        }
                        "rx" | "ry" | "r" => return Err(invalid(pos, "Radius must be positive")),
                        _ => {}
                    }
                }
                value = Value::Num(n);
            }
            values.push(value);
        }
        Ok(values)
    }
    fn reject(&self, at: usize) -> Result<()> {
        if let Some(k) = self.attrs.keys().next() {
            return Err(invalid(
                self.pos(k, at),
                format!("Unsupported 3D attribute {k}"),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ShapeStyle {
    pub file: usize,
    pub kind: String,
    pub style: Attrs,
    pub hidden_style: Attrs,
    pub label: String,
    pub clip_id: Option<String>,
    pub shadow: bool,
    pub receiver: bool,
    pub panel: Option<Panel>,
    pub motion_group: Option<usize>,
    pub scopes: Vec<usize>,
    pub calls: Vec<(String, usize)>,
}

#[derive(Clone)]
struct Scope {
    world: Rc<Vec<Matrix>>,
    local: Rc<Vec<Matrix>>,
    track: Option<usize>,
    group: bool,
    style: Attrs,
    text: Option<String>,
    scopes: Vec<usize>,
    motion_group: Option<usize>,
}

impl Default for Scope {
    fn default() -> Self {
        let id = Rc::new(vec![IDENTITY]);
        Self {
            world: id.clone(),
            local: id,
            track: None,
            group: false,
            style: Attrs::new(),
            text: None,
            scopes: vec![],
            motion_group: None,
        }
    }
}

#[derive(Default)]
pub struct Space {
    pub panel_count: usize,
    active: Option<Rc<RefCell<Collection>>>,
    panel: Option<Active>,
    last: Option<(Camera, Lens, Option<Bounds>)>,
}

type Active = Rc<RefCell<Collection>>;

#[derive(Default)]
struct Collection {
    scene: Scene,
    default_lens: Lens,
    scope: Scope,
    next_scope: usize,
    seen: HashSet<String>,
    started: bool,
    clock: Option<Orbit>,
    sample_index: Option<usize>,
    styles: Vec<ShapeStyle>,
    drawings: Vec<Drawing>,
    lighting: materials::Lighting,
    paints: Vec<Vec<String>>,
    colors: HashMap<Vec<String>, usize>,
    palette: HashMap<(Option<usize>, [u64; 3], String), usize>,
    cache: mesh::Cache,
}

impl Collection {
    fn new(vm: &Vm, at: usize) -> Result<Self> {
        let (bounds, clip) = viewport(vm, None, at)?;
        let (camera, default_lens) = camera::defaults(bounds, at)?;
        let (camera, lens, _) = vm.space.last.unwrap_or((camera, default_lens, None));
        Ok(Self {
            scene: Scene {
                at,
                camera,
                lens,
                viewport: clip.then_some(bounds),
                digits: vm.options.projection_digits as i32,
                ..Default::default()
            },
            default_lens,
            ..Default::default()
        })
    }
    fn pose(&self, i: usize) -> (Camera, Lens) {
        let mut camera = self
            .scene
            .cameras
            .get(i)
            .copied()
            .unwrap_or(self.scene.camera);
        let lens = self.scene.lenses.get(i).copied().unwrap_or(self.scene.lens);
        if let Some(clock) = &self.clock {
            if i != 0 && clock.angle != 0. {
                camera = render::orbit(&camera, rotation(clock.degrees(i)));
            }
        }
        (camera, lens)
    }
    fn finish(&mut self, vm: &mut Vm) -> Result<()> {
        if let Some(clock) = &self.clock {
            self.scene.orbit = Some(render::Orbit {
                angle: clock.angle,
                rotations: (1..=clock.samples)
                    .map(|i| rotation(clock.degrees(i)))
                    .collect(),
            });
        }
        let mut schedule = render::Schedule::default();
        if self.styles.iter().any(|s| s.receiver) {
            schedule.lights = self.lighting.shadows(self.scene.at)?;
        }
        let mut nodes = self.draw(vm, &schedule)?;
        let needs_ns = vm
            .actual_ns
            .last()
            .and_then(|a| a.get(""))
            .map(String::as_str)
            != Some(crate::svg::SVG);
        for node in &mut nodes {
            let index = node
                .trace
                .first()
                .copied()
                .ok_or_else(|| invalid(node.at, "Missing projected shape"))?;
            let drawing = self
                .drawings
                .get(index)
                .ok_or_else(|| invalid(node.at, "Missing drawing information"))?;
            let style = &self.styles[index];
            // A shared motion wrapper has one expansion per path, even
            // when every mesh came from the same statement in a loop.
            if node.trace.len() > 1 {
                let mut paths = node
                    .children
                    .split_off(node.children.len() - node.trace.len());
                for (path, &source) in paths.iter_mut().zip(&node.trace) {
                    self.drawings[source].apply(
                        path,
                        self.scene.shapes[source].at,
                        &self.styles[source],
                    );
                }
                drawing.apply(node, self.scene.shapes[index].at, style);
                node.children.extend(paths);
            } else {
                drawing.apply(node, self.scene.shapes[index].at, style);
            }
            if needs_ns {
                node.attrs.insert("xmlns".into(), crate::svg::SVG.into());
            }
            vm.count_node(node.at)
                .and_then(|()| vm.reserve_head(node))
                .map_err(|mut e| {
                    e.file = Some(style.file);
                    e.stack.clone_from(&style.calls);
                    e.call_files.clone_from(&drawing.call_files);
                    let mut position = vm.sources[style.file].position(node.at);
                    position["name"] = style.kind.clone().into();
                    e.details.insert("node".into(), position);
                    e
                })?;
        }
        if vm.options.strict_svg {
            validate_tree(&nodes, vm.parents.last())?;
        }
        // A scene is committed atomically. No projected child can be observed
        // until the entire batch has passed validation and budget checks.
        let start = vm.nodes.len();
        vm.nodes.extend(nodes);
        if vm.nodes.len() > start && vm.scope_ids.is_empty() {
            vm.step_references(start, false);
            vm.event("node", "!space3d", self.scene.at);
        }
        vm.space.last = Some((self.scene.camera, self.scene.lens, self.scene.viewport));
        Ok(())
    }
}

impl Vm {
    pub(crate) fn in_space(&self) -> bool {
        self.space.active.is_some()
    }

    pub(crate) fn in_scene(&self) -> bool {
        self.in_space() || self.space.panel.is_some()
    }

    // A repeated macro call is a new assembly even when it shares the
    // definition, actual arguments and call site with the previous call.
    pub(crate) fn space_expansion(
        &mut self,
        expand: impl FnOnce(&mut Vm) -> Result<()>,
    ) -> Result<()> {
        let Some(active) = self.space.active.clone() else {
            return expand(self);
        };
        {
            let mut scene = active.borrow_mut();
            scene.next_scope += 1;
            let id = scene.next_scope;
            scene.scope.scopes.push(id);
        }
        let result = expand(self);
        active.borrow_mut().scope.scopes.pop();
        result
    }

    pub(crate) fn space_setting(
        &mut self,
        name: &str,
        fields: &[Field],
        body: Option<&Block>,
        env: &Env,
        at: usize,
    ) -> Result<Flow> {
        if let Some(active) = self.space.active.clone() {
            if name == "!space3d" {
                return Err(invalid(at,"!space3d accepts only 3D primitives. Nested spaces and direct text output are unsupported"));
            }
            if active.borrow().scope.group {
                return Err(invalid(at, format!("{name} cannot appear inside a 3D g")));
            }
            let mut f = Fields::default();
            for (k, v, pos) in self.fields(fields, env)? {
                if let Some(k) = k {
                    f.put(&k, v, key_offset(fields, &k, pos));
                } else {
                    f.args.push(v)
                }
            }
            camera::configure(self, &active, name, f, at)?;
            return Ok(Flow::Next);
        }
        if name != "!space3d" {
            return Err(invalid(at, format!("Declare {name} inside !space3d")));
        }
        if !self.canvas_active || self.space.panel.is_some() {
            return Err(invalid(
                at,
                "!space3d must be a direct child of the root svg",
            ));
        }
        let start = self.options.profile3d.then(std::time::Instant::now);
        let active = Rc::new(RefCell::new(Collection::new(self, at)?));
        self.space.active = Some(active.clone());
        let sound_start = self.audio.events.len();
        let result = camera::header(self, &active, fields, env).and_then(|_| match body {
            Some(block) => self.execute(block, env, true),
            None => Err(invalid(at, "!space3d requires a child block")),
        });
        self.space.active = None;
        let kernel_before = self.render_timings.kernel;
        let finish = start.map(|start| {
            self.render_timings.collect += start.elapsed();
            std::time::Instant::now()
        });
        let result = result.and_then(|flow| active.borrow_mut().finish(self).map(|()| flow));
        if let Some(start) = finish {
            self.render_timings.assemble += start
                .elapsed()
                .saturating_sub(self.render_timings.kernel - kernel_before);
        }
        if result.is_err() {
            self.audio.events.truncate(sound_start);
        }
        result
    }

    pub(crate) fn space_text(&mut self, value: &Value, at: usize) -> Result<Flow> {
        let active = self
            .space
            .active
            .clone()
            .ok_or_else(|| invalid(at, "Expected a 3D text element"))?;
        let text = self.svg_value(value, at)?;
        let mut c = active.borrow_mut();
        let label=c.scope.text.as_mut().ok_or_else(||invalid(at,"!space3d accepts only 3D primitives. Nested spaces and direct text output are unsupported"))?;
        label.push_str(&text);
        Ok(Flow::Next)
    }
}

pub(crate) fn invoke(
    vm: &mut Vm,
    name: &str,
    args: Vec<Value>,
    _receiver: Value,
    at: usize,
) -> Result<Value> {
    match name {
        "camera.project" => live_project(vm, &args, at),
        "getCTM" | "getLocalMatrix" => {
            if !args.is_empty() {
                return Err(Error::new(
                    at,
                    "E_TYPE",
                    "Current transform queries take no arguments",
                ));
            }
            vm.charge(at, 16, 768)?;
            let active = vm
                .space
                .active
                .as_ref()
                .ok_or_else(|| {
                    Error::new(
                        at,
                        "E_TYPE",
                        "Query the current transform inside an svg canvas",
                    )
                })?
                .borrow();
            let poses = if name == "getCTM" {
                &active.scope.world
            } else {
                &active.scope.local
            };
            let index = active.sample_index.filter(|_| poses.len() > 1).unwrap_or(0);
            let data = transform::matrix_values(&poses[index]);
            Ok(Value::Matrix(Rc::new(crate::builtins::Matrix::new(
                data.to_vec(),
                at,
            )?)))
        }
        _ => Err(Error::new(
            at,
            "E_TYPE",
            format!("Unknown 3D function {name}"),
        )),
    }
}

impl Space {
    pub(crate) fn cache_context(&self) -> String {
        format!(
            "{:?}",
            self.last.map(|(mut camera, lens, viewport)| {
                camera.at = 0;
                (camera, lens, viewport)
            })
        )
    }
}

fn key_offset(fields: &[Field], name: &str, value_at: usize) -> usize {
    // The SVG sequence validator reports malformed keys at their value.
    if name == "keyTimes" {
        return value_at;
    }
    fields
        .iter()
        .find_map(|f| match f {
            Field::Named(k, pos, v) if k == name && v.at == value_at => Some(*pos),
            _ => None,
        })
        .unwrap_or(value_at)
}

#[cfg(test)]
mod tests;

fn validate_tree(nodes: &[Node], parent: Option<&Node>) -> Result<()> {
    for node in nodes {
        if node.is_element() {
            crate::svg::validation::validate(node, parent, true).map_err(|mut e| {
                e.stack.clone_from(&node.calls);
                e.call_files.clone_from(&node.call_files);
                e.file = Some(node.file);
                e
            })?;
            validate_tree(&node.children, Some(node))?;
        }
    }
    Ok(())
}

/// Live metadata is attached after rendering. Two identical projected
/// shapes can originate from different expansions or source locations.
struct Drawing {
    fields: IndexMap<String, crate::svg::FieldOrigin>,
    trace: Vec<usize>,
    call_files: Vec<usize>,
}
impl Drawing {
    fn apply(&self, node: &mut Node, at: usize, style: &ShapeStyle) {
        if node.at == at {
            node.fields.clone_from(&self.fields);
            node.trace.clone_from(&self.trace);
            node.call_files.clone_from(&self.call_files);
            node.calls.clone_from(&style.calls);
            node.file = style.file;
            for child in &mut node.children {
                self.apply(child, at, style);
            }
        }
    }
}
