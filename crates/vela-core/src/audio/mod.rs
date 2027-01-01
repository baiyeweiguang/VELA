//! Host boundary for an audio track. The library owns event sequencing,
//! block selection, graph state, mixing and sample conversion.
use crate::runtime::callbacks;
use crate::{time::parse_time, Error, Execution, Options, Result, Value};
#[cfg(test)]
use dsp::{wave::construct, Samples};

use vela_stdlib::audio::{
    self as dsp,
    schedule::{Sampling, Track},
};
#[cfg(test)]
type Wave = dsp::wave::Wave<Value>;
pub type Audio = Track<Execution>;
/// Bounded, thread-safe cache. Clones share only detached PCM and costs,
/// never live lexical state, readers or VM references.
#[derive(Clone, Default)]
pub struct AudioBlocks(crate::cache::Fragments);

impl Execution {
    /// Request just [start, start + duration), in seconds, before compile.
    /// A missing duration runs to the declared end or last sound. Selection
    /// is on absolute sample boundaries, not separately rounded lengths.
    pub fn audio_window(
        &mut self,
        start: f64,
        duration: Option<f64>,
        blocks: Option<AudioBlocks>,
    ) -> Result<()> {
        if !start.is_finite() || duration.is_some_and(|t| !t.is_finite()) {
            return Err(Error::new(
                0,
                "E_EXPORT_TIME",
                "Expected finite audio times",
            ));
        }
        self.audio.select(
            crate::time::seconds(start),
            duration.map(crate::time::seconds),
            self.options.sample_rate,
            blocks,
        )?;
        Ok(())
    }

    // A literal or host parameter can bound an early !sound even when the
    // work duration appears later. Leave other expressions in source order.
    pub(crate) fn bound_audio_duration(&mut self, program: &crate::ir::Program) {
        use crate::ir::{ExprKind, Stmt};
        if !self.audio.windowed || self.audio.last_frame.is_some() {
            return;
        }
        let Some(expr) = program.block.code.iter().find_map(Stmt::work_duration) else {
            return;
        };
        let duration = match &expr.kind {
            ExprKind::Num(n) => Some(*n),
            ExprKind::Str(s) => parse_time(&Value::Str(s.to_string())),
            ExprKind::Id(name) => self.verification.inputs.get(name).copied(),
            _ => None,
        };
        if let Some(t) = duration {
            self.audio.bound(t, self.options.sample_rate);
        }
    }
}

impl Sampling for Execution {
    type Kernel = crate::runtime::SamplePlan;
    type Blocks = crate::cache::PcmPlan;
    type Store = AudioBlocks;
    fn track(&self) -> &Audio {
        &self.audio
    }
    fn track_mut(&mut self) -> &mut Audio {
        &mut self.audio
    }
    fn options_mut(&mut self) -> &mut Options {
        &mut self.options
    }
    fn duration(&self) -> Option<f64> {
        self.duration
    }
    fn replaying(&self) -> bool {
        self.binding.replaying && !self.verification.guarded
    }
    fn visual_frame(&self) -> bool {
        self.options.svg_only && self.target == crate::program::Target::Scene
    }
    fn absolute(&self) -> bool {
        self.binding.facts.audio_time
    }
    fn set_time(&self, t: f64) {
        self.globals.define("time", Value::Num(t), false);
    }
    fn inspect(f: &crate::Closure, pending: &mut Vec<Value>) -> bool {
        callbacks::inspect(f, pending)
    }
    fn key(&self, callback: &Value, frames: usize) -> Option<[u8; 32]> {
        self.wave_key(callback, frames)
    }
    fn hits(&self, callback: &Value) -> usize {
        self.numeric_engine.hits(callback)
    }
    fn batch(&mut self) {
        self.numeric_engine.batch()
    }
    fn event(&mut self, kind: &str, name: &str, at: usize) {
        self.event(kind, name, at)
    }
    fn read_wav(&mut self, args: &[Value], at: usize) -> Result<(Value, u32, usize)> {
        let recording =
            self.read_resource(args, at, "audio", "E_AUDIO_PATH", "E_AUDIO_DISABLED")?;
        let path = &recording.path;
        let (samples, rate, channels, frames) = dsp::wav::import(self, &recording.data, path, at)?;
        recording.record(
            &mut self.host.audio_resources,
            at,
            "E_AUDIO_PATH",
            "Recording",
            serde_json::json!({"format":"wav","sample_rate":rate,"channels":channels,"frames":frames}),
        )?;
        Ok((samples, rate, channels))
    }
    fn isolated<R>(
        &mut self,
        callback: &Value,
        at: usize,
        stream: Option<u64>,
        run: impl FnOnce(&mut Self) -> Result<R>,
    ) -> Result<R> {
        callbacks::isolated(self, callback, at, stream, |vm| {
            let old = vm
                .absolute()
                .then(|| vm.globals.get("time", at))
                .transpose()?;
            let previous = vm
                .audio
                .blocks
                .clone()
                .filter(|_| !vm.options.steps && vm.trace.on_event.is_none())
                .map(|store| vm.cache.fragments.replace(store.0));
            let result = run(vm);
            if let Some(blocks) = previous {
                vm.cache.fragments = blocks;
            }
            if let Some(time) = old {
                vm.globals.define("time", time, false);
            }
            result
        })
    }
}
#[cfg(test)]
mod packed_tests;
#[cfg(test)]
mod tests;
