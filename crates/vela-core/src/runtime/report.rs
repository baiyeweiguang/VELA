//! Source-aware diagnostics and provenance for both CLI and Python consumers.
use crate::*;
use indexmap::IndexMap;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use svg::scope::{css_attribute, TIME, URL};
// A non-emitting loop has exactly one changing binding. Keep the first
// real frame and reserve its successors' IDs without allocating JSON rows.
pub(crate) struct FrameRun {
    after: usize,
    count: usize,
    counter: String,
    first: f64,
    stride: f64,
}
impl Execution {
    pub(crate) fn defer_frames(&mut self, counter: &str, count: usize, first: f64, stride: f64) {
        self.trace.frame_runs.push(FrameRun {
            after: self.trace.frames.len(),
            count,
            counter: counter.into(),
            first,
            stride,
        });
        self.trace.next_id += count;
    }
    // Fragments use logical IDs. Decline a fragment containing deferred
    // frames, but allow independent fragments after it to use the cache.
    pub(crate) fn frame_slice(&self, base: usize) -> Option<&[Json]> {
        let start = self
            .trace
            .frames
            .len()
            .checked_sub(self.trace.next_id.checked_sub(base)?)?;
        if self
            .trace
            .frame_runs
            .last()
            .is_some_and(|r| r.after > start)
        {
            return None;
        }
        self.trace.frames.get(start..)
    }
    fn inspection_frames(&self) -> Vec<Json> {
        let mut out = Vec::with_capacity(self.trace.next_id);
        let mut runs = self.trace.frame_runs.iter().peekable();
        for (id, frame) in self.trace.frames.iter().enumerate() {
            out.push(frame.clone());
            if let Some(run) = runs.next_if(|r| r.after == id + 1) {
                let mut value = run.first;
                for index in 1..=run.count {
                    let mut row = frame.clone();
                    row[1]["index"] = index.into();
                    if let Some(binding) = row[1]["bindings"].get_mut(&run.counter) {
                        *binding = value.into();
                    }
                    value += run.stride;
                    out.push(row);
                }
            }
        }
        out
    }
}

fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn walk(nodes: &[Node]) -> Vec<&Node> {
    let mut stack: Vec<_> = nodes.iter().rev().collect();
    let mut all = vec![];
    while let Some(node) = stack.pop() {
        stack.extend(node.children.iter().rev());
        all.push(node)
    }
    all
}
#[derive(Default)]
pub(crate) struct Counts {
    source: HashMap<(usize, usize), usize>,
    sites: HashMap<(usize, usize, Option<usize>), usize>,
}
impl Execution {
    pub(crate) fn count_expansions(&mut self) {
        let mut seen = HashSet::new();
        for n in walk(&self.document.nodes) {
            if n.is_element() && seen.insert((n.file, n.at, n.trace.as_slice())) {
                *self.trace.counts.source.entry((n.file, n.at)).or_default() += 1;
                *self
                    .trace
                    .counts
                    .sites
                    .entry((n.file, n.at, n.calls.last().map(|v| v.1)))
                    .or_default() += 1;
            }
        }
    }
    fn calls(&self, calls: &[(String, usize)], files: &[usize]) -> Json {
        Json::Array(
            calls
                .iter()
                .enumerate()
                .map(|(i, (name, at))| {
                    let mut c = self.sources[files.get(i).copied().unwrap_or(0)].position(*at);
                    c["name"] = json!(name);
                    c
                })
                .collect(),
        )
    }
}
#[derive(Default)]
pub(crate) struct References {
    ids: HashSet<String>,
    pending: IndexMap<String, Error>,
    duplicates: Vec<(String, Error)>,
}
impl References {
    fn scan(&mut self, n: &Node, close: bool) {
        let error = |at, message| Error {
            file: Some(n.file),
            stack: n.calls.clone(),
            call_files: n.call_files.clone(),
            ..Error::new(at, "E_REFERENCE", message)
        };
        let pending = &mut self.pending;
        let ids = &mut self.ids;
        let refer = |id: &str, at, ids: &HashSet<String>, pending: &mut IndexMap<String, Error>| {
            if !id.is_empty() && !ids.contains(id) && !pending.contains_key(id) {
                pending.insert(id.into(), error(at, format!("Unresolved reference #{id}")));
            }
        };
        let css = |v: &str, at, ids: &HashSet<String>, pending: &mut IndexMap<String, Error>| {
            for m in URL.captures_iter(v) {
                if let Some(id) = m.get(1) {
                    if !v[..m.get(0).unwrap().start()].ends_with('-') {
                        refer(id.as_str(), at, ids, pending);
                    }
                }
            }
        };
        for (k, v) in &n.attrs {
            let at = n.offsets.get(k).copied().unwrap_or(n.at);
            match k.as_str() {
                "xml:id" | "id" => {
                    if !ids.insert(v.clone()) {
                        self.duplicates
                            .push((v.clone(), error(at, format!("Duplicate ID '{v}'"))));
                    }
                    pending.swap_remove(v);
                }
                key if n.is_href(key) => {
                    if let Some(key) = v.trim().strip_prefix('#') {
                        let key = percent_encoding::percent_decode_str(key).decode_utf8_lossy();
                        if !(n.namespace == svg::SVG
                            && key.starts_with("svgView(")
                            && key.ends_with(')'))
                        {
                            refer(&key, at, ids, pending);
                        }
                    }
                }
                "begin" | "end" if n.namespace == svg::SVG => {
                    for t in v.split(';') {
                        if let Some(c) = TIME.captures(t) {
                            refer(&c[1], at, ids, pending);
                        }
                    }
                }
                key if css_attribute(key) => css(v, at, ids, pending),
                _ => {}
            }
        }
        if close && n.local() == "style" && n.namespace == svg::SVG {
            let text = n
                .children
                .iter()
                .filter(|c| matches!(c.name.as_str(), "!text" | "!cdata"))
                .map(|c| c.value.as_str())
                .collect::<String>();
            css(&text, n.at, ids, pending);
        }
    }
}
impl Execution {
    pub(crate) fn step_references(&mut self, from: usize, open: bool) {
        if !self.options.steps || !self.trace.scope_ids.is_empty() || self.capturing() {
            return;
        }
        let mut refs = std::mem::take(&mut self.trace.step_refs);
        if open {
            if let Some(n) = self.document.parents.last() {
                refs.scan(n, false);
            }
        } else {
            for n in walk(&self.document.nodes[from..]) {
                refs.scan(n, true);
            }
        }
        let mut pending: Vec<_> = refs.pending.keys().cloned().collect();
        pending.sort();
        let added: Vec<_> = pending
            .iter()
            .filter(|key| self.document.pending.binary_search(key).is_err())
            .cloned()
            .collect();
        self.document.pending = pending;
        for key in added {
            self.event("reference_pending", &key, refs.pending[&key].at);
        }
        self.trace.step_refs = refs;
    }
    pub(crate) fn references(&mut self) -> Result<()> {
        self.scope_objects()?;
        let mut refs = References::default();
        for n in walk(&self.document.nodes) {
            refs.scan(n, true);
        }
        for (id, mut e) in refs.duplicates {
            if let Some(msg) = self
                .extension
                .current()
                .and_then(|state| state.conflict(&id))
            {
                e.message = msg;
                return Err(e);
            }
            self.document.duplicates.push((id, e.at));
            self.trace.warnings.push(e);
        }
        self.document.pending.clear();
        for (id, e) in refs.pending {
            self.document.pending.push(id);
            self.trace.warnings.push(e);
        }
        self.document.pending.sort();
        if self.options.strict_refs && !self.trace.warnings.is_empty() {
            return Err(self.trace.warnings[0].clone());
        }
        Ok(())
    }
    pub fn diagnostic(&self, err: &Error) -> Json {
        let file = err.file.unwrap_or(self.file);
        let fallback = Source::new(self.options.filename.clone(), String::new());
        let src = self.sources.get(file).unwrap_or(&fallback);
        let mut out = src.position(err.at);
        let line = out["line"].as_u64().unwrap() as usize;
        let col = out["column"].as_u64().unwrap() as usize;
        let text = src.text.lines().nth(line - 1).unwrap_or_default();
        let left = col
            .saturating_sub(121)
            .min(text.chars().count().saturating_sub(240));
        if text.chars().count() > 240 {
            out["snippet_column"] = json!(left + 1);
        }
        out["snippet"] = json!(text.chars().skip(left).take(240).collect::<String>());
        out["code"] = json!(err.code);
        out["message"] = json!(err.message);
        out["runtime_checked"] = false.into();
        out["node"] = Json::Null;
        let mut imports = Vec::new();
        let mut index = file;
        while let Some(Some((parent, at))) = self.via.get(index) {
            imports.push(self.sources[*parent].position(*at));
            index = *parent;
        }
        imports.reverse();
        if !imports.is_empty() {
            out["imports"] = json!(imports)
        }
        out["calls"] = json!(err
            .stack
            .iter()
            .enumerate()
            .map(|(i, (name, at))| {
                let mut q = self
                    .sources
                    .get(err.call_files.get(i).copied().unwrap_or(file))
                    .unwrap_or(src)
                    .position(*at);
                q["name"] = json!(name);
                q
            })
            .collect::<Vec<_>>());
        if let Some(i) = err.frame {
            out["frame"] = json!(i)
        }
        if self.random.random_calls > 0 {
            out["seed"] = json!(self.random.seed)
        }
        out.as_object_mut().unwrap().extend(err.details.clone());
        for key in ["calls", "imports"] {
            if let Some(list) = out
                .get_mut(key)
                .and_then(Json::as_array_mut)
                .filter(|v| v.len() > 12)
            {
                let count = list.len() - 12;
                list.drain(6..6 + count);
                out[format!("{key}_omitted")] = json!({"after":6,"count":count});
            }
        }
        fn clip(v: &mut Json, n: usize) {
            if let Some(s) = v.as_str().filter(|s| s.chars().count() > n) {
                let first = s.chars().take(n / 2).collect::<String>();
                let last = s
                    .chars()
                    .skip(s.chars().count() - n / 2 + 1)
                    .collect::<String>();
                *v = json!(format!("{first}…{last}"));
            }
        }
        clip(&mut out["message"], 512);
        if out["node"].is_object() {
            clip(&mut out["node"]["name"], 160);
        }
        for row in out["calls"].as_array_mut().unwrap() {
            clip(&mut row["name"], 160);
        }
        for k in ["attribute", "parameter"] {
            if let Some(v) = out.get_mut(k) {
                clip(v, 160)
            }
        }
        out
    }
    pub fn manifest(&self, output: &[u8]) -> Json {
        let files:Vec<_>=self.sources.iter().enumerate().map(|(i,src)|{
            json!({"path":self.project_path(i).unwrap_or_else(|_|src.name.clone()),"sha256":digest(src.text.as_bytes())})
        }).collect();
        let mut out = json!({"sources":files});
        if !self.host.audio_resources.is_empty() {
            out["audio_files"] = json!(self.host.audio_resources)
        }
        if !self.host.image_resources.is_empty() {
            out["images"] = json!(self.host.image_resources)
        }
        out["project_sha256"] = json!(digest(
            &serde_json::to_vec(if out.as_object().unwrap().len() == 1 {
                &out["sources"]
            } else {
                &out
            })
            .unwrap()
        ));
        if let Some(report) = self.verification_report() {
            out["verification"] = report;
        }
        let all = walk(&self.document.nodes);
        let mut origins = vec![];
        let mut elements = vec![];
        let mut instances = vec![];
        let mut headers = vec![];
        let mut layouts = HashMap::new();
        let mut identifiers = HashMap::new();
        for n in all {
            let src = &self.sources[n.file];
            let mut row = src.position(n.at);
            row["name"] = json!(n.name);
            row["calls"] = self.calls(&n.calls, &n.call_files);
            origins.push(row);
            if !n.is_element() {
                continue;
            }
            let id = (n.file, n.at, n.trace.as_slice());
            if let Some(index) = identifiers.get(&id) {
                elements.push(*index);
                continue;
            }
            identifiers.insert(id, instances.len());
            let layout = n.fields.iter().collect::<Vec<_>>();
            let header = *layouts.entry((n.file, layout)).or_insert_with(|| {
                let mut fields = Map::new();
                for (k, f) in &n.fields {
                    let mut p = src.position(f.at);
                    p.as_object_mut().unwrap().remove("file");
                    p["kind"] = json!(f.kind);
                    if f.at != f.value {
                        p["value_offset"] = f.value.into()
                    }
                    if let Some(name) = &f.binding {
                        p["binding"] = json!(name)
                    }
                    if let Some((file, at)) = f.argument {
                        p["argument"] = self.sources[file].position(at);
                    }
                    if let Some(path) = &f.path {
                        p["path"] = json!(path)
                    }
                    if f.overrides > 0 {
                        p["overrides"] = f.overrides.into()
                    }
                    fields.insert(k.clone(), p);
                }
                headers.push(fields);
                headers.len() - 1
            });
            elements.push(instances.len());
            let count = self
                .trace
                .counts
                .source
                .get(&(n.file, n.at))
                .copied()
                .unwrap_or(1);
            let sites = self
                .trace
                .counts
                .sites
                .get(&(n.file, n.at, n.calls.last().map(|p| p.1)))
                .copied()
                .unwrap_or(1);
            instances.push(json!({"header":header,"frame":n.trace.last().filter(|&&x|x<self.trace.next_id).map_or(0,|x|x+1),"instances":count,"callsite_instances":sites}));
        }
        out["inspection"] =
            json!({"elements":elements,"instances":instances,"headers":headers,"frames":[]});
        out["inspection"]["frames"] = Json::Array(self.inspection_frames());
        out["origins"] = json!(origins);
        out["pending"] = json!(self.document.pending);
        out["duplicates"] = json!(self.document.duplicates);
        out["source"] = json!(self.options.filename);
        out["source_sha256"] = out["sources"][0]["sha256"].clone();
        out["output_sha256"] = json!(digest(output));
        out["output_bytes"] = json!(output.len());
        out["syntax"] = json!(self.version);
        out["opaque"] = json!(self.document.opaque);
        out["runtime_checked"] = false.into();
        out["strict_svg"] = json!(self.options.strict_svg);
        out["vm"] = json!({"used":"rust","version":VERSION});
        out["backend"] = json!(format!("vela-rust/{VERSION}"));
        if let Some(p) = self.providers {
            (p.report)(self, &mut out);
        }
        out["numeric"] = self.numeric_engine.summary(self.options.numeric);
        out["serialization"] = json!(if self.document.opaque {
            "opaque"
        } else {
            "XML 1.0 / UTF-8 / compact"
        });
        out["step_version"] = json!(2);
        out["limits"] = json!(self.budget.limits);
        let audio = self.audio.current();
        out["budget_used"] = json!({"source_bytes":self.source_bytes,"steps":self.budget.steps,"allocation":self.budget.allocated,"nodes":self.budget.node_count,"output":output.len(),"modules":self.sources.len().saturating_sub(1),"module_depth":self.module_depth,"audio_events":audio.map_or(0, |a| a.events.len()),"audio_samples":audio.map_or(0, |a| a.sample_calls),"audio_frames":audio.map_or(0, |a| a.pcm.len()/8)});
        out["steps"] = json!(self.budget.steps);
        out["seed"] = json!(self.random.seed);
        out["active_seed"] = json!(self.random.active_seed);
        out["random_position"] = json!(self.random.random_position);
        out["random_calls"] = json!(self.random.random_calls);
        out["random_algorithm"] = "splitmix64-v1".into();
        if let Some(p) = self.providers {
            (p.audio_report)(self, &mut out);
        }
        out["svg_optimization"] = json!(self.document.svg_stats);
        out["svg_optimization"]["level"] = json!(self.options.optimization);
        out["svg_optimization"]["optimize_2d"] = json!(self.options.optimize_2d);
        out["svg_optimization"]["svg_target"] = json!(self.options.svg_target);
        if self.options.cache.is_some() {
            out["incremental"] = self.cache_stats.clone();
        }
        out
    }

    #[cfg(feature = "media")]
    pub(super) fn report_provider(&self, out: &mut Json) {
        vela_stdlib::binding::report(out, &self.options, &self.render_stats, &self.render_timings);
    }

    #[cfg(feature = "media")]
    pub(super) fn report_audio(&self, out: &mut Json) {
        out["audio"] = self.audio.summary(&self.options);
        if self.audio.reuse_stats.events > 0 {
            out["wave_reuse"] = json!(self.audio.reuse_stats);
        }
        for e in &self.audio.events {
            let item = &mut out["audio"]["events"][e.index];
            item.as_object_mut().unwrap().extend(
                self.sources[e.file]
                    .position(e.at)
                    .as_object()
                    .unwrap()
                    .clone(),
            );
            item["calls"] = self.calls(&e.calls, &e.call_files);
        }
    }
}
