// Rebase every source location in a copied statement. This includes binding
// targets and named XML fields, which an ordinary read-dependency walk skips.
// Syntax and executable IR share this traversal. IR lists and child handles
// copy on write. Declaration indices and literal values never need patching.
use super::{Block, Body, Expr, ExprKind as E, Field, Stmt, StmtKind as S};
use crate::frontend::Edit;

enum Node<'a> {
    Statement(&'a mut Stmt),
    Expression(&'a mut Expr),
}

fn block<'a>(stack: &mut Vec<Node<'a>>, body: &'a mut Block) {
    stack.extend(body.code.edit().iter_mut().map(Node::Statement));
}

pub(super) fn relocate(
    stmt: &mut Stmt,
    shift: impl Fn(&mut usize),
    statement: impl Fn(&mut Stmt) -> &mut S,
    expression: impl Fn(&mut Expr),
) {
    use Node::{Expression as X, Statement};
    let mut stack = vec![Statement(stmt)];
    while let Some(node) = stack.pop() {
        match node {
            Statement(stmt) => {
                match statement(stmt) {
                    S::Declare { bindings, .. } => {
                        for (target, value) in bindings.edit() {
                            stack.push(X(target));
                            stack.extend(value.iter_mut().map(X));
                        }
                    }
                    S::Function { params, body, .. } => {
                        stack.extend(params.edit().iter_mut().map(X));
                        block(&mut stack, body);
                    }
                    S::Block(body) => block(&mut stack, body),
                    S::Seed(value) | S::Return(value) => stack.extend(value.iter_mut().map(X)),
                    S::If(test, yes, no) => {
                        stack.push(X(test));
                        block(&mut stack, yes);
                        if let Some(body) = no {
                            block(&mut stack, body);
                        }
                    }
                    S::Switch(test, cases, body) => {
                        stack.push(X(test));
                        for (condition, _) in cases.edit() {
                            // The second component is a statement index.
                            stack.extend(condition.iter_mut().map(X));
                        }
                        block(&mut stack, body);
                    }
                    S::Loop {
                        init,
                        cond,
                        update,
                        body,
                        ..
                    } => {
                        if let Some(init) = init {
                            stack.push(Statement(init.edit()));
                        }
                        stack.extend(cond.iter_mut().chain(update.edit()).map(X));
                        block(&mut stack, body);
                    }
                    S::Expr(e) | S::Literal(_, _, e) => stack.push(X(e)),
                    S::Element(_, fields, body) | S::Setting(_, fields, body) => {
                        for field in fields.edit() {
                            let value = match field {
                                Field::Named(_, at, value) => {
                                    shift(at);
                                    value
                                }
                                Field::Arg(e) | Field::Spread(e) => e,
                            };
                            stack.push(X(value));
                        }
                        if let Some(body) = body {
                            block(&mut stack, body);
                        }
                    }
                    S::Raw(_) | S::Break | S::Continue => {}
                }
            }
            X(e) => {
                expression(e);
                match &mut e.kind {
                    E::New(_, args) | E::Array(args) | E::Template(args) => {
                        stack.extend(args.edit().iter_mut().map(X));
                    }
                    E::Object(items) | E::ObjectPattern(items) => {
                        for (key, value) in items.edit() {
                            stack.extend(key.iter_mut().map(X));
                            stack.push(X(value));
                        }
                    }
                    E::Fragment(b) => block(&mut stack, b),
                    E::Lambda(_, params, body) => {
                        stack.extend(params.edit().iter_mut().map(X));
                        match body {
                            Body::Expr(e) => stack.push(X(e.edit())),
                            Body::Block(b) => block(&mut stack, b),
                        }
                    }
                    E::ArrayPattern(items) => {
                        stack.extend(items.edit().iter_mut().flatten().map(X))
                    }
                    E::Call(f, args, _) => {
                        stack.push(X(f.edit()));
                        stack.extend(args.edit().iter_mut().map(X));
                    }
                    E::Get(a, b, _)
                    | E::Binary(_, a, b)
                    | E::Assign(_, a, b)
                    | E::Default(a, b) => stack.extend([X(a.edit()), X(b.edit())]),
                    E::Choose(t, yes, no) => {
                        stack.extend([X(t.edit()), X(yes.edit()), X(no.edit())])
                    }
                    E::Chain(e)
                    | E::Spread(e)
                    | E::Group(e)
                    | E::Unary(_, e)
                    | E::Update(_, e, _)
                    | E::Named(_, e)
                    | E::Attrs(e)
                    | E::Rest(e) => stack.push(X(e.edit())),
                    E::Null
                    | E::Bool(_)
                    | E::Num(_)
                    | E::Bare(..)
                    | E::Str(_)
                    | E::Units(_)
                    | E::Id(_) => {}
                }
            }
        }
    }
}
