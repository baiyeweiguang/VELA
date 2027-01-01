//! JSON over VELA's actual values, including JS callbacks, property order,
//! isolated UTF-16 surrogates, limits and errors at the original call site.
use super::strings::Output;
use super::*;
use indexmap::IndexSet;
use std::collections::HashSet;

struct Reader<'a> {
    text: &'a str,
    pos: usize,
    at: usize,
}
impl Reader<'_> {
    fn error(&self) -> Error {
        let offset = self.text[..self.pos].chars().count();
        type_error(
            self.at,
            format!("Invalid JSON at character offset {offset}"),
        )
    }
    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }
    fn skip(&mut self) {
        self.pos = self.text.len()
            - self
                .rest()
                .trim_start_matches([' ', '\r', '\n', '\t'])
                .len();
    }
    fn take(&mut self, token: char) -> bool {
        self.skip();
        if self.rest().starts_with(token) {
            self.pos += token.len_utf8();
            true
        } else {
            false
        }
    }
    fn string(&mut self, vm: &mut Execution) -> Result<Value> {
        if !self.take('"') {
            return Err(self.error());
        }
        let mut chars = self.rest().chars();
        let mut out = Vec::new();
        loop {
            let c = chars.next().ok_or_else(|| self.error())?;
            match c {
                '"' => {
                    self.pos = self.text.len() - chars.as_str().len();
                    return vm.unit_string(out, self.at);
                }
                '\\' => {
                    let escape = chars.next().ok_or_else(|| self.error())?;
                    out.push(match escape {
                        '"' | '\\' | '/' => escape as u16,
                        'b' => 8,
                        'f' => 12,
                        'n' => 10,
                        'r' => 13,
                        't' => 9,
                        'u' => {
                            let mut num = 0u16;
                            for _ in 0..4 {
                                let digit = chars
                                    .next()
                                    .and_then(|c| c.to_digit(16))
                                    .ok_or_else(|| self.error())?;
                                num = (num << 4) | digit as u16;
                            }
                            num
                        }
                        _ => return Err(self.error()),
                    })
                }
                '\0'..='\x1f' => return Err(self.error()),
                _ => out.extend_from_slice(c.encode_utf16(&mut [0; 2])),
            }
            if out.len() > vm.budget.limits.string {
                return Err(vm.budget.exceeded(self.at, "string", out.len()));
            }
        }
    }
    fn read(&mut self, vm: &mut Execution, depth: usize) -> Result<Value> {
        let at = self.at;
        vm.budget.charge(at, 1, 0)?;
        self.skip();
        let first = self.rest().as_bytes().first().copied();
        match first {
            Some(b'"') => self.string(vm),
            Some(b'[' | b'{') => {
                if depth >= vm.budget.limits.depth {
                    return Err(vm.budget.exceeded(at, "depth", depth + 1));
                }
                vm.budget.charge(at, 1, 96)?;
                self.pos += 1;
                let obj = first == Some(b'{');
                let end = if obj { '}' } else { ']' };
                let mut map = IndexMap::new();
                let mut items = Vec::new();
                if !self.take(end) {
                    loop {
                        if obj {
                            let field = self.string(vm)?;
                            let key = vm.property_key(&field, at)?;
                            if !self.take(':') {
                                return Err(self.error());
                            }
                            vm.budget.capacity(
                                map.len() + usize::from(!map.contains_key(&key)),
                                at,
                                1,
                            )?;
                            let v = stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                                self.read(vm, depth + 1)
                            })?;
                            map.insert(key, v);
                        } else {
                            vm.budget.capacity(items.len() + 1, at, 1)?;
                            items.push(stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                                self.read(vm, depth + 1)
                            })?);
                        }
                        if self.take(end) {
                            break;
                        }
                        if !self.take(',') {
                            return Err(self.error());
                        }
                    }
                }
                if obj {
                    Ok(Value::object(map))
                } else {
                    Ok(Value::array(items))
                }
            }
            _ => {
                let token = self
                    .rest()
                    .split([' ', '\t', '\r', '\n', ',', ']', '}'])
                    .next()
                    .unwrap_or("");
                let result = match token {
                    "true" => Bool(true),
                    "false" => Bool(false),
                    "null" => Null,
                    _ => {
                        static DECIMAL: std::sync::LazyLock<regex::Regex> =
                            std::sync::LazyLock::new(|| {
                                regex::Regex::new(
                                    r"^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$",
                                )
                                .unwrap()
                            });
                        if !DECIMAL.is_match(token) {
                            return Err(self.error());
                        }
                        Num(token.parse().map_err(|_| self.error())?)
                    }
                };
                self.pos += token.len();
                Ok(result)
            }
        }
    }
}

