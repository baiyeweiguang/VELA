use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use vela_core::{
    callback::Kind,
    program::{ExternRegistry, InstanceValue as V, ProgramInstance},
    Execution, Options, Output, Result,
};

fn open(src: &str, r: &ExternRegistry) -> ProgramInstance {
    let p = Execution::script(Default::default()).prepare(src).unwrap();
    ProgramInstance::with_externs(&p, Options::default(), usize::MAX, r).unwrap()
}
fn pair(src: &str, r: &ExternRegistry, mut test: impl FnMut(&mut ProgramInstance)) {
    let machine = || Execution::script(Default::default());
    let p = machine().prepare(src).unwrap();
    let archive = machine().run_program(Output::PROGRAM, &p).unwrap();
    let loaded = machine()
        .load_program(std::str::from_utf8(&archive).unwrap())
        .unwrap();
    for p in [&p, &loaded] {
        test(&mut ProgramInstance::with_externs(p, Default::default(), usize::MAX, r).unwrap());
    }
}
#[test]
fn alias_and_write_barriers() -> Result<()> {
    let mut r = ExternRegistry::default();
    let count = Rc::new(Cell::new(0));
    let calls = count.clone();
    r.register_in("", "change", 2, &["a"], move |_, _| {
        calls.set(calls.get() + 1);
        Ok(V::Null)
    })?;
    r.register("read", 2, |cx, a| {
        assert!(cx.same(&a[0], &a[1])?);
        let nested = cx.get(&a[0], "nested")?;
        cx.set(&nested, "color", &V::String("wrong".into()))?;
        Ok(V::Null)
    })?;
    r.register_in("", "paint", 1, &["a"], |cx, a| {
        let n = cx.get(&a[0], "nested")?;
        cx.set(&n, "color", &V::String("blue".into()))?;
        Err(cx.error("after write"))
    })?;
    r.register("attempt", 2, |cx, a| cx.call(&a[1], &[]))?;
    let src = r#"vela! 0.9;
 extern function change(a,b);extern function read(a,b);extern function paint(a);extern function attempt(a,f);
 const state={nested:{color:"red"}},alias=state;
 export function direct(){change(state,state);}
 export function nested(){change(state,[alias.nested]);}
 export function readonly(){read(state,alias);}
 export function closure(){attempt(state,()=>alias.nested.color="wrong");}
 export function collection(){const m=new Map();m.set(state,state);change(state,m);}
 export function push(){const a=[];attempt(a,()=>a.push(1));}
 export function setMap(){const m=new Map();attempt(m,()=>m.set(1,1));}
 export function next(){const c=[1].values();attempt(c,()=>c.next());}
 export function write(){paint(state);}
 export function color(){return alias.nested.color;}
 "#;
    pair(src, &r, |a| {
        for op in [
            "direct",
            "nested",
            "collection",
            "readonly",
            "closure",
            "push",
            "setMap",
            "next",
        ] {
            assert_eq!(a.call(op, &[], 0.).unwrap_err().code, "E_READONLY", "{op}");
        }
        assert_eq!(count.get(), 0);
        assert!(matches!(a.call("color",&[],0.).unwrap(),V::String(s) if s=="red"));
        assert_eq!(a.call("write", &[], 0.).unwrap_err().code, "E_HOST");
        assert!(matches!(a.call("color",&[],0.).unwrap(),V::String(s) if s=="blue"));
    });
    Ok(())
}

