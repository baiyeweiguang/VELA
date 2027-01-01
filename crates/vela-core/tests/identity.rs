//! Object identities and parent-local submissions are independent axes.
use vela_core::{frontend::format_source, Execution, Options, Output};
fn vm() -> Execution {
    Execution::new(Options::default())
}
fn portable(src: &str) -> String {
    let mut xml = None;
    for text in [
        src.to_string(),
        format_source(src, false).unwrap(),
        format_source(src, true).unwrap(),
    ] {
        let bytes = vm().compile(Output::SVG, &text).unwrap();
        let binary = vm().compile(Output::PROGRAM, &text).unwrap();
        let program = vm()
            .load_program(std::str::from_utf8(&binary).unwrap())
            .unwrap();
        assert_eq!(bytes, vm().run_program(Output::SVG, &program).unwrap());
        if let Some(old) = &xml {
            assert_eq!(&bytes, old)
        }
        xml = Some(bytes);
    }
    String::from_utf8(xml.unwrap()).unwrap()
}
#[test]
fn object_paths() {
    let xml = portable(
        r#"vela! 0.9;
 import {assert} from "std:error";
 function make(){return {key:42};}
 function pass(x){return x;}
 function rec(n){const a={};return n===0?[&a]:[&a,...rec(n-1)];}
 const a=make(), b=a, c=make(), k=&a, xs=[], f=()=>({}), g=()=>({});
 for(let i=0;i<4;i++){xs.push(make());}
 const frag=fragment {circle! 1 2 3;}, prim=circle(1,2,3);
 const ids=rec(2), path=new Path2D("M0 0L1 1");
 a.key=7;
 assert(k==&b && k!=&c && b.key===7 && (7&3)===3,"alias");
 assert(pass(k).child(1)!=k.child("1") && k.child(-1)==(&b).child(-1),"typed");
 assert(k.child("a").child("b")!=k.child("a/b"),"segments");
 assert(&xs==&pass(xs) && &xs[0]!=&xs[1] && &xs[2]!=&xs[3],"loop");
 assert(&f==&pass(f) && &f!=&g && &f()!=&f(),"closure");
 assert(&frag==&pass(frag) && &frag!=&prim && &prim==&pass(prim),"fragments");
 assert(&path==&pass(path) && ids[0]!=ids[1] && ids[1]!=ids[2],"recursion");
 svg! {emit! $prim key=$k;}
 "#,
    );
    assert!(!xml.contains("key="));
}
#[test]
fn no_scalar_coercion() {
    for bad in [
        "&1",
        "&true",
        "&null",
        "&undefined",
        "&'a'",
        "&k",
        "k+1",
        "2*k",
        "+k",
        "k&3",
        "k<k",
        "k.child(1.5)",
        "k.child(9007199254740992)",
        "k.child(true)",
        "k.child({})",
        "k.child()",
        "k.child(1,2)",
    ] {
        let code = format!("vela! 0.9;const a={{}}, k=&a,x={bad};svg!{{}}");
        assert_eq!(
            vm().compile(Output::SVG, &code).unwrap_err().code,
            "E_TYPE",
            "{bad}"
        );
    }
}
#[test]
fn local_keys_and_values() {
    let xml = portable(
        r#"vela! 0.9;
 import {inspect} from "std:fragment";
 import {assert} from "std:error";
 const c=circle(2,3,1);
 function Panel(children=[]){
    const p=children.placements;
    assert(children[0]===children[1],"aliases");
    assert(&children[0]==p[0].sourceIdentity && p[0].sourceIdentity==p[1].sourceIdentity && p[0].instanceIdentity!=p[1].instanceIdentity,"slots");
    fragment {g! {for(const v of children){emit! $v;}}}
 }
 function Dot(x){fragment {circle! $x 2 1;}}
 function read(key){return key;}
 const f=fragment {emit! $c;emit! $c;};
 const a=inspect(f), b=inspect(f);
 assert(read(key:4)===4 && a.sourceIdentity==&f,"root");
 assert(a.children[0].sourceIdentity==&c && a.children[1].sourceIdentity==&c,"source");
 assert(a.children[0].instanceIdentity!=a.children[1].instanceIdentity && b.children[0].instanceIdentity==a.children[0].instanceIdentity,"slots");
 svg! {Panel! key=p {emit! $c key=1; emit! $c key="1";} Dot! 2 key=$(&c);emit! $f key=pair;g! key=left{circle! 1 2 3 key=x;}g! key=right{circle! 2 2 3 key=x;}}
 "#,
    );
    assert_eq!(xml.matches("<circle").count(), 7);
    assert!(!xml.contains("key="));
}
#[test]
fn same_key_refreshes_source_and_keeps_instance() {
    let xml = portable(
        r#"vela! 0.9;
 import {inspect} from "std:fragment";
 import {assert} from "std:error";
 duration! 2s;
 const a=circle(1,2,3),b=circle(9,2,3);
 const f=fragment {emit! $(time<1?a:b) key=one;};
 const y=inspect(f,{time:1}).children[0],x=inspect(f,{time:0}).children[0];
 assert(x.sourceIdentity==&a && y.sourceIdentity==&b,"source");
 assert(x.instanceIdentity==y.instanceIdentity && x.geometry.cx===1 && y.geometry.cx===9,"stale");
 svg! {emit! $f;}
 "#,
    );
    assert!(xml.contains("attributeName=\"cx\""), "{xml}");
}
#[test]
fn reorder_changes_paint_order_without_swapping_geometry() {
    let xml = portable(
        r#"vela! 0.9; duration! 2s;svg! {for(const id of (time<1?[1,2]:[2,1])) {circle! $(id*10) 5 2 key=$id;}}"#,
    );
    assert!(xml.contains("attributeName=\"display\""));
    assert!(!xml.contains("attributeName=\"cx\""));
}
#[test]
fn duplicate_and_invalid_keys() {
    for k in ["a", "$(1)", "$(&q)", "$((&q).child(1))"] {
        let src = format!("vela! 0.9;const q={{}};svg! {{g! key={k};circle! 1 2 3 key={k};}}");
        let err = vm().compile(Output::SVG, &src).unwrap_err();
        assert_eq!(err.code, "E_DUP_KEY");
        assert!(err.at >= src.rfind("key=").unwrap());
    }
    for k in ["$(true)", "$({})", "$(1.5)", "$(9007199254740992)"] {
        let src = format!("vela! 0.9;svg! {{g! key={k};}}");
        assert_eq!(vm().compile(Output::SVG, &src).unwrap_err().code, "E_TYPE");
    }
}