fn revive(vm: &mut Execution, key: String, v: Value, f: &Value, at: usize) -> Result<Value> {
    match &v {
        Array(arr) => {
            let n = arr.borrow().len();
            for i in 0..n {
                let item = arr.borrow()[i].clone();
                let update = stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                    revive(vm, i.to_string(), item, f, at)
                })?;
                if matches!(update, Undefined) {
                    return Err(Error::new(
                        at,
                        "E_UNSUPPORTED",
                        "A JSON.parse callback cannot create array holes",
                    ));
                }
                arr.borrow_mut()[i] = update;
            }
        }
        Object(map) => {
            for (k, item) in vm.own_items(&v, at)? {
                let update = stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                    revive(vm, k.clone(), item, f, at)
                })?;
                if matches!(update, Undefined) {
                    map.borrow_mut().shift_remove(&k);
                } else {
                    map.borrow_mut().insert(k, update);
                }
            }
        }
        _ => {}
    }
    vm.call(f.clone(), vec![Str(key), v], at)
}

pub(super) fn parse(
    vm: &mut Execution,
    source: &Value,
    reviver: &Value,
    at: usize,
) -> Result<Value> {
    let text = vm.text(source, at)?;
    vm.budget.charge(at, 1 + text.chars().count() / 64, 0)?;
    let mut reader = Reader {
        text: &text,
        pos: 0,
        at,
    };
    let result = reader.read(vm, 0)?;
    reader.skip();
    if reader.pos != text.len() {
        return Err(reader.error());
    }
    if callable(reviver) {
        revive(vm, String::new(), result, reviver, at)
    } else {
        Ok(result)
    }
}