#[test]
fn generations_retention_and_cycles() -> Result<()> {
    let mut r = ExternRegistry::default();
    let saved = Rc::new(RefCell::new(None));
    let out = saved.clone();
    r.register("save", 1, move |cx, a| {
        *out.borrow_mut() = Some((a[0].clone(), cx.retain(&a[0])?));
        Ok(V::Null)
    })?;
    let src = r#"vela! 0.9;
 extern function save(f);
 export function make(){let n=10;save(()=>++n);}
 export function cycle(){const x={};x.self=x;save(x);}
 export function check(a){return a.self===a;}
 "#;
    let mut a = open(src, &r);
    let mut b = open(src, &r);
    a.call("make", &[], 0.)?;
    let (V::Handle(stale), V::Handle(f)) = saved.borrow_mut().take().unwrap() else {
        panic!()
    };
    assert!(a.call_handle(&stale, &[], 0.).is_err());
    assert!(b.call_handle(&f, &[], 0.).is_err());
    for n in [11., 12.] {
        a.collect().unwrap();
        assert!(matches!(a.call_handle(&f,&[],0.)?,V::Number(x) if x==n));
    }
    a.reset()?;
    assert!(a.call_handle(&f, &[], 0.).is_err());
    for i in 0..10_000 {
        a.call("cycle", &[], 0.)?;
        if i % 1000 == 999 {
            let (_, v) = saved.borrow_mut().take().unwrap();
            assert!(matches!(
                a.call("check", std::slice::from_ref(&v), 0.)?,
                V::Bool(true)
            ));
            drop(v);
            assert!(a.collect().unwrap().1 < 5);
        }
    }
    a.call("make", &[], 0.)?;
    let (_, V::Handle(last)) = saved.borrow_mut().take().unwrap() else {
        panic!()
    };
    a.close();
    assert!(b.call_handle(&last, &[], 0.).is_err());
    Ok(())
}

#[test]
fn reentry_uses_remaining_budget() -> Result<()> {
    let mut r = ExternRegistry::default();
    r.register("again", 1, |cx, a| cx.call(&a[0], &[]))?;
    let mut a=open("vela! 0.9; extern function again(f); export function looped(){return again(looped);} export function short(){return 1;}",&r);
    assert_eq!(a.call("looped", &[], 0.).unwrap_err().code, "E_BUDGET");
    let mut polls = 0;
    a.set_cancel(Some(Box::new(move || {
        polls += 1;
        Ok(polls > 35)
    })));
    assert!(a
        .call("looped", &[], 0.)
        .unwrap_err()
        .message
        .contains("cancel"));
    a.set_cancel(None);
    assert!(matches!(a.call("short", &[], 0.)?, V::Number(1.)));
    Ok(())
}

#[test]
fn copied_objects_and_identities() -> Result<()> {
    let mut r = ExternRegistry::default();
    r.register("inspectValues", 1, |cx, a| {
        let v = &a[0];
        let node = cx.get(v, "0")?;
        let same = cx.get(&node, "self")?;
        assert!(cx.same(&node, &same)?);
        let id = cx.identity(&node)?;
        let original = cx.get(v, "1")?;
        assert!(cx.same(&id, &original)?);
        let k = cx.method(&id, "child", &[V::Number(1.)])?;
        let label = cx.method(&id, "child", &[V::String("1".into())])?;
        assert!(!cx.same(&k, &label)?);
        let copy = cx.object()?;
        cx.set(&copy, "self", &copy)?;
        for (i, kind) in [
            Kind::Object,
            Kind::Identity,
            Kind::Null,
            Kind::Undefined,
            Kind::Bool,
            Kind::Number,
            Kind::String,
            Kind::Function,
            Kind::Native,
            Kind::Array,
            Kind::Cursor,
            Kind::Collection,
        ]
        .into_iter()
        .enumerate()
        {
            let x = cx.get(v, &i.to_string())?;
            assert_eq!(cx.kind(&x)?, kind);
            if i == 5 {
                assert!(matches!(x,V::Number(n) if n.is_sign_negative()));
            }
            if i == 6 {
                assert!(matches!(&x,V::String(s) if s=="中文😃\0"));
            }
            if i == 8 {
                assert!(matches!(cx.call(&x, &[V::Number(-2.)])?, V::Number(2.)));
            }
        }
        cx.array(&[node, copy])
    })?;
    pair(
        r#"vela! 0.9; extern function inspectValues(xs);
 export function test(){
 const a={};a.self=a;
 const b=inspectValues([a,&a,null,undefined,false,-0,"中文😃\u0000",()=>1,Math.abs,[],[].values(),new Set()]);
 return &a==&b[0] && &a!=&b[1] && b[1]===b[1].self;
 }"#,
        &r,
        |a| assert!(matches!(a.call("test", &[], 0.).unwrap(), V::Bool(true))),
    );
    Ok(())
}

