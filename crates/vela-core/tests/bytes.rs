//! Opaque byte values exercise the VM directly; no Node.js or filesystem fixture.
use vela_core::{Execution, Options, Value};

const PAYLOAD: &[u8] = b"private-data\0\xff";

fn compiler(options: Options, data: &[u8]) -> Execution {
    let vm = Execution::new(options);
    for (name, value) in [("data", data), ("other", data), ("empty", &[])] {
        vm.globals.define(name, Value::bytes(value.to_vec()), false);
    }
    vm
}

fn check(body: &str, expected: &str) {
    let src = format!("vela! 0.5; {body}");
    let output = compiler(Options::default(), PAYLOAD)
        .compile(vela_core::Output::SVG, &src)
        .unwrap();
    let svg = String::from_utf8(output).unwrap();
    assert!(svg.contains(&format!(r#"out="{expected}""#)), "{svg}");
}

#[test]
fn bytes_are_opaque_objects() {
    check(
        r#"
        function collect({source}, ...args) { return [source,...args]; }
        const items=collect({source:data}, empty);
        const {byteLength}=items[0];
        const sizes=items.map(x=>x.byteLength);
        svg! out=$([typeof data, !!empty, (empty||data)===empty, Array.isArray(data),
                   byteLength, sizes.join("-"), Object.keys(data).length].join(","));
    "#,
        "object,true,true,false,14,14-0,0",
    );
    check(
        "svg! out=$(JSON.stringify([data],(k,v)=>v===data?v.byteLength:v));",
        "[14]",
    );
}

#[test]
fn identity_for_equal_contents() {
    check(
        r#"
        let match=0;
        switch(data) {case other: break; case data: match=1;}
        const map=new Map([[data,1]]);
        const set=new Set([other,data,data]);
        svg! out=$([data===other, data===map.keys().next().value, map.has(other),
                   set.size, [data].includes(other), match].join(","));
    "#,
        "false,true,false,2,false,1",
    );
}

#[test]
fn warmed_closure_does_not_expand_the_payload() {
    let mut options = Options::default();
    options.limits.array = 2;
    options.limits.string = 16;
    options.limits.allocation = 16384;
    let src="vela! 0.5;function identity(x){return x;}for(let i=0;i<20;i++){identity(i);}svg! out=$(identity(data).byteLength);";
    let output = compiler(options, &vec![0; 1_000_000])
        .compile(vela_core::Output::SVG, src)
        .unwrap();
    assert!(String::from_utf8(output)
        .unwrap()
        .contains(r#"out="1000000""#));
}

#[test]
fn rejected_operations_do_not_expose_payloads() {
    for body in [
        "data[0]=1;",
        "data.byteLength++;",
        "data.extra=true;",
        "data.push(1);",
        "const x=data[0];",
        "const x=data.length;",
        "const [x]=data;",
        "const x=[...data];",
        "const x={...data};",
        "for(const x of data){}",
        "Array.from(data);",
        "String(data);",
        "Number(data);",
        "Math.abs(data);",
        "const x=data+1;",
        "const x=data<'a';",
        "const x=''+data;",
        "const x=`${data}`;",
        "const x={[data]:1};",
        "[data].join();",
        "JSON.parse(data);",
        "JSON.stringify(data);",
        "JSON.stringify({x:[data]});",
    ] {
        let mut vm = compiler(Options::default(), PAYLOAD);
        let err = vm
            .compile(vela_core::Output::SVG, &format!("vela! 0.5; {body} svg!;"))
            .unwrap_err();
        assert_eq!(err.code, "E_TYPE", "{body}");
        assert!(
            !vm.diagnostic(&err).to_string().contains("private-data"),
            "{body}"
        );
        assert!(vm.stack.is_empty());
    }
}
