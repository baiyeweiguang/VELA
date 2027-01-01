//! Specialize proven numeric statements from the shared VELA IR.
//! A failed proof can be retried on independent statement ranges.
use super::*;
use crate::{
    ir::{self, Expr, ExprKind as E, Field, Op as Operator, Stmt, StmtKind as S},
    scene::{
        lower::color,
        viewport::{viewport, Viewport},
        Stats, IDENTITY,
    },
    svg,
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

#[path = "fold.rs"]
mod fold;
#[path = "incremental.rs"]
mod incremental;
#[path = "regions.rs"]
pub(crate) mod regions;
pub(super) use incremental::Pages;
#[path = "inline.rs"]
mod inline;
use inline::Function;

type Scope<'s> = HashMap<&'s str, Reg>;
type Reads = HashMap<Box<str>, Reg>;
const MAX_WORK: usize = 100_000;
const UNINITIALIZED: Reg = usize::MAX;

/// Only a parser-issued identity and ranges in the current program are kept.
/// No previous syntax tree or previous executable is pinned.
#[derive(Debug)]
pub(super) struct Lowered {
    at: usize,
    code: Range<Reg>,
    items: Range<usize>,
    work: usize,
    bindings: Box<[Reg]>,
    reads: Arc<Reads>,
}

#[derive(Default)]
struct Namespace<'s> {
    globals: Scope<'s>,
    functions: HashMap<&'s str, Function<'s>>,
}

#[derive(Default)]
struct Builder<'s> {
    retained: bool,
    mutable: HashSet<&'s str>,
    folds: Vec<crate::runtime::numeric::Fold>,
    params: Vec<Param>,
    integer_slots: Dependencies,
    code: Vec<Inst>,
    literals: HashMap<(u8, u64), Arc<Instruction>>,
    namespaces: Vec<Namespace<'s>>,
    file: usize,
    scopes: Vec<Scope<'s>>,
    svg_locals: HashSet<&'s str>,
    file_scope: bool,
    inlined: bool,
    reads: Reads,
    loops: usize,
    work: usize,
    reused: usize,
}

fn binding(e: &Expr) -> Option<&str> {
    e.ident().filter(|k| !matches!(*k, "Math" | "time"))
}

fn dimensions(root: &Stmt, fields: &[Field]) -> Option<Viewport> {
    let mut elem = crate::Node::new("svg", root.at);
    for f in fields {
        let (k, e) = match f {
            Field::Arg(e) => ("viewBox", e),
            Field::Named(k, _, e) if matches!(k.as_str(), "viewBox" | "width" | "height") => {
                (k.as_str(), e)
            }
            _ => return None,
        };
        let (E::Str(s) | E::Bare(s, _)) = &e.kind else {
            return None;
        };
        if elem.attrs.insert(k.into(), s.to_string()).is_some() {
            return None;
        }
    }
    let view = viewport(&elem, root.at).ok()?;
    (view.transform[..4] == IDENTITY[..4]).then_some(view)
}

pub(crate) fn specialize(
    unit: &ir::Program,
    graph: Option<&crate::modules::Graph>,
    previous: Option<&DrawKernel>,
    stats: &mut Stats,
) -> Option<DrawKernel> {
    let (root, decls) = unit.block.code.split_last()?;
    let S::Element(tag, fields, Some(body)) = &root.kind else {
        return None;
    };
    if tag != "svg" || body.code.is_empty() {
        return None;
    }
    // A standalone kernel omits the SVG root. A translated viewBox needs
    // that root, so specialize its moving children through partition().
    let view = dimensions(root, fields)?;
    if view.transform != IDENTITY {
        return None;
    }
    let pages = unit.pages();
    Source {
        unit,
        decls,
        root,
        extent: view.size,
        imports: !unit.imports.is_empty(),
        body: if pages.is_some() { &[] } else { &body.code },
        pages,
    }
    .lower(graph, previous, stats)
}

/// A range and its captures are a view of the original instruction stream.
/// Partial lowering never projects another Program or invents a root scope.
struct Source<'a> {
    unit: &'a ir::Program,
    decls: &'a [Stmt],
    root: &'a Stmt,
    body: &'a [Stmt],
    imports: bool,
    extent: [f64; 2],
    pages: Option<&'a ir::pages::Paged>,
}

