//! Track records are shared with verification. Only a media host builds DSP.
mod record;
pub use record::{AudioEvent, Record};
pub mod observe;
pub const EXPORTS: &[&str] = crate::binding::registry::AUDIO;
// Call layouts must also be available to script-only unit compilers.
pub fn signature(op: &str) -> (&'static [&'static str], &'static [f64]) {
    match op {
        "sine" | "saw" | "triangle" => (&["freq"], &[]),
        "square" => (&["freq", "duty"], &[0.5]),
        "white" | "pink" => (&["seed"], &[0.]),
        "fade" => (&["wave", "duration", "attack", "release"], &[0.005, 0.02]),
        "envelope" => (&["table"], &[]),
        "gain" => (&["wave", "value"], &[]),
        "mix" => (&["wave"], &[]),
        "pan" => (&["mono", "position"], &[]),
        "stereo" => (&["mono", "mono"], &[]),
        "lowpass" | "highpass" => (&["wave", "cutoff", "q"], &[0.707]),
        "bandpass" | "notch" => (&["wave", "cutoff", "q"], &[1.]),
        "delay" => (&["wave", "delay", "feedback", "mix"], &[0., 0.5]),
        "reverb" => (&["wave", "rt60", "mix"], &[1.5, 0.25]),
        "sample" => (&["table", "rate"], &[0.]),
        _ => unreachable!(),
    }
}

#[cfg(feature = "media")]
mod dsp;
#[cfg(feature = "media")]
pub use dsp::*;
#[cfg(feature = "media")]
pub mod export;
#[cfg(feature = "media")]
pub mod graph;
#[cfg(feature = "mdct")]
pub mod mdct;
#[cfg(feature = "media")]
pub mod mix;
#[cfg(feature = "media")]
mod player;
#[cfg(feature = "media")]
pub mod reuse;
#[cfg(feature = "media")]
pub mod schedule;
#[cfg(feature = "media")]
pub(crate) mod source;
#[cfg(feature = "mdct")]
pub mod spectrum;
#[cfg(feature = "media")]
mod values;
#[cfg(feature = "media")]
pub mod wav;
#[cfg(feature = "media")]
pub mod wave;
