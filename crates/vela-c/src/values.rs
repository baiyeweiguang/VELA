use super::*;

struct Scope<'a, 'vm> {
    cx: &'a mut Context<'vm>,
    pins: &'a Pins,
    local: HashMap<Id, V>,
    error: Option<Error>,
    bytes: Vec<Vec<u8>>,
    units: Vec<Vec<u16>>,
    elements: Vec<Vec<f64>>,
}
impl Scope<'_, '_> {
    fn get(&self, k: Id) -> Result<V> {
        self.local
            .get(&k)
            .cloned()
            .map_or_else(|| held(self.pins, k), Ok)
    }
    fn args(&self, p: *const Id, n: usize) -> Result<Vec<V>> {
        input(p, n)?.iter().map(|&k| self.get(k)).collect()
    }
    fn put(&mut self, v: V) -> Id {
        let k = id();
        self.local.insert(k, v);
        k
    }
}

// Scoped TLS erases lifetimes only during the synchronous call. The cell
// points to a stack slot that never moves until Restore runs, even on unwind.
// Nested callbacks replace it, so suspended scopes cannot be accessed.
type Active = (Id, *const c_void);
thread_local! {static ACTIVE:Cell<Active>=const{Cell::new((0,std::ptr::null()))};}
struct Restore(Active);
impl Drop for Restore {
    fn drop(&mut self) {
        ACTIVE.set(self.0)
    }
}

pub(super) fn invoke(
    cx: &mut Context<'_>,
    args: &[V],
    pins: &Pins,
    cb: Callback,
    data: *mut c_void,
) -> Result<V> {
    let mut s = Scope {
        cx,
        pins,
        local: HashMap::new(),
        error: None,
        bytes: vec![],
        units: vec![],
        elements: vec![],
    };
    let ids: Vec<_> = args.iter().map(|v| s.put(v.clone())).collect();
    let scope = RefCell::new(s);
    let k = id();
    let result = {
        let _restore = Restore(ACTIVE.replace((k, std::ptr::from_ref(&scope).cast())));
        cb(k, ids.as_ptr(), ids.len(), data)
    };
    let mut s = scope.into_inner();
    if let Some(err) = s.error.take() {
        return Err(err);
    }
    if result == 0 {
        return Err(s.cx.error("C callback returned no value"));
    }
    s.get(result)
}
fn with<T>(k: Id, f: impl FnOnce(&mut Scope<'_, '_>) -> Result<T>) -> Result<T> {
    let (current, ptr) = ACTIVE.get();
    if current != k || ptr.is_null() {
        return Err(stale());
    }
    // Only invoke installs a pointer and it restores TLS before scope drops.
    let cell = unsafe { &*ptr.cast::<RefCell<Scope>>() };
    let mut s = cell.try_borrow_mut().map_err(|_| stale())?;
    if let Some(err) = &s.error {
        return Err(err.clone());
    }
    let result = catch_unwind(AssertUnwindSafe(|| f(&mut s)))
        .unwrap_or_else(|_| Err(s.cx.error("Internal callback panic")));
    if let Err(e) = &result {
        s.error = Some(e.clone())
    }
    result
}

