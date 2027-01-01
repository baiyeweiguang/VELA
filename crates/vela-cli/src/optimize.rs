//! Greedy, exact source extraction. Every proposed substitution must save
//! tokens in the whole file and recompile to the same XML document.
use crate::token_count::Counter;
use indexmap::IndexMap;
use serde_json::{json, Value as Json};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};
use vela_core::{
    delivery::media::xml::{attributes, equivalent, quote, read_xml, Group, Plan},
    frontend::{format_source, is_identifier, parse, Block, ExprKind, Field, StmtKind},
    Error, Node, Options, Result,
};

fn is_static(block: &Block) -> bool {
    let mut stack = vec![block];
    while let Some(block) = stack.pop() {
        for stmt in &block.code {
            match &stmt.kind {
                StmtKind::Literal(_, _, v) if matches!(v.kind, ExprKind::Str(_)) => {}
                StmtKind::Element(_, fields, children)
                    if fields.iter().all(|field| match field {
                        Field::Arg(v) | Field::Named(_, _, v) => {
                            matches!(v.kind, ExprKind::Str(_) | ExprKind::Bare(_))
                        }
                        Field::Spread(_) => false,
                    }) =>
                {
                    stack.extend(children)
                }
                _ => return false,
            }
        }
    }
    true
}

#[derive(Default)]
struct Counts<'a> {
    values: IndexMap<&'a str, usize>,
    groups: IndexMap<Group<'a>, usize>,
    trees: IndexMap<usize, Vec<&'a Node>>,
}

fn collect(doc: &[Node]) -> Counts<'_> {
    let mut observations = Counts::default();
    let mut stack: Vec<_> = doc.iter().map(|n| (n, true)).collect();
    let mut nodes = vec![];
    while let Some((n, root)) = stack.pop() {
        nodes.push((n, root));
        if !n.is_element() {
            *observations.values.entry(&n.value).or_default() += 1;
            continue;
        }
        let (args, fields) = attributes(n, root);
        for v in args.into_iter().chain(fields.values().copied()) {
            *observations.values.entry(v).or_default() += 1;
        }
        let group: Group<'_> = fields
            .into_iter()
            .filter(|(k, _)| *k != "__proto__" && !k.starts_with("xmlns"))
            .collect();
        if group.len() >= 2 {
            *observations.groups.entry(group).or_default() += 1;
        }
        stack.extend(n.children.iter().map(|child| (child, false)));
    }

    // Intern structural identities bottom-up. Keep XML offsets separate:
    // every occurrence is replaced when a macro is extracted.
    let mut trees = HashMap::new();
    let mut ids = HashMap::new();
    for (node, _) in nodes.iter().rev() {
        let mut attrs: Vec<_> = node.attrs.iter().collect();
        attrs.sort_unstable();
        let children: Vec<usize> = node.children.iter().map(|x| ids[&x.at]).collect();
        let key = (
            &node.name,
            &node.namespace,
            &node.value,
            &node.target,
            attrs,
            children,
        );
        let id = trees.len();
        ids.insert(node.at, *trees.entry(key).or_insert(id));
    }
    for (node, root) in nodes {
        if !root && node.is_element() {
            observations
                .trees
                .entry(ids[&node.at])
                .or_default()
                .push(node);
        }
    }
    observations
}

fn common_groups<'a>(groups: IndexMap<Group<'a>, usize>) -> Vec<Group<'a>> {
    let mut candidates: HashSet<_> = groups
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(g, _)| g.clone())
        .collect();
    for (i, g) in groups.keys().take(256).enumerate() {
        for h in groups.keys().take(i) {
            let common: Group<'_> = g.intersection(h).copied().collect();
            if common.len() >= 2 {
                candidates.insert(common);
            }
        }
    }
    let mut ranked: Vec<_> = candidates
        .into_iter()
        .map(|g| {
            let count: usize = groups
                .iter()
                .filter(|(h, _)| g.is_subset(h))
                .map(|(_, n)| n)
                .sum();
            let size: usize = g
                .iter()
                .map(|(k, v)| k.chars().count() + v.chars().count())
                .sum();
            (count * size, g)
        })
        .collect();
    ranked.sort_unstable();
    ranked.into_iter().rev().take(96).map(|(_, g)| g).collect()
}

