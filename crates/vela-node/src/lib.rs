//! Synchronous Node-API adapter. VM closures capture integer indexes only.
//! Both the JS router and the innermost VM borrow expire on stack unwind.
use napi::{
    bindgen_prelude::External, Env, Error, JsFunction, JsUnknown as Js, NapiRaw, Result, ValueType,
};
use napi_derive::napi;
use scoped_tls_hkt::scoped_thread_local;
use std::cell::RefCell;
use vela_core::{
    callback::Context,
    program::{ExternRegistry, InstanceValue as V, ProgramInstance},
    scene, Execution, Options, Output,
};

scoped_thread_local!(static HOST: (Env, JsFunction));
scoped_thread_local!(static FRAME: for<'a> &'a dyn Fn(String, String, Vec<Js>) -> Result<Js>);

fn diagnostic(e: vela_core::Error) -> Error {
    Error::from_reason(serde_json::to_string(&e).unwrap_or_else(|_| e.to_string()))
}
fn host(e: Error) -> vela_core::Error {
    serde_json::from_str(&e.reason).unwrap_or_else(|_| vela_core::Error::new(0, "E_HOST", e.reason))
}

fn out(env: Env, v: V) -> Result<Js> {
    Ok(match v {
        V::Undefined => env.get_undefined()?.into_unknown(),
        V::Null => env.get_null()?.into_unknown(),
        V::Number(n) => env.create_double(n)?.into_unknown(),
        V::Bool(b) => env.get_boolean(b)?.into_unknown(),
        V::String(s) => env.create_string(&s)?.into_unknown(),
        V::Handle(_) => env.create_external(v, None)?.into_unknown(),
    })
}

fn input(env: Env, v: Js) -> Result<V> {
    Ok(match v.get_type()? {
        ValueType::Undefined => V::Undefined,
        ValueType::Null => V::Null,
        ValueType::Boolean => V::Bool(v.coerce_to_bool()?.get_value()?),
        ValueType::Number => V::Number(v.coerce_to_number()?.get_double()?),
        ValueType::String => V::String(v.coerce_to_string()?.into_utf8()?.into_owned()?),
        // Only the private SDK layer passes native externals. Check the N-API
        // tag above and the Rust payload type before cloning the generation key.
        ValueType::External => env.get_value_external::<V>(&unsafe { v.cast() })?.clone(),
        _ => return Err(Error::from_reason("Expected a Vela value")),
    })
}

#[napi]
pub fn op(action: String, key: String, args: Vec<Js>) -> Result<Js> {
    if !FRAME.is_set() {
        return Err(Error::from_reason("Expired callback scope"));
    }
    FRAME.with(|f| f(action, key, args))
}

