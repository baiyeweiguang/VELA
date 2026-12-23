//! Compile a wave DAG to an iterative per-sample schedule. The compiler
//! shares library nodes by identity; ordinary VELA arguments are calls and
//! run once per argument occurrence, in source order.
use super::dsp::{Argument, Delay, Filter, FilterMode, Frame, Node, Op, Tone};
use super::{finite, integer, signature, type_error, valid, Samples, Wave};
use crate::{Error, Result, Value, Vm};
use std::collections::HashMap;
use std::rc::Rc;

pub(super) struct Reader {
    pub(super) nodes: Vec<Node>,
    pub(super) slots: Vec<Frame>,
    channels: Vec<usize>,
    cost: usize,
    next: usize,
}

fn sample_error(at: usize, s: impl Into<String>) -> Error {
    Error::new(at, "E_AUDIO_SAMPLE", s)
}

fn make_op(w: &Wave, rate: f64) -> Op {
    let param = |i: usize| w.args[i].as_num().expect("validated fixed parameter");
    match w.op {
        "sine" => Op::Tone(Tone::Sine, 0.),
        "saw" => Op::Tone(Tone::Saw, 0.),
        "triangle" => Op::Tone(Tone::Triangle, 0.),
        "square" => Op::Tone(Tone::Square, 0.),
        "white" => Op::White,
        "pink" => Op::Pink([0.; 12]),
        "sample" => Op::Sample(w.data.clone().unwrap()),
        "envelope" => {
            let Some(Samples::Table(points)) = &w.data else {
                unreachable!()
            };
            Op::Envelope(points.clone(), 0)
        }
        "gain" => Op::Gain,
        "fade" => Op::Fade,
        "mix" => Op::Mix,
        "pan" => Op::Pan,
        "stereo" => Op::Stereo,
        "lowpass" | "highpass" | "bandpass" | "notch" => Op::Filter(
            match w.op {
                "lowpass" => FilterMode::Low,
                "highpass" => FilterMode::High,
                "bandpass" => FilterMode::Band,
                _ => FilterMode::Notch,
            },
            Filter::default(),
        ),
        "delay" => Op::Delay(vec![Delay {
            buffer: vec![[0.; 2]; ((rate * param(1) + 0.5) as usize).max(1)],
            feedback: param(2),
        }]),
        "reverb" => Op::Delay(
            [0.0297, 0.0371, 0.0411, 0.0437]
                .into_iter()
                .map(|t| {
                    let len = (rate * t + 0.5) as usize;
                    Delay {
                        buffer: vec![[0.; 2]; len],
                        feedback: (0.001f64.ln() * len as f64 / (param(1) * rate)).exp(),
                    }
                })
                .collect(),
        ),
        _ => unreachable!("invalid waveform operator"),
    }
}

fn storage(w: &Wave, rate: f64) -> usize {
    let mut bytes = 512 + 16 * w.args.len();
    if let Some(Samples::Table(samples)) = &w.data {
        bytes += 16 * samples.len();
    }
    if w.op == "delay" {
        bytes += 16 * ((rate * w.args[1].as_num().unwrap() + 0.5) as usize).max(1);
    } else if w.op == "reverb" {
        for t in [0.0297, 0.0371, 0.0411, 0.0437] {
            bytes += 16 * ((rate * t + 0.5) as usize);
        }
    }
    bytes
}

