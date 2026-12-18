//! The geometry engine must work without a Python host or optional plugins.
use super::*;
use crate::Options;

#[test]
fn packed_arc_flags_and_subpath_boundaries() {
    let mut vm = Vm::new(Options::default());
    let path = Path2D::parse(&mut vm, "M10 0A10 10 0 010 10M40 40h5", 12).unwrap();
    let arc = 5.0 * std::f64::consts::PI;
    assert!((path.total_length() - arc - 5.).abs() < 1e-11);
    let [x, y] = path.point_at_length(arc / 2., 12).unwrap();
    assert!((x - 50.0_f64.sqrt()).abs() < 1e-10 && (x - y).abs() < 1e-10);
    let path = Path2D::parse(&mut vm, "M0 0L3 4M10 10h9", 12).unwrap();
    assert_eq!(path.point_at_length(5., 12).unwrap(), [3., 4.]);
    assert_eq!(path.point_at_length(7., 12).unwrap(), [12., 10.]);
    assert_eq!(path.point_at_length(27., 12).unwrap(), [19., 10.]);
}

#[test]
fn inversion_finds_distances_across_cubic_reversals() {
    let mut vm = Vm::new(Options::default());
    let path = Path2D::parse(&mut vm, "M0 0C100 0-100 0 0 0", 1).unwrap();
    let quarter = 50. / 3.0_f64.sqrt();
    assert!((path.total_length() - 4. * quarter).abs() < 1e-9);
    let [x, _] = path.point_at_length(3. * quarter, 1).unwrap();
    assert!((x + quarter).abs() < 1e-9);
}

#[test]
fn extrusion_edges_exclude_hole_bridges_and_cap_diagonals() {
    let mut vm = Vm::new(Options::default());
    let value = invoke(
        &mut vm,
        "extrude",
        vec![
            Value::Str("M0 0H10V10H0Z M3 3H7V7H3Z".into()),
            Value::Num(2.),
        ],
        Value::Undefined,
        7,
    )
    .unwrap();
    assert_eq!(value.field("vertices").items().unwrap().len(), 16);
    let edges = value.field("edges").items().unwrap();
    assert_eq!(edges.len(), 24);
    let mut degree = [0usize; 16];
    for edge in edges {
        let ids = edge.items().unwrap();
        assert_eq!(ids.len(), 2);
        for id in ids {
            degree[id.as_num().unwrap() as usize] += 1;
        }
    }
    assert_eq!(degree, [3; 16]);
}

#[test]
fn surface_callbacks_run_only_after_capacity_checks() {
    let mut options = Options::default();
    options.limits.array = 400;
    let source = r#"!vela 0.6;import {surface} from "std:3d";
        const m=surface(()=>missing(),20,20);svg;"#;
    let error = Vm::new(options).compile(source).unwrap_err();
    assert_eq!(error.code, "E_BUDGET");
    assert_eq!(error.details["budget"]["metric"], "array");
}

#[test]
fn closed_frame_is_periodic_and_does_not_alias_control_points() {
    let mut vm = Vm::new(Options::default());
    let source = r#"!vela 0.6;import {catmullRom} from "std:3d";
        const points=[[0,0,0],[2,0,1],[3,2,0],[0,3,2],[-1,1,-2]];
        const c=catmullRom(points,true);
        points[0][0]=92;
        const sample=t=>JSON.stringify([c.getFrameAt(t)*[1,0,0,0],c.getPointAt(t)]);
        svg position=$(c.getPointAt(0).join()) seam=$(String(sample(0)===sample(1)));"#;
    vm.compile(source).unwrap();
    assert_eq!(vm.nodes[0].attrs["position"], "0,0,0");
    assert_eq!(vm.nodes[0].attrs["seam"], "true");
}

#[test]
fn packed_geometry_is_charged_before_expansion_at_the_field() {
    use crate::builtins::TypedArray;
    use std::rc::Rc;
    for (field, kind, width) in [("vertices", 'd', 8), ("faces", 'I', 4)] {
        for metric in ["steps", "allocation", "array"] {
            let mut options = Options::default();
            assert!(options.limits.set(metric, 4096));
            let mut vm = Vm::new(options);
            let mut packed = Value::Typed(Rc::new(TypedArray {
                kind,
                data: vec![0; 6000 * width],
            }));
            let err = crate::space3d::unpack(&mut vm, field, &mut packed, 71).unwrap_err();
            assert_eq!(err.code, "E_BUDGET");
            assert_eq!(err.at, 71);
            assert_eq!(err.details["budget"]["metric"], metric);
            assert!(matches!(packed, Value::Typed(_)));
        }
    }
}
