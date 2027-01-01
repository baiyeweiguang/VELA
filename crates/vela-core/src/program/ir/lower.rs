//! Compile complete validated statements. The parser assigns identity only
//! to a complete, unchanged fragment in the same syntactic context. Its
//! decoded instructions survive edits at other sites, including insertions.
use super::*;
use crate::frontend;
use std::collections::HashMap;
use vela_stdlib::vector::Stats;

pub(crate) fn lower(
    unit: &frontend::Parsed,
    previous: Option<&Program>,
    stats: &mut Stats,
) -> Program {
    let mut prior = HashMap::new();
    if let Some(previous) = previous.filter(|_| unit.reused_bytes != 0) {
        prior.reserve(previous.block.code.iter().map(|s| s.count).sum());
        let mut stack = vec![];
        walk::block(&mut stack, &previous.block);
        walk::walk(stack, |item| {
            if let walk::Item::S(stmt) = item {
                if let Some(id) = stmt.id {
                    prior.insert(id, *stmt);
                }
            }
            true
        });
    }
    let positions = Positions::new(unit.source());
    let mut compiler = Lower {
        unit: Some(unit),
        positions: &positions,
        prior,
        emitted: 0,
        reused: 0,
        relocated: 0,
    };
    let source = unit.program();
    let block = compiler.block(&source.block);
    stats.add("ir_statements_lowered", compiler.emitted as u64);
    stats.add("ir_statements_reused", compiler.reused as u64);
    stats.add("ir_statements_relocated", compiler.relocated as u64);
    let mut program = Program(Arc::new(Unit {
        version: source.version.clone(),
        contracts: source.contracts.clone(),
        imports: source.imports.clone(),
        exports: source.exports.clone(),
        block,
        positions,
    }));
    program.index_pages(Some(unit), stats);
    program
}

struct Lower<'a> {
    unit: Option<&'a frontend::Parsed>,
    positions: &'a Positions,
    prior: HashMap<u64, &'a Stmt>,
    emitted: usize,
    reused: usize,
    relocated: usize,
}

