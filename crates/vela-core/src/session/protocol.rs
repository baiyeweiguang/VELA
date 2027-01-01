//! UTF-8 JSON Lines control channel. Pixel and encoded buffers are leased
//! separately, never addressed by a host path. Only the writer owns stdout.
use super::{memory_error, Engine, Files, Patch, Product, Query, Response, Revision};
use crate::scene::{Bindings, CancelToken, Error, FrameSpec, Result, Time};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufRead, Read, Write},
    sync::{
        mpsc::{sync_channel, SyncSender},
        Arc, Mutex,
    },
};

const MAX_LINE: u64 = 8 << 20;
const MAX_CHUNK: usize = 256 << 10;
const MAX_IDS: usize = 1 << 20;
const MAX_REVISIONS: usize = 4096;

fn invalid(why: impl Into<String>) -> Error {
    Error::new("E_PROTOCOL", why, 0)
}
fn unsupported(why: &str) -> Error {
    Error::new("E_UNSUPPORTED", why, 0)
}
fn missing_revision() -> Error {
    Error::new("E_REVISION_GONE", "Unknown or released revision", 0)
}
fn missing_blob() -> Error {
    Error::new("E_BLOB_GONE", "Unknown or released blob", 0)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Open {
        entry: String,
        files: Files,
    },
    Revise {
        base: String,
        patch: Vec<Patch>,
    },
    Evaluate {
        rev: String,
        #[serde(default)]
        bindings: Bindings,
        query: Observation,
    },
    ReadBlob {
        blob: String,
        #[serde(default)]
        offset: usize,
        length: Option<usize>,
    },
    Cancel {
        target: String,
    },
    Release {
        rev: Option<String>,
        blob: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    kind: String,
    #[serde(default)]
    at: Time,
    duration: Option<Time>,
    viewport_px: Option<[u32; 2]>,
    state: Option<serde_json::Map<String, Value>>,
    #[serde(flatten)]
    extra: vela_stdlib::host::ExtraInputs,
    roi_px: Option<Value>,
    backend: Option<String>,
    quality: Option<String>,
    format: Option<String>,
    rgba: Option<[u8; 4]>,
    object: Option<Arc<str>>,
    expect: Option<Arc<super::Expectation>>,
}
impl Observation {
    pub fn query(mut self) -> Result<super::BoundQuery> {
        let inputs = std::mem::take(&mut self.extra).bind(self.state.take(), self.viewport_px);
        Ok(self.target()?.with_inputs(inputs))
    }
    fn target(self) -> Result<Query> {
        // Shape and integer range are region errors just like geometric
        // overflow. Keep them distinguishable from malformed protocol JSON.
        let roi_px = self
            .roi_px
            .map(serde_json::from_value::<[u32; 4]>)
            .transpose()
            .map_err(|_| {
                Error::new(
                    "E_REGION",
                    "Expected roi_px [x,y,width,height] with four unsigned 32-bit integers",
                    0,
                )
            })?;
        if self.backend.as_deref().is_some_and(|s| s != "cpu")
            || self.quality.as_deref().is_some_and(|s| s != "ordered")
        {
            return Err(unsupported("Expected the ordered CPU backend"));
        }
        if self.kind != "verify" && self.rgba.is_some() {
            return Err(invalid("rgba is only valid for verify"));
        }
        if self.kind == "export" && self.format.as_deref() == Some("wav") {
            if roi_px.is_some() || self.object.is_some() || self.expect.is_some() {
                return Err(invalid("WAV does not accept a pixel region or an object"));
            }
            return Ok(Query::Wav {
                at: self.at,
                duration: self
                    .duration
                    .ok_or_else(|| invalid("WAV requires duration"))?,
            });
        }
        if self.duration.is_some() {
            return Err(invalid("duration is only valid for WAV"));
        }
        if let Some(id) = self.object {
            if self.rgba.is_some()
                || self.format.is_some()
                || roi_px.is_some()
                || !matches!(
                    (self.kind.as_str(), self.expect.is_some()),
                    ("inspect", false) | ("verify", true)
                )
            {
                return Err(invalid("Object queries use inspect or verify with expect, without format, rgba or roi_px"));
            }
            if let Some(viewport_px) = self.viewport_px {
                FrameSpec {
                    at: self.at,
                    viewport_px,
                    roi_px: None,
                }
                .region()?;
            }
            return Ok(Query::Object(
                self.at,
                super::ObjectQuery {
                    id,
                    expect: self.expect,
                },
            ));
        }
        if self.expect.is_some() {
            return Err(invalid("expect requires verify with object"));
        }
        if self.kind == "export" && self.format.as_deref() == Some("svg") {
            if roi_px.is_some() {
                return Err(unsupported(
                    "SVG covers the full scene. A viewport can bind expressions, but ROI requires pixels",
                ));
            }
            return Ok(Query::Svg(self.at));
        }
        let spec = || {
            Ok(FrameSpec {
                at: self.at,
                viewport_px: self
                    .viewport_px
                    .ok_or_else(|| invalid("Expected viewport_px"))?,
                roi_px,
            })
        };
        match (self.kind.as_str(), self.format.as_deref()) {
            ("frame", None) => Ok(Query::Frame(spec()?)),
            ("inspect", None) => Ok(Query::Inspect(spec()?)),
            ("verify", None) => Ok(Query::Verify {
                spec: spec()?,
                rgba: self
                    .rgba
                    .ok_or_else(|| invalid("Expected premultiplied rgba"))?,
            }),
            ("export", Some("png")) => Ok(Query::Png(spec()?)),
            _ => Err(unsupported(
                "Expected frame, inspect, verify or export (png/svg/wav)",
            )),
        }
    }
}

#[derive(Default)]
struct Handles {
    ids: HashMap<String, Option<CancelToken>>,
    blobs: HashMap<String, Arc<[u8]>>,
    // A shared output may have many independent leases but only one allocation.
    // Addresses are used solely for this process-local memory accounting.
    owners: HashMap<usize, usize>,
    bytes: usize,
    next: u64,
    max_bytes: usize,
    max_blobs: usize,
}
impl Handles {
    fn lease(&mut self, result: &mut Value, bytes: Arc<[u8]>) -> Result<()> {
        let key = bytes.as_ptr() as usize;
        let cost = if self.owners.contains_key(&key) {
            0
        } else {
            bytes.len()
        };
        if self.blobs.len() >= self.max_blobs || cost > self.max_bytes - self.bytes {
            return Err(memory_error(
                "Release blob leases before requesting more output",
            ));
        }
        *self.owners.entry(key).or_default() += 1;
        self.bytes += cost;
        let blob = format!("b{}", self.next);
        self.next += 1;
        result["blob"] = json!(blob);
        result["bytes"] = json!(bytes.len());
        self.blobs.insert(blob, bytes);
        Ok(())
    }
    fn release(&mut self, blob: &str) -> Result<()> {
        let bytes = self.blobs.remove(blob).ok_or_else(missing_blob)?;
        let key = bytes.as_ptr() as usize;
        let count = self.owners.get_mut(&key).unwrap();
        *count -= 1;
        if *count == 0 {
            self.owners.remove(&key);
            self.bytes -= bytes.len();
        }
        Ok(())
    }
    fn read(&self, blob: &str, offset: usize, length: Option<usize>) -> Result<Value> {
        let data = self.blobs.get(blob).ok_or_else(missing_blob)?;
        let length = length.unwrap_or(MAX_CHUNK);
        if length > MAX_CHUNK || length == 0 || offset > data.len() {
            return Err(invalid(
                "Expected an in-range offset and length in 1..=262144",
            ));
        }
        let end = offset + length.min(data.len() - offset);
        Ok(
            json!({"offset":offset,"length":end-offset,"eof":end==data.len(),
            "data":STANDARD.encode(&data[offset..end])}),
        )
    }

    fn product(&mut self, response: Response, query: &Query, entry: &str) -> Result<Value> {
        let extent = match query.spec() {
            Some(s) => json!({"at":s.at,"viewport_px":s.viewport_px,"roi_px":s.region()?}),
            None => match query {
                Query::Wav { at, duration } => json!({"at":at,"duration":duration}),
                _ => json!({"at":query.at(),"scene":"full"}),
            },
        };
        let mut result = json!({
            "rev":format!("r{}",response.revision),"entry":entry,"coverage":extent,"input_sha256":response.input_sha256,
            "backend":"cpu","quality":"ordered","stats":response.stats,"verification":"not_run",
        });
        match response.product {
            Product::Frame(frame) => {
                result["format"] = json!("rgba8-premultiplied-srgb");
                result["size"] = json!(frame.size);
                result["origin_px"] = json!(frame.origin_px);
                self.lease(&mut result, frame.pixels)?;
            }
            Product::Verified(counterexample) => {
                result["verification"] = json!(if counterexample.is_some() {
                    "counterexample"
                } else {
                    "proved"
                });
                result["method"] = json!("pixel-equality");
                if let Query::Verify { rgba, .. } = query {
                    result["rgba"] = json!(rgba);
                }
                result["counterexample"] = json!(counterexample);
            }
            Product::Object(evidence) => {
                result
                    .as_object_mut()
                    .unwrap()
                    .extend(evidence.as_object().unwrap().clone());
            }
            Product::Inspect(items) => {
                result["method"] = json!("conservative-bounds");
                result["count"] = json!(items.len());
                if items.len() <= 64 {
                    result["candidates"] = json!(items);
                } else {
                    result["format"] = json!("json");
                    let encoded = serde_json::to_vec(&items).map_err(|e| invalid(e.to_string()))?;
                    self.lease(&mut result, encoded.into())?;
                }
            }
            Product::Wav(bytes) => {
                result["format"] = json!("wav");
                self.lease(&mut result, bytes)?;
            }
            Product::Png(bytes) | Product::Svg(bytes) => {
                result["format"] = json!(if matches!(query, Query::Png(_)) {
                    "png"
                } else {
                    "svg"
                });
                if matches!(query, Query::Svg(_)) {
                    result["backend"] = json!("vector");
                    result["quality"] = json!("static");
                }
                self.lease(&mut result, bytes)?;
            }
        }
        Ok(result)
    }
}

struct Session<'a> {
    engine: &'a Engine,
    revisions: HashMap<String, Revision>,
    handles: Arc<Mutex<Handles>>,
    tx: SyncSender<Value>,
}

