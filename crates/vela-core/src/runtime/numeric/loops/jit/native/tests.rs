use super::super::LoopPlan;
use super::*;
fn sample(modulus: f64, first: f64) -> LoopPlan {
    let mut values = [0.; 256];
    values[0] = first;
    values[1] = modulus;
    values[2] = 0.5;
    LoopPlan {
        counter: "i".into(),
        count: 4203,
        stride: 1.,
        values,
        code: vec![Instruction::Rem(3, 0, 1), Instruction::Add(2, 2, 3)].into(),
        maths: Default::default(),
        writes: vec![("x".into(), 2)],
    }
}
#[test]
fn replay_batches_match_the_interpreter() {
    use super::super::Body;
    for (divisor, first) in [
        (257., 0.),
        (3.5, -7.),
        (1., 0.),
        (65537., 4294967280.),
        (4294967295., 0.),
    ] {
        let mut vm = sample(divisor, first);
        let mut fast = sample(divisor, first);
        vm.step();
        fast.step();
        assert!(Body::bind(&mut fast, false).kernel.is_none());
        let mut body = Body::bind(&mut fast, true);
        assert!(body.kernel.is_some());
        while body.remaining > 0 {
            let n = body.remaining.min(37);
            for _ in 0..n {
                vm.step();
            }
            body.run(n);
            assert_eq!(
                body.plan().values.map(f64::to_bits),
                vm.values.map(f64::to_bits)
            );
        }
    }
}

#[test]
fn cache_is_bounded_and_preserves_busy_entries() {
    let mut cache = Cache::default();
    let shape = |a, b| {
        Key::Scalar(Plan(vec![Step {
            op: Instruction::Add(1, a, b),
            unsigned_mod: false,
            coalesce: false,
        }]))
    };
    let key = shape(0, 0);
    assert!(cache.admit(&key, HOT - 1).is_none());
    let first = cache.admit(&key, 1).unwrap();
    let busy = (1..MAX_PLANS)
        .map(|x| cache.admit(&shape(x as u8, 0), HOT).unwrap())
        .collect::<Vec<_>>();
    assert!(cache.admit(&shape(1, 1), HOT).is_none());
    drop(busy);
    assert!(cache.admit(&shape(1, 1), HOT).is_some());
    assert_eq!(cache.entries.len(), MAX_PLANS);
    assert!(Arc::ptr_eq(&cache.admit(&key, 0).unwrap(), &first));
}

#[test]
fn failed_emission_does_not_retry_per_frame() {
    let mut huge = sample(1.5, 0.);
    huge.code = (1..=128).map(|d| Instruction::Rem(d, 0, 200)).collect();
    let key = Key::Scalar(Plan::new(&huge.code, &huge.values, 4202).unwrap());
    assert!(select(&huge.code, &huge.values, 4202).is_none());
    let slot = CACHE.get().unwrap().lock().unwrap().entries[&key]
        .slot
        .clone();
    assert!(matches!(slot.get(), Some(None)));
    assert!(select(&huge.code, &huge.values, 4202).is_none());
    assert!(Arc::ptr_eq(
        &slot,
        &CACHE.get().unwrap().lock().unwrap().entries[&key].slot
    ));
}

#[test]
fn guards_and_cache_identity() {
    let shape = |m, i| {
        let plan = sample(m, i);
        Plan::new(&plan.code, &plan.values, 4202).unwrap()
    };
    assert_eq!(shape(251., 2.), shape(239., 1.));
    assert!(shape(251., 2.).0[0].unsigned_mod);
    for (m, i) in [
        (0., 0.),
        (-0., 0.),
        (-3., 0.),
        (3.25, 0.),
        (1., -42.),
        (2., 4294967290.),
    ] {
        assert!(!shape(m, i).0[0].unsigned_mod);
    }
    let other = sample(25., 1.);
    assert!(select(
        &[Instruction::Binary(Operator::Pow, 5, 4, 2)],
        &other.values,
        4202
    )
    .is_none());
}

