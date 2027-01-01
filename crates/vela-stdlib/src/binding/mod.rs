//! Services supplied by the embedding evaluator. No concrete VM, AST or
//! closures are owned here. Blocks and fields are evaluated in source order.
pub mod clock;
mod directive;
pub(crate) mod error;
pub mod host;
pub(crate) mod registry;
#[cfg(feature = "spatial")]
pub use crate::space3d::projection;
#[cfg(feature = "spatial")]
use crate::space3d::{model, scene};
use crate::{
    host::{RenderTimings, Resources},
    ports::Ports,
    svg::{Attrs, FieldOrigin, Node},
    value::{Types, Value},
    vector::Stats,
    Result,
};
pub use directive::Directive;

/// Live provenance for one submitted value. Never serialized into user data.
#[derive(Clone, Debug, Default)]
pub struct Submission {
    pub placement: Option<std::sync::Arc<crate::value::Placement>>,
    pub trace: Vec<usize>,
    pub site: Option<(usize, usize, String)>,
    pub calls: Vec<(String, usize)>,
    pub files: Vec<usize>,
}
use indexmap::IndexMap;
pub use registry::{
    display_name, external, replayable, samples_callbacks, sink, tag, Signature, Sink,
};
#[cfg(feature = "media")]
pub fn property<T: Types>(v: &Value<T>, key: &str) -> Option<Value<T>> {
    match v {
        Value::Wave(w) => w.property(key),
        #[cfg(feature = "spatial")]
        _ => model::property(v, key),
        #[cfg(not(feature = "spatial"))]
        _ => None,
    }
}
mod counters;
pub use crate::svg::encoding::compact as authored_static;
pub use counters::{report, Stats as Counters};
#[cfg(feature = "spatial")]
pub use scene::{expand, unpack};
use serde_json::Value as Json;
#[derive(Clone, Debug)]
pub enum Flow<T: Types> {
    Next,
    Break,
    Continue,
    Return(Value<T>),
}

pub type Args<T> = Vec<(Option<String>, Value<T>, usize)>;
pub type Origins = IndexMap<String, FieldOrigin>;
/// A deferred native element goes through the ordinary fragment instance,
/// with the same source stack, budget and emission order as a user element.
pub type Emitter<H> = fn(&mut H, &[Value<<H as Host>::T>], usize) -> Result<Flow<<H as Host>::T>>;
pub trait Host: Resources + Sized {
    fn defer(
        &mut self,
        name: &str,
        args: Vec<Value<Self::T>>,
        at: usize,
        emit: Emitter<Self>,
    ) -> Result<Value<Self::T>>;

