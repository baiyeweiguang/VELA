//! Prove whole ranges of loop iterations irrelevant before allocating nodes.
//! A failed proof (including any possible error) leaves work with the ordinary
//! evaluator. The proof never publishes values to its registers or caches.
use super::*;
use std::ops::{AddAssign, Range};

impl DrawKernel {
    /// Keep small programs eligible for sharing one scene across views. Each
    /// loop advance starts at most one fresh evaluation of each register, so
    /// this also bounds the expression budget, even with all caches disabled.
    pub fn may_prune(&self, bindings: &Bindings) -> bool {
        fn advances(block: &Block, bound: &impl Fn(Reg) -> Option<i64>) -> u64 {
            let mut total = 0u64;
            for (_, item) in block {
                let n = match item {
                    Item::Group(_, body) => advances(body, bound),
                    Item::If(_, a, b) => advances(a, bound).max(advances(b, bound)),
                    Item::Loop(_, lo, hi, body) if !body.is_empty() => {
                        let (Some(lo), Some(hi)) = (bound(*lo), bound(*hi)) else {
                            return u64::MAX;
                        };
                        ((hi - lo).max(0) as u64)
                            .saturating_mul(advances(body, bound).saturating_add(1))
                    }
                    _ => 0,
                };
                total = total.saturating_add(n);
            }
            total
        }
        let bound = |r: Reg| {
            let n = match self.code[r].op {
                Op::Literal(Value::Scalar(n)) => n,
                Op::Input(slot) if slot > 0 && (slot as usize) < INDEX => {
                    let p = &self.params[slot as usize];
                    bindings.get(&p.name).copied().unwrap_or(p.default)
                }
                _ => return None,
            };
            integer(n)
        };
        // At least two steps per nonempty iteration, including its first item.
        let n = advances(&self.entry, &bound).min((MAX_STEPS / 2) as u64);
        n > 512 && (n + 1) * self.code.len() as u64 <= MAX_OPS
    }
}

pub(super) fn integer(n: f64) -> Option<i64> {
    // A JS iteration can distinguish -0 from +0, e.g. through atan2.
    (n.to_bits() != (-0.0f64).to_bits() && n.fract() == 0. && n.abs() < 9_007_199_254_740_992.)
        .then_some(n as i64)
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Cost {
    pub steps: usize,
    pub nodes: usize,
}

impl AddAssign for Cost {
    fn add_assign(&mut self, rhs: Self) {
        self.steps = self.steps.saturating_add(rhs.steps);
        self.nodes = self.nodes.saturating_add(rhs.nodes);
    }
}

// Inclusive finite bounds. Arithmetic follows the same operations and order
// as scalar execution. The endpoints need to enclose rounded f64 results,
// including at very large translations, not ideal real-number coordinates.
#[derive(Clone, Copy)]
struct Span(f64, f64);
const ZERO: Span = Span(0., 0.);
const BOOL: Span = Span(0., 1.);

impl Span {
    fn point(x: f64) -> Self {
        Self(x, x)
    }
    fn finite(a: f64, b: f64) -> Option<Self> {
        (a.is_finite() && b.is_finite()).then_some(Self(a, b))
    }
    fn single(self) -> Option<f64> {
        (self.0 == self.1).then_some(self.0)
    }
    fn union(self, b: Self) -> Self {
        Self(self.0.min(b.0), self.1.max(b.1))
    }
    fn neg(self) -> Self {
        Self(-self.1, -self.0)
    }
    fn add(self, b: Self) -> Option<Self> {
        Self::finite(self.0 + b.0, self.1 + b.1)
    }
    fn mul(self, b: Self) -> Option<Self> {
        self.corners(b, |x, y| x * y)
    }
    fn corners(self, b: Self, f: impl Fn(f64, f64) -> f64) -> Option<Self> {
        let [a, b, c, d] = [
            f(self.0, b.0),
            f(self.0, b.1),
            f(self.1, b.0),
            f(self.1, b.1),
        ];
        Self::finite(a.min(b).min(c).min(d), a.max(b).max(c).max(d))
    }
    fn rem(self, b: Self) -> Self {
        // A common flattened grid uses i % columns and floor(i / columns).
        // Tighten x once we are in a single row. Integer quotient tests avoid
        // rounding across a discontinuity at an exact multiple.
        if let (Some(l), Some(h), Some(d)) = (
            integer(self.0),
            integer(self.1),
            b.single().and_then(integer),
        ) {
            if l / d == h / d {
                return Self(self.0 % b.0, self.1 % b.0);
            }
        }
        let m = b.0.abs().max(b.1.abs());
        Self(self.0.min(0.).max(-m), self.1.max(0.).min(m))
    }
    fn value(v: Value) -> Self {
        Self::point(match v {
            Value::Scalar(x) => x,
            // All flag and packed color values fit exactly in the mantissa.
            _ => v.bits() as f64,
        })
    }
    fn kernel(k: Kernel, x: Self, y: Self) -> Option<Self> {
        use crate::ir::Op::{Add, Div, Eq, Ge, Gt, Le, Lt, Mul, Ne, Rem, Sub};
        use vela_stdlib::number::Function::*;
        use Kernel::*;
        match k {
            Binary(Add) => x.add(y),
            Binary(Sub) => x.add(y.neg()),
            Binary(Mul) => x.mul(y),
            Binary(Div | Rem) if y.0 <= 0. && y.1 >= 0. => None,
            Binary(Div) => x.corners(y, |a, b| a / b),
            Binary(Rem) => Some(x.rem(y)),
            Neg => Some(x.neg()),
            Math(Min) => Some(Self(x.0.min(y.0), x.1.min(y.1))),
            Math(Max) => Some(Self(x.0.max(y.0), x.1.max(y.1))),
            Math(Abs) => Some(if x.0 >= 0. {
                x
            } else if x.1 <= 0. {
                x.neg()
            } else {
                Self(0., (-x.0).max(x.1))
            }),
            Math(Floor | Ceil | Round | Sqrt) => Self::finite(math(k, x.0, 0.), math(k, x.1, 0.)),
            // A time- or parameter-only displacement can be much larger
            // than the viewport. Preserve its actual value in that case.
            Binary(crate::ir::Op::Pow) | Math(Sin | Cos | Tan | Pow | Hypot)
                if x.single().is_some() && y.single().is_some() =>
            {
                let exact = math(k, x.0, y.0);
                Self::finite(exact, exact)
            }
            Math(Sin | Cos) => Some(Self(-1., 1.)),
            Not => Some(if let Some(v) = x.single() {
                Self::point(1. - v)
            } else {
                BOOL
            }),
            Binary(Lt | Le | Gt | Ge | Eq | Ne) => {
                if x.1 < y.0 || y.1 < x.0 || (x.single().is_some() && y.single().is_some()) {
                    let args = [Value::Scalar(x.0), Value::Scalar(y.0)];
                    Some(Self::value(kernel(k, args)))
                } else {
                    Some(BOOL)
                }
            }
            _ => None,
        }
    }
}

pub(super) struct Region<'a> {
    demand: [f64; 4],
    scale: [Span; 2],
    offset: [Span; 2],
    code: &'a [Inst],
    cancel: &'a CancelToken,
    inputs: [Span; 128],
    values: Vec<(u64, Span)>,
    pub ranges: u64,
    pub ops: u64,
}

