//! Directly inject the immutable typed values produced by the Node bridge, so
//! none of the packed-data invariants require an installed JavaScript runtime.
use crate::{builtins::TypedArray, Options, Value, Vm};
use std::rc::Rc;

fn typed(kind: char, data: Vec<u8>) -> Value {
    Value::Typed(Rc::new(TypedArray { kind, data }))
}

fn samples(kind: char, data: &[f64]) -> Value {
    typed(
        kind,
        match kind {
            'f' => data
                .iter()
                .flat_map(|&x| (x as f32).to_ne_bytes())
                .collect(),
            'd' => data.iter().flat_map(|x| x.to_ne_bytes()).collect(),
            'H' => data
                .iter()
                .flat_map(|&x| (x as u16).to_ne_bytes())
                .collect(),
            'I' => data
                .iter()
                .flat_map(|&x| (x as u32).to_ne_bytes())
                .collect(),
            _ => unreachable!(),
        },
    )
}

fn source(body: &str) -> String {
    format!("!vela 0.7; import {{gain,sample,mix,envelope}} from \"std:audio\"; svg {{ {body} }}")
}

fn machine(pcm: Value, options: Options) -> Vm {
    let vm = Vm::new(options);
    vm.globals.define("pcm", pcm, false);
    vm
}

#[test]
fn packed_views_follow_the_number_iteration_and_identity_contracts() {
    let src = r#"!vela 0.7;
        const [a,...tail]=pcm;
        const {length,byteLength}=pcm;
        let total=0;
        for(const x of pcm){total+=x;}
        const data=Array.from(pcm,(n,i)=>n+i);
        svg values=$([a,tail.join("-"),length,byteLength,pcm[2],pcm[3]===undefined,
             total,data.join("-"),Object.keys(pcm).join("-"),[...pcm].length,
             pcm===pcm,pcm===copy,new Set([pcm,copy]).size,typeof pcm,
             Array.isArray(pcm),!!empty,empty.length].join(","));"#;
    for (kind, bytes) in [('f', 12), ('d', 24), ('H', 6), ('I', 12)] {
        let mut vm = machine(samples(kind, &[1., 2., 3.]), Options::default());
        vm.globals
            .define("copy", samples(kind, &[1., 2., 3.]), false);
        vm.globals.define("empty", samples(kind, &[]), false);
        let svg = String::from_utf8(vm.compile(src).unwrap()).unwrap();
        assert!(
            svg.contains(&format!(
                "1,2-3,3,{bytes},3,true,6,1-3-5,0-1-2,3,true,false,2,object,false,true,0"
            )),
            "{svg}"
        );
    }
}

#[test]
fn packed_views_are_immutable_and_opaque_in_text_and_diagnostics() {
    for stmt in [
        "pcm[0]=1;",
        "pcm.length=2;",
        "pcm.byteLength++;",
        "String(pcm);",
        "JSON.stringify({data:pcm});",
        "Number(pcm);",
    ] {
        let mut vm = machine(samples('I', &[8654321.]), Options::default());
        let error = vm.compile(&source(stmt)).unwrap_err();
        assert_eq!(error.code, "E_TYPE", "{stmt}");
        assert!(!serde_json::to_string(&error).unwrap().contains("8654321"));
    }
}

#[test]
fn packed_pcm_and_scalar_tables_resample_identically() {
    for kind in ['f', 'd'] {
        let data = samples(kind, &[-0., 0.3, -0.1, 0.25, -0.5, 0.7]);
        let mono = data.items().unwrap();
        let stereo = mono
            .chunks(2)
            .map(|xs| Value::array(xs.to_vec()))
            .collect::<Vec<_>>();
        for rate in [24000, 48000, 96000] {
            for (channels, table) in [(1, &mono), (2, &stereo)] {
                let mut packed = machine(data.clone(), Options::default());
                let mut scalar = machine(Value::array(table.clone()), Options::default());
                packed
                    .compile(&source(&format!(
                        "!sound $(13/sampleRate) $(sample(pcm,{rate},{channels}));"
                    )))
                    .unwrap();
                scalar
                    .compile(&source(&format!(
                        "!sound $(13/sampleRate) $(sample(pcm,{rate}));"
                    )))
                    .unwrap();
                assert_eq!(packed.audio.pcm, scalar.audio.pcm);
            }
        }
    }
}

