//! A frame request must not influence the contents of a sound track.
use vela_core::{scene::Time, Execution, Options, Output};

#[test]
fn waveform_rejects_values_derived_from_the_frame_clock() {
    for code in [
        "const x=time; svg! { sound! $(toPCM('1ms',s=>x*.1)); }",
        "const x=time; svg! { sound! $(toPCM('1ms',true ? (s=>x) : (s=>0))); }",
        "const x=time; const bank=[s=>x,s=>.2]; svg! { sound! $(toPCM('1ms',bank[1-1])); }",
        "const x=timeline(time,1); function level(){return x.progress;} svg! { sound! $(toPCM('1ms',s=>level())); }",
        "const x={now:time}; const tone=s=>x.now; svg! { sound! $(toPCM('1ms',tone)); }",
        "macro note(x){ sound! $(toPCM('1ms',s=>x)); } svg! {note(time);}",
        "const make=x=>s=>x; svg! { sound! $(toPCM('1ms',make(time))); }",
        "const make=()=>{const x=time; return s=>x;}; svg! { sound! $(toPCM('1ms',make())); }",
        "svg! { sound! $(toPCM('1ms',time>0?(s=>.1):(s=>.2))); }",
    ] {
        let source = format!("vela! 0.9; import {{pcm as toPCM}} from \"std:audio\"; {code}");
        for output in [Output::EXPORT, Output::PROGRAM] {
            let err = Execution::new(Options::default()).compile(output, &source).unwrap_err();
            assert_eq!(err.code, "E_STAGE", "{code} {err:?}");
            assert_eq!(err.details["observation_inputs"], serde_json::json!(["time"]));
            assert!(err.message.contains("frame time"), "{code} {err:?}");
        }
    }
}

#[test]
fn helpers_and_local_values_use_sample_time_independently_of_the_frame() {
    let mut reference = None;
    for wave in [
        "s=>time*.1",
        "true?(s=>time*.1):(s=>.2)",
        "[s=>sample()*.1,s=>.2][1-1]",
        "s=>[()=>sample()*.1,()=>.2][1-1]()",
        "s=>sample()*.1",
        "s=>{const now=time; return scale(now);}",
        "s=>{const x=sample(); const read=()=>x; return read()*.1;}",
        "named",
    ] {
        let source = format!(
            r#"vela! 0.9; import {{pcm as toPCM}} from "std:audio";
            function sample(){{return time;}}
            function scale(x){{return x*.1;}}
            const named=s=>scale(sample());
            svg! "0 0 10 10" {{circle! 5 5 1; sound! $(toPCM('2ms',{wave})) begin=1ms;}}"#
        );
        let mut vm = Execution::new(Options::default());
        let doc = vm.compile(Output::EXPORT, &source).unwrap();
        assert!(!vm.reads_time(), "{wave}");
        assert!(!String::from_utf8(doc).unwrap().contains("animate"));
        let pcm = reference.get_or_insert_with(|| vm.audio.pcm.clone());
        assert_eq!(*pcm, vm.audio.pcm, "{wave}");
        assert!(pcm.iter().any(|&x| x != 0));
        for t in [0, 1] {
            let mut vm = Execution::new(Options::default());
            vm.compile(Output::scene(Time(t, 1)), &source).unwrap();
            assert_eq!(*pcm, vm.audio.pcm, "{wave} @ {t}");
        }
    }
}

#[test]
fn sample_clock_in_a_named_helper_does_not_block_an_animated_svg() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
        duration! 2s;
        function level(){return time*.1;}
        const tone=s=>level();
        svg! "0 0 10 10" {circle! $time 5 1; sound! $(toPCM('1ms',tone));}"#;
    let mut vm = Execution::new(Options::default());
    let svg = String::from_utf8(vm.compile(Output::EXPORT, source).unwrap()).unwrap();
    assert_eq!(svg.matches("<animate ").count(), 1, "{svg}");
    assert!(svg.contains("attributeName=\"cx\""), "{svg}");
    assert!(vm.audio.pcm.iter().any(|&x| x != 0));
}

#[test]
fn sample_time_writes_do_not_escape_through_captures_or_aliases() {
    let source = r#"vela! 0.9; import {pcm as toPCM} from "std:audio";
        let n=1;
        const outer={items:[1]};
        const alias=outer.items;
        function step(){n=time; alias[0]=n; return n;}
        svg! {
            sound! $(toPCM('1ms',step));
            sound! $(toPCM(n/1000,step));
            for(let i=0;i<outer.items[0];i++){circle! $n 1 1;}
        }"#;
    let mut vm = Execution::new(Options::default());
    let svg = String::from_utf8(vm.compile(Output::SVG, source).unwrap()).unwrap();
    assert!(svg.contains("cx=\"1\""), "{svg}");
    assert!(!vm.reads_time());
}
