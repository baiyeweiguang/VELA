//! C ABI only. All VM access goes through the public Rust host API.
//! See include/vela.h for pointer, thread, and ownership contracts.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::{c_char, c_void, CStr, CString},
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};
use values::invoke;
use vela_core::{
    callback::{Context, Kind},
    program::{ExternRegistry, InstanceValue as V, ProgramInstance},
    scene::{SceneProgram, Stats, Time},
    Error, Execution, Options, Output, Program, Result, Source,
};
type Id = u64;
type Str = *const c_char;
type Callback = extern "C" fn(Id, *const Id, usize, *mut c_void) -> Id;
type Pins = Rc<RefCell<HashMap<Id, V>>>;

#[repr(C)]
#[derive(Default)]
struct Span {
    data: *const c_void,
    len: usize,
}
impl Span {
    fn of<T>(s: &[T]) -> Self {
        Self {
            data: s.as_ptr().cast(),
            len: std::mem::size_of_val(s),
        }
    }
}

fn id() -> Id {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    if n == 0 {
        std::process::abort()
    }
    n
}
thread_local! {
    static LAST:RefCell<CString>=RefCell::default();
    static ENGINES:RefCell<HashMap<Id,Box<Engine>>>=RefCell::default();
}
fn bad(s: &str) -> Error {
    Error::new(0, "E_INPUT", s)
}
fn stale() -> Error {
    Error::new(0, "E_HANDLE", "Expired, foreign or busy token")
}
fn failure(s: &str) {
    LAST.with(|v| v.replace(CString::new(s.replace('\0', "\\0")).unwrap()));
}
fn guard<T: Default>(f: impl FnOnce() -> Result<T>) -> T {
    catch_unwind(AssertUnwindSafe(|| match f() {
        Ok(v) => v,
        Err(e) => {
            failure(&format!("{}: {}", e.code, e.message));
            T::default()
        }
    }))
    .unwrap_or_else(|_| {
        let _ = catch_unwind(|| failure("E_HOST: internal panic"));
        T::default()
    })
}
// Every export runs inside the unwind boundary, including validators.
mod values;
#[no_mangle]
extern "C" fn vela_error() -> Str {
    guard(|| Ok(LAST.with(|s| s.borrow().as_ptr())))
}

// The C caller guarantees allocation provenance, initialization, alignment
// and lifetime. Reject NULL and unrepresentable lengths before making slices.
fn input<'a, T>(p: *const T, n: usize) -> Result<&'a [T]> {
    if n == 0 {
        return Ok(&[]);
    }
    if p.is_null() || !p.is_aligned() || n > isize::MAX as usize / size_of::<T>() {
        return Err(bad("Invalid input span"));
    }
    Ok(unsafe { std::slice::from_raw_parts(p, n) })
}
fn text<'a>(p: Str, n: usize) -> Result<&'a str> {
    std::str::from_utf8(input(p.cast(), n)?).map_err(|_| bad("Invalid UTF-8"))
}
fn name<'a>(p: Str) -> Result<&'a str> {
    if p.is_null() {
        return Err(bad("Missing name"));
    }
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .map_err(|_| bad("Invalid UTF-8"))
}
fn out<T>(p: *mut T, v: T) -> Result<i32> {
    if p.is_null() || !p.is_aligned() {
        return Err(bad("Invalid output pointer"));
    }
    unsafe { p.write(v) };
    Ok(1)
}
fn number(v: &V) -> Result<f64> {
    if let V::Number(n) = v {
        Ok(*n)
    } else {
        Err(bad("Expected number"))
    }
}
fn boolean(v: &V) -> Result<i32> {
    if let V::Bool(n) = v {
        Ok(*n as i32)
    } else {
        Err(bad("Expected bool"))
    }
}
fn string(v: &V) -> Result<Span> {
    if let V::String(s) = v {
        Ok(Span::of(s.as_bytes()))
    } else {
        Err(bad("Expected UTF-8 string"))
    }
}
fn held(pins: &Pins, k: Id) -> Result<V> {
    pins.borrow().get(&k).cloned().ok_or_else(stale)
}
fn keep(pins: &Pins, v: V) -> Id {
    let k = id();
    pins.borrow_mut().insert(k, v);
    k
}