#[derive(Clone, Default)]
struct Candidate<'a> {
    definitions: Vec<String>,
    plan: Plan<'a>,
}

impl Candidate<'_> {
    fn variable(&self) -> String {
        let n = self.definitions.len();
        if n < 26 {
            ((b'a' + n as u8) as char).to_string()
        } else {
            format!("v{n}")
        }
    }
    fn js_value(&self, x: &str) -> String {
        if let Some(code) = self.plan.values.get(x) {
            return code[1..].to_string();
        }
        if x == "0"
            || (!x.starts_with('0')
                && (1..=14).contains(&x.len())
                && x.bytes().all(|b| b.is_ascii_digit()))
        {
            x.into()
        } else {
            quote(x)
        }
    }
}

struct Search<'a> {
    doc: &'a [Node],
    version: &'a str,
    text: String,
    best: Candidate<'a>,
    count: &'a mut dyn FnMut(&str) -> Result<usize>,
    changes: Vec<Json>,
    cost: usize,
}

impl<'a> Search<'a> {
    fn propose(&mut self, stage: &str, candidate: Candidate<'a>) -> Result<()> {
        let text = format!(
            "vela! {};{}{}",
            self.version,
            candidate.definitions.concat(),
            candidate.plan.render(self.doc, true)
        );
        let cost = (self.count)(&text)?;
        if cost < self.cost
            && crate::execution(Options::default())
                .compile(vela_core::Output::SVG, &text)
                .and_then(|svg| read_xml(&svg))
                .is_ok_and(|output| equivalent(self.doc, &output))
        {
            self.changes.push(json!({
                "pass":stage,
                "before":self.cost,
                "after":cost,
                "saved":self.cost-cost
            }));
            self.text = text;
            self.cost = cost;
            self.best = candidate;
        }
        Ok(())
    }
    fn run(mut self) -> Result<(String, Json)> {
        let Counts {
            mut values,
            groups,
            trees,
        } = collect(self.doc);
        self.propose("canonical", Candidate::default())?;
        for (&v, &n) in &values {
            if !(2..=4096).contains(&v.matches(';').count())
                || self.best.plan.values.contains_key(v)
            {
                continue;
            }
            let mut occurrences: HashMap<&str, usize> = HashMap::new();
            for frame in v.split(';').filter(|s| s.chars().count() >= 3) {
                *occurrences.entry(frame).or_default() += 1;
            }
            if !occurrences.values().any(|&c| c > 1) {
                continue;
            }
            let mut p = self.best.clone();
            let mut items = vec![];
            for frame in v.split(';') {
                if occurrences.get(frame).is_some_and(|&c| c > 1)
                    && !p.plan.values.contains_key(frame)
                {
                    let name = p.variable();
                    p.definitions
                        .push(format!("const {name}={};", quote(frame)));
                    p.plan.values.insert(frame, format!("${name}"));
                }
                items.push(p.js_value(frame));
            }
            let code = format!(r#"[{}].join(";")"#, items.join(","));
            let expr = if n > 1 {
                let name = p.variable();
                p.definitions.push(format!("const {name}={code};"));
                format!("${name}")
            } else {
                format!("$({code})")
            };
            p.plan.values.insert(v, expr);
            self.propose("sequence", p)?;
        }
        values.sort_by_key(|_, n| Reverse(*n));
        for (v, n) in values {
            if n < 2 || v.chars().count() < 4 || self.best.plan.values.contains_key(v) {
                continue;
            }
            let mut p = self.best.clone();
            let name = p.variable();
            p.definitions.push(format!("const {name}={};", quote(v)));
            p.plan.values.insert(v, format!("${name}"));
            self.propose("string", p)?;
        }
        for nodes in trees.into_values().rev().filter(|ns| ns.len() >= 2) {
            let mut p = self.best.clone();
            let name = p.variable();
            let body = p
                .plan
                .render(std::slice::from_ref(*nodes.last().unwrap()), false);
            p.definitions.push(format!("macro {name}(){{{body}}}"));
            for node in nodes {
                p.plan.macros.insert(node.at, name.clone());
            }
            self.propose("macro", p)?;
        }
        for group in common_groups(groups) {
            let mut p = self.best.clone();
            let name = p.variable();
            let fields = group
                .iter()
                .map(|&(k, v)| {
                    let key = if k.is_ascii() && is_identifier(k) {
                        k.into()
                    } else {
                        quote(k)
                    };
                    format!("{key}:{}", p.js_value(v))
                })
                .collect::<Vec<_>>()
                .join(",");
            p.definitions.push(format!("const {name}={{{fields}}};"));
            p.plan.groups.push((group, name));
            self.propose("attributes", p)?;
        }
        Ok((self.text, Json::Array(self.changes)))
    }
}

pub(crate) fn standalone(source: &str, encoding: &str, opts: Options) -> Result<String> {
    let mut counter = Counter::open(encoding)?;
    let compact = format_source(source, true)?;
    let (text, _) = optimize(source, &compact, opts, |text| counter.count(text))?;
    Ok(text)
}

/// Optimize with a caller-supplied token counter. Check the compact candidate
/// against both the full mix and each track before trying static substitutions.
pub fn optimize(
    source: &str,
    compact: &str,
    mut opts: Options,
    mut count: impl FnMut(&str) -> Result<usize>,
) -> Result<(String, Json)> {
    let mut vm = crate::execution(opts.clone());
    let output = vm.compile(vela_core::Output::SVG, source)?;
    opts.seed = vm.random.seed;
    let mut check = crate::execution(opts);
    if check.compile(vela_core::Output::SVG, compact)? != output
        || vm.audio.pcm != check.audio.pcm
        || vm.audio.events.len() != check.audio.events.len()
        || !vm
            .audio
            .events
            .iter()
            .zip(&check.audio.events)
            .all(|(a, b)| {
                (a.track, a.start, a.channels, &a.pcm) == (b.track, b.start, b.channels, &b.pcm)
            })
    {
        return Err(Error::new(0, "E_XML", "Formatting changed the output"));
    }
    let left = count(source)?;
    let right = count(compact)?;
    let text = if left <= right {
        source.to_string()
    } else {
        compact.to_string()
    };
    let program = parse(source)?;
    if vm.document.opaque || !program.imports.is_empty() || !is_static(&program.block) {
        return Ok((text, Json::Array(vec![])));
    }
    let doc = read_xml(&output)?;
    Search {
        doc: &doc,
        version: &program.version,
        text,
        best: Candidate::default(),
        cost: left.min(right),
        count: &mut count,
        changes: vec![],
    }
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_counts_cover_the_complete_source() {
        let source = format!("vela! 0.6;svg!{{{}}}", "circle! 1 2 3 fill=red;".repeat(10));
        let (text, changes) =
            optimize(&source, &source, Options::default(), |s| Ok(s.len())).unwrap();
        let changes = changes.as_array().unwrap();
        assert!(changes.iter().any(|row| row["pass"] == "macro"));
        let saved: u64 = changes
            .iter()
            .map(|row| row["saved"].as_u64().unwrap())
            .sum();
        assert_eq!(saved as usize, source.len() - text.len());
        assert!(text.starts_with("vela! 0.6;"));
    }

    #[cfg(feature = "media")]
    #[test]
    fn formatting_must_preserve_each_audio_track() {
        let source =
            "vela! 0.6;import {pcm} from \"std:audio\";svg!{sound! $(pcm(.001,s=>.125)) track=1;}";
        let changed = source.replace("track=1", "track=2");
        let error = optimize(source, &changed, Options::default(), |s| Ok(s.len())).unwrap_err();
        assert_eq!(error.code, "E_XML");
    }
}
