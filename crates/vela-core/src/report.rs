//! Source-aware diagnostics and provenance for both CLI and Python consumers.
use crate::*;
use indexmap::IndexMap;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::LazyLock};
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
impl Vm {
    pub(crate) fn count_expansions(&mut self) {
        let mut seen = HashSet::new();
        for n in walk(&self.nodes) {
            if n.is_element() && seen.insert((n.file, n.at, n.trace.as_slice())) {
                *self.counts.source.entry((n.file, n.at)).or_default() += 1;
                *self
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
        static URL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?is)/\*.*?\*/|\burl\(\s*['"]?#([^\s'"()\\]+)['"]?\s*\)|"[^"]*"|'[^']*'"#)
                .unwrap()
        });
        static TIME: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^\s*([^\s.;]+)\.[a-zA-Z_][\w-]*(?:\(\d+\))?\s*(?:[+-]|$)").unwrap()
        });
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
                key if key == "href"
                    || n.xlinks.contains(k)
                    || key == "xlink:href" && n.projected =>
                {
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
                "fill" | "stroke" | "clip-path" | "mask" | "filter" | "cursor" | "marker"
                | "marker-start" | "marker-mid" | "marker-end" | "style" | "color-profile"
                | "shape-inside" | "shape-subtract" | "offset-path" => css(v, at, ids, pending),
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
impl Vm {
    pub(crate) fn step_references(&mut self, from: usize, open: bool) {
        if !self.options.steps || !self.scope_ids.is_empty() || self.in_scene() {
            return;
        }
        let mut refs = std::mem::take(&mut self.step_refs);
        if open {
            if let Some(n) = self.parents.last() {
                refs.scan(n, false);
            }
        } else {
            for n in walk(&self.nodes[from..]) {
                refs.scan(n, true);
            }
        }
        let mut pending: Vec<_> = refs.pending.keys().cloned().collect();
        pending.sort();
        let added: Vec<_> = pending
            .iter()
            .filter(|key| self.pending.binary_search(key).is_err())
            .cloned()
            .collect();
        self.pending = pending;
        for key in added {
            self.event("reference_pending", &key, refs.pending[&key].at);
        }
        self.step_refs = refs;
    }
    pub(crate) fn references(&mut self) -> Result<()> {
        let mut refs = References::default();
        for n in walk(&self.nodes) {
            refs.scan(n, true);
        }
        for (id, mut e) in refs.duplicates {
            if self.space.panel_count > 0 && id.starts_with("__vela_plane_") {
                e.message = format!("ID '{id}' conflicts with an internal plane reference");
                return Err(e);
            }
            self.duplicates.push((id, e.at));
            self.warnings.push(e);
        }
        self.pending.clear();
        for (id, e) in refs.pending {
            self.pending.push(id);
            self.warnings.push(e);
        }
        self.pending.sort();
        if self.options.strict_refs && !self.warnings.is_empty() {
            return Err(self.warnings[0].clone());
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
        if self.random_calls > 0 {
            out["seed"] = json!(self.seed)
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
        if !self.js_modules.is_empty() {
            out["javascript"] = json!(self.js_modules)
        }
        if !self.audio_resources.is_empty() {
            out["audio_files"] = json!(self.audio_resources)
        }
        if !self.image_resources.is_empty() {
            out["images"] = json!(self.image_resources)
        }
        out["project_sha256"] = json!(digest(
            &serde_json::to_vec(if out.as_object().unwrap().len() == 1 {
                &out["sources"]
            } else {
                &out
            })
            .unwrap()
        ));
        if let Some(report) = self.verification.report() {
            out["verification"] = report;
        }
        let all = walk(&self.nodes);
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
                .counts
                .source
                .get(&(n.file, n.at))
                .copied()
                .unwrap_or(1);
            let sites = self
                .counts
                .sites
                .get(&(n.file, n.at, n.calls.last().map(|p| p.1)))
                .copied()
                .unwrap_or(1);
            instances.push(json!({"header":header,"frame":n.trace.last().filter(|&&x|x<self.frames.len()).map_or(0,|x|x+1),"instances":count,"callsite_instances":sites}));
        }
        out["inspection"] = json!({"elements":elements,"instances":instances,"headers":headers,"frames":self.frames});
        out["origins"] = json!(origins);
        out["pending"] = json!(self.pending);
        out["duplicates"] = json!(self.duplicates);
        out["source"] = json!(self.options.filename);
        out["source_sha256"] = out["sources"][0]["sha256"].clone();
        out["output_sha256"] = json!(digest(output));
        out["output_bytes"] = json!(output.len());
        out["syntax"] = json!(self.version);
        out["opaque"] = json!(self.opaque);
        out["runtime_checked"] = false.into();
        out["strict_svg"] = json!(self.options.strict_svg);
        out["projection_digits"] = json!(self.options.projection_digits);
        out["vm"] = json!({"used":"rust","version":VERSION});
        out["backend"] = json!(format!("vela-rust/{VERSION}"));
        out["backend3d"] = json!({"used":"rust","jobs":self.options.jobs,"counters":self.render_stats,"parallel_frames":self.render_stats.parallel_frames});
        if self.options.profile3d {
            let t = &self.render_timings;
            // Rust passes scene data directly. Preserve the two transfer
            // columns for clients comparing profiles with previous releases.
            out["backend3d"]["timings"] = json!({
                "collect":t.collect.as_secs_f64(), "kernel":t.kernel.as_secs_f64(),
                "assemble":t.assemble.as_secs_f64(), "pack":0.0, "unpack":0.0,
            });
        }
        out["numeric"] = self.numeric_engine.summary(self.options.numeric);
        out["serialization"] = json!(if self.opaque {
            "opaque"
        } else {
            "XML 1.0 / UTF-8 / compact"
        });
        out["step_version"] = json!(2);
        out["limits"] = json!(self.limits);
        out["budget_used"] = json!({"source_bytes":self.source_bytes,"steps":self.steps,"allocation":self.allocated,"nodes":self.node_count,"output":output.len(),"modules":self.sources.len().saturating_sub(1)+self.js_modules.len(),"module_depth":self.module_depth,"audio_events":self.audio.events.len(),"audio_samples":self.audio.sample_calls,"audio_frames":self.audio.pcm.len()/8});
        out["steps"] = json!(self.steps);
        out["seed"] = json!(self.seed);
        out["active_seed"] = json!(self.active_seed);
        out["random_position"] = json!(self.random_position);
        out["random_calls"] = json!(self.random_calls);
        out["random_algorithm"] = "splitmix64-v1".into();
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
        out["svg_optimization"] = json!(self.svg_stats);
        out["svg_optimization"]["level"] = json!(self.options.optimization);
        out["svg_optimization"]["optimize_2d"] = json!(self.options.optimize_2d);
        out["svg_optimization"]["visual_error"] = json!(self.options.visual_error);
        out["svg_optimization"]["svg_target"] = json!(self.options.svg_target);
        if self.options.cache.is_some() {
            out["incremental"] = self.cache_stats.clone();
        }
        out
    }
}