#[no_mangle]
extern "C" fn vela_fail(c: Id, reason: Str) -> Id {
    guard(|| with(c, |s| Err(s.cx.error(name(reason)?))))
}
#[no_mangle]
extern "C" fn vela_retain(c: Id, v: Id) -> Id {
    guard(|| with(c, |s| Ok(keep(s.pins, s.cx.retain(&s.get(v)?)?))))
}
#[no_mangle]
extern "C" fn vela_kind(c: Id, v: Id) -> i32 {
    guard(|| {
        with(c, |s| {
            use Kind::*;
            Ok(match s.cx.kind(&s.get(v)?)? {
                Undefined => 1,
                Null => 2,
                Bool => 3,
                Number => 4,
                String => 5,
                Units => 6,
                Array => 7,
                Object => 8,
                Collection => 9,
                Cursor => 10,
                Function => 11,
                Native => 12,
                Fragment => 13,
                Identity => 14,
                Bytes => 15,
                Typed => 16,
                Matrix => 17,
                Path2D => 18,
                Curve => 19,
                Wave => 20,
            })
        })
    })
}
#[no_mangle]
extern "C" fn vela_same(c: Id, a: Id, b: Id) -> i32 {
    guard(|| with(c, |s| Ok(s.cx.same(&s.get(a)?, &s.get(b)?)? as i32)))
}
#[no_mangle]
extern "C" fn vela_undefined(c: Id) -> Id {
    guard(|| {
        with(c, |s| {
            let v = V::Undefined;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_null(c: Id) -> Id {
    guard(|| {
        with(c, |s| {
            let v = V::Null;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_bool(c: Id, b: i32) -> Id {
    guard(|| {
        with(c, |s| {
            let v = V::Bool(b != 0);
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_number(c: Id, n: f64) -> Id {
    guard(|| {
        with(c, |s| {
            let v = {
                if !n.is_finite() {
                    return Err(bad("Expected finite number"));
                }
                V::Number(n)
            };
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_string(c: Id, p: Str, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = V::String(text(p, n)?.to_owned());
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_as_number(c: Id, v: Id, p: *mut f64) -> i32 {
    guard(|| with(c, |s| out(p, number(&s.get(v)?)?)))
}
#[no_mangle]
extern "C" fn vela_as_bool(c: Id, v: Id, p: *mut i32) -> i32 {
    guard(|| with(c, |s| out(p, boolean(&s.get(v)?)?)))
}
#[no_mangle]
extern "C" fn vela_as_string(c: Id, v: Id) -> Span {
    guard(|| {
        with(c, |s| {
            let V::String(value) = s.get(v)? else {
                return Err(bad("Expected UTF-8 string"));
            };
            let span = Span::of(value.as_bytes());
            s.bytes.push(value.into_bytes());
            Ok(span)
        })
    })
}
#[no_mangle]
extern "C" fn vela_object(c: Id) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.object()?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_array(c: Id, p: *const Id, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.array(&s.args(p, n)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_get(c: Id, o: Id, key: Str) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.get(&s.get(o)?, name(key)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_set(c: Id, o: Id, key: Str, v: Id) -> i32 {
    guard(|| {
        with(c, |s| {
            s.cx.set(&s.get(o)?, name(key)?, &s.get(v)?)?;
            Ok(1)
        })
    })
}
#[no_mangle]
extern "C" fn vela_identity(c: Id, v: Id) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.identity(&s.get(v)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_inspect(c: Id, v: Id, opts: Id) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.inspect(&s.get(v)?, &s.get(opts)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_construct(c: Id, key: Str, p: *const Id, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.construct(name(key)?, &s.args(p, n)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_invoke(c: Id, v: Id, p: *const Id, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.call(&s.get(v)?, &s.args(p, n)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_method(c: Id, v: Id, key: Str, p: *const Id, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.method(&s.get(v)?, name(key)?, &s.args(p, n)?)?;
            Ok(s.put(v))
        })
    })
}

#[no_mangle]
extern "C" fn vela_typed(c: Id, k: c_char, p: *const u8, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.typed(k as u8 as char, input(p, n)?.to_vec())?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_bytes(c: Id, p: *const u8, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.bytes(input(p, n)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_buffer(c: Id, v: Id, start: usize, count: usize, k: *mut c_char) -> Span {
    guard(|| {
        with(c, |s| {
            let (kind, data) = s.cx.buffer(&s.get(v)?, start, count)?;
            out(k, kind as c_char)?;
            let span = Span::of(&data);
            s.bytes.push(data);
            Ok(span)
        })
    })
}
#[no_mangle]
extern "C" fn vela_utf16(c: Id, p: *const u16, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.utf16(input(p, n)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_units(c: Id, v: Id) -> Span {
    guard(|| {
        with(c, |s| {
            let units = s.cx.units(&s.get(v)?)?;
            let span = Span::of(&units);
            s.units.push(units);
            Ok(span)
        })
    })
}
#[no_mangle]
extern "C" fn vela_matrix(c: Id, p: *const f64, n: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v = s.cx.matrix(input(p, n)?)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_elements(c: Id, v: Id) -> Span {
    guard(|| {
        with(c, |s| {
            let elements = s.cx.elements(&s.get(v)?)?;
            let span = Span::of(&elements);
            s.elements.push(elements);
            Ok(span)
        })
    })
}

#[no_mangle]
extern "C" fn vela_view(c: Id, storage: Id, k: c_char, offset: usize, count: usize) -> Id {
    guard(|| {
        with(c, |s| {
            let v =
                s.cx.typed_view(&s.get(storage)?, k as u8 as char, offset, count)?;
            Ok(s.put(v))
        })
    })
}
#[no_mangle]
extern "C" fn vela_view_info(
    c: Id,
    v: Id,
    kind: *mut c_char,
    offset: *mut usize,
    count: *mut usize,
) -> i32 {
    guard(|| {
        with(c, |s| {
            let (k, o, n) = s.cx.view_info(&s.get(v)?)?;
            out(kind, k as c_char)?;
            out(offset, o)?;
            out(count, n)
        })
    })
}
#[no_mangle]
extern "C" fn vela_same_storage(c: Id, a: Id, b: Id) -> i32 {
    guard(|| with(c, |s| Ok(s.cx.same_storage(&s.get(a)?, &s.get(b)?)? as i32)))
}
