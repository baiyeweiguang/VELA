//! Only the full host registers the domain entry points. A linked unit records
//! the same names in either host and never carries a process-local pointer.
use crate::{
    ir::{Block, Field},
    Env, Error, Execution, Flow, Result, Value,
};
use std::{
    cell::OnceCell,
    ops::{Deref, DerefMut},
};
use vela_stdlib::binding;

#[cfg(feature = "media")]
pub type Audio = crate::audio::Audio;
#[cfg(not(feature = "media"))]
pub type Audio = vela_stdlib::audio::Record;

pub(crate) struct Providers {
    pub invoke: fn(&mut Execution, &str, Vec<Value>, Value, usize) -> Result<Value>,
    pub report: fn(&Execution, &mut crate::Json),
    pub audio_report: fn(&Execution, &mut crate::Json),
    pub bound: fn(&mut Execution, &crate::ir::Program),
    pub property: fn(&Value, &str) -> Option<Value>,
    pub call: fn(&Value, &mut Execution, Vec<Value>, usize) -> Result<Value>,
    pub sink:
        fn(binding::Sink, &mut Execution, &[Field], Option<&Block>, &Env, usize) -> Result<Flow>,
    pub wav: fn(&[u8], usize) -> Result<Vec<u8>>,
    pub expand: fn(&mut Execution, &crate::Closure, &Env, usize) -> Result<()>,
    pub active: fn(&binding::State) -> bool,
    pub capturing: fn(&binding::State) -> bool,
    pub mix: fn(&mut Execution) -> Result<()>,
    pub noise: fn(u64, u64) -> f64,
}

impl Providers {
    #[cfg(not(feature = "media"))]
    pub const DEFAULT: Option<&'static Self> = None;
    #[cfg(feature = "media")]
    pub const DEFAULT: Option<&'static Self> = Some(&Self {
        invoke: binding::invoke,
        report: Execution::report_provider,
        audio_report: Execution::report_audio,
        bound: Execution::bound_audio_duration,
        property: binding::property,
        call: Value::call_library,
        sink: binding::Sink::emit,
        wav: vela_stdlib::audio::export::wav,
        expand: |vm, f, env, at| binding::expand(vm, |vm| vm.expand_uncached(f, env, at)),
        active: binding::State::active,
        capturing: binding::State::capturing,
        mix: vela_stdlib::audio::schedule::mix_audio,
        noise: vela_stdlib::audio::noise,
    });
}

impl Execution {
    pub(crate) fn provider(&self, at: usize) -> Result<&'static Providers> {
        self.providers
            .ok_or_else(|| Error::new(at, "E_UNSUPPORTED", "This operation requires a media host"))
    }
}

/// Per-request state. An unused library consumes one pointer and no heap storage.
/// Inspection during cleanup must not create the state it is inspecting.
#[derive(Default)]
pub struct DomainState<T>(OnceCell<Box<T>>);
impl<T> DomainState<T> {
    pub fn initialized(&self) -> bool {
        self.0.get().is_some()
    }
    pub(crate) fn current(&self) -> Option<&T> {
        self.0.get().map(Box::as_ref)
    }
    pub(crate) fn current_mut(&mut self) -> Option<&mut T> {
        self.0.get_mut().map(Box::as_mut)
    }
}
impl<T: Default> Deref for DomainState<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0.get_or_init(Box::default)
    }
}
impl<T: Default> DerefMut for DomainState<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0.get_or_init(Box::default);
        self.0.get_mut().unwrap()
    }
}
impl Execution {
    pub(crate) fn extension_active(&self) -> bool {
        self.providers
            .is_some_and(|p| self.extension.current().is_some_and(p.active))
    }
    pub(crate) fn capturing(&self) -> bool {
        self.providers
            .is_some_and(|p| self.extension.current().is_some_and(p.capturing))
    }
}