impl Source<'_> {
    fn lower(
        self,
        graph: Option<&crate::modules::Graph>,
        previous: Option<&DrawKernel>,
        stats: &mut Stats,
    ) -> Option<DrawKernel> {
        let Self {
            unit,
            decls,
            root,
            body,
            imports,
            extent,
            pages,
        } = self;
        let c = &unit.contracts;
        if !unit.exports.is_empty()
            || !c.claims.is_empty()
            || !c.annotations.is_empty()
            || c.params.len() >= INDEX
            || !decls.iter().all(|s| {
                if let Some(duration) = s.work_duration() {
                    match &duration.kind {
                        E::Str(_) | E::Bare(..) | E::Num(_) => true,
                        E::Id(name) => c.params.iter().any(|p| p.name == *name),
                        _ => false,
                    }
                } else {
                    crate::modules::declaration(s)
                        || matches!(s.kind, S::Loop { .. } | S::Declare { mutable: true, .. })
                }
            })
        {
            return None;
        }
        let mut b = Builder {
            retained: true,
            params: vec![Param {
                name: "time".into(),
                default: 0.,
                at: 0,
            }],
            namespaces: (0..graph.map_or(1, |g| g.units.len()))
                .map(|_| Namespace::default())
                .collect(),
            file_scope: true,
            ..Default::default()
        };
        for p in &c.params {
            if matches!(p.name.as_str(), "time" | "Math") {
                return None;
            }
            let at = unit.byte(p.at);
            let slot = b.params.len();
            if matches!(p.domain.kind.as_str(), "ℕ" | "ℤ") {
                b.integer_slots |= 1u128 << slot;
            }
            let reg = b.leaf(
                at,
                Op::Input(slot as u8),
                previous.and_then(|old| old.code.get(slot - 1)),
            )?;
            if b.namespaces[0].globals.insert(&p.name, reg).is_some() {
                return None;
            }
            b.params.push(Param {
                name: p.name.clone(),
                default: p.default,
                at,
            });
        }

        // The shared VM validates parameter domains and where constraints even
        // when the result is a specialized draw program. These guards remain
        // instance checks, never a reason to rerun static loops at frame time.
        if imports {
            b.link(graph?)?;
        }
        b.functions(decls, true)?;
        b.functions(body, false)?;
        let mut entry = Block::new();
        let mut lowered = HashMap::new();
        let mut size = [0; 2];
        for stmt in decls.iter().chain([root]).chain(body) {
            let at = stmt.byte;
            if std::ptr::eq(stmt, root) {
                b.file_scope = false;
                for i in 0..2 {
                    let old = previous.map(|p| &p.code[p.size[i]]);
                    size[i] = b.leaf(at, Op::Literal(Value::Scalar(extent[i])), old)?;
                }
                continue;
            }
            if stmt.work_duration().is_some() || b.definition(stmt)? {
                continue;
            }
            // A mutable binding invalidates ordinary immutable-statement
            // reuse. Its downstream instructions still use content fingerprints.
            if let S::Declare {
                mutable: true,
                bindings,
            } = &stmt.kind
            {
                b.declare(bindings, 0, true)?;
                b.reads.clear();
                continue;
            }
            // A scan is the ordered state update preceding a run of pure
            // emissions. Its terminal values remain available after the loop.
            if let S::Loop { body, .. } = &stmt.kind {
                let scan = !b.mutable.is_empty()
                    && matches!(body.code.first().map(|s| &s.kind), Some(S::Expr(_)));
                if b.file_scope || scan {
                    b.recurrence(stmt, (!b.file_scope).then_some(&mut entry))?;
                    b.reads.clear();
                    continue;
                }
            }
            // The ID is solely an incremental match hint. Decoded programs and
            // synthesized statements can always lower without an editor session.
            let names = if matches!(stmt.kind, S::Declare { .. }) {
                stmt.names.as_slice()
            } else {
                &[]
            };
            if let (Some(id), Some(prev)) = (stmt.id, previous) {
                if let Some(plan) = prev
                    .lowered
                    .get(&id)
                    .and_then(|plan| b.reuse(prev, plan, at, names, &mut entry))
                {
                    b.reused += plan.code.len();
                    lowered.insert(id, plan);
                    continue;
                }
            }
            let (start, first, work) = (b.code.len(), entry.len(), b.work);
            b.inlined = false;
            b.statement(stmt, 0, &mut entry)?;
            // Cross-statement instructions carry the callee's original source
            // positions. Re-emit just these call sites on edit. The unchanged
            // loops beside them still share their previous blocks.
            let Some(id) = stmt.id.filter(|_| !b.inlined) else {
                b.reads.clear();
                continue;
            };
            // A later initializer can read an earlier binding in the same
            // declaration. Only captures outside this statement guard reuse.
            for name in names {
                b.reads.remove(name.as_str());
            }
            lowered.insert(
                id,
                Lowered {
                    at,
                    code: start..b.code.len(),
                    items: first..entry.len(),
                    work: b.work - work,
                    bindings: names
                        .iter()
                        .map(|name| b.namespaces[0].globals[name.as_str()])
                        .collect(),
                    reads: Arc::new(std::mem::take(&mut b.reads)),
                },
            );
        }
        stats.add("frontend_lowered_ops", (b.code.len() - b.reused) as u64);
        stats.add("frontend_reused_ops", b.reused as u64);
        // A change in visibility can change the allocation debit of the
        // document. Keep those loop/scene combinations on metered replay.
        if !b.folds.is_empty()
            && (variable_cost(&entry, &b.code)
                || b.code
                    .iter()
                    .any(|i| matches!(i.op, Op::Kernel(Kernel::Select)) && i.deps & 1 != 0))
        {
            return None;
        }
        if !b.mutable.is_empty() && b.folds.is_empty() {
            return None;
        }
        let pages = match pages {
            Some(snapshot) => Some(Pages::lower(snapshot, previous, stats)?),
            None => None,
        };
        Some(DrawKernel {
            pages,
            region_offset: [0.; 2],
            retained_root: (!b.folds.is_empty()).then_some(root.byte),
            folds: b.folds,
            node_limit: usize::MAX,
            params: b.params,
            integer_slots: b.integer_slots,
            code: b.code,
            size,
            entry,
            lowered,
        })
    }
}