#[test]
fn inspection_scopes_and_order() {
    portable(
        r#"vela! 0.9;
import {inspect} from "std:fragment";
import {assert} from "std:error";
duration! 2s;
const a=circle(1,2,1),b=circle(4,2,1);
const f=fragment {for(const v of (time<1?[a,b]:[b,a])){emit! $v key=$(&v);}};
const before=inspect(f,{time:0}).children,after=inspect(f,{time:1}).children;
assert(before[0].instanceIdentity==after[1].instanceIdentity && before[1].instanceIdentity==after[0].instanceIdentity,"sort");
const outer=fragment {g! key=left {emit! $a key=same;}g! key=right {emit! $a key=same;}};
const groups=inspect(outer).children;
assert(groups[0].children[0].instanceIdentity!=groups[1].children[0].instanceIdentity,"parents");
assert(inspect(a).children[0].sourceIdentity==&a && inspect(a).children[0].instanceIdentity!=inspect(b).children[0].instanceIdentity,"primitive");
svg! {emit! $a;}"#,
    );
}

#[test]
fn metadata_is_read_only() {
    for code in [
        "const c=circle(1,2,3);const s=inspect(c);s.children[0].sourceIdentity=0;svg!{}",
        "function Wrap(children){children.placements[0].instanceIdentity=0;fragment{g!;}}svg!{Wrap!{circle! 0 1 2;}}",
    ] {
        let src=format!(r#"vela! 0.9;import {{inspect}} from "std:fragment";{code}"#);
        assert_eq!(vm().compile(Output::SVG,&src).unwrap_err().code,"E_READONLY");
    }
}

#[test]
fn linked_library_preserves_order_and_does_not_capture_named_arguments() {
    let mut compiler = Execution::new(Options {
        modules: [(
            "ui.vela".into(),
            "vela! 0.9;export function Dot(x,y){fragment{circle! $x $y 1;}}".into(),
        )]
        .into(),
        ..Default::default()
    });
    let src = r#"vela! 0.9;import {Dot} from ui;let n=0;svg!{Dot! $(++n) key=$(++n) y=$(++n);}"#;
    let bytes = compiler.compile(Output::PROGRAM, src).unwrap();
    let p = vm()
        .load_program(std::str::from_utf8(&bytes).unwrap())
        .unwrap();
    let svg = String::from_utf8(vm().run_program(Output::SVG, &p).unwrap()).unwrap();
    assert!(svg.contains("cx=\"1\" cy=\"3\""), "{svg}");
    assert!(!svg.contains("key="));
}

#[cfg(feature = "spatial")]
#[test]
fn library_records_share_the_submission_contract() {
    let svg = portable(
        r#"vela! 0.9; import * as d from "std:3d";
 const a=d.point({x:1,y:2,z:3,r:2});
 svg! {d.scene! key=view camera=$({eye:[0,0,10],fx:20,fy:20}) {
   emit! $a key=$(&a); d.point! $({x:2,y:1,z:3,r:2}) key=right;
 }}"#,
    );
    assert_eq!(svg.matches("<circle").count(), 2);
    assert!(!svg.contains("key="));
}

#[test]
fn reordered_multi_root_fragments_keep_their_local_slots() {
    let xml = portable(
        r#"vela! 0.9;duration! 2s;
function Pair(x){fragment {circle! $x 2 1;circle! $x 5 1;}}
svg! {for(const id of (time<1?[1,2]:[2,1])) {Pair! $(id*10) key=$id;}}"#,
    );
    assert!(xml.contains("attributeName=\"display\""));
    assert!(!xml.contains("attributeName=\"cx\""));
}

#[test]
fn computed_metadata_does_not_depend_on_a_literal_property_name() {
    let xml = portable(
        r#"vela! 0.9;
function Parent(children){
  const alias=children, k="place"+"ments", a=alias[k];
  fragment {circle! $(a.length) 0 2;}
}
svg! {Parent! {circle! 1 2 3;}}"#,
    );
    assert!(xml.contains("cx=\"1\""));
}

#[test]
fn first_metadata_read_after_reordering_uses_the_submission_order() {
    portable(
        r#"vela! 0.9;
import {assert} from "std:error";
const a=circle(1,0,1),b=circle(2,0,1);
function read(x,k){return x[k];}
function Parent(children){
    const alias=children;
    children.reverse();
    const p=read(alias,"place"+"ments");
    assert(p===alias.placements && alias[0]===b && alias[1]===a,"alias");
    assert(p[0].sourceIdentity==&a && p[1].sourceIdentity==&b,"original positions");
    alias.pop();
    assert(p.length===2 && children.placements===p,"snapshot");
    fragment {circle! $(p.length) 0 1;}
}
svg! {Parent! {emit! $a;emit! $b;}}"#,
    );
}

#[test]
fn metadata_lookups_cross_module_and_destructuring_boundaries() {
    let mut compiler = Execution::new(Options {
        modules: [(
            "read.vela".into(),
            r#"vela! 0.9;export function count(xs){const {placements:p}=xs;return p.length;}"#
                .into(),
        )]
        .into(),
        ..Default::default()
    });
    let src = r#"vela! 0.9;import {count} from read;
function Panel(children){const alias=children;fragment {circle! $(count(alias)) 2 3;}}
svg! {Panel! {circle! 1 2 3;}}"#;
    let binary = compiler.compile(Output::PROGRAM, src).unwrap();
    let program = vm()
        .load_program(std::str::from_utf8(&binary).unwrap())
        .unwrap();
    let xml = String::from_utf8(vm().run_program(Output::SVG, &program).unwrap()).unwrap();
    assert!(xml.contains("cx=\"1\""), "{xml}");
}
