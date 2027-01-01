//! Incremental syntax is owned by the editor and released by one-shot builds.
#[cfg(feature = "scene")]
use crate::session::Pool;
use crate::{frontend, ir, Result, Source};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use vela_stdlib::vector::Stats;

#[cfg(all(test, feature = "scene"))]
mod tests;

#[derive(Clone)]
pub(crate) struct Unit {
    source: UnitSource,
    pub program: ir::Program,
}

#[derive(Clone)]
enum UnitSource {
    Parsed(frontend::Parsed),
    Paged(Arc<str>),
}

impl UnitSource {
    fn text(&self) -> &str {
        match self {
            Self::Parsed(p) => p.source(),
            Self::Paged(s) => s,
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct SourceCache {
    #[cfg(all(test, feature = "scene"))]
    probe: Option<Arc<tests::Probe>>,
    #[cfg(feature = "scene")]
    pub pool: std::sync::Weak<Pool>,
    units: BTreeMap<String, Unit>,
    /// Validated entry-file edit ranges, consumed on the first lower only.
    pub edits: Vec<ir::pages::Edit>,
    pub files: BTreeMap<String, Arc<str>>,
    pub editable: bool,
}

impl SourceCache {
    // With no shared scheduler, lower in link order without speculative file reads.
    pub fn workers(&self, _requested: usize) -> usize {
        #[cfg(feature = "scene")]
        match _requested {
            0 => crate::session::default_workers(),
            n => n.min(crate::session::MAX_WORKERS),
        }
        #[cfg(not(feature = "scene"))]
        {
            1
        }
    }
    pub fn retain_used(&mut self, sources: &[crate::Source]) {
        self.units
            .retain(|name, _| sources.iter().any(|s| s.name == *name));
        self.files.clear();
    }
    fn hit(&self, src: &Source, edited: bool) -> Option<&Unit> {
        self.units.get(&src.name).filter(|u| {
            std::ptr::eq(u.source.text(), &*src.text) || (!edited && u.source.text() == &*src.text)
        })
    }
    pub fn needs_lowering(&self, src: &Source) -> bool {
        self.hit(src, false).is_none()
    }
    pub fn schedule(&self, src: Source, _helpers: usize) -> Arc<Lowering> {
        let job = Arc::new(Lowering {
            #[cfg(all(test, feature = "scene"))]
            probe: self.probe.clone(),
            previous: self.units.get(&src.name).cloned(),
            src,
            editable: self.editable,
            result: OnceLock::new(),
        });
        #[cfg(feature = "scene")]
        Pool::schedule(&self.pool, _helpers, &job);
        job
    }
    pub fn lower(&mut self, src: &Source, stats: &mut Stats) -> Result<ir::Program> {
        let edits = std::mem::take(&mut self.edits);
        if let Some(unit) = self.hit(src, !edits.is_empty()) {
            stats.add("frontend_reused_bytes", src.text.len() as u64);
            stats.add("frontend_unit_hits", 1);
            return Ok(unit.program.clone());
        }
        #[cfg(all(test, feature = "scene"))]
        let _active = self.probe.as_ref().map(|probe| probe.enter(src));
        let unit = Unit::build(src, self.units.get(&src.name), &edits, self.editable, stats)?;
        Ok(self.install(src, unit))
    }
    fn install(&mut self, src: &Source, unit: Unit) -> ir::Program {
        if self.editable {
            let program = unit.program.clone();
            self.units.insert(src.name.clone(), unit);
            program
        } else {
            unit.program
        }
    }
}

/// The linker can claim queued work itself. It only waits for an already
/// running parser, never for a free worker or another module.
pub(crate) struct Lowering {
    #[cfg(all(test, feature = "scene"))]
    probe: Option<Arc<tests::Probe>>,
    pub src: Source,
    previous: Option<Unit>,
    editable: bool,
    result: OnceLock<Result<(Unit, Stats)>>,
}

impl Lowering {
    pub fn run(&self) -> &Result<(Unit, Stats)> {
        self.result.get_or_init(|| {
            std::panic::catch_unwind(|| {
                #[cfg(all(test, feature = "scene"))]
                let _active = self.probe.as_ref().map(|probe| probe.enter(&self.src));
                let mut stats = Stats::default();
                let unit = Unit::build(
                    &self.src,
                    self.previous.as_ref(),
                    &[],
                    self.editable,
                    &mut stats,
                )?;
                Ok((unit, stats))
            })
            .unwrap_or_else(|_| Err(crate::Error::new(0, "E_WORKER", "Module worker panicked")))
        })
    }
    pub fn cancel(&self) {
        let _ = self
            .result
            .get_or_init(|| Err(crate::Error::new(0, "E_BUDGET", "Compilation canceled")));
    }
    pub fn join(&self, cache: &mut SourceCache, stats: &mut Stats) -> Result<ir::Program> {
        let (unit, delta) = self.run().as_ref().map_err(Clone::clone)?;
        for (key, n) in &delta.0 {
            stats.add(key, *n);
        }
        Ok(cache.install(&self.src, unit.clone()))
    }
}

impl Unit {
    fn build(
        src: &Source,
        previous: Option<&Self>,
        edits: &[ir::pages::Edit],
        editable: bool,
        stats: &mut Stats,
    ) -> Result<Self> {
        let (program, parsed) = if let Some(program) =
            previous.and_then(|u| u.program.revise(u.source.text(), &src.text, edits, stats))
        {
            (program, None)
        } else {
            let parsed = frontend::incremental::parse_shared(
                &src.text,
                previous.and_then(|u| match &u.source {
                    UnitSource::Parsed(p) => Some(p),
                    UnitSource::Paged(_) => None,
                }),
            )?;
            stats.add("frontend_parsed_bytes", parsed.parsed_bytes as u64);
            stats.add("frontend_reused_bytes", parsed.reused_bytes as u64);
            let program = ir::lower(&parsed, previous.map(|u| &u.program), stats);
            (program, Some(parsed))
        };
        // Only editable non-paged IR needs the syntax tree for later reuse.
        let source = match parsed {
            Some(p) if editable && program.pages().is_none() => UnitSource::Parsed(p),
            _ => UnitSource::Paged(src.text.clone()),
        };
        Ok(Self { source, program })
    }
}

#[test]
fn paged_sources_release_syntax_and_resume_incremental_parsing_after_scope_changes() {
    let mut cache = SourceCache {
        editable: true,
        ..Default::default()
    };
    let svg = format!(
        "vela! 0.9;svg! \"0 0 10 10\" {{{}}}",
        "circle! 1 1 1;".repeat(ir::pages::PAGE + 1)
    );
    let src = |s: &str| crate::Source::shared("entry.vela".into(), s.into());
    let input = src(&svg);
    cache.lower(&input, &mut Stats::default()).unwrap();
    let stored = &cache.units[&input.name].source;
    assert!(matches!(stored, UnitSource::Paged(_)));
    assert!(std::ptr::eq(stored.text(), &*input.text));

    let dynamic = src(&svg.replacen("circle! 1", "circle! $time", 1));
    let program = cache.lower(&dynamic, &mut Stats::default()).unwrap();
    assert!(program.pages().is_none());
    let stored = &cache.units[&input.name].source;
    assert!(matches!(stored, UnitSource::Parsed(_)));
    assert!(std::ptr::eq(stored.text(), &*dynamic.text));

    let mut stats = Stats::default();
    cache.lower(&input, &mut stats).unwrap();
    assert!(stats.0["frontend_reused_bytes"] >= ("circle! 1 1 1;".len() * ir::pages::PAGE) as u64);
    assert!(matches!(
        cache.units[&input.name].source,
        UnitSource::Paged(_)
    ));
}
