//! A Python handle owns a lease on one immutable revision. Derivatives keep
//! the same engine. Wait for CPU jobs with the GIL released.
use super::*;
use std::sync::Arc;
use vela_core::{
    scene::{Bindings, CancelToken},
    session::{Config, Engine, Files, Observation, Patch, Product, Revision},
};

fn fail(e: vela_core::scene::Error) -> PyErr {
    PyValueError::new_err(e.to_string())
}
#[pyclass(frozen)]
pub(super) struct RevisionHandle {
    engine: Engine,
    revision: Revision,
}

#[pymethods]
impl RevisionHandle {
    #[new]
    fn new(py: Python<'_>, entry: &str, files: &str, settings: &str) -> PyResult<Self> {
        let options: Options = serde_json::from_str(settings).map_err(bad_option)?;
        let files: Files = serde_json::from_str(files).map_err(bad_option)?;
        py.allow_threads(move || {
            let engine = Engine::new(Config {
                options,
                ..Default::default()
            });
            let revision = engine.open(entry, files).map_err(fail)?;
            Ok(Self { engine, revision })
        })
    }
    fn compile_stats(&self) -> String {
        json!(self.revision.compile_stats()).to_string()
    }
    fn revise(&self, py: Python<'_>, patch: &str) -> PyResult<Self> {
        let patch: Vec<Patch> = serde_json::from_str(patch).map_err(bad_option)?;
        let revision = py
            .allow_threads(move || self.engine.revise(&self.revision, patch))
            .map_err(fail)?;
        Ok(Self {
            engine: self.engine.clone(),
            revision,
        })
    }
    fn evaluate<'py>(
        &self,
        py: Python<'py>,
        bindings: &str,
        query: &str,
    ) -> PyResult<(String, Bound<'py, PyBytes>)> {
        let b: Bindings = serde_json::from_str(bindings).map_err(bad_option)?;
        let q: Json = serde_json::from_str(query).map_err(bad_option)?;
        let query = serde_json::from_value::<Observation>(q.clone())
            .map_err(bad_option)?
            .query()
            .map_err(fail)?;
        let response = py
            .allow_threads(move || {
                self.engine
                    .evaluate(&self.revision, &b, query, &CancelToken::default())
            })
            .map_err(fail)?;
        let mut meta = json!({"input_sha256":response.input_sha256,"revision":response.revision,"stats":response.stats,"query":q});
        let bytes: Arc<[u8]> = match response.product {
            Product::Frame(frame) => {
                meta["size"] = json!(frame.size);
                meta["origin_px"] = json!(frame.origin_px);
                frame.pixels
            }
            Product::Png(data) | Product::Svg(data) | Product::Wav(data) => data,
            Product::Object(evidence) => {
                meta.as_object_mut()
                    .unwrap()
                    .extend(evidence.as_object().unwrap().clone());
                Arc::default()
            }
            Product::Inspect(candidates) => {
                meta["candidates"] = json!(candidates);
                Arc::default()
            }
            Product::Verified(failure) => {
                meta["proved"] = json!(failure.is_none());
                meta["counterexample"] = json!(failure);
                Arc::default()
            }
        };
        Ok((meta.to_string(), PyBytes::new(py, &bytes)))
    }
}
