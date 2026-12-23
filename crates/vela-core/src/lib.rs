//! Deterministic VELA compiler, shared by the command line and bindings.
pub mod audio;
pub mod builtins;
mod compiler;
pub mod exec;
mod image;
pub mod incremental;
mod javascript;
pub mod math;
pub mod media;
pub mod model;
mod modules;
pub mod render;
mod report;
mod resource;
pub mod space3d;
pub mod svg;
pub mod syntax;
mod value;
mod verify;
pub use compiler::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value as Json};
use std::collections::HashMap;
use std::path::PathBuf;
pub use svg::{serialize, Attrs, Clock, Node};
pub use value::{Closure, Env, Value};
pub use verify::DeliveryPlan;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Error {
    pub at: usize,
    pub code: String,
    pub message: String,
    pub file: Option<usize>,
    pub frame: Option<usize>,
    pub call_files: Vec<usize>,
    pub stack: Vec<(String, usize)>,
    pub details: Map<String, Json>,
}
impl Error {
    pub fn new(at: usize, code: &str, message: impl Into<String>) -> Self {
        Self {
            at,
            code: code.to_owned(),
            message: message.into(),
            ..Self::default()
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at {}: {}", self.code, self.at, self.message)
    }
}
impl std::error::Error for Error {}
#[derive(Clone, Debug)]
pub enum Flow {
    Next,
    Break,
    Continue,
    Return(Value),
}
// Keep the hot path as an integer comparison. In manifests and API input,
// null denotes an absent limit and round-trips through media export.
mod step_limit {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(value: &usize, s: S) -> Result<S::Ok, S::Error> {
        (*value != usize::MAX).then_some(*value).serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
        Ok(Option::<usize>::deserialize(d)?.unwrap_or(usize::MAX))
    }
}
macro_rules! limits {
    ($($(#[$attr:meta])* $k:ident:$v:expr),*) => {
        #[derive(Clone,Debug,Serialize,Deserialize)]
        #[serde(default)]
        pub struct Limits{$($(#[$attr])* pub $k:usize),*}
        impl Default for Limits {fn default()->Self{Self{$($k:$v),*}}}
        impl Limits {
            pub fn get(&self,k:&str)->Option<usize>{match k {$(stringify!($k)=>Some(self.$k),)*_=>None}}
            pub fn set(&mut self,k:&str,v:usize)->bool{ match k {$(stringify!($k)=>self.$k=v,)*_=>return false} true}
        }
    }
}
// Step counters are observational unless a caller sets a finite limit.
limits!(#[serde(with="step_limit")] steps:usize::MAX,depth:256,array:1_000_000,string:8_000_000,nodes:100_000,output:32<<20,
    allocation:usize::try_from(4096u64<<20).unwrap_or(usize::MAX),audio_events:100_000,
    audio_samples:48_000*600,audio_frames:48_000*300,export_bytes:128<<20,modules:256,module_depth:64,source_bytes:32<<20);
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub limits: Limits,
    pub params: std::collections::BTreeMap<String, f64>,
    pub strict_verification: bool,
    #[serde(with = "step_limit")]
    pub verification_steps: usize,
    pub baseline: Option<Json>,
    pub strict_refs: bool,
    pub strict_svg: bool,
    pub jobs: usize,
    pub profile3d: bool,
    pub optimization: u8,
    pub projection_digits: usize,
    pub visual_error: Option<f64>,
    pub optimize_2d: bool,
    pub svg_target: String,
    pub seed: Option<u64>,
    pub sample_rate: usize,
    pub tracks: Vec<usize>,
    pub clip: String,
    pub svg_only: bool,
    pub check: bool,
    pub steps: bool,
    pub observe: bool,
    pub filename: String,
    pub numeric: bool,
    pub snapshots: bool,
    pub cache: Option<PathBuf>,
    pub modules_enabled: bool,
    pub modules: HashMap<String, String>,
    pub module_root: Option<PathBuf>,
    pub node: Option<PathBuf>,
    pub outputs: Vec<PathBuf>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            params: Default::default(),
            strict_verification: false,
            verification_steps: usize::MAX,
            baseline: None,
            strict_refs: false,
            strict_svg: false,
            profile3d: false,
            jobs: std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(4),
            optimization: 0,
            projection_digits: 6,
            visual_error: None,
            optimize_2d: false,
            svg_target: "portable".into(),
            seed: None,
            sample_rate: 48000,
            tracks: vec![],
            clip: "error".into(),
            svg_only: false,
            check: false,
            steps: false,
            observe: false,
            filename: "main.vela".into(),
            numeric: true,
            snapshots: false,
            cache: None,
            modules_enabled: false,
            modules: HashMap::new(),
            module_root: None,
            node: None,
            outputs: vec![],
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Source {
    pub name: String,
    pub text: String,
    #[serde(skip)]
    starts: std::sync::OnceLock<Vec<usize>>,
}
impl Source {
    pub fn new(name: String, text: String) -> Self {
        Self {
            name,
            text,
            starts: Default::default(),
        }
    }
    pub fn position(&self, at: usize) -> Json {
        // Source offsets are Unicode scalar positions (including CRLF pairs).
        let starts = self.starts.get_or_init(|| {
            let mut v = vec![0];
            let mut cr = false;
            for (i, c) in self.text.chars().enumerate() {
                match c {
                    '\n' if cr => *v.last_mut().unwrap() = i + 1,
                    '\r' | '\n' => v.push(i + 1),
                    _ => {}
                }
                cr = c == '\r';
            }
            v
        });
        let line = starts.partition_point(|&p| p <= at);
        json!({"file":self.name,"line":line,"column":at-starts[line-1]+1,"offset":at})
    }
}
