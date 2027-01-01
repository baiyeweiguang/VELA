use super::*;
use std::{cell::Cell, rc::Rc};

#[test]
fn borrowed_storage_is_guarded_and_overlaps_never_enter() {
    let mut vm = Execution::script(Default::default());
    let b = Rc::new(vela_stdlib::TypedArray {
        kind: 'f',
        data: vec![0; 64].into(),
    });
    let typed = Value::Typed(b.clone());
    let a = Value::array(vec![typed.clone()]);
    let record = Value::object([("nested".into(), a.clone())].into());
    let count = Rc::new(Cell::new(0));
    let entered = count.clone();
    let cb = move |_: &mut Context<'_>, _: &[V]| {
        entered.set(entered.get() + 1);
        Ok(V::Null)
    };
    let bytes = std::sync::Arc::new(vec![0u8; 64]);
    for pair in [
        vec![Value::bytes(bytes.clone()), Value::bytes(bytes)],
        vec![a.clone(), a.clone()],
        vec![record.clone(), a.clone()],
        vec![record.clone(), typed.clone()],
        vec![typed.clone(), typed.clone()],
    ] {
        assert_eq!(
            vm.invoke_external(0, Some(&cb), &[1], pair, 0)
                .unwrap_err()
                .code,
            "E_READONLY"
        );
    }
    let Value::Array(v) = &a else { panic!() };
    let guard = v.borrow_mut();
    assert!(vm
        .invoke_external(0, Some(&cb), &[], vec![record.clone()], 0)
        .is_err());
    drop(guard);
    assert!(vm
        .invoke_external(0, Some(&cb), &[], vec![Value::Unset], 0)
        .is_err());
    assert_eq!(count.get(), 0);
    vm.invoke_external(0, Some(&cb), &[], vec![record.clone(), record], 0)
        .unwrap();
    assert_eq!(count.get(), 1);
    vm.invoke_external(
        0,
        Some(&|cx, args| {
            let (_, mut copy) = cx.buffer(&args[0], 1, 2)?;
            copy.fill(255);
            assert!(cx.set(&args[0], "0", &V::Number(2.)).is_err());
            Ok(V::Undefined)
        }),
        &[0],
        vec![typed],
        0,
    )
    .unwrap();
    assert_eq!(&*b.data, &[0; 64]);
}

#[test]
fn checked_buffers_units_and_constructors() {
    let mut vm = Execution::script(Default::default());
    vm.invoke_external(
        1,
        Some(&|cx, _| {
            for n in [4096 * 3, 48000 * 2] {
                let data = 0.5f32.to_ne_bytes().repeat(n);
                let v = cx.typed('f', data)?;
                assert_eq!(cx.kind(&v)?, Kind::Typed);
                let (_, copy) = cx.buffer(&v, 1, n - 1)?;
                assert_eq!(copy, 0.5f32.to_ne_bytes().repeat(n - 1));
                let mut sum = n as f64;
                for i in [0, n - 1] {
                    let V::Number(x) = cx.get(&v, &i.to_string())? else {
                        panic!()
                    };
                    sum += x;
                }
                assert_eq!(sum, n as f64 + 1.);
                assert!(cx.buffer(&v, usize::MAX, 1).is_err());
            }
            for (kind, width) in [('d', 8), ('I', 4), ('H', 2)] {
                let v = cx.typed(kind, vec![0; width * 2])?;
                assert_eq!(cx.buffer(&v, 1, 1)?, (kind, vec![0; width]));
                assert!(cx.typed(kind, vec![0; 1]).is_err());
            }
            assert!(cx.typed('f', f32::NAN.to_ne_bytes().to_vec()).is_err());
            let b = cx.bytes(&[])?;
            assert_eq!(cx.kind(&b)?, Kind::Bytes);
            assert_eq!(cx.buffer(&b, 0, 0)?, ('B', vec![]));
            let u = cx.utf16(&[0xd800])?;
            assert_eq!(cx.kind(&u)?, Kind::Units);
            assert_eq!(cx.units(&u)?, vec![0xd800]);
            let m = cx.matrix(&[1., 0., 0., 0., 1., 0., 0., 0., 1.])?;
            let t = cx.method(&m, "T", &[])?;
            assert_eq!(cx.elements(&m)?, cx.elements(&t)?);
            let path = cx.construct("Path2D", &[V::String("M0 0L3 4".into())])?;
            assert!(matches!(
                cx.method(&path, "getTotalLength", &[])?,
                V::Number(5.)
            ));
            let map = cx.construct("Map", &[])?;
            cx.method(&map, "set", &[path.clone(), m.clone()])?;
            let value = cx.method(&map, "get", &[path])?;
            assert!(cx.same(&value, &m)?);
            Ok(V::Null)
        }),
        &[],
        vec![],
        0,
    )
    .unwrap();
}

#[test]
fn replay_requires_exact_site_inputs_and_consumption() {
    let mut vm = Execution::script(Default::default());
    let entry = vm.external_entry(3, &[Value::Num(-0.)], 8, &[]);
    vm.record_external(entry, &Value::Num(17.), true);
    let tape = vm.external.tape.clone();
    for (slot, input, at) in [(3, 0., 8), (4, -0., 8), (3, -0., 9)] {
        vm.external.tape = tape.reader();
        assert_eq!(
            vm.invoke_external(slot, None, &[], vec![Value::Num(input)], at)
                .unwrap_err()
                .code,
            "E_STAGE_EFFECT"
        );
    }
    vm.external.tape = tape.reader();
    assert!(vm.external.tape.finish().is_err());
    assert!(matches!(
        vm.invoke_external(3, None, &[], vec![Value::Num(-0.)], 8),
        Ok(Value::Num(17.))
    ));
    vm.external.tape.finish().unwrap();
    assert!(vm
        .invoke_external(3, None, &[], vec![Value::Num(-0.)], 8)
        .is_err());
}