#[test]
fn comparisons_aliasing_and_spills_preserve_bits() {
    use Instruction::*;
    use Operator::{Eq, Ge, Gt, Le, Lt, Ne};
    let mut code = vec![];
    // Force both targets to mix registers and slots, including destinations
    // that alias operands and a helper call that clobbers scratch registers.
    for i in 2..42 {
        code.push(Add(i, 0, 1));
    }
    code.extend([
        Sub(2, 0, 2),
        Mul(3, 2, 3),
        Div(4, 3, 1),
        Rem(5, 4, 1),
        Neg(6, 2),
        Select(7, 190, 2, 7),
        Select(40, 190, 40, 5),
        Select(41, 41, 6, 7),
        Neg(42, 190),
        Select(43, 190, 190, 191),
    ]);
    for (i, op) in [Eq, Ne, Lt, Le, Gt, Ge].into_iter().enumerate() {
        code.push(Binary(op, 44 + i as u8, 190, 191));
        code.push(Select(64 + i as u8, 44 + i as u8, 190, 191));
    }
    code.push(Copy(200, 40));
    for a in [-2., -0., 0., 0.5, f64::INFINITY, f64::NAN] {
        for b in [-0., 0.5, f64::NAN] {
            let mut vm = sample(3.25, -2.);
            vm.code = code.clone().into();
            vm.values[190] = a;
            vm.values[191] = b;
            let mut native = vm.values;
            let kernel = select(&vm.code, &native, vm.count).expect("expected native block");
            for n in [0, 1, 4, 17, 64] {
                for _ in 0..n {
                    vm.step();
                }
                // SAFETY: cumulative n does not exceed vm.count, and the
                // exact checked inputs and tape remain bound for this run.
                unsafe { kernel.run(&mut native, n) };
                assert_eq!(native.map(f64::to_bits), vm.values.map(f64::to_bits));
            }
        }
    }
}

#[test]
fn function_restores_slot_zero_and_accepts_changing_inputs() {
    use super::super::Function;
    use Instruction::*;
    assert!(Function::compile(&[Copy(0, 3)]).is_none());
    let code = [Add(4, 0, 3), Mul(5, 4, 3), Rem(6, 4, 7)];
    let function = Function::compile(&code).unwrap();
    std::thread::scope(|scope| {
        for (x, y, modulus) in [(-0., 3., 4.), (-2., -3., 5.), (7.5, 0.5, 1.25)] {
            let function = &function;
            scope.spawn(move || {
                let mut values = [0f64; 256];
                values[0] = x;
                values[3] = y;
                values[7] = modulus;
                function.run(&mut values);
                assert_eq!(values[0].to_bits(), x.to_bits());
                assert_eq!(values[5], (x + y) * y);
                assert_eq!(values[6].to_bits(), ((x + y) % modulus).to_bits());
            });
        }
    });
}

#[test]
fn concurrent_vms_share_code_but_not_inputs() {
    use Instruction::*;
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        let threads = (0..4)
            .map(|id| {
                let barrier = &barrier;
                scope.spawn(move || {
                    let code = [Add(2, 0, 1), Rem(3, 2, 4), Mul(5, 3, 1)];
                    let mut values = [0.; 256];
                    values[1] = (id + 1) as f64;
                    values[4] = (id + 5) as f64;
                    barrier.wait();
                    let kernel = select(&code, &values, HOT).unwrap();
                    // SAFETY: a single step on the same checked values.
                    unsafe { kernel.run(&mut values, 1) };
                    assert_eq!(values[5], values[1] * values[1]);
                    kernel._owner
                })
            })
            .collect::<Vec<_>>();
        let slots = threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>();
        assert!(slots.iter().all(|s| Arc::ptr_eq(s, &slots[0])));
    });
}

#[test]
fn native_map_binds_checked_columns_and_immutable_descriptors() {
    use crate::runtime::numeric::map::{Kernel::*, LANES, REGISTERS};
    use vela_stdlib::number::Function::{Abs, Cos, Max, Sin, Sqrt};
    let op = |target, op, x, y| Operation {
        target,
        op,
        x,
        y,
        pair: None,
        uniform: [false; 2],
        temporary: false,
    };
    let ops: Arc<[_]> = vec![
        op(2, Binary(Operator::Add), 0, 1),
        op(3, Binary(Operator::Sub), 2, 1),
        op(4, Binary(Operator::Mul), 3, 1),
        op(5, Binary(Operator::Div), 4, 1),
        op(6, Math(Abs), 5, 5),
        op(7, Math(Sqrt), 6, 6),
        op(8, Binary(Operator::Rem), 7, 1),
        Operation {
            pair: Some(95),
            ..op(9, Math(Cos), 8, 8)
        },
        op(10, Neg, 95, 95),
        op(11, Math(Max), 9, 10),
        op(94, Binary(Operator::Add), 11, 95),
    ]
    .into();
    let site = Site::default();
    let map = Map::bind(&ops, &site).unwrap();
    let again = Map::bind(&Arc::from(ops.to_vec()), &site).unwrap();
    assert!(Arc::ptr_eq(&map._owner, &again._owner));
    for x in [-0., -12.25, 6., 1e10] {
        let mut frame = [[0.; LANES]; REGISTERS];
        frame[0] = std::array::from_fn(|i| x * (1. + i as f64));
        frame[1] = [1.125; LANES];
        let mut expected = frame;
        for op in ops.iter() {
            op.execute(&mut expected);
        }
        again.run(&mut frame);
        for (column, reference) in frame.iter().zip(expected) {
            assert_eq!(column.map(f64::to_bits), reference.map(f64::to_bits));
        }
    }
    for bad in [
        op(96, Binary(Operator::Add), 0, 1),
        op(1, Math(Sin), 255, 0),
        op(1, Select, 0, 2),
    ] {
        assert!(Map::bind(&vec![bad].into(), &site).is_none());
    }
}