impl<'s> Builder<'s> {
    fn leaf(&mut self, at: usize, op: Op, previous: Option<&Inst>) -> Option<Reg> {
        if let Some(old) = previous {
            if old.op == op {
                self.reused += 1;
                self.code.push(Inst {
                    at,
                    data: old.data.clone(),
                });
                return Some(self.code.len() - 1);
            }
        }
        self.push(at, op, &[], Type::Scalar)
    }

    fn step(&mut self, depth: usize) -> Option<()> {
        self.work += 1;
        (self.work <= MAX_WORK && depth <= 48).then_some(())
    }
    /// Only retained ports need a fingerprint. A constant block is folded
    /// into a sealed page before its temporary register file is released.
    fn combine(&self, tag: [u8; 3], payload: u64, args: &[Reg]) -> (Digest, Dependencies) {
        if !self.retained {
            return ([0; 32], 0);
        }
        let mut h = Sha256::new();
        h.update(b"vela/program/3");
        h.update(tag);
        h.update(payload.to_le_bytes());
        let mut deps = 0;
        for &reg in args {
            h.update(self.code[reg].code);
            deps |= self.code[reg].deps;
        }
        (h.finalize().into(), deps)
    }
    fn push(&mut self, at: usize, op: Op, args: &[Reg], ty: Type) -> Option<Reg> {
        let depth = args.iter().map(|&r| self.code[r].depth).max().unwrap_or(0) + 1;
        if depth > 128 {
            return None;
        }
        let (kind, payload) = match op {
            Op::Literal(v) => (0, v.bits()),
            Op::Input(slot) => (1, u64::from(slot)),
            Op::Kernel(Kernel::Binary(op)) => (3, op as u64),
            Op::Kernel(Kernel::Math(f)) => (6, f as u64),
            Op::Kernel(Kernel::Neg) => (7, 0),
            Op::Kernel(Kernel::Not) => (8, 0),
            Op::Kernel(Kernel::Select) => (9, 0),
            Op::Fold(_, out) => (4, out as u64),
            Op::Scan(_, out) => (5, out as u64),
        };
        let (code, mut deps) = self.combine([0, ty as u8, kind], payload, args);
        if let Op::Input(slot) = op {
            deps = 1u128 << slot;
        }
        let r = self.code.len();
        self.code.push(Inst {
            at,
            data: Arc::new(Instruction {
                op,
                args: args.into(),
                ty,
                conditional: matches!(op, Op::Kernel(Kernel::Select))
                    || args.iter().any(|&r| self.code[r].conditional),
                code,
                deps,
                depth,
            }),
        });
        Some(r)
    }
    fn lit(&mut self, at: usize, v: Value) -> Option<Reg> {
        // Repeated dimensions, coordinates and paint constants need just
        // one immutable instruction. Registers retain their own origins.
        let key = (v.ty() as u8, v.bits());
        if let Some(data) = self.literals.get(&key) {
            self.code.push(Inst {
                at,
                data: data.clone(),
            });
            return Some(self.code.len() - 1);
        }
        let reg = self.push(at, Op::Literal(v), &[], v.ty())?;
        self.literals.insert(key, self.code[reg].data.clone());
        Some(reg)
    }
    fn check(&self, r: Reg, ty: Type) -> Option<Reg> {
        (self.code[r].ty == ty).then_some(r)
    }
    fn scalar(&mut self, e: &'s Expr, d: usize) -> Option<Reg> {
        let r = self.expr(e, d)?;
        self.check(r, Type::Scalar)
    }
    fn select(&mut self, at: usize, test: Reg, yes: Reg, no: Reg) -> Option<Reg> {
        self.check(test, Type::Flag)?;
        let ty = self.code[yes].ty;
        self.check(no, ty)?;
        self.push(at, Op::Kernel(Kernel::Select), &[test, yes, no], ty)
    }
    fn atom(&mut self, at: usize, s: &'s str) -> Option<Reg> {
        if let Some(&r) = self.scopes.iter().rev().find_map(|scope| scope.get(s)) {
            return (r != UNINITIALIZED).then_some(r);
        }
        if self.file == 0 && self.file_scope && self.svg_locals.contains(s) {
            return None;
        }
        if let Some(&r) = self.namespaces[self.file].globals.get(s) {
            if !self.reads.contains_key(s) {
                self.reads.insert(s.into(), r);
            }
            return Some(r);
        }
        if s == "time" {
            self.push(at, Op::Input(0), &[], Type::Scalar)
        } else {
            None
        }
    }

