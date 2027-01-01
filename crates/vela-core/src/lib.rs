//! Deterministic VELA compiler, shared by the command line and bindings.
#[cfg(feature = "media")]
pub mod audio;
pub mod callback;
pub mod delivery;
pub mod frontend;
mod interop;
pub use vela_stdlib::math;
pub mod model;
pub mod program;
#[cfg(feature = "scene")]
pub mod render;
pub mod runtime;
#[cfg(feature = "scene")]
pub mod scene;
#[cfg(feature = "scene")]
pub mod session;

mod time;
mod verify;
use delivery::{media, svg, vector};
#[cfg(feature = "scene")]
use interop::image;
use program::{ir, modules, Target};
pub use program::{Output, Program};
#[cfg(feature = "scene")]
use render::raster;
use runtime::{builtins, report, value};
pub use runtime::{Execution, Inputs};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value as Json};
#[path = "session/cache/mod.rs"]
pub mod cache;
use std::collections::HashMap;
use std::path::PathBuf;
pub use svg::{serialize, Attrs, Node};
pub use value::{Closure, Env, Value};
pub use verify::DeliveryPlan;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use vela_stdlib::{Error, Result};
pub type Flow = vela_stdlib::binding::Flow<runtime::value::Runtime>;
pub use vela_stdlib::host::{Limits, Options};
#[derive(Clone, Debug, Serialize)]
pub struct Source {
    pub name: String,
    pub text: std::sync::Arc<str>,
    #[serde(skip)]
    starts: std::sync::OnceLock<Vec<usize>>,
}
impl Source {
    pub fn new(name: String, text: String) -> Self {
        Self::shared(name, text.into())
    }
    pub(crate) fn shared(name: String, text: std::sync::Arc<str>) -> Self {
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