#[derive(Default)]
struct Engine {
    options: Options,
    bindings: ExternRegistry,
    pins: Pins,
    program: Option<Program>,
    sources: Vec<Source>,
    instance: Option<ProgramInstance>,
    scene: Option<SceneProgram>,
    output: Vec<u8>,
}
impl Engine {
    fn instance(&mut self) -> Result<&mut ProgramInstance> {
        self.instance
            .as_mut()
            .ok_or_else(|| bad("Start an instance first"))
    }
    fn program(&self) -> Result<&Program> {
        self.program
            .as_ref()
            .ok_or_else(|| bad("Load a program first"))
    }
    fn retire(&mut self) {
        self.pins.borrow_mut().clear();
        self.instance = None;
        self.scene = None;
        self.output.clear();
    }
    fn load(&mut self, file: &str, data: &str, archive: bool) -> Result<i32> {
        self.retire();
        self.program = None;
        self.options.filename = file.into();
        self.options.module_root = if archive {
            None
        } else {
            Path::new(file)
                .canonicalize()
                .ok()
                .and_then(|p| p.parent().map(Path::to_owned))
        };
        let mut vm = Execution::new(self.options.clone());
        let result = if archive {
            vm.load_program(data)
        } else {
            vm.prepare(data)
        };
        self.sources = vm.sources.clone();
        self.program = Some(result?);
        Ok(1)
    }
    fn run(&mut self, f: impl FnOnce(&mut Execution, &Program) -> Result<Vec<u8>>) -> Result<i32> {
        self.retire();
        let mut vm = Execution::new(self.options.clone());
        vm.set_externs(&self.bindings);
        let result = f(&mut vm, self.program()?);
        self.pins.borrow_mut().clear();
        self.output = result?;
        Ok(1)
    }
    fn boundary(
        &mut self,
        run: impl FnOnce(&mut ProgramInstance, &Pins) -> Result<V>,
    ) -> Result<Id> {
        self.output.clear();
        let pins = self.pins.clone();
        let vm = self.instance()?;
        let result = run(vm, &pins)?;
        self.output = vm.take_stdout();
        Ok(keep(&pins, result))
    }
}
// Remove before execution. No TLS borrow across C calls. Same-engine
// recursion is rejected. A panicking engine is retired, never reused.
fn engine<T>(k: Id, f: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
    let mut e = ENGINES
        .with(|t| t.borrow_mut().remove(&k))
        .ok_or_else(stale)?;
    let result = f(&mut e).map_err(|mut err| {
        if err.file.is_some() || err.at != 0 || !err.stack.is_empty() {
            let mut vm = Execution::new(e.options.clone());
            vm.sources = e.sources.clone();
            err.message = vm.diagnostic(&err).to_string();
        }
        err
    });
    ENGINES.with(|t| t.borrow_mut().insert(k, e));
    result
}
#[no_mangle]
extern "C" fn vela_new() -> Id {
    guard(|| {
        let k = id();
        ENGINES.with(|t| t.borrow_mut().insert(k, Box::default()));
        Ok(k)
    })
}
#[no_mangle]
extern "C" fn vela_close(e: Id) -> i32 {
    guard(|| {
        ENGINES
            .with(|t| t.borrow_mut().remove(&e))
            .ok_or_else(stale)?;
        Ok(1)
    })
}
#[no_mangle]
extern "C" fn vela_register_f64_2(
    e: Id,
    key: Str,
    cb: Option<extern "C" fn(f64, f64) -> f64>,
) -> i32 {
    guard(|| {
        let cb = cb.ok_or_else(|| bad("Missing callback"))?;
        engine(e, |e| {
            e.bindings.register(name(key)?, 2, move |_, a| {
                Ok(V::Number(cb(number(&a[0])?, number(&a[1])?)))
            })?;
            Ok(1)
        })
    })
}
#[no_mangle]
extern "C" fn vela_register(
    e: Id,
    module: Str,
    key: Str,
    arity: usize,
    grants: *const Str,
    n: usize,
    cb: Option<Callback>,
    data: *mut c_void,
) -> i32 {
    guard(|| {
        let cb = cb.ok_or_else(|| bad("Missing callback"))?;
        let grants = input(grants, n)?
            .iter()
            .map(|&p| name(p))
            .collect::<Result<Vec<_>>>()?;
        engine(e, |e| {
            let pins = e.pins.clone();
            e.bindings.register_in(
                name(module)?,
                name(key)?,
                arity,
                &grants,
                move |cx, args| invoke(cx, args, &pins, cb, data),
            )?;
            Ok(1)
        })
    })
}
#[no_mangle]
extern "C" fn vela_limit(e: Id, key: Str, n: usize) -> i32 {
    guard(|| {
        engine(e, |e| {
            if e.program.is_some() || !e.options.limits.set(name(key)?, n) {
                return Err(bad("Set a known limit before loading"));
            }
            Ok(1)
        })
    })
}
#[no_mangle]
extern "C" fn vela_load(e: Id, path: Str) -> i32 {
    guard(|| {
        engine(e, |e| {
            let p = name(path)?;
            let s = std::fs::read_to_string(p).map_err(|x| bad(&format!("{p}: {x}")))?;
            e.load(p, &s, p.ends_with(".vprog"))
        })
    })
}
#[no_mangle]
extern "C" fn vela_source(e: Id, p: Str, n: usize) -> i32 {
    guard(|| engine(e, |e| e.load("<memory>", text(p, n)?, false)))
}
#[no_mangle]
extern "C" fn vela_output(e: Id) -> Span {
    guard(|| engine(e, |e| Ok(Span::of(&e.output))))
}
#[no_mangle]
extern "C" fn vela_script(e: Id, status: *mut u8) -> i32 {
    guard(|| {
        engine(e, |e| {
            if status.is_null() {
                return Err(bad("Missing exit code"));
            }
            e.run(|vm, p| {
                let (code, s) = vm.run_script(p, vec![])?;
                out(status, code)?;
                Ok(s)
            })
        })
    })
}
#[no_mangle]
extern "C" fn vela_svg(e: Id) -> i32 {
    guard(|| engine(e, |e| e.run(|vm, p| vm.run_program(Output::EXPORT, p))))
}
#[no_mangle]
extern "C" fn vela_audio(e: Id, start: f64, duration: f64, event: usize) -> i32 {
    guard(|| {
        engine(e, |e| {
            e.run(|vm, p| {
                vm.audio_window(start, Some(duration), None)?;
                vm.run_program(Output::AUDIO, p)?;
                let a = vm
                    .audio
                    .events
                    .get(event)
                    .ok_or_else(|| bad("Unknown audio event"))?;
                Ok(a.pcm.iter().flat_map(|x| x.to_ne_bytes()).collect())
            })
        })
    })
}
#[no_mangle]
extern "C" fn vela_scene(e: Id) -> i32 {
    guard(|| {
        engine(e, |e| {
            let mut s = None;
            e.run(|vm, p| {
                s = Some(vm.run_program(Output::scene(Time(0, 1)), p)?);
                Ok(vec![])
            })?;
            e.scene = s;
            Ok(1)
        })
    })
}
#[no_mangle]
extern "C" fn vela_frame(e: Id, n: i64, d: u64, size: *mut [u32; 2]) -> i32 {
    guard(|| {
        engine(e, |e| {
            e.output.clear();
            let scene = e.scene.as_ref().ok_or_else(|| bad("Bind a scene first"))?;
            let src = e.program()?.source();
            let (_, frame) = scene
                .frame(Time(n, d), None, None, &mut Stats::default())
                .map_err(|x| vela_core::program::source_error(src, x))?;
            e.output = frame.pixels.to_vec();
            out(size, frame.size)
        })
    })
}
#[no_mangle]
extern "C" fn vela_start(e: Id) -> i32 {
    guard(|| {
        engine(e, |e| {
            e.retire();
            let result = ProgramInstance::with_externs(
                e.program()?,
                e.options.clone(),
                e.options.limits.allocation,
                &e.bindings,
            );
            if result.is_err() {
                e.pins.borrow_mut().clear()
            }
            e.instance = Some(result?);
            Ok(1)
        })
    })
}
#[no_mangle]
extern "C" fn vela_reset(e: Id) -> i32 {
    guard(|| {
        engine(e, |e| {
            e.instance()?;
            let old = e.pins.take();
            if let Err(err) = e.instance()?.reset() {
                e.pins.replace(old);
                return Err(err);
            }
            e.output.clear();
            Ok(1)
        })
    })
}
fn arguments(pins: &Pins, argv: *const Id, n: usize) -> Result<Vec<V>> {
    input(argv, n)?.iter().map(|&k| held(pins, k)).collect()
}
#[no_mangle]
extern "C" fn vela_call(e: Id, key: Str, argv: *const Id, n: usize, t: f64) -> Id {
    guard(|| {
        engine(e, |e| {
            e.boundary(|vm, pins| vm.call(name(key)?, &arguments(pins, argv, n)?, t))
        })
    })
}
#[no_mangle]
extern "C" fn vela_apply(e: Id, k: Id, argv: *const Id, n: usize, t: f64) -> Id {
    guard(|| {
        engine(e, |e| {
            e.boundary(|vm, pins| {
                let V::Handle(h) = held(pins, k)? else {
                    return Err(bad("Expected function"));
                };
                vm.call_handle(&h, &arguments(pins, argv, n)?, t)
            })
        })
    })
}
#[no_mangle]
extern "C" fn vela_scope(e: Id, cb: Option<Callback>, data: *mut c_void, t: f64) -> Id {
    guard(|| {
        engine(e, |e| {
            e.boundary(|vm, pins| {
                let cb = cb.ok_or_else(|| bad("Missing callback"))?;
                vm.with_values(t, |cx| invoke(cx, &[], pins, cb, data))
            })
        })
    })
}
#[no_mangle]
extern "C" fn vela_release(e: Id, k: Id) -> i32 {
    guard(|| {
        engine(e, |e| {
            e.pins.borrow_mut().remove(&k).ok_or_else(stale)?;
            Ok(1)
        })
    })
}
#[no_mangle]
extern "C" fn vela_read_number(e: Id, k: Id, p: *mut f64) -> i32 {
    guard(|| engine(e, |e| out(p, number(&held(&e.pins, k)?)?)))
}
#[no_mangle]
extern "C" fn vela_read_bool(e: Id, k: Id, p: *mut i32) -> i32 {
    guard(|| engine(e, |e| out(p, boolean(&held(&e.pins, k)?)?)))
}
#[no_mangle]
extern "C" fn vela_read_string(e: Id, k: Id) -> Span {
    guard(|| engine(e, |e| string(e.pins.borrow().get(&k).ok_or_else(stale)?)))
}

#[no_mangle]
extern "C" fn vela_set_cancel(
    e: Id,
    cb: Option<extern "C" fn(*mut c_void) -> i32>,
    data: *mut c_void,
) -> i32 {
    guard(|| {
        engine(e, |e| {
            let hook =
                cb.map(|f| Box::new(move || Ok(f(data) != 0)) as Box<dyn FnMut() -> Result<bool>>);
            e.instance()?.set_cancel(hook);
            Ok(1)
        })
    })
}
