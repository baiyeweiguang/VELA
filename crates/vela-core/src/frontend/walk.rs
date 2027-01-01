//! Shared iterative traversal for syntax snapshots and executable IR. Both
//! modules supply their own concrete types through super. Simple declaration
//! targets are bindings, not reads. Returning false stops the walk.
use super::{Block, Body, Expr, ExprKind as E, Field, Stmt, StmtKind as S};

#[derive(Clone, Copy)]
pub(crate) enum Item<'a> {
    S(&'a Stmt),
    E(&'a Expr),
}

pub(crate) fn block<'a>(stack: &mut Vec<Item<'a>>, b: &'a Block) {
    stack.extend(b.code.iter().map(Item::S));
}

pub(crate) fn body<'a>(stack: &mut Vec<Item<'a>>, b: &'a Body) {
    match b {
        Body::Block(b) => block(stack, b),
        Body::Expr(e) => stack.push(Item::E(e)),
    }
}

pub(crate) fn walk<'a>(mut stack: Vec<Item<'a>>, mut visit: impl FnMut(&Item<'a>) -> bool) -> bool {
    while let Some(node) = stack.pop() {
        if !visit(&node) {
            return false;
        }
        node.children(&mut stack, block);
    }
    true
}

impl<'a> Item<'a> {
    /// Lexical visitors can schedule a nested block as one scope. Flat walks
    /// expand its statements directly, in their original traversal order.
    pub(crate) fn children(
        self,
        stack: &mut Vec<Item<'a>>,
        mut nested: impl FnMut(&mut Vec<Item<'a>>, &'a Block),
    ) {
        match self {
            Item::S(stmt) => match &stmt.kind {
                S::Declare { bindings, .. } => {
                    for (p, v) in bindings {
                        if !matches!(p.kind, E::Id(_)) {
                            stack.push(Item::E(p));
                        }
                        stack.extend(v.iter().map(Item::E));
                    }
                }
                S::Function { params, body, .. } => {
                    stack.extend(params.iter().map(Item::E));
                    nested(stack, body);
                }
                S::If(cond, yes, no) => {
                    stack.push(Item::E(cond));
                    nested(stack, yes);
                    if let Some(b) = no {
                        nested(stack, b);
                    }
                }
                S::Switch(v, cases, b) => {
                    stack.push(Item::E(v));
                    nested(stack, b);
                    for (test, _) in cases {
                        stack.extend(test.iter().map(Item::E));
                    }
                }
                S::Loop {
                    init,
                    cond,
                    update,
                    body,
                    ..
                } => {
                    if let Some(init) = init {
                        stack.push(Item::S(init));
                    }
                    stack.extend(cond.iter().chain(update).map(Item::E));
                    nested(stack, body);
                }
                S::Block(b) => nested(stack, b),
                S::Return(Some(x)) | S::Seed(Some(x)) | S::Expr(x) | S::Literal(_, _, x) => {
                    stack.push(Item::E(x))
                }
                S::Element(_, fields, child) | S::Setting(_, fields, child) => {
                    if let Some(b) = child {
                        nested(stack, b);
                    }
                    for field in fields {
                        let (Field::Arg(expr) | Field::Named(_, _, expr) | Field::Spread(expr)) =
                            field;
                        stack.push(Item::E(expr));
                    }
                }
                _ => {}
            },
            Item::E(expr) => match &expr.kind {
                E::New(_, args) | E::Array(args) | E::Template(args) => {
                    stack.extend(args.iter().map(Item::E))
                }
                E::ArrayPattern(items) => stack.extend(items.iter().flatten().map(Item::E)),
                E::Call(f, args, _) => {
                    stack.push(Item::E(f));
                    stack.extend(args.iter().map(Item::E));
                }
                E::Fragment(b) => nested(stack, b),
                E::Lambda(_, params, b) => {
                    stack.extend(params.iter().map(Item::E));
                    match b {
                        Body::Block(b) => nested(stack, b),
                        Body::Expr(_) => body(stack, b),
                    }
                }
                E::Object(fields) | E::ObjectPattern(fields) => {
                    for (k, v) in fields {
                        stack.extend(k.iter().map(Item::E));
                        stack.push(Item::E(v));
                    }
                }
                E::Get(x, y, _) | E::Binary(_, x, y) | E::Assign(_, x, y) | E::Default(x, y) => {
                    stack.extend([Item::E(x), Item::E(y)])
                }
                E::Choose(t, x, y) => stack.extend([Item::E(t), Item::E(x), Item::E(y)]),
                E::Chain(x)
                | E::Group(x)
                | E::Spread(x)
                | E::Unary(_, x)
                | E::Update(_, x, _)
                | E::Named(_, x)
                | E::Attrs(x)
                | E::Rest(x) => stack.push(Item::E(x)),
                _ => {}
            },
        }
    }
}

impl Expr {
    /// Traverse only declaration targets. Defaults and computed object keys
    /// are expressions, and are evaluated later by the binding instructions.
    pub fn try_for_each_binding<'a, E>(
        &'a self,
        f: &mut impl FnMut(&'a str) -> Result<(), E>,
    ) -> Result<(), E> {
        use super::ExprKind::*;
        match &self.kind {
            Id(name) => f(name)?,
            Default(x, _) | Attrs(x) | Rest(x) => x.try_for_each_binding(f)?,
            ArrayPattern(items) => {
                for item in items.iter().flatten() {
                    item.try_for_each_binding(f)?;
                }
            }
            ObjectPattern(items) => {
                for (_, item) in items {
                    item.try_for_each_binding(f)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn binding_names(&self) -> Vec<&str> {
        let mut names = vec![];
        let Ok(()) = self.try_for_each_binding(&mut |name| {
            names.push(name);
            Ok::<_, std::convert::Infallible>(())
        });
        names
    }
}
