//! A file-level numeric recurrence is one multi-output expression. Each
//! assigned name is rebound to its final SSA slot before lowering later code.
use super::*;
use crate::runtime::numeric::Fold;

impl<'s> Builder<'s> {
    pub(super) fn recurrence(&mut self, stmt: &'s Stmt, trace: Option<&mut Block>) -> Option<()> {
        let loop_ = stmt.counted()?;
        if loop_.stride != 1. {
            return None;
        }
        let index = binding(loop_.target)?;
        let body = loop_.body;
        let lo = self.bound(loop_.start, index, 0)?;
        let hi = self.bound(loop_.end, index, 0)?;
        let mut args = vec![lo, hi];
        let at = stmt.byte;
        self.work += 16;
        if self.work > MAX_WORK {
            return None;
        }
        let mut outputs = vec![];
        let mut inputs = vec![];
        // Do not hoist a local binding across an emission or a side effect.
        let cut = body
            .code
            .iter()
            .take_while(|s| matches!(s.kind, S::Expr(_)))
            .count();
        let state = if trace.is_some() {
            if loop_.inclusive
                || cut == 0
                || cut == body.code.len()
                || !body.code[cut..]
                    .iter()
                    .all(|s| matches!(s.kind, S::Element(..)))
            {
                return None;
            }
            &body.code[..cut]
        } else {
            &body.code[..]
        };
        let mut fold = Fold::lower(
            self,
            state,
            index,
            loop_.inclusive,
            |k| {
                inputs.push(k.to_owned());
                Some(())
            },
            |k| {
                let key = *self.mutable.get(k)?;
                outputs.push(key);
                Some(())
            },
        )?;
        for k in inputs {
            if self.file_scope && self.svg_locals.contains(k.as_str()) {
                return None;
            }
            let r = if k == "time" {
                self.push(at, Op::Input(0), &[], Type::Scalar)?
            } else {
                *self.namespaces[0].globals.get(k.as_str())?
            };
            args.push(self.check(r, Type::Scalar)?);
        }
        if let E::Id(key) = &loop_.end.kind {
            if outputs.contains(&key.as_str()) {
                return None;
            }
        }
        self.work += args.len() * outputs.len();
        if self.work > MAX_WORK {
            return None;
        }
        let id = self.folds.len();
        fold.scan = trace.is_some();
        let digest = fold.digest();
        self.folds.push(fold);
        let first = self.code.len();
        for (i, &key) in outputs.iter().enumerate() {
            let out = self.push(at, Op::Fold(id, i), &args, Type::Scalar)?;
            let data = Arc::get_mut(&mut self.code[out].data)?;
            let mut h = Sha256::new();
            h.update(data.code);
            h.update(digest);
            data.code = h.finalize().into();
            self.namespaces[0].globals.insert(key, out);
        }
        if let Some(entry) = trace {
            let cursor = self.push(at, Op::Input(INDEX as u8), &[], Type::Scalar)?;
            // Closures use their defining scope. While emitting, the shared
            // lexical bindings must denote this prefix, not the final fold.
            let locals = Scope::from([(index, cursor)]);
            for (i, &key) in outputs.iter().enumerate() {
                let reg = self.push(at, Op::Scan(id, i), &[first + i, cursor, lo], Type::Scalar)?;
                if key == index {
                    return None;
                }
                self.namespaces[0].globals.insert(key, reg);
            }
            self.scopes.push(locals);
            self.loops += 1;
            let mut draws = Block::new();
            for emit in &body.code[cut..] {
                self.statement(emit, 1, &mut draws)?;
            }
            self.loops -= 1;
            self.scopes.pop();
            for (i, key) in outputs.into_iter().enumerate() {
                self.namespaces[0].globals.insert(key, first + i);
            }
            entry.push((at, Item::Loop(INDEX, lo, hi, draws)));
        }
        Some(())
    }
}
