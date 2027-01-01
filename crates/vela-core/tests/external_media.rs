#![cfg(feature = "scene")]
use std::{cell::Cell, rc::Rc};
use vela_core::{
    callback::Kind,
    program::{ExternRegistry, InstanceValue as V},
    scene::{Stats, Time},
    Execution, Output, Result,
};
fn machine(r: &ExternRegistry) -> Execution {
    let mut vm = Execution::new(Default::default());
    vm.set_externs(r);
    vm
}
#[test]
fn replay_observations_do_not_repeat_effects() -> Result<()> {
    let hits = Rc::new(Cell::new(0));
    let counter = hits.clone();
    let mut r = ExternRegistry::default();
    r.register("once", 1, move |_, a| {
        counter.set(counter.get() + 1);
        Ok(a[0].clone())
    })?;
    let src = r#"vela! 0.9;
 import {inspect} from "std:fragment";
 import {assert} from "std:error";
 extern function once(x);
 duration! 3s;
 const x=once(2);
 const item=fragment {circle! $(once(3)) 2 1;};
 svg! "0 0 16 8" {emit! $item;rect! $(x*time) 0 4 8 fill=red;}
 const snap=inspect(item);
 assert(snap.children[0].geometry.cx===3,"inspect");"#;
    let p = machine(&r).prepare(src)?;
    let bytes = machine(&r).run_program(Output::PROGRAM, &p)?;
    let loaded = machine(&r).load_program(std::str::from_utf8(&bytes).unwrap())?;
    assert_eq!(hits.get(), 0);
    for p in [&p, &loaded] {
        let before = hits.get();
        let svg = machine(&r).run_program(Output::EXPORT, p)?;
        assert!(String::from_utf8(svg).unwrap().contains("animate"));
        assert_eq!(hits.get(), before + 2);
        let scene = machine(&r).run_program(Output::scene(Time(0, 1)), p)?;
        let mut frames = vec![];
        for t in [2, 0, 1, 2] {
            frames.push(
                scene
                    .frame(Time(t, 1), None, None, &mut Stats::default())
                    .unwrap()
                    .1
                    .pixels,
            );
        }
        assert_eq!(frames[0], frames[3]);
        assert_ne!(frames[0], frames[1]);
        assert_eq!(hits.get(), before + 4);
    }
    Ok(())
}

#[test]
fn changing_input_cannot_reuse_or_repeat() -> Result<()> {
    let hits = Rc::new(Cell::new(0));
    let counter = hits.clone();
    let mut r = ExternRegistry::default();
    r.register("once", 1, move |_, args| {
        counter.set(counter.get() + 1);
        Ok(args[0].clone())
    })?;
    let src = "vela! 0.9; extern function once(x);duration! 3s;svg! {circle! $(once(time)) 2 3;}";
    let e = machine(&r)
        .compile(Output::scene(Time(0, 1)), src)
        .err()
        .unwrap();
    assert_eq!(e.code, "E_STAGE_EFFECT");
    assert_eq!(hits.get(), 0);
    Ok(())
}
#[test]
fn pcm_source_and_window() -> Result<()> {
    for bad in [false, true] {
        let mut r = ExternRegistry::default();
        r.register("source", 1, |cx, a| {
            let o = cx.object()?;
            for (k, n) in [("sampleRate", 48000.), ("channels", 2.), ("frames", 3.)] {
                cx.set(&o, k, &V::Number(n))?;
            }
            cx.set(&o, "read", &a[0])?;
            Ok(o)
        })?;
        let calls = Rc::new(Cell::new(0));
        let hits = calls.clone();
        r.register("read", 2, move |cx, a| {
            hits.set(hits.get() + 1);
            let [V::Number(s), V::Number(n)] = a else {
                panic!()
            };
            let samples = [1f32, -1., 0.5, -0.5, 0., 0.];
            let data = &samples[(*s as usize * 2)..((*s + *n) as usize * 2)];
            cx.typed(
                'f',
                if bad {
                    vec![]
                } else {
                    data.iter().flat_map(|n| n.to_ne_bytes()).collect()
                },
            )
        })?;
        let mut vm = machine(&r);
        let src="vela! 0.9; extern function source(f);extern function read(start,count);const audio=source(read);svg! {sound! $audio;}";
        vm.audio_window(1. / 48000., Some(2. / 48000.), None)?;
        let result = vm.compile(Output::AUDIO, src);
        if bad {
            assert_eq!(result.unwrap_err().code, "E_AUDIO_SAMPLE");
        } else {
            result?;
            assert_eq!(&vm.audio.events[0].pcm[..], &[0.5, -0.5, 0., 0.]);
        }
        assert_eq!(calls.get(), 1);
    }
    Ok(())
}