fn reply(id: &Value, result: Result<Value>) -> Value {
    match result {
        Ok(mut fields) => {
            fields["v"] = json!(1);
            fields["ok"] = json!(true);
            fields["id"] = id.clone();
            fields
        }
        Err(error) => json!({"v":1,"id":id,"ok":false,"error":error}),
    }
}

impl Session<'_> {
    fn insert(&mut self, rev: Revision) -> Result<Value> {
        if self.revisions.len() >= MAX_REVISIONS {
            return Err(memory_error(
                "Release revision leases before opening more versions",
            ));
        }
        let key = format!("r{}", rev.id());
        let result = json!({"rev":key,"digest":rev.digest(),"entry_sha256":rev.file_digest(rev.entry()),"stats":rev.compile_stats(),"diagnostics":[]});
        self.revisions.insert(key, rev);
        Ok(result)
    }
    /// None means the worker owns the single terminal response for this ID.
    fn process(&mut self, id: &str, request: Request) -> Result<Option<Value>> {
        let fields = match request {
            Request::Open { entry, files } => self.insert(self.engine.open(&entry, files)?)?,
            Request::Revise { base, patch } => {
                let base = self.revisions.get(&base).ok_or_else(missing_revision)?;
                self.insert(self.engine.revise(base, patch)?)?
            }
            Request::Evaluate {
                rev,
                bindings,
                query,
            } => {
                let version = self.revisions.get(&rev).ok_or_else(missing_revision)?;
                let query = query.query()?;
                let token = CancelToken::default();
                self.handles
                    .lock()
                    .unwrap()
                    .ids
                    .insert(id.into(), Some(token.clone()));
                let handles = self.handles.clone();
                let tx = self.tx.clone();
                let target = id.to_string();
                let entry = version.entry().to_string();
                let pending = self.engine.submit(
                    version,
                    &bindings,
                    query.clone(),
                    token,
                    Box::new(move |response| {
                        let result = {
                            let mut state = handles.lock().unwrap();
                            let token = state.ids.get_mut(&target).unwrap().take().unwrap();
                            token
                                .check()
                                .and(response)
                                .and_then(|r| state.product(r, &query.query, &entry))
                        };
                        let _ = tx.send(reply(&json!(target), result));
                    }),
                );
                if let Err(e) = pending {
                    self.handles.lock().unwrap().ids.insert(id.into(), None);
                    return Err(e);
                }
                return Ok(None);
            }
            Request::ReadBlob {
                blob,
                offset,
                length,
            } => self.handles.lock().unwrap().read(&blob, offset, length)?,
            Request::Cancel { target } => {
                let state = self.handles.lock().unwrap();
                let status = match state.ids.get(&target) {
                    Some(Some(token)) => {
                        token.cancel();
                        "accepted"
                    }
                    Some(None) => "already_finished",
                    None => "unknown",
                };
                json!({"status":status})
            }
            Request::Release { rev, blob } => {
                match (rev, blob) {
                    (Some(rev), None) => {
                        self.revisions.remove(&rev).ok_or_else(missing_revision)?;
                    }
                    (None, Some(blob)) => self.handles.lock().unwrap().release(&blob)?,
                    _ => return Err(invalid("Release exactly one rev or blob")),
                }
                json!({"released":true})
            }
        };
        Ok(Some(fields))
    }

    fn line(&mut self, line: &[u8]) -> Option<Value> {
        let mut id = Value::Null;
        let result = (|| -> Result<Option<Value>> {
            if line.len() as u64 > MAX_LINE {
                return Err(invalid("JSON line exceeds 8 MiB"));
            }
            let mut value: Value =
                serde_json::from_slice(line).map_err(|e| invalid(e.to_string()))?;
            let map = value
                .as_object_mut()
                .ok_or_else(|| invalid("Expected JSON object"))?;
            let Some(Value::String(name)) = map.remove("id") else {
                return Err(invalid("Expected string id"));
            };
            if name.is_empty() || name.len() > 128 {
                return Err(invalid("Expected id with 1..=128 bytes"));
            }
            {
                let mut state = self.handles.lock().unwrap();
                if state.ids.contains_key(&name) {
                    return Err(invalid("Duplicate request id"));
                }
                if state.ids.len() >= MAX_IDS {
                    return Err(memory_error("Session ID limit reached"));
                }
                state.ids.insert(name.clone(), None);
            }
            id = json!(name);
            if map.remove("v") != Some(json!(1)) {
                return Err(invalid("Expected protocol v=1"));
            }
            let request = serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
            self.process(&name, request)
        })();
        result.transpose().map(|r| reply(&id, r))
    }
}

