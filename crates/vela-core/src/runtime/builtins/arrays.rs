use super::*;
use std::cmp::Ordering;
use std::collections::HashSet;

impl Execution {
    pub(super) fn length_value(&mut self, v: &Value, at: usize) -> Result<usize> {
        Ok((self.numeric(v, at)? as usize).min(9_007_199_254_740_991u64 as usize))
    }
    pub(super) fn bound(
        &mut self,
        n: usize,
        v: &Value,
        default: usize,
        at: usize,
    ) -> Result<usize> {
        if matches!(v, Undefined) {
            return Ok(default);
        }
        let pos = self.numeric(v, at)? as isize;
        Ok(if pos < 0 {
            n.saturating_sub(pos.unsigned_abs())
        } else {
            (pos as usize).min(n)
        })
    }

    pub(super) fn array_from(&mut self, src: &Value, mapper: &Value, at: usize) -> Result<Value> {
        let map = !matches!(mapper, Undefined);
        if map {
            self.callback(mapper, at)?;
        }
        let mut out = Vec::new();
        let mut iter = None;
        let mut n = 0;
        match src {
            Str(_) | Units(_) | Array(_) | Typed(_) | Collection(_) | Cursor(_) => {
                iter = Some(self.iterable(src, at)?)
            }
            Null | Undefined => {
                return Err(type_error(at, "Array.from cannot read null or undefined"))
            }
            Bytes(_) => return Err(type_error(at, "Array.from cannot read Bytes")),
            Object(_) => {
                n = self.length_value(&src.field("length"), at)?;
                self.budget.capacity(n, at, 0)?;
            }
            _ => {}
        }
        for i in 0usize.. {
            let item = if let Some(it) = &mut iter {
                let Some(value) = it.next(self, at)? else {
                    break;
                };
                value
            } else if i < n {
                src.field(&i.to_string())
            } else {
                break;
            };
            self.budget.capacity(i + 1, at, 1)?;
            out.push(if map {
                self.call(mapper.clone(), vec![item, Num(i as f64)], at)?
            } else {
                item
            });
        }
        Ok(Value::array(out))
    }

    fn append_one(&mut self, out: &mut Vec<Value>, v: &Value, at: usize) -> Result<()> {
        if let Array(a) = v {
            let a = a.borrow();
            self.budget.capacity(out.len() + a.len(), at, a.len())?;
            out.extend(a.iter().cloned());
        } else {
            self.budget.capacity(out.len() + 1, at, 1)?;
            out.push(v.clone());
        }
        Ok(())
    }

    fn flatten(&mut self, src: &Value, d: &Value, at: usize) -> Result<Value> {
        let depth = if matches!(d, Undefined) {
            1
        } else {
            self.numeric(d, at)? as usize
        };
        let Array(a) = src else { unreachable!() };
        let mut stack = vec![(Rc::clone(a), 0usize)];
        // Shared children are legal. Only the current ancestry can form a
        // cycle, and a finite depth may intentionally flatten a cycle.
        let cap = (self.budget.limits.steps - self.budget.steps)
            .min((self.budget.limits.allocation - self.budget.allocated) / 160);
        let mut active = (depth > cap).then(|| HashSet::from([Rc::as_ptr(a)]));
        let mut out = Vec::new();
        while let Some((array, i)) = stack.last_mut() {
            let item = array.borrow().get(*i).cloned();
            *i += 1;
            let Some(item) = item else {
                if let Some(seen) = &mut active {
                    seen.remove(&Rc::as_ptr(array));
                }
                stack.pop();
                continue;
            };
            if stack.len() <= depth {
                if let Array(inner) = item {
                    self.budget.charge(at, 1, 160)?;
                    if active
                        .as_mut()
                        .is_some_and(|seen| !seen.insert(Rc::as_ptr(&inner)))
                    {
                        return Err(Error::new(
                            at,
                            "E_BUDGET",
                            "Expanding a cyclic array exceeds the execution budget",
                        ));
                    }
                    stack.push((inner, 0));
                    continue;
                }
            }
            self.budget.capacity(out.len() + 1, at, 1)?;
            out.push(item);
        }
        Ok(Value::array(out))
    }