    fn expr(&mut self, e: &'s Expr, d: usize) -> Option<Reg> {
        use Kernel::*;
        let at = e.byte;
        self.step(d)?;
        match &e.kind {
            E::Id(s) => self.atom(at, s),
            E::Num(x) if x.is_finite() => self.lit(at, Value::Scalar(*x)),
            E::Bool(b) => self.lit(at, Value::Flag(*b)),
            E::Group(arg) => self.expr(arg, d + 1),
            E::Unary(op, arg) => {
                let a = self.expr(arg, d + 1)?;
                let (k, ty) = match op {
                    Operator::Add => return self.check(a, Type::Scalar),
                    Operator::Sub => (Neg, Type::Scalar),
                    Operator::Not => (Not, Type::Flag),
                    _ => return None,
                };
                self.check(a, ty)?;
                self.push(at, Op::Kernel(k), &[a], ty)
            }
            E::Binary(op, a, b) => {
                let a = self.expr(a, d + 1)?;
                let b = self.expr(b, d + 1)?;
                use Operator::{Add, Div, Eq, Ge, Gt, Le, Lt, Mul, Ne, Pow, Rem, Sub};
                let ty = match op {
                    Operator::And | Operator::Or => {
                        let and = *op == Operator::And;
                        let fallback = self.lit(at, Value::Flag(!and))?;
                        return if and {
                            self.select(at, a, b, fallback)
                        } else {
                            self.select(at, a, fallback, b)
                        };
                    }
                    Eq | Ne => {
                        self.check(b, self.code[a].ty)?;
                        Type::Flag
                    }
                    Add | Sub | Mul | Div | Rem | Pow | Lt | Le | Gt | Ge => {
                        self.check(a, Type::Scalar)?;
                        self.check(b, Type::Scalar)?;
                        if matches!(op, Lt | Le | Gt | Ge) {
                            Type::Flag
                        } else {
                            Type::Scalar
                        }
                    }
                    _ => return None,
                };
                let k = Binary(*op);
                self.push(at, Op::Kernel(k), &[a, b], ty)
            }
            E::Choose(test, yes, no) => {
                let test = self.expr(test, d + 1)?;
                let yes = self.expr(yes, d + 1)?;
                let no = self.expr(no, d + 1)?;
                self.select(at, test, yes, no)
            }
            E::Get(m, k, false)
                if m.ident() == Some("Math")
                    && !self.scopes.iter().any(|s| s.contains_key("Math"))
                    && matches!(&k.kind,E::Str(x) if x.as_ref()=="PI") =>
            {
                self.lit(at, Value::Scalar(std::f64::consts::PI))
            }
            E::Call(f, args, false) => {
                if let Some(name) = f.ident() {
                    return self.inline(name, args, d + 1);
                }
                let E::Get(m, k, false) = &f.kind else {
                    return None;
                };
                let E::Str(op) = &k.kind else { return None };
                if m.ident() != Some("Math") || self.scopes.iter().any(|s| s.contains_key("Math")) {
                    return None;
                }
                // Recognizing a Math builtin does not imply a packed draw kernel.
                // Eligibility also controls which SVG projection owns the viewport.
                use vela_stdlib::number::Function::{self as MathFn, *};
                let f = MathFn::resolve(op)?;
                match (f, args.len()) {
                    (Abs | Floor | Ceil | Round | Sin | Cos | Tan | Sqrt, 1)
                    | (Pow | Hypot | Atan2 | Max | Min, 2) => {}
                    _ => return None,
                }
                let args = args
                    .iter()
                    .map(|e| self.scalar(e, d + 1))
                    .collect::<Option<Vec<_>>>()?;
                self.push(at, Op::Kernel(Math(f)), &args, Type::Scalar)
            }
            _ => None,
        }
    }