/// Serve protocol v1. At EOF, drain accepted requests and flush their responses.
/// Open/revise publish synchronously. Evaluations pin their input before returning
/// control to the reader, so subsequent release and cancellation remain safe.
pub fn serve(
    engine: &Engine,
    mut input: impl BufRead,
    mut output: impl Write + Send,
) -> io::Result<()> {
    let config = engine.pool.config();
    let (tx, rx) = sync_channel::<Value>(16);
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || -> io::Result<()> {
            for value in rx {
                serde_json::to_writer(&mut output, &value)?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
            Ok(())
        });
        let mut session = Session {
            engine,
            tx,
            revisions: HashMap::new(),
            handles: Arc::new(Mutex::new(Handles {
                max_bytes: config.blob_bytes,
                max_blobs: config.blob_handles,
                ..Default::default()
            })),
        };
        let mut line = Vec::new();
        loop {
            line.clear();
            if (&mut input)
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut line)?
                == 0
            {
                break;
            }
            if line.len() as u64 > MAX_LINE && !line.ends_with(b"\n") {
                input.skip_until(b'\n')?;
            }
            if let Some(response) = session.line(&line) {
                if session.tx.send(response).is_err() {
                    break;
                }
            }
        }
        drop(session);
        writer
            .join()
            .map_err(|_| io::Error::other("Response writer panicked"))?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_leases_charge_shared_pixels_once_and_release_independently() {
        let mut handles = Handles {
            max_bytes: 8,
            max_blobs: 3,
            ..Default::default()
        };
        let pixels: Arc<[u8]> = Arc::from(*b"abcdefgh");
        let mut result = json!({});
        handles.lease(&mut result, pixels.clone()).unwrap();
        handles.lease(&mut result, pixels).unwrap();
        assert_eq!(handles.bytes, 8);
        assert_eq!(
            handles.lease(&mut result, Arc::from([0])).unwrap_err().code,
            "E_MEMORY_BUDGET"
        );
        handles.release("b0").unwrap();
        assert_eq!(handles.read("b0", 0, None).unwrap_err().code, "E_BLOB_GONE");
        assert_eq!(
            handles.read("b1", 2, Some(3)).unwrap()["data"],
            STANDARD.encode("cde")
        );
        assert!(handles.read("b1", 2, Some(MAX_CHUNK + 1)).is_err());
        assert!(handles.read("b1", usize::MAX, None).is_err());
        handles.release("b1").unwrap();
        assert_eq!(handles.bytes, 0);
    }
}
