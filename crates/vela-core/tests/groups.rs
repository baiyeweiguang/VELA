//! Local namespaces must survive expansion, projection, verification and observation.
use vela_core::{
    render::raster,
    scene::{output, CancelToken, FrameSpec, Stats, Time},
    Error, Execution, Options, Output,
};

fn svg(source: &str) -> Result<String, Error> {
    let mut vm = Execution::new(Options {
        check: true,
        strict_refs: true,
        ..Default::default()
    });
    vm.compile(Output::SVG, source)
        .map(|s| String::from_utf8(s).unwrap())
}

#[test]
fn repeated_macros_keep_local_references_and_anchors() {
    let source = r##"vela! 0.9;
macro wheel() {
  use! "#mark" fill="url(#ink)";
  defs! {
    linearGradient! id=ink {stop! 0 red; stop! 1 blue;}
    circle! 0 0 2 id=mark;
  }
  circle! 1 2 1 id=hub;
  g! id=inner { use! "#mark" style="stroke:url('#ink')"; }
}
svg! "0 0 80 40" {
  g! id=rear transform="translate(10 15)" {wheel();}
  g! id=front transform="translate(50 15)" {wheel();}
  use! "#rear.hub";
}
verify! { svg.has("rear.hub"); svg.has("front.hub"); }
verify! artifact {
  @rear.hub(0)*[1,2] = [11,17];
  @front.hub(0)*[1,2] = [51,17];
  @rear.inner(0)*[0,0] = [10,15];
}"##;
    let xml = svg(source).unwrap();
    for g in ["rear", "front"] {
        assert_eq!(
            xml.matches(&format!(r##"href="#{g}--mark""##)).count(),
            2,
            "{xml}"
        );
        assert!(xml.contains(&format!("url(#{g}--ink)")), "{xml}");
        assert!(xml.contains(&format!("url('#{g}--ink')")), "{xml}");
    }
    assert!(xml.contains(r##"href="#rear--hub""##), "{xml}");
    let err = svg(&source.replace("#rear.hub", "#hub")).unwrap_err();
    assert_eq!(err.code, "E_REFERENCE");
    assert!(err.message.contains("Ambiguous"));
}

#[test]
fn local_names_shadow_ancestors_and_keep_properties_distinct() {
    let source = r##"vela! 0.9;
svg! "0 0 80 40" width=80 height=40 {
  circle! 7 8 2 id=hub;
  g! id=rear {
    g! id=inner {use! "#hub";}
    circle! 4 5 2 id=hub;
    circle! 6 9 3 id=x;
  }
  use! "#hub";
}
verify! artifact {
  @rear.hub(0).x = 4;
  @rear.hub.r = 2;
  @("rear.x")(0).center = [6,9];
  @hub(0).center = [7,8];
}"##;
    let xml = svg(source).unwrap();
    assert!(xml.contains(r##"href="#rear--hub""##), "{xml}");
    assert!(xml.contains(r##"href="#hub""##), "{xml}");
    assert_eq!(
        svg(&source.replace("id=hub;", "id=rear--x;"))
            .unwrap_err()
            .code,
        "E_REFERENCE"
    );
}

#[test]
fn inspect_carries_the_inherited_name_and_composed_matrix() {
    let source = r#"vela! 0.9;
svg! "0 0 80 40" width=80 height=40 {
  g! id=bike transform="translate(10 15)" {
    g! id=rear transform="scale(2)" {circle! 1 2 1;}
    g! id=front transform="translate(20 0)" {circle! 1 2 1 id=hub;}
  }
}"#;
    let program = Execution::new(Options::default())
        .compile(Output::scene(Time::default()), source)
        .unwrap();
    let scene = program
        .instantiate(Time::default(), &mut Stats::default())
        .unwrap();
    let items = raster::inspect(
        &scene,
        &FrameSpec {
            at: Time::default(),
            viewport_px: [160, 80],
            roi_px: None,
        },
        &CancelToken::default(),
    )
    .unwrap();
    assert_eq!(items[0].id.as_deref(), Some("rear"));
    assert_eq!(items[0].transform_px, Some([4., 0., 0., 4., 20., 30.]));
    assert_eq!(items[1].id.as_deref(), Some("hub"));
    assert!(output::svg(&scene).unwrap().contains("id=\"hub\""));
}

#[test]
fn projected_group_id_is_not_inherited_as_a_shape_attribute() {
    let source = r#"vela! 0.9;
import * as d from "std:3d";
function axle(options,children=[]){d.group(options,[d.line({x1:0,y1:0,z1:0,x2:2,y2:1,z2:0,stroke:"black",fill:"none",id:"rod"}),d.point({x:0,y:0,z:0,id:"pin"}),...children])}
svg! "0 0 100 100" { d.scene! camera=$({eye:[0,0,10],mode:"ortho",fx:10,fy:10,cx:50,cy:50}) {
    axle! $({id:"rear"}) {d.group! options=$({id:"mount"}) {d.group! options=$({id:"seat"}) {}}}
    axle! $({id:"front",transform:"translate(2 0 0)"});
} }"#;
    let xml = svg(source).unwrap();
    for id in [
        "rear",
        "rear--rod",
        "rear--pin",
        "mount",
        "seat",
        "front",
        "front--rod",
        "front--pin",
    ] {
        assert_eq!(xml.matches(&format!(r#"id="{id}""#)).count(), 1, "{xml}");
    }
}

#[test]
fn svg_import_preserves_local_and_foreign_identities() {
    use vela_core::delivery::media::{import_svg, read_xml, xml::equivalent};
    let scoped = r##"<svg xmlns="http://www.w3.org/2000/svg"><g id="bike"><g><g id="bike--rear"><circle id="bike--rear--hub"/><use href="#bike--rear--hub"/></g></g></g></svg>"##;
    let foreign = scoped.replace("bike--rear--hub", "hub");
    for (input, asset) in [(scoped, false), (foreign.as_str(), false)] {
        let source = import_svg(input.as_bytes(), true).unwrap();
        assert_eq!(source.contains("raw-svg!"), asset, "{source}");
        let xml = svg(&source).unwrap();
        assert!(equivalent(
            &read_xml(input.as_bytes()).unwrap(),
            &read_xml(xml.as_bytes()).unwrap()
        ));
    }
}

#[test]
fn scoped_css_and_timing_keep_visible_targets() {
    let src = r##"vela! 0.9;
 svg! "0 0 20 10" width=20 height=10 {
 style! {|#a, #unused{fill:red} #solo{fill:#abc}|}
 g! id=p {circle! 5 5 4 id=a begin="a.click" end="a.end";circle! 0 0 1 id=solo;}
 g! id=q {circle! 15 5 4 id=a;}
 use! "#p.solo";
 }"##;
    let xml = svg(src).unwrap();
    for item in [
        r#"id="solo""#,
        r##"href="#solo""##,
        "p--a.click",
        "p--a.end",
        "#solo{fill:#abc}",
    ] {
        assert!(xml.contains(item), "{xml}");
    }
    let scene = Execution::new(Options {
        strict_refs: true,
        ..Default::default()
    })
    .compile(Output::scene(Time::default()), src)
    .unwrap();
    let (_, rgba) = scene
        .frame(Time::default(), Some([20, 10]), None, &mut Stats::default())
        .unwrap();
    for x in [5, 15] {
        let i = 4 * (100 + x);
        assert_eq!(&rgba.pixels[i..i + 4], &[255, 0, 0, 255], "{xml}");
    }
}

#[test]
fn quantified_claims_keep_qualified_paths_for_unique_ids() {
    let src = r#"vela! 0.9; duration! 2s;
    svg! "-50 -50 100 100" {
        g! id=drive transform=$(rotate(180*time)) {
            g! id=arm transform="translate(25 0)" {circle! 0 0 3;}
            g! id=pin {circle! 25 0 1;}
        }
    }
    verify! artifact { ∀ t ∈ [0,2], ‖@drive.arm*[0,0]-@drive.pin*[25,0]‖ ≤ .01; }"#;
    let xml = svg(src).unwrap();
    assert!(xml.contains(r#"id="arm""#));
    assert!(xml.contains(r#"id="pin""#));
    assert_eq!(
        svg(&src.replace("25 0)", "26 0)")).unwrap_err().code,
        "E_VERIFY"
    );
}