#[cfg(target_arch = "aarch64")]
#[test]
fn feedback_aliases_require_equal_bits_and_nonoverlapping_lifetimes() {
    use Instruction::*;
    let mut v = [0.; 256];
    let safe = [Sub(3, 1, 2), Add(4, 2, 3), Copy(1, 4), Copy(2, 4)];
    let plan = Plan::new(&safe, &v, 100).unwrap();
    assert!(plan.0[2].coalesce && plan.0[3].coalesce);
    v[2] = -0.;
    assert!(!Plan::new(&safe, &v, 100).unwrap().0[3].coalesce);
    v[2] = 0.;
    for code in [
        [Add(4, 1, 2), Sub(3, 1, 4), Copy(1, 4)],
        [Add(1, 2, 3), Sub(4, 1, 2), Copy(1, 4)],
        [Add(4, 2, 3), Sub(3, 1, 4), Copy(1, 0)],
    ] {
        assert!(!Plan::new(&code, &v, 100).unwrap().0[2].coalesce);
    }
    let mut vm = sample(2., 0.);
    vm.code = vec![
        Sub(4, 1, 2),
        Mul(5, 4, 3),
        Add(6, 2, 5),
        Copy(2, 6),
        Copy(7, 6),
    ]
    .into();
    for j in 1..=32 {
        vm.values[3] = j as f64 / 64.;
        vm.step();
        let mut native = vm.values;
        let kernel = select(&vm.code, &native, vm.count).unwrap();
        for n in [1, 17, 64, 3, 63] {
            for _ in 0..n {
                vm.step();
            }
            // SAFETY: all calls use the checked plan and register file, and the
            // sum of trip counts is below the admitted bound.
            unsafe { kernel.run(&mut native, n) };
            assert_eq!(native.map(f64::to_bits), vm.values.map(f64::to_bits));
        }
    }
}

#[test]
fn native_map_reads_both_sources_before_reusing_an_aliased_slot() {
    use crate::runtime::numeric::map::{Kernel::Binary, LANES, REGISTERS};
    let ops: Arc<[_]> = [
        (0, Operator::Add, 0, 0),
        (1, Operator::Sub, 0, 1),
        (0, Operator::Mul, 1, 0),
        (1, Operator::Div, 1, 1),
    ]
    .map(|(target, op, x, y)| Operation {
        target,
        op: Binary(op),
        x,
        y,
        pair: None,
        uniform: [false; 2],
        temporary: false,
    })
    .into();
    let map = Map::bind(&ops, &Site::default()).unwrap();
    let mut frame = [[0.; LANES]; REGISTERS];
    frame[0] = std::array::from_fn(|i| (i as f64 - 4.) * -0.25);
    frame[1] = [0.375; LANES];
    let mut expected = frame;
    for &op in ops.iter() {
        op.execute(&mut expected);
    }
    map.run(&mut frame);
    for (col, reference) in frame.iter().zip(expected) {
        assert_eq!(col.map(f64::to_bits), reference.map(f64::to_bits));
    }
}

#[cfg(target_arch = "aarch64")]
#[test]
fn native_projection_avoids_temporary_stores_and_keys_the_broadcast_proof() {
    use crate::runtime::numeric::map::{Kernel::Binary, LANES, REGISTERS};
    let a = Operation {
        target: 2,
        op: Binary(Operator::Mul),
        x: 0,
        y: 1,
        pair: None,
        uniform: [false, true],
        temporary: true,
    };
    let b = Operation {
        target: 3,
        x: 2,
        y: 2,
        uniform: [false; 2],
        temporary: false,
        ..a
    };
    let site = Site::default();
    let bind = |first| Map::bind(&Arc::from([first, b]), &site).unwrap();
    let projected = bind(a);
    let varying = bind(Operation {
        uniform: [false; 2],
        ..a
    });
    let visible = bind(Operation {
        temporary: false,
        ..a
    });
    assert!(!Arc::ptr_eq(&projected._owner, &varying._owner));
    assert!(!Arc::ptr_eq(&projected._owner, &visible._owner));
    let mut frame = [[0.; LANES]; REGISTERS];
    frame[0] = std::array::from_fn(|i| (i + 3) as f64);
    frame[2] = [f64::NAN; LANES];
    for k in [-0., 17., -1.5] {
        frame[1].fill(k);
        projected.run(&mut frame);
        assert!(frame[2].iter().all(|x| x.is_nan()));
        assert_eq!(frame[3], frame[0].map(|x| (x * k) * (x * k)));
    }
    visible.run(&mut frame);
    assert_eq!(frame[2], frame[0].map(|x| x * -1.5));
    frame[1] = std::array::from_fn(|i| i as f64);
    varying.run(&mut frame);
    for i in 0..LANES {
        let v = frame[0][i] * frame[1][i];
        assert_eq!(frame[3][i], v * v);
    }
}
