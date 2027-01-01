//! Serializable invocation settings, counters and shared limits.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value as Json};
use std::{collections::HashMap, path::PathBuf};
/// Shared execution limits and detached byte products. A data processor
/// needs neither a lexical scope nor an evaluator to use these services.
pub trait Resources {
    fn options(&self) -> &Options;
    fn budget(&mut self) -> &mut Budget;
    fn cached(&self) -> bool {
        false
    }
    fn product_get(&mut self, _kind: &str, _key: &[u8]) -> Option<Vec<u8>> {
        None
    }
    fn product_put(&mut self, _kind: &str, _key: &[u8], _bytes: Vec<u8>) {}
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Inputs {
    pub state: Option<Map<String, Json>>,
    pub camera: Option<Map<String, Json>>,
    pub viewport: Option<[u32; 2]>,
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
    /// Maximum concurrent source lowerings, including the caller. Zero selects
    /// the host default. Scheduling never participates in project identity.
    #[serde(skip)]
    pub jobs: usize,
    pub inputs: Inputs,
    pub limits: Limits,
    pub params: std::collections::BTreeMap<String, f64>,
    pub strict_verification: bool,
    #[serde(with = "step_limit")]
    pub verification_steps: usize,
    pub baseline: Option<Json>,
    pub strict_refs: bool,
    pub strict_svg: bool,
    pub profile3d: bool,
    pub optimization: u8,
    pub projection_digits: usize,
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
    pub outputs: Vec<PathBuf>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            jobs: 0,
            limits: Limits::default(),
            inputs: Inputs::default(),
            params: Default::default(),
            strict_verification: false,
            verification_steps: usize::MAX,
            baseline: None,
            strict_refs: false,
            strict_svg: false,
            profile3d: false,
            optimization: 0,
            projection_digits: 6,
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
            outputs: vec![],
        }
    }
}
/// Wall-clock profiling is opt-in and stays outside cached logical costs.
#[derive(Default)]
pub struct RenderTimings {
    pub collect: std::time::Duration,
    pub kernel: std::time::Duration,
    pub assemble: std::time::Duration,
}

#[derive(Default)]
pub struct Budget {
    pub steps: usize,
    pub allocated: usize,
    pub limits: Limits,
    pub cancel: Option<Box<dyn FnMut() -> Result<bool>>>,
    pub loop_scratch_charged: usize,
    pub sample_scratch: usize,
    pub callback_error: Option<Error>,
    pub output_bytes: usize,
    pub node_count: usize,
}
impl Budget {
    pub fn exceeded(&self, at: usize, name: &str, n: usize) -> Error {
        let limit = self.limits.get(name).unwrap_or(0);
        let unit = match name {
            "steps" => 1_000_000,
            "allocation" => 1 << 20,
            _ => 0,
        };
        let count = |v: usize| {
            if unit > 0 && v >= unit && v % unit == 0 {
                format!("{}M", v / unit)
            } else {
                v.to_string()
            }
        };
        let option = format!("--max-{}", name.replace('_', "-"));
        let mut err = Error::new(
            at,
            "E_BUDGET",
            format!(
                "Budget exceeded for {name}, used {}, limit {} ({option})",
                count(n),
                count(limit)
            ),
        );
        err.details.insert(
            "budget".into(),
            json!({"metric":name,"used":n,"limit":limit,"option":option}),
        );
        err
    }
    #[inline]
    pub fn charge(&mut self, at: usize, steps: usize, size: usize) -> Result<()> {
        if let Some(err) = self.callback_error.take() {
            return Err(err);
        }
        self.steps = self.steps.saturating_add(steps);
        let reused = self.sample_scratch.min(size);
        self.sample_scratch -= reused;
        self.allocated = self.allocated.saturating_add(size - reused);
        if self.steps > self.limits.steps {
            return Err(self.exceeded(at, "steps", self.steps));
        }
        if self.allocated > self.limits.allocation {
            return Err(self.exceeded(at, "allocation", self.allocated));
        }
        if let Some(callback) = self.cancel.as_mut() {
            if callback()? {
                return Err(Error::new(at, "E_BUDGET", "Compilation canceled"));
            }
        }
        Ok(())
    }
    pub fn capacity(&mut self, n: usize, at: usize, added: usize) -> Result<()> {
        if n > self.limits.array {
            return Err(self.exceeded(at, "array", n));
        }
        self.charge(at, added, added.saturating_mul(32))
    }
}

#[derive(Deserialize, Default)]
pub struct ExtraInputs {
    camera: Option<Map<String, Json>>,
}
impl ExtraInputs {
    pub fn bind(self, state: Option<Map<String, Json>>, viewport: Option<[u32; 2]>) -> Inputs {
        Inputs {
            camera: self.camera,
            state,
            viewport,
        }
    }
}
impl Inputs {
    pub fn inherit(&mut self, defaults: &Self) {
        if self.camera.is_none() {
            self.camera.clone_from(&defaults.camera)
        }
    }
    pub fn library_value(&self, used: bool) -> Option<Json> {
        if !used && self.camera.is_none() {
            return None;
        }
        let mut camera = self.camera.clone().unwrap_or_default();
        for (name, default) in [
            ("eye", serde_json::json!([0, 0, 10])),
            ("target", serde_json::json!([0, 0, 0])),
            ("up", serde_json::json!([0, 1, 0])),
            ("near", Json::from(0.01)),
            ("far", Json::from(1e9)),
        ] {
            camera.entry(name).or_insert(default);
        }

        Some(Json::Object(camera))
    }
}
impl Options {
    pub fn valid_media(&self) -> bool {
        self.projection_digits <= 6
            && matches!(self.sample_rate, 44100 | 48000)
            && self.tracks.iter().all(|n| *n < 256)
    }
    pub fn rendering_key(&self) -> usize {
        self.projection_digits
    }
}