    pub(super) fn array_method(
        &mut self,
        name: &str,
        receiver: &Value,
        args: &[Value],
        at: usize,
    ) -> Result<Value> {
        let Array(a) = receiver else { unreachable!() };
        if ARRAY_MUTATORS.contains(&name) {
            self.require_mutable(receiver, at)?;
        }
        let first = argument(args, 0);
        let second = argument(args, 1);
        let n = a.borrow().len();
        if matches!(name, "push" | "unshift" | "fill" | "splice")
            && args.iter().any(Value::may_retain)
        {
            self.globals.record_container(receiver);
        }
        if ITER.contains(&name) {
            self.budget.charge(at, 1, 128)?;
            return Ok(Cursor::create(receiver, name));
        }
        Ok(match name {
            "at" => {
                let i = self.numeric(first, at)? as isize;
                let pos = if i < 0 {
                    n.checked_sub(i.unsigned_abs())
                } else {
                    Some(i as usize)
                };
                pos.and_then(|i| a.borrow().get(i).cloned())
                    .unwrap_or_default()
            }
            "includes" => {
                if n == 0 {
                    return Ok(Bool(false));
                }
                let start = self.bound(n, second, 0, at)?;
                for item in &a.borrow()[start..] {
                    self.budget.charge(at, 1 + item.string_len() / 64, 0)?;
                    if item.same_value_zero(first) {
                        return Ok(Bool(true));
                    }
                }
                Bool(false)
            }
            "concat" => {
                let mut out = Vec::new();
                self.append_one(&mut out, receiver, at)?;
                for item in args {
                    self.append_one(&mut out, item, at)?;
                }
                Value::array(out)
            }
            "flat" => return self.flatten(receiver, first, at),
            "toReversed" | "toSorted" => {
                self.budget.capacity(n, at, n)?;
                let mut out = a.borrow().clone();
                if name == "toReversed" {
                    out.reverse();
                    Value::array(out)
                } else {
                    return self.sort_array(&Value::array(out), first, at);
                }
            }
            "reverse" => {
                self.budget.charge(at, n, 0)?;
                a.borrow_mut().reverse();
                receiver.clone()
            }
            "push" | "unshift" => {
                self.budget.capacity(n + args.len(), at, args.len())?;
                if name == "unshift" && !args.is_empty() {
                    self.budget.charge(at, n, 0)?;
                    a.borrow_mut().splice(0..0, args.iter().cloned());
                } else {
                    a.borrow_mut().extend_from_slice(args);
                }
                Num((n + args.len()) as f64)
            }
            "pop" | "shift" => {
                if name == "shift" {
                    self.budget.charge(at, n, 0)?;
                    if n == 0 {
                        Undefined
                    } else {
                        a.borrow_mut().remove(0)
                    }
                } else {
                    a.borrow_mut().pop().unwrap_or_default()
                }
            }
            "fill" => {
                let start = self.bound(n, second, 0, at)?;
                let end = self.bound(n, argument(args, 2), n, at)?.max(start);
                self.budget.charge(at, end - start, 0)?;
                a.borrow_mut()[start..end].fill(first.clone());
                receiver.clone()
            }
            "splice" => {
                let start = self.bound(n, first, 0, at)?;
                let count = match args.len() {
                    0 => 0,
                    1 => n - start,
                    _ => self.length_value(second, at)?.min(n - start),
                };
                let added = args.len().saturating_sub(2);
                self.budget.capacity(n - count + added, at, added)?;
                self.budget.capacity(count, at, count)?;
                if added != count {
                    self.budget.charge(at, n - start - count, 0)?;
                }
                Value::array(
                    a.borrow_mut()
                        .splice(start..start + count, args.iter().skip(2).cloned())
                        .collect(),
                )
            }
            "join" => {
                let sep = match first {
                    Undefined => vec![44],
                    Str(_) | Units(_) => first.units(),
                    _ => self.text(first, at)?.encode_utf16().collect(),
                };
                return self.join_array(receiver, &sep, at);
            }
            "slice" => {
                let start = self.bound(n, first, 0, at)?;
                let end = self.bound(n, second, n, at)?.max(start);
                self.budget.capacity(end - start, at, end - start)?;
                Value::array(a.borrow()[start..end].to_vec())
            }
            "sort" => return self.sort_array(receiver, first, at),
            _ => return self.array_callback(name, receiver, first, args.get(1).cloned(), at),
        })
    }

