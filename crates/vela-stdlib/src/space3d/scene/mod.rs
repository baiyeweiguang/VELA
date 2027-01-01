//! Evaluate one space at the observation time into world-space primitives.
mod cache;
mod camera;
pub(crate) mod data;
mod faces;
mod groups;
mod materials;
mod mesh;
mod panels;
mod shapes;
mod transform;

use crate::binding::{Flow, Host};
use crate::space3d::projection;
use crate::space3d::projection::rotation;
use crate::space3d::projection::{Bounds, Camera, Lens, Matrix, Scene, V3};
use crate::value::{Types, Value};
use crate::{
    svg::{Attrs, Node},
    Error, Result,
};
use indexmap::IndexMap;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};
use transform::{decimal, parse_components, split_xyz, IDENTITY};

pub(crate) use camera::{default_camera, default_lens, project_point, viewport};

use crate::geometry::PARAM_RANGE;
pub(crate) use materials::ShadowLight;
pub use mesh::unpack;
pub(crate) use panels::{panel_nodes, Panel};

fn invalid(at: usize, message: impl Into<String>) -> Error {
    Error::new(at, "E_3D", message)
}

fn scalar<T: Types>(value: &Value<T>, at: usize) -> Result<f64> {
    match value {
        Value::Num(n) if n.abs() <= 1e24 => Ok(*n),
        Value::Str(s) => Ok(decimal(s, at)?),
        _ => Err(invalid(at, PARAM_RANGE)),
    }
}