#[test]
fn fragment_identity_placement_and_wave() -> Result<()> {
    let mut r = ExternRegistry::default();
    r.register("make", 2, |cx, args| {
        let fragment = cx.call(&args[0], &[V::Number(4.)])?;
        assert_eq!(cx.kind(&fragment)?, Kind::Fragment);
        let wave = cx.call(&args[1], &[V::Number(440.)])?;
        assert_eq!(cx.kind(&wave)?, Kind::Wave);
        Ok(fragment)
    })?;
    let src = r#"vela! 0.9;
 import {assert} from "std:error";
 import {inspect} from "std:fragment";
 import {sine} from "std:audio";
 extern function make(factory,oscillator);
 function dot(x){fragment {circle! $x 2 1;}}
 const c=make(dot,sine);
 const f=fragment {emit! $c key=left;emit! $c key=right;};
 const pair=inspect(f).children;
 assert(pair[0].sourceIdentity==&c && pair[1].sourceIdentity==&c && pair[0].instanceIdentity!=pair[1].instanceIdentity,"identity");
 svg! {emit! $f;}"#;
    let svg = machine(&r).compile(Output::EXPORT, src)?;
    assert_eq!(
        String::from_utf8(svg).unwrap().matches("<circle").count(),
        2
    );
    Ok(())
}

#[cfg(feature = "spatial")]
#[test]
fn curve_library_method() -> Result<()> {
    let mut r = ExternRegistry::default();
    r.register("length", 1, |cx, a| {
        assert_eq!(cx.kind(&a[0])?, Kind::Curve);
        cx.method(&a[0], "getLength", &[])
    })?;
    machine(&r).compile(Output::SVG,r#"vela! 0.9; import {catmullRom} from "std:3d"; extern function length(c); const n=length(catmullRom([[0,0,0],[0,0,1]]));svg!{circle! $n 1 1;}"#)?;
    Ok(())
}

#[test]
fn inspect_after_failed_write_preserves_old_observation() -> Result<()> {
    use vela_core::program::ProgramInstance;
    let mut r = ExternRegistry::default();
    r.register_in("", "paint", 1, &["target"], |cx, a| {
        cx.set(&a[0], "x", &V::Number(9.))?;
        Err(cx.error("after write"))
    })?;
    let src = r#"vela! 0.9;
    extern function paint(target);
    const state={x:2}, alias=state;
    export function draw(){const x=alias.x;return fragment {circle! $x 1 1;};}
    export function fail(){paint(state);}"#;
    let p = machine(&r).prepare(src)?;
    let mut a = ProgramInstance::with_externs(&p, Default::default(), usize::MAX, &r)?;
    let snapshot = |a: &mut ProgramInstance| {
        let f = a.call("draw", &[], 0.)?;
        a.with_values(0., |cx| cx.inspect(&f, &V::Undefined))
    };
    let old = snapshot(&mut a)?;
    assert_eq!(a.call("fail", &[], 0.).unwrap_err().code, "E_HOST");
    let new = snapshot(&mut a)?;
    a.with_values(0., |cx| {
        for (v, x) in [(old, 2.), (new, 9.)] {
            let mut field = v;
            for k in ["children", "0", "geometry", "cx"] {
                field = cx.get(&field, k)?;
            }
            assert!(matches!(field,V::Number(n) if n==x));
        }
        Ok(V::Undefined)
    })?;
    Ok(())
}
