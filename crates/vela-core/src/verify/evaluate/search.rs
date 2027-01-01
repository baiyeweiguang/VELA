//! Only interval enclosures prove a universal assertion. Probe actual
//! instants for counterexamples, including knots near an inconclusive bound.
use super::*;
use crate::verify::diagnostic::{exact, MAX_SUBDIVISION};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap},
};

type Comparison = (Range, String, Range);
fn priority(comparison: Option<&Comparison>) -> Q {
    match comparison {
        Some((x, op, y)) => match op.as_str() {
            "≥" | ">=" | ">" => &y.hi - &x.lo,
            "≤" | "<=" | "<" => &x.hi - &y.lo,
            _ => int(0),
        },
        None => int(0),
    }
}

impl Eval<'_, '_> {
    fn replay_at(
        &mut self,
        name: &str,
        body: &Term,
        vars: &mut Vars,
        t: &Q,
    ) -> Check<Option<bool>> {
        self.trace.probes += 1;
        self.trace.empty_paint = None;
        self.detail = Json::Null;
        vars.insert(name.to_owned(), num(t.clone()));
        self.trace.probing = Some(t.clone());
        let result = self.value(body, vars).and_then(|v| v.truth());
        self.trace.probing = None;
        match result {
            Ok(false) => {
                self.witness[name] = vars[name].json();
                if !t.is_integer() {
                    self.witness["time_exact"] = json!(exact(t));
                }
                Ok(Some(false))
            }
            Err(e) if e == "Bounds overlap" => Ok(None),
            other => other.map(Some),
        }
    }

    pub(super) fn time_interval(
        &mut self,
        name: &str,
        body: &Term,
        vars: &mut Vars,
        domain: Range,
        closed: bool,
    ) -> Check<Val> {
        self.trace.sampled = None;
        let mut pending = BinaryHeap::new();
        let mut seen = BTreeSet::new();
        let mut unresolved = None;
        let mut extras = 0;
        let mut knots = None;
        // Rank ambiguous siblings by possible violation, then explore one
        // path to resolution. Deterministic left-first tie breaking.
        pending.push((
            int(0),
            0usize,
            Reverse(domain.lo.clone()),
            domain.hi.clone(),
        ));
        while let Some((_, depth, Reverse(lo), hi)) = pending.pop() {
            let span = Range { lo, hi };
            self.trace.peak_time = None;
            self.trace.intervals += 1;
            if self.trace.intervals > 4096 {
                return Err("SVG interval budget exceeded".into());
            }
            self.trace.span = Some((span.clone(), depth));
            self.trace.comparison = None;
            charge(self.fuel, 64)?;
            vars.insert(name.to_owned(), Val::N(span.clone()));
            let result = self.value(body, vars).and_then(|v| v.truth());
            match result {
                Ok(true) => continue,
                Err(e) if e != "Bounds overlap" => return Err(e),
                _ => (),
            }
            let mid = (&span.lo + &span.hi) / int(2);
            let mut probes = vec![];
            if let Some(t) = self
                .trace
                .peak_time
                .take()
                .filter(|t| t > &span.lo && t < &span.hi)
            {
                probes.push(t);
            }
            probes.push(mid.clone());
            if depth == 0 {
                probes.push(span.lo.clone());
                if closed {
                    probes.push(span.hi.clone())
                }
            }
            let enclosure = self.trace.comparison.take();
            let mut i = 0;
            while i < probes.len() {
                let probe = probes[i].clone();
                i += 1;
                if probe == domain.hi && !closed || !seen.insert(probe.clone()) {
                    continue;
                }
                let replay = self.replay_at(name, body, vars, &probe);
                self.trace.comparison = enclosure.clone();
                match replay? {
                    Some(false) => return Ok(Val::Bool(false)),
                    // For overlapping spatial bounds, try nearby changes in
                    // the actual SVG before bisecting the same time again.
                    uncertain
                        if (uncertain.is_none() || depth >= 6)
                            && extras < 12
                            && !self.trace.objects.is_empty() =>
                    {
                        if knots.is_none() {
                            knots = Some(self.evidence.scene()?.events(
                                &self.trace.objects,
                                &domain,
                                self.fuel,
                            )?);
                        }
                        let events = knots.as_ref().unwrap();
                        for t in [
                            events.range(..&probe).next_back(),
                            events
                                .range((
                                    std::ops::Bound::Excluded(&probe),
                                    std::ops::Bound::Unbounded,
                                ))
                                .next(),
                        ]
                        .into_iter()
                        .flatten()
                        {
                            if !seen.contains(t) && extras < 12 {
                                probes.push(t.clone());
                                extras += 1;
                            }
                        }
                    }
                    _ => (),
                }
            }
            self.detail = Json::Null;
            if depth >= MAX_SUBDIVISION || span.lo == span.hi {
                unresolved.get_or_insert((span, depth, enclosure, self.trace.intervals));
            } else {
                let risk = if self.trace.objects.len() > 1 {
                    priority(enclosure.as_ref())
                } else {
                    int(0)
                };
                pending.push((risk.clone(), depth + 1, Reverse(span.lo), mid.clone()));
                pending.push((risk, depth + 1, Reverse(mid), span.hi));
            }
            // Once proof is impossible, reserve a bounded second pass for
            // counterexamples on the remaining frontier. Never drop a gap.
            if let Some((_, _, _, at)) = &unresolved {
                if self.trace.intervals - at >= 24 {
                    break;
                }
            }
        }
        if let Some((span, depth, comparison, _)) = unresolved {
            self.trace.span = Some((span, depth));
            self.trace.comparison = comparison;
            return Err("Bounds overlap at SVG time resolution".into());
        }
        Ok(Val::Bool(true))
    }
}