    fn bind(&mut self, name: &'s str, reg: Reg) -> Option<()> {
        if self.scopes.is_empty() && self.namespaces[self.file].functions.contains_key(name) {
            return None;
        }
        self.scopes
            .last_mut()
            .unwrap_or(&mut self.namespaces[self.file].globals)
            .insert(name, reg)
            .is_none_or(|old| old == UNINITIALIZED)
            .then_some(())
    }

    fn enter(&mut self, body: &'s ir::Block, mut scope: Scope<'s>) -> Option<()> {
        // Use the VM's lexical allocation plan. A read before a declaration
        // cannot resolve to a same-named value in an enclosing block.
        for &index in &body.declarations {
            for name in &body.code[index].names {
                if scope.insert(name, UNINITIALIZED).is_some() {
                    return None;
                }
            }
        }
        self.scopes.push(scope);
        Some(())
    }

    fn declare(
        &mut self,
        bindings: &'s [(Expr, Option<Expr>)],
        depth: usize,
        mutable: bool,
    ) -> Option<()> {
        for (id, value) in bindings {
            let name = binding(id)?;
            let reg = self.expr(value.as_ref()?, depth + 1)?;
            if mutable {
                self.check(reg, Type::Scalar)?;
                self.mutable.insert(name);
            }
            self.bind(name, reg)?;
        }
        Some(())
    }

    fn nested(&mut self, body: &'s ir::Block, d: usize, scope: Scope<'s>) -> Option<Block> {
        self.enter(body, scope)?;
        let mut items = Block::new();
        for stmt in &body.code {
            self.statement(stmt, d + 1, &mut items)?;
        }
        self.scopes.pop();
        Some(items)
    }

    fn bound(&mut self, e: &'s Expr, index: &str, d: usize) -> Option<Reg> {
        let reg = self.scalar(e, d + 1)?;
        match &e.kind {
            E::Num(n) if n.fract() == 0. && n.abs() < 1e9 => Some(reg),
            E::Id(k)
                if k != index
                    && self.code[reg].deps & self.integer_slots != 0
                    && matches!(self.code[reg].op, Op::Input(_)) =>
            {
                Some(reg)
            }
            _ => None,
        }
    }

    fn statement(&mut self, stmt: &'s Stmt, d: usize, out: &mut Block) -> Option<()> {
        self.step(d)?;
        let at = stmt.byte;
        let item = match &stmt.kind {
            S::Declare {
                mutable: false,
                bindings,
            } => return self.declare(bindings, d, false),
            S::If(test, yes, no) => {
                let r = self.expr(test, d + 1)?;
                self.check(r, Type::Flag)?;
                Item::If(
                    r,
                    self.nested(yes, d, Scope::new())?,
                    match no {
                        Some(b) => self.nested(b, d, Scope::new())?,
                        None => Block::new(),
                    },
                )
            }
            S::Loop { .. } => {
                let loop_ = stmt.counted()?;
                if loop_.stride != 1. || loop_.inclusive {
                    return None;
                }
                let index = binding(loop_.target)?;
                let lo = self.bound(loop_.start, index, d)?;
                let hi = self.bound(loop_.end, index, d)?;
                let slot = INDEX + self.loops;
                if slot >= 128 {
                    return None;
                }
                let cursor = self.push(at, Op::Input(slot as u8), &[], Type::Scalar)?;
                self.loops += 1;
                let body = self.nested(loop_.body, d, Scope::from([(index, cursor)]))?;
                self.loops -= 1;
                Item::Loop(slot, lo, hi, body)
            }
            S::Element(tag, fields, body) => self.element(tag, fields, body.as_ref(), d)?,
            _ => return None,
        };
        out.push((at, item));
        Some(())
    }