#[test]
fn direct_reads_agree_with_stereo_render_and_interruptible_accounting() {
    let src = source(
        r#"
        const w=sample(pcm,24000,2), dt=1/sampleRate;
        !sound $(5*dt) $w;
        circle $(w(-dt)[0]) $(w(dt)[0]) $(w(3*dt)[1]);
    "#,
    );
    for kind in ['f', 'd'] {
        let pcm = samples(kind, &[0.5, -0.5, 0., 0.5]);
        let mut vm = machine(pcm.clone(), Options::default());
        let mut slow = machine(pcm, Options::default());
        slow.cancel = Some(Box::new(|| Ok(false)));
        let out = vm.compile(&src).unwrap();
        assert_eq!(out, slow.compile(&src).unwrap());
        assert!(String::from_utf8(out)
            .unwrap()
            .contains(r#"cx="0" cy="0.25" r="0.25""#));
        assert_eq!(
            vm.audio.events[0].pcm,
            [0.5, -0.5, 0.25, 0., 0., 0.5, 0., 0.25, 0., 0.]
        );
        assert_eq!(vm.audio.pcm, slow.audio.pcm);
        assert_eq!((vm.steps, vm.allocated), (slow.steps, slow.allocated));
    }
}

#[test]
fn large_inputs_borrow_the_original_bytes_and_reuse_readers() {
    let pcm = typed('f', vec![0; 4_000_000]);
    let mut options = Options::default();
    options.limits.allocation = 20_000;
    let mut vm = machine(pcm.clone(), options);
    for channels in [1., 2.] {
        let wave = super::construct(
            &mut vm,
            "sample",
            vec![pcm.clone(), Value::Num(48000.), Value::Num(channels)],
            0,
            1,
        )
        .unwrap();
        let (Some(super::Samples::Packed(borrowed, n)), Value::Typed(original)) =
            (&wave.data, &pcm)
        else {
            panic!()
        };
        assert_eq!(*n, channels as usize);
        assert!(Rc::ptr_eq(borrowed, original));
    }
    vm.compile(&source(
        "!sound $(2/sampleRate) $(sample(pcm,undefined,2));",
    ))
    .unwrap();
    assert_eq!(vm.audio.pcm, [0; 16]);
}

#[test]
fn precision_is_preserved_until_the_final_sample_is_written() {
    for rate in [44100, 48000] {
        let mut vm = machine(
            samples('d', &[0.5 + 2f64.powi(-30), 0.5].repeat(256)),
            Options {
                sample_rate: rate,
                ..Options::default()
            },
        );
        let svg = vm
            .compile(&source(
                r#"
            const w=sample(pcm), delta=mix(w,s=>-.5);
            !sound $(pcm.length/sampleRate) $(gain(delta,2**29));
            circle $((w(0)-.5)*2**30) 0 1;
        "#,
            ))
            .unwrap();
        assert!(String::from_utf8(svg).unwrap().contains(r#"cx="1""#));
        assert_eq!(vm.audio.events[0].pcm, [0.5, 0.].repeat(256));
    }
    let mut vm = machine(samples('d', &[2f64.powi(150)]), Options::default());
    vm.compile(&source(
        "!sound $(1/sampleRate) $(gain(sample(pcm),2**-151));",
    ))
    .unwrap();
    assert_eq!(vm.audio.events[0].pcm, [0.5]);
    let mut vm = machine(samples('d', &[0.25, 0.5, 0., 1e60]), Options::default());
    let err = vm
        .compile(&source("!sound 1ms $(sample(pcm,undefined,2));"))
        .unwrap_err();
    assert_eq!(err.code, "E_AUDIO_SAMPLE");
    assert_eq!(err.details["sample_index"], 1);
    assert_eq!(err.details["channel"], 1);
}

#[test]
fn packed_input_validation_precedes_visual_sampling_skip() {
    let pcm = samples('f', &[1., 0.]);
    let mut cases = vec![
        ("sample(pcm)", samples('d', &[])),
        ("sample(pcm)", samples('H', &[1., 0.])),
        ("sample(pcm)", samples('I', &[1., 0.])),
        ("sample(pcm,44100,2)", samples('f', &[1.])),
        ("sample(pcm,44100,1)", Value::array(vec![Value::Num(1.)])),
        (
            "sample(pcm,44100,2)",
            Value::array(vec![Value::array(vec![Value::Num(1.), Value::Num(0.)])]),
        ),
    ];
    for expr in [
        "sample(pcm,0)",
        "sample(pcm,1,2,1)",
        "envelope(pcm)",
        "sample(pcm,undefined,0)",
        "sample(pcm,undefined,3)",
        "sample(pcm,undefined,1.5)",
        "sample(pcm,undefined,true)",
        "sample(pcm,undefined,null)",
        "sample(pcm,undefined,NaN)",
    ] {
        cases.push((expr, pcm.clone()));
    }
    for (expr, data) in cases {
        let mut vm = machine(
            data,
            Options {
                svg_only: true,
                ..Options::default()
            },
        );
        assert_eq!(
            vm.compile(&source(&format!("!sound 1ms $({expr});")))
                .unwrap_err()
                .code,
            "E_TYPE",
            "{expr}"
        );
    }
}

#[test]
fn only_read_frames_and_interpolation_neighbours_must_be_finite() {
    for kind in ['f', 'd'] {
        for value in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            for channels in [1, 2] {
                let mut data = vec![0.; 3 * channels];
                *data.last_mut().unwrap() = value;
                for rate in [48000, 36000] {
                    for n in [2, 3] {
                        let mut vm = machine(samples(kind, &data), Options::default());
                        let result = vm.compile(&source(&format!(
                            "!sound $({n}/sampleRate) $(gain(sample(pcm,{rate},{channels}),.5));"
                        )));
                        assert_eq!(result.is_ok(), n == 2, "{kind} {channels} {rate} {n}");
                    }
                }
            }
        }
    }
}

#[test]
fn packed_cache_key_includes_sample_format_shape_and_contents() {
    let data = [0.25, 0.5, -0.25, 0.125];
    let waveform = |pcm: Value, channels| {
        let mut vm = Vm::new(Options::default());
        super::construct(
            &mut vm,
            "sample",
            vec![pcm, Value::Num(48000.), Value::Num(channels)],
            0,
            1,
        )
        .unwrap()
    };
    let key = |w: &super::Wave| w.cache_inputs().unwrap().0;
    let mono = waveform(samples('f', &data), 1.);
    let fingerprint = key(&mono);
    assert!(mono.fingerprint.get().is_some());
    assert_eq!(key(&mono), fingerprint);
    assert_eq!(key(&waveform(samples('f', &data), 1.)), fingerprint);
    assert_ne!(key(&waveform(samples('f', &data), 2.)), fingerprint);
    let same_bytes = data
        .iter()
        .flat_map(|x| (*x as f32).to_ne_bytes())
        .collect();
    assert_ne!(key(&waveform(typed('d', same_bytes), 1.)), fingerprint);
    assert_ne!(
        key(&waveform(samples('f', &[0., 0.5, -0.25, 0.125]), 1.)),
        fingerprint
    );
}

#[test]
fn direct_wave_readers_release_expired_state_without_losing_live_delay() {
    let mut vm = Vm::new(Options::default());
    let src = r#"!vela 0.7;
        import {delay} from "std:audio";
        svg {
            function probe(i){ const w=delay(s=>i,.1); return w(0); }
            const live=delay(s=>.25,1/sampleRate,0,1);
            live(0);
            for(let i=0;i<12;i++){ probe(i); }
            circle $(live(1/sampleRate)) 0 1;
        }"#;
    let svg = vm.compile(src).unwrap();
    assert!(String::from_utf8(svg).unwrap().contains(r#"cx="0.25""#));
    assert!(vm.audio.readers.is_empty());
}