impl<'a> Region<'a> {
    pub fn new(
        bounds: [u32; 4],
        scale: [f64; 2],
        offset: [f64; 2],
        code: &'a [Inst],
        inputs: &Inputs,
        cancel: &'a CancelToken,
    ) -> Self {
        Self {
            demand: bounds.map(f64::from),
            scale: scale.map(Span::point),
            offset: std::array::from_fn(|i| Span::point(scale[i] * offset[i])),
            code,
            cancel,
            inputs: inputs.map(Span::value),
            values: vec![(0, ZERO); code.len()],
            ranges: 0,
            ops: 0,
        }
    }
    pub fn advance(&mut self, slot: usize, index: i64) {
        self.inputs[slot] = Span::point(index as f64);
    }

    pub fn plan(
        &mut self,
        slot: usize,
        range: Range<i64>,
        body: &Block,
        skips: &mut Vec<(Range<i64>, Cost)>,
    ) -> Result<()> {
        if range.is_empty() || self.ops >= MAX_STEPS as u64 {
            return Ok(());
        }
        self.cancel.check()?;
        self.ranges += 1;
        if let Some(cost) = self.iterations(slot, range.clone(), body) {
            if let Some((last, prev)) = skips.last_mut() {
                if last.end == range.start {
                    last.end = range.end;
                    *prev += cost;
                    return Ok(());
                }
            }
            skips.push((range, cost));
        } else if range.end - range.start > 8 {
            let mid = range.start + (range.end - range.start) / 2;
            self.plan(slot, range.start..mid, body, skips)?;
            self.plan(slot, mid..range.end, body, skips)?;
        }
        Ok(())
    }

    fn read(&mut self, r: Reg) -> Option<Span> {
        let (epoch, value) = self.values[r];
        if epoch == self.ranges {
            return Some(value);
        }
        self.ops += 1;
        let inst = &self.code[r];
        let args = &inst.args;
        let val = match inst.op {
            Op::Fold(..) | Op::Scan(..) => return None,
            Op::Literal(v) => Span::value(v),
            Op::Input(slot) => self.inputs[slot as usize],
            Op::Kernel(Kernel::Select) => match self.read(args[0])?.single() {
                Some(1.) => self.read(args[1])?,
                Some(_) => self.read(args[2])?,
                None => self.read(args[1])?.union(self.read(args[2])?),
            },
            Op::Kernel(k) => {
                let x = self.read(args[0])?;
                let y = if args.len() == 2 {
                    self.read(args[1])?
                } else {
                    ZERO
                };
                Span::kernel(k, x, y)?
            }
        };
        self.values[r] = (self.ranges, val);
        Some(val)
    }