impl Lower<'_> {
    fn block(&mut self, block: &frontend::Block) -> Block {
        let mut declarations = Vec::new();
        let code = block
            .code
            .iter()
            .enumerate()
            .map(|(i, source)| {
                let stmt = self.statement(source);
                if matches!(
                    stmt.kind,
                    StmtKind::Declare { .. } | StmtKind::Function { .. }
                ) {
                    declarations.push(i);
                }
                stmt
            })
            .collect();
        Block {
            code,
            declarations: declarations.into(),
        }
    }

    fn statement(&mut self, source: &frontend::Stmt) -> Stmt {
        let at = source.at;
        let first = self.emitted + self.reused;
        let (key, byte) = self
            .unit
            .and_then(|unit| unit.statement(at, first))
            .unwrap_or_else(|| (0, self.positions.byte(at)));
        let id = (key != 0).then_some(key);
        if let Some(&stmt) = id.and_then(|key| self.prior.get(&key)) {
            self.reused += stmt.count;
            if (stmt.at, stmt.byte) == (at, byte) {
                return stmt.clone();
            }
            self.relocated += stmt.count;
            return stmt.relocated(at, byte);
        }
        self.emitted += 1;
        let kind = stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || {
            self.statement_kind(&source.kind)
        });
        let names = source
            .binding_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        Stmt(Arc::new(Instruction {
            at,
            id,
            byte,
            kind,
            names,
            count: self.emitted + self.reused - first,
        }))
    }

    fn statement_kind(&mut self, kind: &frontend::StmtKind) -> StmtKind {
        use frontend::StmtKind as S;
        use StmtKind as I;
        match kind {
            S::Raw(data) => I::Raw(data.clone()),
            S::Declare { mutable, bindings } => I::Declare {
                mutable: *mutable,
                bindings: bindings
                    .iter()
                    .map(|(target, init)| (self.expr(target), self.optional(init)))
                    .collect(),
            },
            S::Function {
                name,
                params,
                body,
                is_macro,
                external,
            } => I::Function {
                name: name.clone(),
                params: self.exprs(params),
                body: self.block(body),
                is_macro: *is_macro,
                external: *external,
            },
            S::Block(b) => I::Block(self.block(b)),
            S::Seed(e) => I::Seed(self.optional(e)),
            S::If(test, yes, no) => I::If(
                self.expr(test),
                self.block(yes),
                no.as_ref().map(|b| self.block(b)),
            ),
            S::Switch(value, cases, body) => I::Switch(
                self.expr(value),
                cases
                    .iter()
                    .map(|(e, start)| (self.optional(e), *start))
                    .collect(),
                self.block(body),
            ),
            S::Loop {
                kind,
                init,
                cond,
                update,
                body,
            } => I::Loop {
                kind: LoopKind::decode(kind),
                init: init.as_ref().map(|stmt| Arc::new(self.statement(stmt))),
                cond: self.optional(cond),
                update: self.exprs(update),
                body: self.block(body),
            },
            S::Break => I::Break,
            S::Continue => I::Continue,
            S::Return(e) => I::Return(self.optional(e)),
            S::Expr(e) => I::Expr(self.expr(e)),
            S::Element(name, fields, body) => I::Element(
                name.clone(),
                self.fields(fields, true),
                body.as_ref().map(|b| self.block(b)),
            ),
            S::Setting(name, fields, body) => I::Setting(
                Directive::decode(name),
                self.fields(fields, name == "emit!"),
                body.as_ref().map(|b| self.block(b)),
            ),
            S::Literal(kind, target, value) => {
                I::Literal(kind.clone(), target.clone(), self.expr(value))
            }
        }
    }

    fn fields(&mut self, fields: &[frontend::Field], user: bool) -> List<Field> {
        let mut lower = |e: &frontend::Expr| {
            let mut expr = self.expr(e);
            if let (true, frontend::ExprKind::Bare(raw), ExprKind::Str(s)) =
                (user, &e.kind, &expr.kind)
            {
                if let Some(n) = frontend::field_number(raw) {
                    expr.kind = ExprKind::Bare(s.clone(), n);
                }
            }
            expr
        };
        fields
            .iter()
            .map(|field| match field {
                frontend::Field::Arg(e) => Field::Arg(lower(e)),
                frontend::Field::Named(name, at, e) => Field::Named(name.clone(), *at, lower(e)),
                frontend::Field::Spread(e) => Field::Spread(lower(e)),
            })
            .collect()
    }

    fn exprs(&mut self, exprs: &[frontend::Expr]) -> List<Expr> {
        exprs.iter().map(|e| self.expr(e)).collect()
    }

    fn optional(&mut self, expr: &Option<frontend::Expr>) -> Option<Expr> {
        expr.as_ref().map(|e| self.expr(e))
    }

    fn pair_list(
        &mut self,
        pairs: &[(Option<frontend::Expr>, frontend::Expr)],
    ) -> List<(Option<Expr>, Expr)> {
        pairs
            .iter()
            .map(|(k, v)| (self.optional(k), self.expr(v)))
            .collect()
    }

    fn child(&mut self, expr: &frontend::Expr) -> Arc<Expr> {
        Arc::new(self.expr(expr))
    }

    fn expr(&mut self, expr: &frontend::Expr) -> Expr {
        let kind = stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || self.expr_kind(&expr.kind));
        Expr {
            at: expr.at,
            byte: self.positions.byte(expr.at),
            kind,
        }
    }

    fn expr_kind(&mut self, kind: &frontend::ExprKind) -> ExprKind {
        use frontend::ExprKind as E;
        use ExprKind as I;
        match kind {
            E::Fragment(body) => I::Fragment(self.block(body)),
            E::Null => I::Null,
            E::Bool(b) => I::Bool(*b),
            E::Num(v) => I::Num(*v),
            E::Str(s) | E::Bare(s) => I::Str(s.as_str().into()),
            E::Units(units) => I::Units(units.clone()),
            E::Id(name) => I::Id(name.clone()),
            E::New(name, args) => I::New(name.clone(), self.exprs(args)),
            E::Array(items) => I::Array(self.exprs(items)),
            E::Object(pairs) => I::Object(self.pair_list(pairs)),
            E::Template(parts) => I::Template(self.exprs(parts)),
            E::Lambda(name, params, body) => I::Lambda(
                name.clone(),
                self.exprs(params),
                match body {
                    frontend::Body::Block(b) => Body::Block(self.block(b)),
                    frontend::Body::Expr(e) => Body::Expr(self.child(e)),
                },
            ),
            E::Get(object, key, optional) => I::Get(self.child(object), self.child(key), *optional),
            E::Call(f, args, optional) => I::Call(self.child(f), self.exprs(args), *optional),
            E::Chain(e) => I::Chain(self.child(e)),
            E::Spread(e) => I::Spread(self.child(e)),
            E::Group(e) => I::Group(self.child(e)),
            E::Unary(op, arg) => I::Unary(Op::decode(op), self.child(arg)),
            E::Binary(op, left, right) => {
                I::Binary(Op::decode(op), self.child(left), self.child(right))
            }
            E::Choose(test, yes, no) => {
                I::Choose(self.child(test), self.child(yes), self.child(no))
            }
            E::Assign(op, target, value) => {
                I::Assign(Op::decode(op), self.child(target), self.child(value))
            }
            E::Update(op, target, prefix) => I::Update(Op::decode(op), self.child(target), *prefix),
            E::ArrayPattern(items) => {
                I::ArrayPattern(items.iter().map(|e| self.optional(e)).collect())
            }
            E::ObjectPattern(pairs) => I::ObjectPattern(self.pair_list(pairs)),
            E::Named(k, e) => I::Named(k.clone(), self.child(e)),
            E::Attrs(e) => I::Attrs(self.child(e)),
            E::Rest(target) => I::Rest(self.child(target)),
            E::Default(target, value) => I::Default(self.child(target), self.child(value)),
        }
    }
}

pub(super) fn sibling(stmt: &frontend::Stmt, positions: &Positions) -> Option<Stmt> {
    let mut builder = Lower {
        unit: None,
        positions,
        prior: HashMap::new(),
        emitted: 0,
        reused: 0,
        relocated: 0,
    };
    let mut stmt = builder.statement(stmt);
    Arc::get_mut(&mut stmt.0)?.id = Some(frontend::identity(1)?);
    Some(stmt)
}