fn operate(
    env: Env,
    cx: &mut Context<'_>,
    action: &str,
    key: &str,
    mut args: Vec<Js>,
) -> Result<Js> {
    if action == "bytes" {
        let data = args
            .pop()
            .ok_or_else(|| Error::from_reason("Missing buffer"))?;
        if !data.is_buffer()? {
            return Err(Error::from_reason("Expected Buffer"));
        }
        // A zero-length Node Buffer may have a null pointer. Borrow exactly
        // its live bytes until cx.bytes copies them, without reentering JS.
        let mut ptr = std::ptr::null_mut();
        let mut length = 0;
        let status = unsafe {
            napi::sys::napi_get_buffer_info(env.raw(), data.raw(), &mut ptr, &mut length)
        };
        if status != napi::sys::Status::napi_ok || (ptr.is_null() && length != 0) {
            return Err(Error::from_reason("Invalid Buffer"));
        }
        let bytes = if length == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), length) }
        };
        return out(env, cx.bytes(bytes).map_err(diagnostic)?);
    }
    if action == "utf16" {
        let units = args
            .pop()
            .ok_or_else(|| Error::from_reason("Missing string"))?
            .coerce_to_string()?
            .into_utf16()?;
        return out(
            env,
            cx.utf16(&units.as_slice()[..units.len() - 1])
                .map_err(diagnostic)?,
        );
    }
    let a = args
        .into_iter()
        .map(|v| input(env, v))
        .collect::<Result<Vec<_>>>()?;
    let invalid = || Error::from_reason("Invalid operation arguments");
    let first = || a.first().ok_or_else(invalid);
    let second = || a.get(1).ok_or_else(invalid);
    let v = match action {
        "array" => cx.array(&a),
        "object" => cx.object(),
        "get" => cx.get(first()?, key),
        "set" => cx.set(first()?, key, second()?).map(|_| V::Undefined),
        "retain" => cx.retain(first()?),
        "kind" => cx.kind(first()?).map(|k| V::String(format!("{k:?}"))),
        "same" => cx.same(first()?, second()?).map(V::Bool),
        "identity" => cx.identity(first()?),
        "inspect" => cx.inspect(first()?, second()?),
        "call" => cx.call(first()?, &a[1..]),
        "method" => cx.method(first()?, key, &a[1..]),
        "construct" => cx.construct(key, &a),
        "matrix" => cx.matrix(
            &a.iter()
                .map(|v| {
                    if let V::Number(n) = v {
                        Ok(*n)
                    } else {
                        Err(invalid())
                    }
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        "elements" => {
            return Ok(env.create_array_with_length(0).and_then(|mut list| {
                for (i, x) in cx
                    .elements(first()?)
                    .map_err(diagnostic)?
                    .iter()
                    .enumerate()
                {
                    list.set_element(i as u32, env.create_double(*x)?)?;
                }
                Ok(list.into_unknown())
            })?)
        }
        "units" => {
            return Ok(env
                .create_string_utf16(&cx.units(first()?).map_err(diagnostic)?)?
                .into_unknown())
        }
        "storage" => cx.same_storage(first()?, second()?).map(V::Bool),
        "buffer" => {
            let (kind, offset, count) = cx.view_info(first()?).map_err(diagnostic)?;
            let (_, data) = cx.buffer(first()?, 0, count).map_err(diagnostic)?;
            let mut buf = env.create_buffer_with_data(data)?.into_raw();
            buf.set_named_property("kind", kind.to_string())?;
            buf.set_named_property("offsetBytes", offset as f64)?;
            return Ok(buf.into_unknown());
        }
        "typed" => {
            let [storage, V::Number(offset), V::Number(count)] = a.as_slice() else {
                return Err(invalid());
            };
            cx.typed_view(
                storage,
                key.chars().next().ok_or_else(invalid)?,
                *offset as usize,
                *count as usize,
            )
        }
        _ => return Err(invalid()),
    };
    out(env, v.map_err(diagnostic)?)
}

fn scoped<T>(env: Env, cx: &mut Context<'_>, run: impl FnOnce() -> Result<T>) -> Result<T> {
    let borrowed = RefCell::new(cx);
    FRAME.set(
        &|action, key, a| {
            let mut cx = borrowed
                .try_borrow_mut()
                .map_err(|_| Error::from_reason("Callback already borrowed"))?;
            operate(env, &mut cx, &action, &key, a)
        },
        run,
    )
}

fn dispatch(index: usize, cx: &mut Context<'_>, args: &[V]) -> vela_core::Result<V> {
    HOST.with(|(env, router)| {
        env.run_in_scope(|| {
            scoped(*env, cx, || {
                let mut actual = vec![env.create_uint32(index as u32)?.into_unknown()];
                for arg in args {
                    actual.push(out(*env, arg.clone())?)
                }
                let reply = router.call(None, &actual)?.coerce_to_object()?;
                if let Some(reason) = reply.get_named_property::<Option<String>>("failure")? {
                    return Err(Error::from_reason(reason));
                }
                input(*env, reply.get_named_property("value")?)
            })
        })
    })
    .map_err(host)
}

#[napi(object)]
pub struct Binding {
    pub module: String,
    pub name: String,
    pub arity: u32,
    pub writable: Vec<String>,
}
#[napi(object)]
pub struct Settings {
    pub filename: String,
    pub root: Option<String>,
    pub depth: Option<u32>,
    pub steps: Option<u32>,
    pub start: Option<f64>,
    pub duration: Option<f64>,
    pub argv: Vec<String>,
}
type Instance = RefCell<Option<ProgramInstance>>;
#[napi]
pub fn execute(
    env: Env,
    action: String,
    text: String,
    settings: Settings,
    bindings: Vec<Binding>,
    router: JsFunction,
) -> Result<Js> {
    let mut opts = Options {
        filename: settings.filename,
        module_root: settings.root.map(Into::into),
        ..Default::default()
    };
    if let Some(depth) = settings.depth {
        opts.limits.depth = depth as usize;
    }
    if let Some(steps) = settings.steps {
        opts.limits.steps = steps as usize;
    }
    let mut r = ExternRegistry::default();
    for (index, b) in bindings.into_iter().enumerate() {
        r.register_in(
            &b.module,
            &b.name,
            b.arity as usize,
            &b.writable.iter().map(String::as_str).collect::<Vec<_>>(),
            move |cx, a| dispatch(index, cx, a),
        )
        .map_err(diagnostic)?;
    }
    let mut vm = Execution::new(opts.clone());
    let p = if text.starts_with("VELA/") {
        vm.load_program(&text)
    } else {
        vm.prepare(&text)
    }
    .map_err(diagnostic)?;
    vm.set_externs(&r);
    HOST.set(&(env, router), || {
        let bytes = match action.as_str() {
            "build" => vm.run_program(Output::PROGRAM, &p).map_err(diagnostic)?,
            "run" => {
                let (status, stdout) = vm.run_script(&p, settings.argv).map_err(diagnostic)?;
                let mut result = env.create_object()?;
                result.set_named_property("status", status as u32)?;
                result.set_named_property("stdout", String::from_utf8_lossy(&stdout).as_ref())?;
                return Ok(result.into_unknown());
            }
            "open" => {
                let instance =
                    ProgramInstance::with_externs(&p, opts, usize::MAX, &r).map_err(diagnostic)?;
                let cell: Instance = RefCell::new(Some(instance));
                return Ok(env.create_external(cell, None)?.into_unknown());
            }
            "scene" => {
                let scene = vm
                    .run_program(Output::scene(scene::Time(0, 1)), &p)
                    .map_err(diagnostic)?;
                return Ok(env.create_external(scene, None)?.into_unknown());
            }
            "audio" => {
                vm.audio_window(settings.start.unwrap_or_default(), settings.duration, None)
                    .map_err(diagnostic)?;
                vm.run_program(Output::AUDIO, &p).map_err(diagnostic)?;
                // Use the mixed stereo window, including all committed events.
                std::mem::take(&mut vm.audio.pcm)
            }
            "svg" => vm.run_program(Output::EXPORT, &p).map_err(diagnostic)?,
            _ => return Err(Error::from_reason("Unknown output")),
        };
        Ok(env.create_buffer_with_data(bytes)?.into_unknown())
    })
}

#[napi]
pub fn frame(env: Env, scene: External<scene::SceneProgram>, time: f64) -> Result<Js> {
    let frame = scene
        .frame(
            scene::seconds(time).map_err(diagnostic)?,
            None,
            None,
            &mut Default::default(),
        )
        .map_err(|e| Error::from_reason(e.message))?
        .1;
    Ok(env
        .create_buffer_with_data(frame.pixels.to_vec())?
        .into_unknown())
}

#[napi]
pub fn instance(
    env: Env,
    cell: External<Instance>,
    action: String,
    name: String,
    args: Vec<Js>,
    time: f64,
    router: JsFunction,
    job: JsFunction,
) -> Result<Js> {
    let mut guard = cell
        .try_borrow_mut()
        .map_err(|_| Error::from_reason("Use the active callback for reentry"))?;
    if action == "close" {
        guard.take();
        return out(env, V::Undefined);
    }
    let i = guard
        .as_mut()
        .ok_or_else(|| Error::from_reason("Closed instance"))?;
    HOST.set(&(env, router), || {
        let a = args
            .into_iter()
            .map(|v| input(env, v))
            .collect::<Result<Vec<_>>>()?;
        let v = match action.as_str() {
            "scope" => i.with_values(time, |cx| {
                scoped(env, cx, || {
                    job.call_without_args(None)?;
                    Ok(V::Undefined)
                })
                .map_err(host)
            }),
            "call" => i.call(&name, &a, time),
            "handle" => match a.first() {
                Some(V::Handle(h)) => i.call_handle(h, &a[1..], time),
                _ => return Err(Error::from_reason("Expected a closure")),
            },
            "reset" => i.reset().map(|_| V::Undefined),
            _ => return Err(Error::from_reason("Unknown instance operation")),
        };
        out(env, v.map_err(diagnostic)?)
    })
}