    fn array_callback(
        &mut self,
        name: &str,
        receiver: &Value,
        f: &Value,
        mut acc: Option<Value>,
        at: usize,
    ) -> Result<Value> {
        let Array(a) = receiver else { unreachable!() };
        self.callback(f, at)?;
        let n = a.borrow().len();
        if name == "map" {
            self.budget.capacity(n, at, n)?;
        }
        let mut out = Vec::new();
        // Read each element at invocation time. Mutating the receiver from
        // a callback is valid and must not invalidate the iteration.
        for i in 0..n {
            let item = match a.borrow().get(i).cloned() {
                Some(v) => v,
                None if matches!(name, "find" | "findIndex") => Undefined,
                None if name == "map" => {
                    return Err(Error::new(
                        at,
                        "E_UNSUPPORTED",
                        "map cannot produce holes in the result",
                    ))
                }
                None => break,
            };
            let index = Num(i as f64);
            if name == "reduce" {
                acc = Some(if let Some(prev) = acc {
                    self.call(f.clone(), vec![prev, item, index, receiver.clone()], at)?
                } else {
                    item
                });
                continue;
            }
            let result = self.call(f.clone(), vec![item.clone(), index, receiver.clone()], at)?;
            match name {
                "map" => out.push(result),
                "flatMap" => self.append_one(&mut out, &result, at)?,
                "filter" if result.truth() => {
                    self.budget.capacity(out.len() + 1, at, 1)?;
                    out.push(item);
                }
                "every" if !result.truth() => return Ok(Bool(false)),
                "some" if result.truth() => return Ok(Bool(true)),
                "find" if result.truth() => return Ok(item),
                "findIndex" if result.truth() => return Ok(Num(i as f64)),
                _ => {}
            }
        }
        Ok(match name {
            "reduce" => acc.ok_or_else(|| {
                type_error(at, "reduce on an empty array requires an initial value")
            })?,
            "every" => Bool(true),
            "some" => Bool(false),
            "findIndex" => Num(-1.),
            "forEach" | "find" => Undefined,
            _ => Value::array(out),
        })
    }

    fn sort_array(&mut self, receiver: &Value, callback: &Value, at: usize) -> Result<Value> {
        let Array(a) = receiver else { unreachable!() };
        let custom = !matches!(callback, Undefined);
        if custom {
            self.callback(callback, at)?;
        }
        let n = a.borrow().len();
        self.budget.charge(at, n, n * 64)?;
        let mut items: Vec<_> = a
            .borrow()
            .iter()
            .filter(|v| !matches!(v, Undefined))
            .cloned()
            .collect();
        let mut less = |x: &Value, y: &Value| -> Result<bool> {
            if custom {
                let v = self.call(callback.clone(), vec![x.clone(), y.clone()], at)?;
                Ok(self.numeric(&v, at)? < 0.)
            } else {
                let x = self.primitive(x, at)?;
                let y = self.primitive(y, at)?;
                let x = if matches!(x, Units(_)) {
                    x.units()
                } else {
                    self.text(&x, at)?.encode_utf16().collect()
                };
                let y = if matches!(y, Units(_)) {
                    y.units()
                } else {
                    self.text(&y, at)?.encode_utf16().collect()
                };
                self.budget.charge(at, 1 + (x.len() + y.len()) / 64, 0)?;
                Ok(x.cmp(&y) == Ordering::Less)
            }
        };
        // A JS comparator can throw or be non-transitive. A stable merge
        // stops at the first exception and makes no total-order assumption.
        let mut temp = Vec::with_capacity(items.len());
        let mut width = 1;
        while width < items.len() {
            temp.clear();
            for chunk in items.chunks(width * 2) {
                let (mut l, mut r) = chunk.split_at(width.min(chunk.len()));
                while !l.is_empty() && !r.is_empty() {
                    let side = if less(&r[0], &l[0])? { &mut r } else { &mut l };
                    temp.push(side[0].clone());
                    *side = &side[1..];
                }
                temp.extend_from_slice(l);
                temp.extend_from_slice(r);
            }
            std::mem::swap(&mut items, &mut temp);
            width *= 2;
        }
        items.resize(n, Undefined);
        let mut target = a.borrow_mut();
        let end = target.len().min(n);
        target.splice(..end, items);
        Ok(receiver.clone())
    }
}
