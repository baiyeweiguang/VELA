//! Compile a wave DAG to an iterative per-sample schedule. The compiler
//! shares library nodes by identity; ordinary VELA arguments are calls and
//! run once per argument occurrence, in source order.
use super::{
    valid,
    wave::{finite, Input, Value, Wave},
};
use super::{Argument, Frame, Op};
use crate::host::Resources;
use crate::{Error, Result};
use std::collections::HashMap;
use std::rc::Rc;

pub struct Reader<V, P> {
    pub nodes: Vec<Node<V, P>>,
    pub slots: Vec<Frame>,
    channels: Vec<usize>,
    fixed_layout: bool,
    pub cost: usize,
    pub next: usize,
}

pub fn sample_error(at: usize, s: impl Into<String>) -> Error {
    Error::new(at, "E_AUDIO_SAMPLE", s)
}

pub struct Node<V, P> {
    pub channels: usize,
    pub op: Step<V, P>,
    pub args: Vec<Argument>,
}

pub enum Step<V, P> {
    Callback(std::rc::Weak<Wave<V>>, usize, Option<P>),
    Replay(Rc<super::reuse::Buffer>),
    Dsp(Op),
}

impl<V: Value, P> Reader<V, P> {
    pub fn new(
        vm: &mut impl Resources,
        wave: &Rc<Wave<V>>,
        at: usize,
        mut recipes: Option<&mut Vec<super::reuse::Recipe>>,
    ) -> Result<Self> {
        let mut slots = HashMap::new();
        let mut stack = vec![(wave, Vec::new())];
        let mut nodes = Vec::new();
        let mut cost = 0;
        let rate = vm.options().sample_rate as f64;
        while let Some((w, args)) = stack.last_mut() {
            let w = *w;
            if args.len() < w.args.len() {
                let index = args.len();
                match w.args[index].input() {
                    Input::Num(v) => args.push(Argument::Literal(v)),
                    Input::Wave(child) if child.is_graph() => {
                        if let Some(&slot) = slots.get(&child.id) {
                            args.push(Argument::Source(slot));
                        } else {
                            stack.push((child, Vec::new()));
                        }
                    }
                    _ => {
                        vm.budget().charge(at, 1, 128)?;
                        args.push(Argument::Source(nodes.len()));
                        // A direct-read cache must not retain a closure whose
                        // lexical environment contains the graph itself.
                        if let Some(keys) = &mut recipes {
                            keys.push(super::reuse::Recipe::default());
                        }
                        nodes.push(Node {
                            channels: 0,
                            op: Step::Callback(Rc::downgrade(w), index, None),
                            args: vec![],
                        });
                    }
                }
                continue;
            }
            let (w, args) = stack.pop().unwrap();
            let op = Op::prepare(w.op, &args, w.data.as_ref(), rate, |bytes| {
                vm.budget().charge(at, 1 + args.len(), bytes)
            })?;
            cost += 1 + args.len();
            slots.insert(w.id, nodes.len());
            if let Some(keys) = &mut recipes {
                keys.push(super::reuse::Recipe::new(w, &args, keys));
            }
            nodes.push(Node {
                channels: w.channels,
                op: Step::Dsp(op),
                args,
            });
        }
        Ok(Self {
            channels: vec![0; nodes.len()],
            slots: vec![[0.; 2]; nodes.len()],
            nodes,
            cost,
            next: 0,
            fixed_layout: false,
        })
    }

    // Only an event owns its final schedule exclusively. Direct readers,
    // callbacks and signal-driven controls keep per-sample input checks.
    // A mono port checks channel width once. Every node still checks its
    // output for finite samples on every tick.
    pub(super) fn seal_layout(&mut self) {
        self.fixed_layout = self.nodes.iter().all(|node| match &node.op {
            Step::Callback(..) => false,
            Step::Replay(_) => true,
            Step::Dsp(op) => {
                op.inputs(node.channels)
                    .1
                    .iter()
                    .zip(&node.args)
                    .all(|(&kind, arg)| {
                        matches!(kind, "wave" | "mono") || matches!(arg, Argument::Literal(_))
                    })
            }
        });
    }

    pub fn tick(
        &mut self,
        rate: f64,
        s: f64,
        n: usize,
        at: usize,
        mut callback: impl FnMut(&V, &mut Option<P>) -> Result<V>,
    ) -> Result<(Frame, usize)> {
        for (i, node) in self.nodes.iter_mut().enumerate() {
            let (frame, channels) = match &mut node.op {
                Step::Callback(parent, arg, plan) => {
                    let parent = parent
                        .upgrade()
                        .ok_or_else(|| sample_error(at, "Expired waveform"))?;
                    let value = callback(&parent.args[*arg], plan)?;
                    sample(&value, at, node.channels)?
                }
                Step::Replay(buffer) => (buffer.frame(n), node.channels),
                Step::Dsp(op) => {
                    // The first successful tick resolves channel counts in
                    // topological order, after any cached subgraph replacement.
                    let channels = if self.fixed_layout && self.next != 0 {
                        node.channels
                    } else {
                        let (kind, kinds, mut channels) = op.inputs(node.channels);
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
                        channels
                    };
                    let frame = op
                        .process(&node.args, channels, &self.slots[..i], s, n, rate)
                        .ok_or_else(|| sample_error(at, "Waveform computation is out of range"))?;
                    (frame, channels)
                }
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

pub(super) fn invalid_channel(at: usize, i: usize) -> Error {
    let mut e = sample_error(
        at,
        "Audio samples must be finite numbers representable as float32",
    );
    e.details.insert("channel".into(), i.into());
    e
}

pub fn sample<V: Value>(v: &V, at: usize, expected: usize) -> Result<(Frame, usize)> {
    let channel = |v: &V, i: usize| finite(v).ok_or_else(|| invalid_channel(at, i));
    if let Input::Array(a) = v.input() {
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