    fn field(&mut self, e: &'s Expr, d: usize) -> Option<Reg> {
        if let E::Str(s) | E::Bare(s, _) = &e.kind {
            let n: f64 = s.parse().ok()?;
            if !n.is_finite() {
                return None;
            }
            let at = e.byte;
            self.lit(at, Value::Scalar(n))
        } else {
            self.scalar(e, d + 1)
        }
    }

    fn element(
        &mut self,
        tag: &str,
        fields: &'s [Field],
        body: Option<&'s ir::Block>,
        d: usize,
    ) -> Option<Item> {
        if self
            .namespaces
            .get(self.file)
            .is_some_and(|ns| ns.functions.contains_key(tag))
            || self.scopes.iter().any(|scope| scope.contains_key(tag))
        {
            return None;
        }
        let shape = match tag {
            "g" => None,
            "rect" => Some(Shape::Rect),
            "line" => Some(Shape::Line),
            "ellipse" => Some(Shape::Ellipse),
            "circle" => Some(Shape::Circle),
            _ => return None,
        };
        if shape.is_some() == body.is_some() {
            return None;
        }
        let sig = svg::signature(tag);
        let mut args = vec![None; sig.len()];
        let mut pose = Pose::default();
        let (mut fill, mut stroke, mut width) = (None, None, None);
        let mut pos = 0;
        for f in fields {
            let (key, e) = match f {
                Field::Arg(e) => {
                    let key = *sig.get(pos)?;
                    pos += 1;
                    (key, e)
                }
                Field::Named(k, _, e) => (k.as_str(), e),
                Field::Spread(_) => return None,
            };
            let (target, reg) = if let Some(i) = sig.iter().position(|&x| x == key) {
                (&mut args[i], self.field(e, d)?)
            } else {
                match key {
                    "opacity" => (&mut pose.opacity, self.field(e, d)?),
                    "stroke-width" if shape.is_some() => (&mut width, self.field(e, d)?),
                    "fill" | "stroke" if shape.is_some() => {
                        let E::Str(raw) = &e.kind else { return None };
                        let at = e.byte;
                        let rgba = if raw.as_ref() == "none" && key == "fill" {
                            [0; 4]
                        } else {
                            let rgba = color(raw, 1., at).ok()?;
                            // The packed fill slot reserves zero alpha for
                            // "none". Preserve an explicit transparent paint
                            // as Some(Solid(...)) in the ordinary VM.
                            if key == "fill" && rgba[3] == 0 {
                                return None;
                            }
                            rgba
                        };
                        let target = if key == "fill" {
                            &mut fill
                        } else {
                            &mut stroke
                        };
                        (target, self.lit(at, Value::Color(rgba))?)
                    }
                    _ => return None,
                }
            };
            if target.replace(reg).is_some() {
                return None;
            }
        }
        let Some(shape) = shape else {
            return Some(Item::Group(pose, self.nested(body?, d, Scope::new())?));
        };
        if width.is_some() && stroke.is_none() {
            return None;
        }
        let args = args.into_iter().collect::<Option<Box<[_]>>>()?;
        let (code, deps) = self.combine([1, shape as u8, 0], 0, &args);
        let geometry = Port {
            shape,
            literal: args
                .iter()
                .all(|&r| matches!(self.code[r].op, Op::Literal(_))),
            args,
            code,
            deps,
        };
        Some(Item::Draw(Arc::new(Draw {
            geometry,
            fill,
            stroke,
            width,
            pose,
        })))
    }
}

fn variable_cost(block: &Block, code: &[Inst]) -> bool {
    block.iter().any(|(_, item)| match item {
        Item::If(test, yes, no) => {
            code[*test].deps & 1 != 0 || variable_cost(yes, code) || variable_cost(no, code)
        }
        Item::Group(_, body) | Item::Loop(_, _, _, body) => variable_cost(body, code),
        Item::Draw(_) => false,
    })
}