#[test]
fn explicit_value_scope_retains_results_only() -> Result<()> {
    let mut a = open(
        "vela! 0.9; export function first(x){return x[0];}",
        &ExternRegistry::default(),
    );
    let mut escaped = V::Null;
    let input = a.with_values(0., |cx| {
        let record = cx.object()?;
        cx.set(&record, "word", &V::String("old".into()))?;
        escaped = record.clone();
        cx.array(&[record])
    })?;
    let first = a.call("first", &[input], 0.)?;
    a.with_values(0., |cx| {
        assert_eq!(cx.kind(&escaped).unwrap_err().code, "E_HANDLE");
        assert_eq!(
            cx.set(&first, "word", &V::Null).unwrap_err().code,
            "E_READONLY"
        );
        assert!(matches!(cx.get(&first,"word")?,V::String(s) if s=="old"));
        Ok(V::Null)
    })?;
    a.reset()?;
    assert_eq!(
        a.with_values(0., |cx| cx.get(&first, "word"))
            .unwrap_err()
            .code,
        "E_HANDLE"
    );
    Ok(())
}

#[test]
fn shared_binary_views_preserve_identity_and_check_byte_intersections() -> Result<()> {
    let mut r = ExternRegistry::default();
    let count = Rc::new(Cell::new(0));
    r.register("paint", 1, |_, _| Ok(V::Null))?;
    let hits = count.clone();
    r.register_in("", "change", 2, &["a"], move |_, _| {
        hits.set(hits.get() + 1);
        Ok(V::Null)
    })?;
    r.register("read", 2, |cx, args| {
        assert!(cx.same_storage(&args[0], &args[1])?);
        Ok(V::Bool(cx.same(&args[0], &args[1])?))
    })?;
    let source = concat!(
        include_str!("../../../tests/extern/src/write.vela"),
        "\nexport function both(a,b){return read(a,b);}",
        "\nexport function deep(a,b){change([a],{child:b});}"
    );
    pair(source, &r, |a| {
        let mut views = Vec::new();
        a.with_values(0., |cx| {
            let bytes = cx.bytes(&[1, 2, 3, 4, 5, 6, 7, 8])?;
            for (k, offset, n) in [
                ('H', 0, 2),
                ('H', 0, 2),
                ('B', 3, 2),
                ('I', 4, 1),
                ('d', 8, 0),
                ('I', 0, 1),
                ('H', 1, 1),
            ] {
                let view = cx.typed_view(&bytes, k, offset, n)?;
                assert_eq!(cx.view_info(&view)?, (k, offset, n));
                assert!(cx.same_storage(&bytes, &view)?);
                views.push(cx.retain(&view)?);
            }
            let other = cx.typed('H', vec![1, 2, 3, 4])?;
            assert!(!cx.same_storage(&views[0], &other)?);
            views.push(cx.retain(&other)?);
            views.push(cx.retain(&bytes)?);
            for (k, offset, n) in [
                ('d', 1, 1),
                ('f', usize::MAX, 1),
                ('d', 0, usize::MAX),
                ('B', 9, 0),
                ('?', 0, 0),
            ] {
                assert!(cx.typed_view(&bytes, k, offset, n).is_err());
            }
            Ok(V::Null)
        })
        .unwrap();
        let args = |i: usize, j: usize| [views[i].clone(), views[j].clone()];
        count.set(0);
        for (i, j) in [
            (0, 0),
            (0, 1),
            (0, 2),
            (2, 0),
            (0, 5),
            (0, 6),
            (8, 3),
            (2, 3),
        ] {
            for op in ["buffers", "deep"] {
                assert_eq!(a.call(op, &args(i, j), 0.).unwrap_err().code, "E_READONLY");
            }
        }
        assert_eq!(count.get(), 0);
        for (i, j) in [(0, 3), (0, 4), (0, 7), (4, 8)] {
            a.call("buffers", &args(i, j), 0.).unwrap();
        }
        assert_eq!(count.get(), 4);
        for j in 0..=6 {
            assert!(matches!(a.call("both",&args(0,j),0.).unwrap(),V::Bool(same) if same==(j==0)));
        }
        a.with_values(0., |cx| {
            assert_eq!(cx.buffer(&views[6], 0, 1)?, ('H', vec![2, 3]));
            assert_eq!(cx.buffer(&views[2], 0, 2)?, ('B', vec![4, 5]));
            Ok(V::Null)
        })
        .unwrap();
    });
    Ok(())
}