impl Reader {
    pub fn new(
        vm: &mut Vm,
        wave: &Rc<Wave>,
        at: usize,
        mut recipes: Option<&mut Vec<super::reuse::Recipe>>,
    ) -> Result<Self> {
        let mut slots = HashMap::new();
        let mut stack = vec![(wave, Vec::new())];
        let mut nodes = Vec::new();
        let mut cost = 0;
        let rate = vm.options.sample_rate as f64;
        while let Some((w, args)) = stack.last_mut() {
            let w = *w;
            if args.len() < w.args.len() {
                let index = args.len();
                match &w.args[index] {
                    Value::Num(v) => args.push(Argument::Literal(*v)),
                    Value::Wave(child) if child.spectrum.is_none() => {
                        if let Some(&slot) = slots.get(&child.id) {
                            args.push(Argument::Source(slot));
                        } else {
                            stack.push((child, Vec::new()));
                        }
                    }
                    _ => {
                        vm.charge(at, 1, 128)?;
                        args.push(Argument::Source(nodes.len()));
                        // A direct-read cache must not retain a closure whose
                        // lexical environment contains the graph itself.
                        if let Some(keys) = &mut recipes {
                            keys.push(super::reuse::Recipe::default());
                        }
                        nodes.push(Node {
                            channels: 0,
                            op: Op::Callback(Rc::downgrade(w), index, None),
                            args: vec![],
                        });
                    }
                }
                continue;
            }
            let (w, args) = stack.pop().unwrap();
            vm.charge(at, 1 + args.len(), storage(w, rate))?;
            cost += 1 + args.len();
            slots.insert(w.id, nodes.len());
            if let Some(keys) = &mut recipes {
                keys.push(super::reuse::Recipe::new(w, &args, keys));
            }
            nodes.push(Node {
                channels: w.channels,
                op: make_op(w, rate),
                args,
            });
        }
        Ok(Self {
            channels: vec![0; nodes.len()],
            slots: vec![[0.; 2]; nodes.len()],
            nodes,
            cost,
            next: 0,
        })
    }

    pub fn prepare_event(&mut self, vm: &mut Vm, frames: usize, at: usize) -> Result<()> {
        vm.charge(at, self.cost.saturating_mul(frames), 0)?;
        // Direct reads of a wave can interleave with arbitrary user code.
        // Only freeze captures for a complete event with no opaque siblings.
        if frames < 8 {
            return Ok(());
        }
        let mut bytes = 0usize;
        for node in &mut self.nodes {
            if let Op::Callback(parent, arg, slot) = &mut node.op {
                let parent = parent
                    .upgrade()
                    .ok_or_else(|| sample_error(at, "Expired waveform"))?;
                let Some(plan) = crate::exec::SamplePlan::new(vm, &parent.args[*arg]) else {
                    for other in &mut self.nodes {
                        if let Op::Callback(_, _, slot) = &mut other.op {
                            *slot = None;
                        }
                    }
                    return Ok(());
                };
                bytes = bytes.saturating_add(plan.storage());
                // Bound plan construction as well as execution for large DAGs.
                if bytes > vm.limits.allocation.saturating_sub(vm.allocated) {
                    return vm.charge(at, 0, bytes);
                }
                *slot = Some(plan);
            }
        }
        if bytes > 0 {
            vm.charge(at, 0, bytes)?;
        }
        Ok(())
    }

    pub fn tick(&mut self, vm: &mut Vm, s: f64, n: usize, at: usize) -> Result<(Frame, usize)> {
        let rate = vm.options.sample_rate as f64;
        for (i, node) in self.nodes.iter_mut().enumerate() {
            let mut channels;
            let frame = if let Op::Callback(parent, arg, plan) = &mut node.op {
                let parent = parent
                    .upgrade()
                    .ok_or_else(|| sample_error(at, "Expired waveform"))?;
                let value = if let Some(plan) = plan {
                    plan.sample(vm, &parent.args[*arg], s, n, at)?
                } else {
                    vm.call(
                        parent.args[*arg].clone(),
                        vec![Value::Num(s), Value::Num(n as f64)],
                        at,
                    )?
                };
                let result = sample(&value, at, node.channels)?;
                channels = result.1;
                result.0
            } else {
                let kind = match node.op {
                    Op::Tone(..) => "tone",
                    Op::Pan => "pan",
                    Op::Stereo => "stereo",
                    Op::Filter(..) => "filter",
                    Op::Gain => "gain",
                    _ => "",
                };
                channels = match node.op {
                    Op::Pan | Op::Stereo => 2,
                    Op::Sample(_) | Op::Replay(_) => node.channels,
                    _ => 1,
                };
                let kinds = match node.op {
                    Op::Tone(..) => signature("square").0,
                    Op::Filter(..) => signature("lowpass").0,
                    Op::Gain | Op::Pan | Op::Stereo => signature(kind).0,
                    _ => &[][..],
                };
                for (j, arg) in node.args.iter().enumerate() {
                    if let Argument::Source(slot) = arg {
                        if let Some(&param) = kinds.get(j).filter(|&&k| k != "wave") {
                            if self.channels[*slot] != 1
                                || !valid(param, self.slots[*slot][0], rate)
                            {
                                return Err(sample_error(at,format!("Invalid {param} input to {kind}. Expected a valid mono sample")));
                            }
                        }
                        channels = channels.max(self.channels[*slot]);
                    }
                }
                node.channels = channels;
                node.process(&self.slots[..i], s, n, rate)
                    .ok_or_else(|| sample_error(at, "Waveform computation is out of range"))?
            };
            if !frame[0].is_finite() || !frame[1].is_finite() {
                return Err(sample_error(at, "Waveform requires finite samples"));
            }
            node.channels = channels;
            self.channels[i] = channels;
            self.slots[i] = frame;
        }
        self.next = n.saturating_add(1);
        // Reuse can shrink the schedule without reallocating its scratch arrays.
        let last = self.nodes.len() - 1;
        Ok((self.slots[last], self.channels[last]))
    }
}