    fn option(&mut self, r: Option<Reg>, default: f64) -> Option<Span> {
        r.map_or(Some(Span::point(default)), |r| self.read(r))
    }

    fn iterations(&mut self, slot: usize, range: Range<i64>, body: &Block) -> Option<Cost> {
        if body.is_empty() || range.is_empty() {
            return Some(Cost::default());
        }
        let n = usize::try_from(range.end - range.start).ok()?;
        self.inputs[slot] = Span(range.start as f64, (range.end - 1) as f64);
        let cost = self.block(body)?;
        Some(Cost {
            steps: cost.steps.checked_add(1)?.checked_mul(n)?,
            nodes: cost.nodes.checked_mul(n)?,
        })
    }

    fn block(&mut self, block: &Block) -> Option<Cost> {
        let mut cost = Cost {
            steps: block.len(),
            nodes: 0,
        };
        for (_, item) in block {
            match item {
                Item::Draw(draw) => {
                    self.outside(draw)?;
                    cost.nodes += 1;
                }
                Item::Group(pose, body) => {
                    // Finite opacity is clamped, but evaluating it can fail.
                    self.option(pose.opacity, 1.)?;
                    cost.nodes += 1;
                    cost += self.block(body)?;
                }
                Item::If(test, yes, no) => {
                    cost += match self.read(*test)?.single() {
                        Some(1.) => self.block(yes)?,
                        Some(_) => self.block(no)?,
                        None => {
                            // Alternating styles can have different geometry
                            // but still consume identical logical budgets.
                            let a = self.block(yes)?;
                            let b = self.block(no)?;
                            (a == b).then_some(a)?
                        }
                    };
                }
                Item::Loop(slot, lo, hi, body) => {
                    let lo = integer(self.read(*lo)?.single()?)?;
                    let hi = integer(self.read(*hi)?.single()?)?;
                    cost += self.iterations(*slot, lo..hi, body)?;
                }
            }
            if cost.nodes > MAX_NODES || cost.steps > MAX_STEPS {
                return None;
            }
        }
        Some(cost)
    }

    fn outside(&mut self, draw: &Draw) -> Option<()> {
        // Prove paint evaluation safe too. A hidden expression error must
        // still be diagnosed, even outside the viewport.
        for r in [draw.fill, draw.stroke].into_iter().flatten() {
            self.read(r)?;
        }
        let reach = if draw.stroke.is_some() {
            let width = self.option(draw.width, 1.)?;
            if width.0 < 0. {
                return None;
            }
            // Specialized strokes have miter limit 4.
            width.mul(Span::point(0.5))?.mul(Span::point(4.))?.1
        } else {
            0.
        };
        self.option(draw.pose.opacity, 1.)?;
        let args = &draw.geometry.args;
        let ax = self.read(args[0])?;
        let ay = self.read(args[1])?;
        let (x, y);
        match draw.geometry.shape {
            shape @ (Shape::Rect | Shape::Circle | Shape::Ellipse) => {
                let w = self.read(args[2])?;
                let h = if matches!(shape, Shape::Circle) {
                    w
                } else {
                    self.read(args[3])?
                };
                if w.0 < 0. || h.0 < 0. {
                    return None;
                }
                ax.add(w)?;
                ay.add(h)?;
                if matches!(shape, Shape::Rect) {
                    x = Span(0., w.1);
                    y = Span(0., h.1);
                } else {
                    ax.add(w.neg())?;
                    ay.add(h.neg())?;
                    x = Span(-w.1, w.1);
                    y = Span(-h.1, h.1);
                }
            }
            Shape::Line => {
                x = ZERO.union(self.read(args[2])?.add(ax.neg())?);
                y = ZERO.union(self.read(args[3])?.add(ay.neg())?);
            }
        }
        let grow = Span(-reach, reach);
        let (x, y) = (x.add(grow)?, y.add(grow)?);
        // Match the raster planner: compose the device and root transforms,
        // then the anchor, then the local extent. Never reassociate these.
        let [sx, sy] = self.scale;
        let [dx, dy] = self.offset;
        let u = sx.mul(x)?.add(sx.mul(ax)?.add(dx)?)?;
        let v = sy.mul(y)?.add(sy.mul(ay)?.add(dy)?)?;
        let [l, t, r, bottom] = self.demand;
        (u.1 + 2. <= l || u.0 - 2. >= r || v.1 + 2. <= t || v.0 - 2. >= bottom).then_some(())
    }
}
