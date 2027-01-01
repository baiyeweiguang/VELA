//! Module names, effect and call metadata are available to every compiler.
//! A script host can link a media recipe without compiling its evaluator.
use super::Directive;
pub fn exports(module: &str) -> Option<&'static [&'static str]> {
    match module {
        "std:audio" => Some(AUDIO),
        #[cfg(feature = "spatial")]
        "std:3d" => Some(MODEL),
        "std:image" => Some(&["read"]),
        "std:fragment" => Some(&["inspect"]),
        "std:error" => Some(&["assert", "error"]),
        "std:io" => Some(&["println"]),
        _ => None,
    }
}

pub fn missing(name: &str) -> String {
    if matches!(name, "mdct" | "noise") {
        format!("Import {name} first with import {{{name}}} from \"std:audio\";")
    } else {
        format!("Undefined name {name}")
    }
}

pub(crate) const AUDIO: &[&str] = &[
    "sine", "saw", "square", "triangle", "white", "pink", "noise", "fade", "envelope", "gain",
    "mix", "pan", "stereo", "lowpass", "highpass", "bandpass", "notch", "delay", "reverb",
    "sample", "read", "mdct", "float32", "pcm",
];

pub(crate) const MODEL: &[&str] = &[
    "scene",
    "group",
    "plane",
    "mesh",
    "point",
    "light",
    "polygon",
    "line",
    "box",
    "sphere",
    "cylinder",
    "cone",
    "torus",
    "icosahedron",
    "extrude",
    "lathe",
    "loft",
    "sweep",
    "surface",
    "bezier",
    "catmullRom",
    "project",
    "dot",
    "cross",
    "normalize",
];

/// The same effect classification guards staging, dynamic calls and replay.
/// Sampled constructors retain their callback arguments. An MDCT also owns
/// mutable decoding state that cannot be detached with a cached fragment.
pub fn external(name: &str) -> bool {
    matches!(name, "read" | "image.read" | "println")
}
pub fn replayable(name: &str) -> bool {
    !external(name) && name != "mdct"
}
pub fn samples_callbacks(name: &str) -> bool {
    !external(name) && AUDIO.contains(&name)
}

/// Optional tag-call signature. Data constructors are eligible only inside
/// a child list, while fragment factories can also emit directly.
#[derive(Clone, Copy)]
pub struct Signature {
    pub names: &'static [&'static str],
    pub required: usize,
}

pub fn tag(name: &str, collecting: bool) -> Option<Signature> {
    let names = tag_names(name, collecting)?;
    let required = match name {
        "project" | "dot" | "cross" | "pcm" | "stereo" => 2,
        "point" | "mesh" | "plane" | "line" | "polygon" | "assert" | "error" | "inspect"
        | "normalize" | "float32" | "mdct" | "sample" => 1,
        "sine" | "saw" | "triangle" | "square" | "white" | "pink" | "gain" | "pan" | "fade"
        | "envelope" | "delay" | "reverb" | "lowpass" | "highpass" | "bandpass" | "notch" => {
            names.len() - crate::audio::signature(name).1.len()
        }
        _ => 0,
    };
    Some(Signature { names, required })
}

fn tag_names(name: &str, collecting: bool) -> Option<&'static [&'static str]> {
    match name {
        "project" => Some(&["view", "point"]),
        "group" => Some(&["options", "children"]),
        "line" | "mesh" | "plane" | "light" | "polygon" => Some(&["data", "style"]),
        "point" => Some(&["p", "style"]),
        "pcm" => Some(&["duration", "wave", "channels", "begin"]),
        "inspect" => Some(&["fragment", "options"]),
        "assert" => Some(&["condition", "message"]),
        "error" => Some(&["message", "code"]),
        "scene" => Some(&["camera", "children"]),
        "box" if collecting => Some(&["width", "height", "depth"]),
        "sphere" if collecting => Some(&["radius", "segments", "rings"]),
        "cylinder" | "cone" if collecting => Some(&["radius", "height", "segments"]),
        "torus" if collecting => Some(&["radius", "tube", "segments", "rings"]),
        "icosahedron" if collecting => Some(&["diameter"]),
        "extrude" if collecting => Some(&["profile", "depth"]),
        "lathe" if collecting => Some(&["profile", "segments"]),
        "loft" if collecting => Some(&["rings"]),
        "surface" if collecting => Some(&["callback", "u", "v", "options"]),
        "sweep" if collecting => Some(&["profile", "path", "segments"]),
        "bezier" if collecting => Some(&["points"]),
        "catmullRom" if collecting => Some(&["points", "closed"]),
        "normalize" if collecting => Some(&["vector"]),
        "dot" | "cross" if collecting => Some(&["a", "b"]),
        "float32" if collecting => Some(&["samples"]),
        "noise" if collecting => Some(&["index", "seed"]),
        "stereo" if collecting => Some(&["left", "right"]),
        "sample" if collecting => Some(&["table", "rate"]),
        "mdct" if collecting => Some(&["data"]),
        "sine" | "saw" | "triangle" | "square" | "white" | "pink" | "gain" | "pan" | "fade"
        | "envelope" | "delay" | "reverb" | "lowpass" | "highpass" | "bandpass" | "notch"
            if collecting =>
        {
            Some(crate::audio::signature(name).0)
        }
        _ => None,
    }
}

pub fn display_name(name: &str) -> String {
    if MODEL.contains(&name) {
        format!("std:3d.{name}")
    } else {
        name.into()
    }
}

/// Output sinks are resolved after lexical element lookup, before XML.
pub fn sink(name: &str) -> Option<Sink> {
    (name == Directive::Sound.as_str()).then_some(Sink::Pcm)
}

#[derive(Clone, Copy)]
pub enum Sink {
    Pcm,
}

impl Sink {
    pub fn reader(self) -> &'static str {
        "read"
    }
}
