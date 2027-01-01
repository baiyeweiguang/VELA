use super::*;

fn growing_collection<'a>(item: &walk::Item<'a>) -> Option<&'a str> {
    let walk::Item::E(e) = item else { return None };
    match &e.kind {
        E::Call(f, ..) => match &f.kind {
            E::Get(base, key, _) if matches!(string(key), Some("push" | "unshift" | "splice")) => {
                id(base)
            }
            _ => None,
        },
        E::Assign(_, target, _) => match &target.kind {
            E::Get(base, _, _) => id(base),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn stable_iteration(source: &Expr, body: &Block) -> bool {
    let Some(name) = id(source) else { return true };
    let mut stack = Vec::new();
    walk::block(&mut stack, body);
    walk::walk(stack, |item| growing_collection(item) != Some(name))
}

impl<'a> Pass<'a> {
    pub(super) fn fixed_names(&self, expr: &Expr) -> bool {
        walk::walk(vec![walk::Item::E(expr)], |i| match i {
            walk::Item::E(e) => !id(e)
                .and_then(|k| self.lookup(k))
                .is_some_and(|v| v.deps.dynamic()),
            _ => true,
        })
    }

    pub(super) fn bounded_loop(
        &self,
        kind: LoopKind,
        init: Option<&Stmt>,
        cond: &Option<Expr>,
        update: &[Expr],
        body: &Block,
        changed: &BTreeSet<usize>,
    ) -> bool {
        let Some(cond) = cond else { return false };
        let mut steps = update;
        let mut statements = &body.code[..];
        if kind != LoopKind::For {
            let Some((last, rest)) = body.code.split_last() else {
                return false;
            };
            let S::Expr(e) = &last.kind else {
                return false;
            };
            steps = std::slice::from_ref(e);
            statements = rest;
        }
        let [step] = steps else { return false };
        let (cursor, up) = match &step.kind {
            E::Update(op, x, _) => (x, *op == Op::Inc),
            E::Assign(op, x, k)
                if matches!(op, Op::AddAssign | Op::SubAssign)
                    && matches!(k.kind,E::Num(n) if n>=1.0 && n.is_finite()) =>
            {
                (x, *op == Op::AddAssign)
            }
            _ => return false,
        };
        let Some(cursor) = id(cursor) else {
            return false;
        };
        let Some(start) = self.lookup(cursor) else {
            return false;
        };
        if !(if up { start.bound.lo } else { start.bound.hi }) {
            return false;
        }
        if let Some(init) = init {
            if !matches!(init.kind, S::Declare { .. }) || !init.names.iter().any(|s| s == cursor) {
                return false;
            }
        }
        let mut stack = Vec::new();
        stack.extend(statements.iter().map(walk::Item::S));
        let mut writes = BTreeSet::new();
        writes.insert(cursor);
        if !walk::walk(stack, |item| match item {
            walk::Item::E(Expr {
                kind: E::Update(_, x, _) | E::Assign(_, x, _),
                ..
            }) => {
                let mut target = x.as_ref();
                while let E::Get(x, _, _) | E::Group(x) = &target.kind {
                    target = x;
                }
                if let Some(name) = id(target) {
                    writes.insert(name);
                    return name != cursor;
                }
                true
            }
            walk::Item::E(_) => {
                if let Some(name) = growing_collection(item) {
                    writes.insert(name);
                }
                true
            }
            walk::Item::S(s) if kind != LoopKind::For && matches!(s.kind, S::Continue) => false,
            _ => true,
        }) {
            return false;
        }
        let mut tests = vec![cond];
        while let Some(test) = tests.pop() {
            match &test.kind {
                E::Group(t) => tests.push(t),
                E::Binary(Op::And, x, y) => {
                    tests.push(x);
                    tests.push(y);
                }
                E::Binary(op, x, y) => {
                    let end = if id(x) == Some(cursor)
                        && matches!((up, op), (true, Op::Lt | Op::Le) | (false, Op::Gt | Op::Ge))
                    {
                        y
                    } else if id(y) == Some(cursor)
                        && matches!((up, op), (false, Op::Lt | Op::Le) | (true, Op::Gt | Op::Ge))
                    {
                        x
                    } else {
                        continue;
                    };
                    let bound = self
                        .bounds
                        .get(&(self.file, end.at))
                        .copied()
                        .unwrap_or(Bound::OPEN);
                    if (if up { bound.hi } else { bound.lo })
                        && walk::walk(vec![walk::Item::E(end)], |i| match i {
                            walk::Item::E(e) => {
                                !changed.contains(&e.at)
                                    && !id(e).is_some_and(|name| writes.contains(name))
                            }
                            _ => true,
                        })
                    {
                        return true;
                    }
                }
                _ => (),
            }
        }
        false
    }
}

/// Recognize a structural recursion with a fixed base and a decreasing
/// integer argument. Other dynamic recursive calls require an explicit
/// finite construction-time depth.
pub(super) fn decreasing(fun: Function<'_>, args: &[Expr], values: &[Fact<'_>]) -> bool {
    let FunctionBody::Block(body) = fun.body else {
        return false;
    };
    let Some(first) = body.code.first() else {
        return false;
    };
    let S::If(test, yes, _) = &first.kind else {
        return false;
    };
    let E::Binary(Op::Le | Op::Lt, n, k) = &test.kind else {
        return false;
    };
    let Some(name) = id(n) else { return false };
    if !matches!(k.kind,E::Num(x) if x.is_finite())
        || !matches!(yes.code.first().map(|s| &s.kind), Some(S::Return(_)))
    {
        return false;
    }
    let mut stack = vec![];
    walk::block(&mut stack, yes);
    if !walk::walk(stack, |i| {
        !matches!(
            i,
            walk::Item::E(Expr {
                kind: E::Call(..),
                ..
            })
        )
    }) {
        return false;
    }
    fun.params
        .iter()
        .zip(args)
        .zip(values)
        .any(|((p, arg), value)| {
            let E::Binary(Op::Sub, x, by) = &arg.kind else {
                return false;
            };
            id(p) == Some(name)
                && value.bound.hi
                && id(x) == Some(name)
                && matches!(by.kind,E::Num(n) if n>=1.0 && n.is_finite())
        })
}