fn count<T: Types>(value: &Value<T>, min: usize, max: usize, at: usize) -> Result<usize> {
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

fn numbers<const N: usize, T: Types>(values: &[Value<T>], at: usize) -> Result<[f64; N]> {
    if values.len() != N {
        return Err(invalid(at, format!("Expected {N} coordinate components")));
    }
    let mut result = [0.; N];
    for (x, v) in result.iter_mut().zip(values) {
        *x = scalar(v, at)?;
    }
    Ok(result)
}

fn vector<const N: usize, T: Types>(value: &Value<T>, at: usize) -> Result<[f64; N]> {
    match value {
        Value::Array(a) => numbers(&a.borrow(), at),
        Value::Str(s) => Ok(parse_components(&split_xyz(s), at)?),
        _ => Err(invalid(at, format!("Expected {N} coordinate components"))),
    }
}

#[derive(Clone, Default)]
struct Fields<T: Types> {
    args: Vec<Value<T>>,
    attrs: IndexMap<String, Value<T>>,
    offsets: IndexMap<String, usize>,
}

impl<T: Types> Fields<T> {
    fn put(&mut self, k: &str, v: Value<T>, at: usize) {
        self.attrs.insert(k.into(), v);
        self.offsets.insert(k.into(), at);
    }
    fn pop(&mut self, key: &str) -> Option<Value<T>> {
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
    ) -> Result<Vec<Value<T>>> {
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
    pub point_radius: f64,
    pub clip_id: Option<String>,
    pub shadow: bool,
    pub receiver: bool,
    pub panel: Option<Panel>,
    pub scopes: Vec<usize>,
    pub calls: Vec<(String, usize)>,
}

#[derive(Clone)]
struct Scope {
    world: Matrix,
    local: Matrix,
    group: bool,
    style: Attrs,
    text: Option<String>,
    scopes: Vec<usize>,
}

impl Default for Scope {
    fn default() -> Self {
        Self {
            world: IDENTITY,
            local: IDENTITY,
            group: false,
            style: Attrs::new(),
            text: None,
            scopes: vec![],
        }
    }
}

#[derive(Default)]
pub struct Space {
    origins: HashMap<usize, data::Site>,
    active: Option<Rc<RefCell<Collection>>>,
    panel: Option<Active>,
}

type Active = Rc<RefCell<Collection>>;

#[derive(Default)]
struct Collection {
    scene: Scene,
    default_lens: Lens,
    scope: Scope,
    next_scope: usize,
    named_groups: IndexMap<usize, (Node, Vec<usize>)>,
    seen: HashSet<camera::OptionGroup>,
    started: bool,
    pose_angle: Option<f64>,
    styles: Vec<ShapeStyle>,
    drawings: Vec<Drawing>,
    lighting: materials::Lighting,
    paints: Vec<String>,
    colors: HashMap<String, usize>,
    cache: mesh::Cache,
}

impl Collection {
    fn attach(&self, node: &mut Node, index: usize) {
        self.drawings[index].apply(node, self.scene.shapes[index].at, &self.styles[index]);
    }

    fn new<H: Host>(vm: &H, at: usize) -> Result<Self> {
        let (bounds, clip) = viewport(vm, None, at)?;
        let (camera, default_lens) = camera::defaults(bounds, at)?;
        let lens = default_lens;
        let camera = camera::observed(vm, camera)?;
        Ok(Self {
            scene: Scene {
                at,
                camera,
                lens,
                viewport: clip.then_some(bounds),
                digits: vm.options().projection_digits as i32,
                ..Default::default()
            },
            default_lens,
            ..Default::default()
        })
    }
    // Resolve projection failures against the live expansion, including
    // frames in imported macros. Cached geometry has no source ownership.
    fn projection_error<H: Host>(&self, vm: &H, index: usize, mut err: Error) -> Error {
        let style = &self.styles[index];
        err.file = Some(style.file);
        err.stack.clone_from(&style.calls);
        err.call_files.clone_from(&self.drawings[index].call_files);
        let mut node = vm.position(style.file, self.drawings[index].at);
        node["name"] = style.kind.clone().into();
        err.details.insert("node".into(), node);
        err
    }
    fn finish<H: Host>(&mut self, vm: &mut H) -> Result<()> {
        let lights = if self.styles.iter().any(|s| s.receiver) {
            self.lighting.shadows(self.scene.at)?
        } else {
            vec![]
        };
        // A byte offset alone is ambiguous across modules and macro instances.
        // Project with one SourceId per drawing, disjoint from authored offsets
        // (which fit isize). Restore the live location on both exits.
        for (index, shape) in self.scene.shapes.iter_mut().enumerate() {
            shape.at = !index;
        }
        let mut nodes = self.draw(vm, &lights).map_err(|mut err| {
            let index = !err.at;
            if let Some(drawing) = self.drawings.get(index) {
                err.at = drawing.at;
                self.projection_error(vm, index, err)
            } else {
                err
            }
        })?;
        let needs_ns = vm.needs_ns();
        let mut paths = Vec::new();
        for node in &mut nodes {
            let index = node
                .trace
                .first()
                .copied()
                .ok_or_else(|| invalid(node.at, "Missing projected shape"))?;
            if index >= self.drawings.len() {
                return Err(invalid(node.at, "Missing drawing information"));
            }
            if !self.named_groups.is_empty() {
                paths.push(
                    self.styles[index]
                        .scopes
                        .iter()
                        .copied()
                        .filter(|i| self.named_groups.contains_key(i))
                        .collect(),
                );
            }
            self.attach(node, index);
            if needs_ns {
                node.attrs.insert("xmlns".into(), crate::svg::SVG.into());
            }
            vm.reserve(node)
                .map_err(|e| self.projection_error(vm, index, e))?;
        }
        if !self.named_groups.is_empty() {
            nodes = groups::assemble(
                vm,
                &self.named_groups,
                nodes,
                paths,
                needs_ns,
                self.scene.at,
            )?;
        }
        vm.publish(nodes, "std:3d.scene", self.scene.at)?;

        Ok(())
    }
}

impl crate::binding::State {
    pub fn active(&self) -> bool {
        self.active.is_some()
    }
    pub fn capturing(&self) -> bool {
        self.active() || self.panel.is_some()
    }
}

// A repeated macro call is a new assembly even when it shares the
// definition, actual arguments and call site with the previous call.
pub fn expand<H: Host>(vm: &mut H, expand: impl FnOnce(&mut H) -> Result<()>) -> Result<()> {
    let Some(active) = vm.state().active.clone() else {
        return expand(vm);
    };
    {
        let mut scene = active.borrow_mut();
        scene.next_scope += 1;
        let id = scene.next_scope;
        scene.scope.scopes.push(id);
    }
    let result = expand(vm);
    active.borrow_mut().scope.scopes.pop();
    result
}

fn collect<H: Host>(
    vm: &mut H,
    at: usize,
    build: impl FnOnce(&mut H, &Active) -> Result<Flow<H::T>>,
) -> Result<Flow<H::T>> {
    if !vm.canvas_active() || vm.state().panel.is_some() || vm.state().active() {
        return Err(invalid(at, "scene requires an active SVG canvas"));
    }
    let start = vm.options().profile3d.then(std::time::Instant::now);
    let active = Rc::new(RefCell::new(Collection::new(vm, at)?));
    vm.state_mut().active = Some(active.clone());
    let sound_start = vm.event_count();
    let result = build(vm, &active);
    vm.state_mut().active = None;
    let kernel_before = vm.timings().kernel;
    let finish = start.map(|start| {
        vm.timings().collect += start.elapsed();
        std::time::Instant::now()
    });
    let result = result.and_then(|flow| active.borrow_mut().finish(vm).map(|()| flow));
    if let Some(start) = finish {
        let timings = vm.timings();
        timings.assemble += start
            .elapsed()
            .saturating_sub(timings.kernel - kernel_before);
    }
    if result.is_err() {
        vm.rollback(sound_start);
    }
    result
}

pub(crate) fn invoke<H: Host>(
    vm: &mut H,
    name: &str,
    args: Vec<Value<H::T>>,
    _receiver: Value<H::T>,
    at: usize,
) -> Result<Value<H::T>> {
    match name {
        "getCTM" | "getLocalMatrix" => {
            if !args.is_empty() {
                return Err(Error::new(
                    at,
                    "E_TYPE",
                    "Current transform queries take no arguments",
                ));
            }
            vm.budget().charge(at, 16, 768)?;
            let active = vm
                .state()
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
            let pose = if name == "getCTM" {
                &active.scope.world
            } else {
                &active.scope.local
            };
            let data = transform::matrix_values(pose);
            Ok(Value::Matrix(Rc::new(H::T::matrix(data.to_vec(), at)?)))
        }
        _ => Err(Error::new(
            at,
            "E_TYPE",
            format!("Unknown 3D function {name}"),
        )),
    }
}

/// Live metadata is attached after rendering. Two identical projected
/// shapes can originate from different expansions or source locations.
struct Drawing {
    placement: Option<std::sync::Arc<crate::value::Placement>>,
    at: usize,
    fields: IndexMap<String, crate::svg::FieldOrigin>,
    trace: Vec<usize>,
    call_files: Vec<usize>,
}
impl Drawing {
    fn apply(&self, node: &mut Node, at: usize, style: &ShapeStyle) {
        if node.at == at {
            node.at = self.at;
            node.placement.clone_from(&self.placement);
            // The submitted key replaces the insertion index, never the drawing channel.
            if self.placement.as_ref().is_some_and(|p| p.keyed) {
                if let Some((_, slot, _)) = &mut node.series {
                    *slot = 0;
                }
            }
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
