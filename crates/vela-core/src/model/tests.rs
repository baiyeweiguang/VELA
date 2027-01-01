//! The geometry engine must work without a Python host or optional plugins.
use super::*;
#[cfg(feature = "media")]
use crate::Value;
use crate::{Execution, Options};
#[cfg(feature = "media")]
use vela_stdlib::binding::invoke;

#[test]
fn packed_arc_flags_and_subpath_boundaries() {
    let mut vm = Execution::new(Options::default());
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
    let mut vm = Execution::new(Options::default());
    let path = Path2D::parse(&mut vm, "M0 0C100 0-100 0 0 0", 1).unwrap();
    let quarter = 50. / 3.0_f64.sqrt();
    assert!((path.total_length() - 4. * quarter).abs() < 1e-9);
    let [x, _] = path.point_at_length(3. * quarter, 1).unwrap();
    assert!((x + quarter).abs() < 1e-9);
}

#[test]
#[cfg(feature = "media")]
fn extrusion_edges_exclude_hole_bridges_and_cap_diagonals() {
    let mut vm = Execution::new(Options::default());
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
#[cfg(feature = "media")]
fn surface_callbacks_run_only_after_capacity_checks() {
    let mut options = Options::default();
    options.limits.array = 400;
    let source = r#"vela! 0.6;import {surface} from "std:3d";
        const m=surface(()=>missing(),20,20);svg!;"#;
    let error = Execution::new(options)
        .compile(crate::Output::SVG, source)
        .unwrap_err();
    assert_eq!(error.code, "E_BUDGET");
    assert_eq!(error.details["budget"]["metric"], "array");
}

#[test]
#[cfg(feature = "media")]
fn closed_frame_is_periodic_and_does_not_alias_control_points() {
    let mut vm = Execution::new(Options::default());
    let source = r#"vela! 0.6;import {catmullRom} from "std:3d";
        const points=[[0,0,0],[2,0,1],[3,2,0],[0,3,2],[-1,1,-2]];
        const c=catmullRom(points,true);
        points[0][0]=92;
        const sample=t=>JSON.stringify([c.getFrameAt(t)*[1,0,0,0],c.getPointAt(t)]);
        svg! position=$(c.getPointAt(0).join()) seam=$(String(sample(0)===sample(1)));"#;
    vm.compile(crate::Output::SVG, source).unwrap();
    assert_eq!(vm.document.nodes[0].attrs["position"], "0,0,0");
    assert_eq!(vm.document.nodes[0].attrs["seam"], "true");
}

#[test]
#[cfg(feature = "media")]
fn packed_geometry_is_charged_before_expansion_at_the_field() {
    use crate::builtins::TypedArray;
    use std::rc::Rc;
    for (field, kind, width) in [("vertices", 'd', 8), ("faces", 'I', 4)] {
        for metric in ["steps", "allocation", "array"] {
            let mut options = Options::default();
            assert!(options.limits.set(metric, 4096));
            let mut vm = Execution::new(options);
            let mut packed = Value::Typed(Rc::new(TypedArray {
                kind,
                data: vec![0; 6000 * width].into(),
            }));
            let err = vela_stdlib::binding::unpack(&mut vm, field, &mut packed, 71).unwrap_err();
            assert_eq!(err.code, "E_BUDGET");
            assert_eq!(err.at, 71);
            assert_eq!(err.details["budget"]["metric"], metric);
            assert!(matches!(packed, Value::Typed(_)));
        }
    }
}

#[cfg(feature = "spatial")]
#[test]
fn packed_mesh_matches_records_and_validates_fields() {
    use crate::{builtins::TypedArray, Output};
    use std::rc::Rc;
    let packed = |kind, xs: &[f64]| {
        Value::Typed(Rc::new(TypedArray {
            kind,
            data: xs
                .iter()
                .flat_map(|&x| match kind {
                    'I' => (x as u32).to_ne_bytes().to_vec(),
                    'H' => (x as u16).to_ne_bytes().to_vec(),
                    'f' => (x as f32).to_ne_bytes().to_vec(),
                    _ => x.to_ne_bytes().to_vec(),
                })
                .collect::<Vec<_>>()
                .into(),
        }))
    };
    let plain = r#"const g={vertices:[[0,0,0],[1,0,0],[1,1,0],[0,1,0]],
        faces:[[0,1,2],[0,2,3]],edges:[[1,0],[2,3]],uv:[[0,0],[1,0],[1,1],[0,1]],groups:[1,0]};"#;
    let render = |shape: Option<Value>, attrs: &str| {
        let mut vm = Execution::new(Options::default());
        let setup = if let Some(g) = shape {
            vm.globals.define("g", g, false);
            ""
        } else {
            plain
        };
        vm.compile(
            Output::SVG,
            &format!(
                r#"vela! 0.9; import * as d from "std:3d";
          function stage(children,**view){{ d.scene(view,children) }}
          function mesh3(vertices,faces,**attrs){{ d.mesh({{vertices,faces}},attrs) }}
          {setup} svg! {{ stage! {{ mesh3! {attrs} stroke=navy; }} }}"#
            ),
        )
    };
    let shape = |field: &str, value: Value| {
        let mut fields = indexmap::indexmap! {
            "vertices".into()=>packed('f',&[0.,0.,0.,1.,0.,0.,1.,1.,0.,0.,1.,0.]),
            "faces".into()=>packed('I',&[0.,1.,2.,0.,2.,3.]),
            "edges".into()=>packed('H',&[1.,0.,2.,3.]),
            "uv".into()=>packed('d',&[0.,0.,1.,0.,1.,1.,0.,1.]),
            "groups".into()=>packed('I',&[1.,0.])
        };
        if !field.is_empty() {
            fields.insert(field.into(), value);
        }
        Value::object(fields)
    };
    let texture = r#"...$g texture=$(fragment {rect! 0 0 1 1 fill=teal;})"#;
    for attrs in [
        texture,
        r##"$(g.vertices) $(g.faces) edges=$(g.edges) groups=$(g.groups) materials=$(["#abc","#f00"])"##,
        r#"$(g.vertices) $(g.faces) edges=$(g.edges) mode=wireframe transform="translate(2 0 0) scale(-1 1 1)""#,
    ] {
        let expected = render(None, attrs).unwrap();
        assert_eq!(
            render(Some(shape("", Value::Null)), attrs).unwrap(),
            expected
        );
        assert_eq!(
            render(
                Some(shape(
                    "groups",
                    Value::array(vec![Value::Num(1.), Value::Num(0.)])
                )),
                attrs
            )
            .unwrap(),
            expected
        );
    }
    for (field, kind, xs, msg) in [
        ("vertices", 'I', &[1., 2., 3.][..], "Float32Array"),
        ("vertices", 'f', &[1., 2.], "multiple of 3"),
        ("vertices", 'd', &[1e25, 0., 0.], "1e24"),
        ("faces", 'f', &[0., 1., 2.], "Uint16Array"),
        ("faces", 'I', &[0., 1.], "multiple of 3"),
        ("faces", 'I', &[0., 1., 0.], "repeat"),
        ("faces", 'I', &[0., 1., 4294967295.], "integer"),
        ("faces", 'I', &[0., 1., 2., 0., 1., 4.], "integer"),
        ("edges", 'I', &[0.], "multiple of 2"),
        ("edges", 'I', &[1., 3.], "belong to a face"),
        ("groups", 'H', &[0.], "per face"),
        ("groups", 'd', &[1., 0.], "Uint16Array"),
        ("uv", 'f', &[0., 1., 0.], "multiple of 2"),
        ("uv", 'f', &[0., 1.], "per vertex"),
        ("uv", 'f', &[0., 0., 1., 0., 1., 1., 0., 2.], "in [0,1]"),
    ] {
        let err = render(Some(shape(field, packed(kind, xs))), texture).unwrap_err();
        assert_eq!(err.code, "E_3D");
        assert!(err.message.contains(msg), "{field}: {err:?}");
    }
}