    type T: Types;
    type Field;
    type Env;
    type Block;
    fn state(&self) -> &State;
    fn state_mut(&mut self) -> &mut State;
    fn input(&self) -> &Value<Self::T>;
    fn counters(&mut self) -> &mut Counters;
    fn timings(&mut self) -> &mut RenderTimings;
    fn stats(&mut self) -> &mut Stats;
    fn bound(&self) -> bool;
    fn ports(&self) -> Option<&Ports>;
    fn cached_nodes(
        &mut self,
        key: String,
        offsets: Vec<usize>,
        build: impl FnOnce(&mut Self) -> Result<Vec<Node>>,
    ) -> Result<Vec<Node>>;
    fn cached_value(
        &mut self,
        domain: (&[u8], &str, &str),
        key: &str,
        args: &[Value<Self::T>],
        at: usize,
        build: impl FnOnce(&mut Self) -> Result<Value<Self::T>>,
    ) -> Result<Value<Self::T>>;
    fn canvas(&self) -> &Attrs;
    fn canvas_active(&self) -> bool;
    fn depth(&self) -> usize;
    fn needs_ns(&self) -> bool;
    fn submission(
        &self,
        array: &Value<Self::T>,
        index: usize,
        record: &Value<Self::T>,
    ) -> Submission;
    fn nesting(&self) -> Vec<usize>;
    fn file(&self) -> usize;
    fn stack(&self) -> &Vec<(String, usize)>;
    fn call_files(&self) -> &Vec<usize>;
    fn position(&self, file: usize, at: usize) -> Json;
    fn fields(
        &mut self,
        fields: &[Self::Field],
        env: &Self::Env,
        origins: Option<&mut Origins>,
    ) -> Result<Args<Self::T>>;
    fn argument_field(&self, object: &Value<Self::T>, key: &str) -> Option<usize>;
    fn key_offset(fields: &[Self::Field], name: &str, at: usize) -> usize;
    fn origins(fields: &[Self::Field], signature: &[&str]) -> Origins;
    fn svg_value(&mut self, value: &Value<Self::T>, at: usize) -> Result<String>;
    fn array_value(kind: &str, name: &str, items: &[Value<Self::T>], at: usize) -> Result<String>;
    fn capture_fragment(&mut self, fragment: Value<Self::T>, at: usize) -> Result<Vec<Node>>;
    fn call(
        &mut self,
        f: Value<Self::T>,
        args: Vec<Value<Self::T>>,
        at: usize,
    ) -> Result<Value<Self::T>>;
    fn call_method(
        &mut self,
        f: Value<Self::T>,
        receiver: Value<Self::T>,
        args: Vec<Value<Self::T>>,
        at: usize,
    ) -> Result<Value<Self::T>>;
    fn reserve(&mut self, node: &Node) -> Result<()>;
    fn publish(&mut self, nodes: Vec<Node>, label: &str, at: usize) -> Result<()>;
    fn event_count(&self) -> usize;
    fn rollback(&mut self, start: usize);
    fn rings(
        &mut self,
        path: &Value<Self::T>,
        at: usize,
        emit: impl FnMut(&mut Self, Vec<[f64; 2]>) -> Result<()>,
    ) -> Result<bool>;
}
#[cfg(feature = "media")]
pub fn invoke<H: crate::audio::schedule::Sampling>(
    vm: &mut H,
    name: &str,
    args: Vec<Value<H::T>>,
    receiver: Value<H::T>,
    at: usize,
) -> Result<Value<H::T>> {
    match name {
        #[cfg(feature = "spatial")]
        "scene" | "mesh" | "point" | "light" | "polygon" | "line" | "group" | "plane" => {
            scene::data::invoke(vm, name, args, at)
        }
        "pcm.read" => crate::audio::schedule::read_pcm(vm, receiver, &args, at),
        "sample.read" => crate::audio::source::table(vm, receiver, &args, at),
        #[cfg(feature = "spatial")]
        "getCTM" | "getLocalMatrix" if vm.state().active() => {
            scene::invoke(vm, name, args, receiver, at)
        }
        _ => match crate::audio::EXPORTS.iter().find(|&&op| op == name) {
            Some(op) => crate::audio::schedule::invoke(vm, op, args, at),
            #[cfg(feature = "spatial")]
            None => model::invoke(vm, name, args, receiver, at),
            #[cfg(not(feature = "spatial"))]
            None => Err(crate::Error::new(
                at,
                "E_IMPORT",
                format!("Unavailable library function {name}"),
            )),
        },
    }
}
/// Observation namespace. A query depends on the current scope. Reading a
/// property instead depends on the immutable host snapshot.
pub const INPUT: &str = "camera";
pub const VALUE_DOMAIN: (&[u8], &str, &str) = (
    b"std:3d.model",
    "space3d_model_hits",
    "space3d_model_builds",
);
pub fn internal_id(id: &str) -> bool {
    id.starts_with("__vela_plane_")
}
pub use crate::math::deterministic_math;

#[derive(Default)]
pub struct State {
    pub serial: usize,
    #[cfg(feature = "spatial")]
    spatial: scene::Space,
}
impl State {
    pub fn conflict(&self, id: &str) -> Option<String> {
        (self.serial > 0 && internal_id(id))
            .then(|| format!("ID '{id}' conflicts with an internal plane reference"))
    }
}
#[cfg(feature = "spatial")]
impl std::ops::Deref for State {
    type Target = scene::Space;
    fn deref(&self) -> &Self::Target {
        &self.spatial
    }
}
#[cfg(feature = "spatial")]
impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.spatial
    }
}

#[cfg(not(feature = "spatial"))]
impl State {
    pub fn active(&self) -> bool {
        false
    }
    pub fn capturing(&self) -> bool {
        false
    }
}
#[cfg(all(feature = "media", not(feature = "spatial")))]
pub fn expand<H: Host>(vm: &mut H, expand: impl FnOnce(&mut H) -> Result<()>) -> Result<()> {
    expand(vm)
}