pub fn sample(v: &Value, at: usize, expected: usize) -> Result<(Frame, usize)> {
    let channel = |v: &Value, i: usize| {
        finite(v).ok_or_else(|| {
            let mut e = sample_error(
                at,
                "Audio samples must be finite numbers representable as float32",
            );
            e.details.insert("channel".into(), i.into());
            e
        })
    };
    if let Value::Array(a) = v {
        if expected != 1 {
            if let [x, y] = a.borrow().as_slice() {
                return Ok(([channel(x, 0)?, channel(y, 1)?], 2));
            }
        }
    } else if expected != 2 {
        return Ok(([channel(v, 0)?; 2], 1));
    }
    Err(sample_error(
        at,
        "The waveform must consistently return numbers or [L,R] pairs",
    ))
}

pub fn read(vm: &mut Vm, w: &Rc<Wave>, args: Vec<Value>, at: usize) -> Result<Value> {
    let invalid = || {
        type_error(
            at,
            "A waveform expects a finite time in seconds and an optional sample index",
        )
    };
    if !(1..=2).contains(&args.len()) {
        return Err(invalid());
    }
    let s = finite(&args[0]).ok_or_else(invalid)?;
    let rate = vm.options.sample_rate as f64;
    let n = if args.len() == 2 {
        integer(&args[1])
            .ok_or_else(|| type_error(at, "Sample index must be a nonnegative safe integer"))?
            as usize
    } else if s.abs() < 9007199254740992. / rate {
        (s * rate + 0.5).floor() as usize
    } else {
        usize::MAX
    };
    let nested = vm.audio.active.contains(&w.id);
    if w.sequential
        && (n as f64 >= 9007199254740992.
            || s != n as f64 / rate
            || n != 0 && (nested || vm.audio.readers.get(&w.id).is_none_or(|(_, r)| r.next != n)))
    {
        return Err(type_error(
            at,
            "Read stateful waveforms sequentially from time 0 at the sample rate",
        ));
    }
    let mut reader = match vm.audio.readers.remove(&w.id) {
        Some((_, r)) if !w.sequential || n != 0 => r,
        _ => {
            if w.sequential || vm.audio.readers.len() >= 16 {
                vm.audio
                    .readers
                    .retain(|_, (owner, _)| owner.strong_count() != 0);
            }
            Reader::new(vm, w, at, None)?
        }
    };
    vm.charge(at, reader.cost, 0)?;
    if !nested {
        vm.audio.active.insert(w.id);
    }
    let result = reader.tick(vm, s, n, at);
    if !nested {
        vm.audio.active.remove(&w.id);
        vm.audio.readers.insert(w.id, (Rc::downgrade(w), reader));
    }
    let (x, c) = result?;
    if c == 2 {
        vm.capacity(2, at, 2)?;
        Ok(Value::array(x.map(Value::Num).to_vec()))
    } else {
        Ok(Value::Num(x[0]))
    }
}