struct Writer<'a> {
    out: Output,
    gap: Vec<u16>,
    f: Option<&'a Value>,
    keys: Option<Vec<String>>,
    active: HashSet<usize>,
    at: usize,
}
impl Writer<'_> {
    fn push(&mut self, vm: &mut Execution, s: &str) -> Result<()> {
        self.out.append(vm, &s.encode_utf16().collect::<Vec<_>>())
    }
    fn quote(&mut self, vm: &mut Execution, text: Vec<u16>) -> Result<()> {
        self.push(vm, "\"")?;
        let mut chunk = String::new();
        for unit in char::decode_utf16(text) {
            match unit {
                Ok('"') => chunk.push_str("\\\""),
                Ok('\\') => chunk.push_str("\\\\"),
                Ok('\n') => chunk.push_str("\\n"),
                Ok('\r') => chunk.push_str("\\r"),
                Ok('\t') => chunk.push_str("\\t"),
                Ok('\x08') => chunk.push_str("\\b"),
                Ok('\x0c') => chunk.push_str("\\f"),
                Ok(c) if c < ' ' => chunk.push_str(&format!("\\u{:04x}", c as u32)),
                Ok(c) => chunk.push(c),
                Err(e) => chunk.push_str(&format!("\\u{:04x}", e.unpaired_surrogate())),
            }
            if chunk.len() >= 4096 {
                self.push(vm, &chunk)?;
                chunk.clear();
            }
        }
        if !chunk.is_empty() {
            self.push(vm, &chunk)?;
        }
        self.push(vm, "\"")
    }
    fn transform(&mut self, vm: &mut Execution, key: &str, mut v: Value) -> Result<Value> {
        vm.budget.charge(self.at, 1, 0)?;
        if let Object(_) = v {
            let to_json = v.field("toJSON");
            if callable(&to_json) {
                v = vm.call(to_json, vec![Str(key.into())], self.at)?;
            }
        }
        if let Some(f) = self.f {
            v = vm.call(f.clone(), vec![Str(key.into()), v], self.at)?;
        }
        Ok(match v {
            Native(ref name)
                if !matches!(name.as_str(), "Math" | "JSON" | vela_stdlib::binding::INPUT) =>
            {
                Undefined
            }
            Function(_) => Undefined,
            _ if v.library_name().is_some() => Undefined,
            _ => v,
        })
    }
    fn indent(&mut self, vm: &mut Execution, depth: usize) -> Result<()> {
        if self.gap.is_empty() {
            return Ok(());
        }
        self.push(vm, "\n")?;
        self.out.append(vm, &self.gap.repeat(depth))
    }
    fn encode(&mut self, vm: &mut Execution, value: &Value, depth: usize) -> Result<()> {
        match value {
            Str(_) | Units(_) => self.quote(vm, value.units()),
            Num(n) if n.is_finite() => self.push(vm, &decimal(*n)),
            Bool(b) => self.push(vm, if *b { "true" } else { "false" }),
            Num(_) | Undefined | Null => self.push(vm, "null"),
            Typed(_) | Bytes(_) => Err(type_error(
                self.at,
                "JSON.stringify cannot encode binary data",
            )),
            _ => {
                let identity = value.identity();
                if identity.is_some_and(|id| !self.active.insert(id)) {
                    return Err(type_error(
                        self.at,
                        "JSON.stringify encountered a circular reference",
                    ));
                }
                if depth >= vm.budget.limits.depth {
                    return Err(vm.budget.exceeded(self.at, "depth", depth + 1));
                }
                let array = matches!(value, Array(_));
                self.push(vm, if array { "[" } else { "{" })?;
                // Snapshot keys once but read each value after previous callbacks.
                let names = if matches!(value, Object(_)) {
                    if let Some(keys) = &self.keys {
                        keys.clone()
                    } else {
                        vm.own_items(value, self.at)?
                            .into_iter()
                            .map(|(k, _)| k)
                            .collect()
                    }
                } else {
                    Vec::new()
                };
                let count = match value {
                    Array(a) => a.borrow().len(),
                    _ => names.len(),
                };
                let mut first = true;
                for i in 0..count {
                    let (key, child) = match value {
                        Array(arr) => (
                            i.to_string(),
                            arr.borrow().get(i).cloned().unwrap_or_default(),
                        ),
                        _ => (names[i].clone(), value.field(&names[i])),
                    };
                    let child = self.transform(vm, &key, child)?;
                    if !array && matches!(child, Undefined) {
                        continue;
                    }
                    if !first {
                        self.push(vm, ",")?;
                    }
                    first = false;
                    self.indent(vm, depth + 1)?;
                    if !array {
                        self.quote(vm, key.encode_utf16().collect())?;
                        self.push(vm, if self.gap.is_empty() { ":" } else { ": " })?;
                    }
                    stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                        self.encode(vm, &child, depth + 1)
                    })?;
                }
                if !first {
                    self.indent(vm, depth)?;
                }
                if let Some(id) = identity {
                    self.active.remove(&id);
                }
                self.push(vm, if array { "]" } else { "}" })
            }
        }
    }
}

pub(super) fn stringify(
    vm: &mut Execution,
    value: &Value,
    replacer: &Value,
    space: &Value,
    at: usize,
) -> Result<Value> {
    let gap = match space {
        Num(n) => vec![32; (*n as usize).min(10)],
        Str(_) | Units(_) => vm.string_units(space, at)?.into_iter().take(10).collect(),
        _ => vec![],
    };
    let keys = if let Array(a) = replacer {
        let mut keys = IndexSet::new();
        let a = a.borrow();
        vm.budget.charge(at, a.len(), 64 * a.len())?;
        for v in a.iter() {
            if matches!(v, Num(_) | Str(_) | Units(_)) {
                keys.insert(vm.property_key(v, at)?);
            }
        }
        Some(keys.into_iter().collect())
    } else {
        None
    };
    let mut writer = Writer {
        out: Output::new(at),
        gap,
        keys,
        at,
        active: HashSet::new(),
        f: callable(replacer).then_some(replacer),
    };
    let root = writer.transform(vm, "", value.clone())?;
    if matches!(root, Undefined) {
        return Ok(Undefined);
    }
    writer.encode(vm, &root, 0)?;
    writer.out.finish(vm)
}
