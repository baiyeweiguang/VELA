//! Reconcile typed outputs with the retained stream in the same paint order.
//! An observation never writes into the shared template or any sibling pose.
use super::*;

impl Instance {
    // A fully typed document normally pays nothing for partitioning. On
    // the first guard failure, bind the same region plan as a mixed program
    // and measure its debits once. Later failures need only the residual VM.
    pub(super) fn deopt(
        &self,
        at: Time,
        cache: &DrawCache,
        cancel: &CancelToken,
        stats: &mut Stats,
        view: Option<View>,
    ) -> Result<Pose> {
        if let Some(plan) = self.refinement.get() {
            return plan.at(at, cache, cancel, stats, view);
        }
        let ranges = (!self.binding.vector_export && self.binding.facts.inputs.time())
            .then(|| self.program.entry())
            .and_then(|program| {
                crate::runtime::draw::regions::partition(
                    program,
                    Some(self.program.graph()),
                    &self.binding,
                    self.options.limits.nodes.saturating_sub(1),
                )
            });
        if let Some(regions) = ranges.filter(|p| p.ranges.len() > 1) {
            let plan = self.evaluate(at, None, cancel, stats, Some((Arc::new(regions), vec![])))?;
            // Never publish partial binding state after cancellation.
            cancel.check()?;
            let plan = self.refinement.get_or_init(|| Box::new(plan));
            stats.add("numeric_refinements", 1);
            return plan.at(at, cache, cancel, stats, view);
        }
        stats.add("numeric_deopts", 1);
        self.sample(at, None, cancel, stats)
    }

    pub(super) fn mixed(
        &self,
        at: Time,
        cache: &DrawCache,
        cancel: &CancelToken,
        stats: &mut Stats,
        view: Option<View>,
    ) -> Result<Pose> {
        let regions = self.binding.regions.as_ref().unwrap();
        let mut outputs = Vec::with_capacity(self.slots.len());
        let mut replay = regions.time && at != self.at;
        let view = view.filter(|_| self.retained().can_prune_regions(replay));
        for part in regions.ranges.iter().take(self.slots.len()) {
            match part
                .kernel
                .instantiate(&self.options.params, at, cache, cancel, stats, view)
            {
                Ok(scene) => {
                    stats.add("numeric_regions", 1);
                    outputs.push(Some(scene.nodes));
                }
                Err(e) if guard_failed(&e) => {
                    // A failing region returns to its own instructions. Other
                    // ranges retain their plans, slots and current captures.
                    stats.add("numeric_deopts", 1);
                    outputs.push(None);
                    replay = true;
                }
                Err(e) => return Err(e),
            }
        }
        let replayed;
        let plan = if replay {
            stats.add("residual_replays", 1);
            let costs = self
                .slots
                .iter()
                .zip(&outputs)
                .map(|(slot, output)| output.as_ref().map(|_| slot.cost.clone()))
                .collect();
            replayed = match self.evaluate(at, None, cancel, stats, Some((regions.clone(), costs)))
            {
                Err(e) if e.code == "E_BUDGET" => {
                    cancel.check()?;
                    return self.sample(at, None, cancel, stats);
                }
                result => result?,
            };
            &replayed
        } else {
            self
        };
        let mut pose = plan.retained().pose(at, cancel)?;
        if plan.slots.iter().any(|s| s.insert == usize::MAX) {
            // A newly active document-wide stylesheet, animation or
            // compositing effect can see every sibling. Reconcile the
            // whole document, never paint an incomplete layer.
            return self.sample(at, None, cancel, stats);
        }
        splice(&mut pose, &plan.slots, &outputs, cancel)?;
        Ok(pose)
    }
}

pub(super) fn guard_failed(e: &Error) -> bool {
    matches!(
        e.code.as_str(),
        "E_NUMERIC" | "E_RANGE" | "E_SCENE" | "E_LIMIT"
    )
}

fn splice(
    pose: &mut Pose,
    slots: &[Slot],
    outputs: &[Option<SceneNodes>],
    cancel: &CancelToken,
) -> Result<()> {
    if slots.is_empty() {
        return Ok(());
    }
    let [root] = Arc::<[Node]>::make_mut(&mut pose.scene.nodes) else {
        unreachable!("region root")
    };
    let NodeKind::Group(children) = &mut root.kind else {
        unreachable!("numeric region under SVG")
    };
    let mut merged = columns::SequenceBuilder::default();
    let mut start = 0;
    for slot in slots {
        cancel.check()?;
        merged.retain(children, start..slot.insert);
        merged.append(outputs[slot.region].as_ref().unwrap());
        start = slot.insert + slot.replace;
    }
    merged.retain(children, start..children.len());
    *children = merged.finish();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Output;

    fn program(text: &str, numeric: bool) -> SceneProgram {
        Execution::new(Options {
            numeric,
            modules_enabled: true,
            ..Default::default()
        })
        .compile(Output::scene(Time(0, 1)), text)
        .unwrap()
    }

    const RUN: &str = "for(let i=0;i<128;i++){ circle! $(i%16+k) $(Math.floor(i/16)+2) 1; }";

    const SHIFTED: &str = r#"vela! 0.9; // 不在原点
        svg! "-384 16 768 32" {
            g! opacity=.65 {
                for(let i=0;i<768;i++) {
                    rect! $(i-384+time) $(18+i%8) 3 8 fill=blue stroke=red stroke-width=1.5;
                }
            }
        }"#;

    #[test]
    fn translated_columns_keep_root_order_pixels_and_locations() {
        let mixed = SHIFTED.replace(
            "g! opacity",
            r#"
            defs! { clipPath! id=c { rect! -136 22 18 20; } }
            path! "M-148 30h24v10h-24Z" fill=green;
            g! opacity"#,
        );
        let mixed = format!(
            r#"{}
            circle! -124 30 12 fill=red clip-path="url(#c)";
        }}"#,
            mixed.strip_suffix('}').unwrap()
        );
        for source in [SHIFTED, &mixed] {
            let fast = program(source, true);
            let slow = program(source, false);
            for (at, viewport) in [(Time(1, 8), [768, 32]), (Time(5, 4), [1024, 48])] {
                let roi = [250, 3, 21, 28];
                let mut stats = Stats::default();
                let (spec, crop) = fast
                    .frame(at, Some(viewport), Some(roi), &mut stats)
                    .unwrap();
                assert_eq!(stats.0["numeric_regions"], 1);
                assert!(stats.0["scene_nodes_skipped"] > 100, "{stats:?}");
                let render = |p: &SceneProgram, region| {
                    p.frame(at, Some(viewport), region, &mut Stats::default())
                        .unwrap()
                        .1
                };
                assert!(crop == render(&slow, Some(roi)));
                let full = render(&slow, None);
                assert!(full == render(&fast, None));
                let [x, y, w, h] = roi;
                for j in 0..h {
                    let start = ((y + j) * viewport[0] + x) * 4;
                    assert_eq!(
                        crop.pixels[(j * w * 4) as usize..((j + 1) * w * 4) as usize],
                        full.pixels[start as usize..(start + w * 4) as usize]
                    );
                }
                let inspect = |p: &SceneProgram| {
                    let scene = p.instantiate(at, &mut Stats::default()).unwrap();
                    raster::inspect(&scene, &spec, &CancelToken::default())
                        .unwrap()
                        .into_iter()
                        .map(|c| (c.origin, c.bounds_px))
                        .collect::<Vec<_>>()
                };
                let hits = inspect(&fast);
                assert!(hits
                    .iter()
                    .any(|(i, _)| *i == source.find("rect! $(").unwrap()));
                assert_eq!(hits, inspect(&slow));
                assert!(
                    fast.svg(at, &mut Stats::default()).unwrap()
                        == slow.svg(at, &mut Stats::default()).unwrap()
                );
            }
        }
    }

    #[test]
    fn translated_regions_preserve_binding_errors() {
        for body in [
            "circle! $time 3 -1;",
            "rect! $time 2 4 -8;",
            "circle! $time 4 2 stroke=red stroke-width=-1;",
            "circle! $time 3 -1; rect! 4 0 -1 3;",
        ] {
            let source = format!(r#"vela! 0.9; svg! "-10 0 20 20" {{ {body} }}"#);
            let failure = |numeric| {
                let mut vm = Execution::new(Options {
                    numeric,
                    ..Default::default()
                });
                let err = vm
                    .compile(Output::scene(Time::default()), &source)
                    .err()
                    .unwrap();
                (err.code, err.at, err.message)
            };
            assert_eq!(failure(true), failure(false));
        }
    }

    #[test]
    fn translated_regions_keep_guards_errors_and_cancellation() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let at = Time(1, 1);
        let roi = Some([10, 1, 23, 28]);
        for field in [r#"width=1536"#, r#"transform="translate(4 0)""#] {
            let text = SHIFTED.replace("32\" {", &format!("32\" {field} {{"));
            let fast = program(&text, true);
            assert!(fast.plan.binding.kernel.is_none());
            assert!(fast.plan.binding.regions.is_none());
        }
        let animation = SHIFTED.replace(
            "g! opacity",
            r#"
            g! transform=$(translate(time,0)) { rect! -368 20 10 10 fill=green; }
            g! opacity"#,
        );
        let mut stats = Stats::default();
        let frame = program(&animation, true)
            .frame(at, None, roi, &mut stats)
            .unwrap();
        assert_eq!(stats.0["numeric_regions"], 1);
        assert_eq!(stats.0["scene_nodes_skipped"], 0);
        assert!(
            frame
                == program(&animation, false)
                    .frame(at, None, roi, &mut Stats::default())
                    .unwrap()
        );

        // A nonfinite coordinate outside the requested cell is still an error.
        let text = SHIFTED.replace("i-384+time", "i-384+1/(i+1-768*time)");
        let fast = program(&text, true);
        let slow = program(&text, false);
        let checks = AtomicUsize::new(0);
        let token = CancelToken::new(move || checks.fetch_add(1, Ordering::Relaxed) >= 3);
        let err = fast
            .plan
            .at(Time(5, 4), &fast.ports, &token, &mut Stats::default(), None)
            .err()
            .unwrap();
        assert_eq!(err.code, "E_CANCELLED");
        let error = |p: &SceneProgram| p.frame(at, None, roi, &mut Stats::default()).unwrap_err();
        assert_eq!(error(&fast), error(&slow));
        let after = |p: &SceneProgram| p.svg(Time(2, 1), &mut Stats::default()).unwrap();
        assert!(after(&fast) == after(&slow));
        let limited = |numeric| {
            let mut options = Options {
                numeric,
                ..Default::default()
            };
            options.limits.nodes = 640;
            let error = Execution::new(options)
                .compile(Output::scene(Time::default()), SHIFTED)
                .err()
                .unwrap();
            assert_eq!(error.code, "E_BUDGET");
            (error.at, error.message)
        };
        assert_eq!(limited(true), limited(false));
    }

    fn compare(source: &str, expect_replay: bool) {
        let fast = program(source, true);
        let slow = program(source, false);
        for n in [2, 0, 7, 1, 2] {
            let at = Time(n, 60);
            let mut stats = Stats::default();
            let (_, frame) = fast.frame(at, None, None, &mut stats).unwrap();
            let (_, reference) = slow.frame(at, None, None, &mut Stats::default()).unwrap();
            assert!(frame.pixels == reference.pixels, "{source} @ {n}");
            assert!(
                stats.0.contains_key("numeric_regions"),
                "{source} {stats:?}"
            );
            assert_eq!(
                stats.0.contains_key("residual_replays"),
                expect_replay && n != 0,
                "{source} @ {n} {stats:?}"
            );
        }
    }

    #[test]
    fn unrelated_visuals_keep_the_numeric_range() {
        for extra in [
            r#"path! "M0 0H10V10H0Z" fill=red;"#,
            r#"g! transform=$(translate(1,1)) {rect! -1 -1 10 10 fill=blue;}"#,
            r#"text! 1 12 font-size=8 {|vela|}"#,
            r#"defs! {filter! id=f {feGaussianBlur! stdDeviation=2;}} rect! 1 2 6 7 filter="url(#f)";"#,
            r#"sound! $(toPCM('1ms',s=>s*0.1));"#,
            r#"d.scene! camera=$({eye:[0,0,10],fx:10,fy:10}) {d.point! $({x:1,y:1,z:0,r:2,fill:"red"});}"#,
        ] {
            let s = format!(
                r#"vela! 0.9;import * as d from "std:3d";import {{pcm as toPCM}} from "std:audio";const k=Math.round(time*60); svg! "0 0 32 32" {{ {RUN} {extra} }}"#
            );
            compare(&s, false);
        }
    }

    #[test]
    fn dynamic_residual_preserves_paint_order_and_scope() {
        let s = format!(
            r#"vela! 0.9;svg! "0 0 32 32" {{
            const k=Math.round(time*60);
            {RUN}
            g! transform=$(translate(k,1)) {{rect! 1 1 7 10 fill=red;}}
            {RUN}
            path! "M0 0H5V5H0Z" fill=blue;
            {RUN}
        }}"#
        );
        compare(&s, true);
    }

    #[test]
    fn unrelated_bindings_and_imports_are_not_guard_inputs() {
        let s = format!(
            r#"vela! 0.9;import * as d from "std:3d";
            import {{box}} from "std:3d";
            const model=box(4,2,1);
            svg! "0 0 32 32" {{
                d.scene! camera=$({{eye:[0,0,10],fx:10,fy:10,orbit:time*15}}) {{
                    d.mesh! $({{...model,fill:"red"}});
                }}
                const k=Math.round(time*60);
                {RUN}
            }}"#
        );
        compare(&s, true);
    }

    #[test]
    fn one_guard_failure_keeps_the_other_loop_typed() {
        let s = format!(
            r#"vela! 0.9;
            const k=Math.round(time*60); svg! "0 0 32 32" {{
                {RUN}
                circle! $(1 / (1-time) > 0 ? 1 : 2) 12 3 fill=red;
                path! "M0 0H5V5H0Z" fill=blue;
            }}"#
        );
        let fast = program(&s, true);
        let slow = program(&s, false);
        for sec in [0, 1, 2, 1] {
            let at = Time(sec, 1);
            let mut stats = Stats::default();
            let (_, frame) = fast.frame(at, None, None, &mut stats).unwrap();
            let (_, reference) = slow.frame(at, None, None, &mut Stats::default()).unwrap();
            assert!(frame.pixels == reference.pixels);
            assert_eq!(
                stats.0.get("numeric_regions"),
                Some(&(if sec == 1 { 1 } else { 2 })),
                "{stats:?}"
            );
            assert_eq!(
                stats.0.contains_key("numeric_deopts"),
                sec == 1,
                "{stats:?}"
            );
        }
    }

    #[test]
    fn fully_numeric_deopt_reuses_the_same_partition() {
        let s = format!(
            r#"vela! 0.9;
            const k=Math.round(time*60); svg! "0 0 32 32" {{
                {RUN}
                circle! $(1 / (1-time) > 0 ? 1 : 2) 12 3 fill=red;
            }}"#
        );
        let fast = program(&s, true);
        let slow = program(&s, false);
        for (n, sec) in [0, 1, 2, 1].into_iter().enumerate() {
            let at = Time(sec, 1);
            let mut stats = Stats::default();
            let (_, frame) = fast.frame(at, None, None, &mut stats).unwrap();
            let (_, reference) = slow.frame(at, None, None, &mut Stats::default()).unwrap();
            assert!(frame.pixels == reference.pixels);
            assert_eq!(
                stats.0.contains_key("numeric_refinements"),
                n == 1,
                "{stats:?}"
            );
            assert_eq!(
                stats.0.contains_key("numeric_deopts"),
                sec == 1,
                "{stats:?}"
            );
            assert_eq!(
                stats.0.contains_key("numeric_regions"),
                sec == 1,
                "{stats:?}"
            );
        }
    }

    #[test]
    fn mixed_diagnostics_keep_unicode_source_locations_after_multiple_loops() {
        let s = format!(
            r#"vela! 0.9; // 起点
            const k=Math.round(time*60); svg! "0 0 32 32" {{
                {RUN}
                path! "M0 0H5V5H0Z" fill=blue;
                {RUN}
                circle! $(1 / (1-time)) 12 3 fill=red;
                {RUN}
            }}"#
        );
        let fast = program(&s, true);
        let slow = program(&s, false);
        let failure = |p: &SceneProgram| {
            let mut stats = Stats::default();
            let e = p
                .instantiate(Time(1, 1), &mut stats)
                .err()
                .expect("nonfinite coordinate");
            (e.code, e.origin, e.message)
        };
        assert_eq!(failure(&fast), failure(&slow));
        let mut stats = Stats::default();
        let a = fast.instantiate(Time(2, 1), &mut stats).unwrap();
        let b = slow.instantiate(Time(2, 1), &mut Stats::default()).unwrap();
        assert_eq!(output::svg(&a).unwrap(), output::svg(&b).unwrap());
        assert_eq!(stats.0.get("numeric_regions"), Some(&4), "{stats:?}");
    }

    #[test]
    fn mutable_captures_stay_in_the_original_scope() {
        let s = format!(
            r#"vela! 0.9;
            const k=Math.round(time*60); svg! "0 0 32 32" {{
                let x=k;
                {RUN}
                x+=2;
                circle! $x 9 4 fill=red;
                {RUN}
                x+=4;
                circle! $x 8 3 fill=blue;
            }}"#
        );
        compare(&s, true);
    }

    #[test]
    fn scan_rechecks_output_limits_when_decimal_width_grows() {
        let text = r#"vela! 0.9; let x=0; svg! "0 0 32 32" {
            for(let i=0;i<4;i++){x+=time*1.22222222222; circle! $x 2 1 fill="        red";}
        }"#;
        // Prepare at normal limits, then bind the same typed plan with a
        // small budget so the test exercises the bind guard, not eligibility.
        let mut prepared = Execution::new(Options::default());
        let linked = prepared.prepare(text).unwrap();
        linked.specialize(&mut prepared);
        let mut binding = std::mem::take(&mut prepared.binding);
        binding.freeze();
        assert!(binding.kernel.as_ref().unwrap().has_folds());
        let check = |numeric| {
            let mut options = Options {
                numeric,
                ..Default::default()
            };
            options.limits.output = 280;
            let mut vm = Execution::new(options);
            if numeric {
                vm.binding = binding.clone();
            }
            let program = vm.run_program(Output::scene(Time(0, 1)), &linked).unwrap();
            let error = program
                .instantiate(Time(1, 1), &mut Stats::default())
                .err()
                .unwrap();
            assert_eq!(error.code, "E_BUDGET");
            (error.origin, error.message)
        };
        assert_eq!(check(true), check(false));
    }

    #[test]
    fn document_wide_style_keeps_all_descendants() {
        let s = format!(
            r#"vela! 0.9;const k=Math.round(time*60); svg! "0 0 32 32" {{ {RUN} style! {{|circle{{fill:red}}|}} }}"#
        );
        let generic = program(&s, false);
        let mixed = program(&s, true);
        for n in [0, 3] {
            let render = |p: &SceneProgram| {
                p.frame(Time(n, 60), None, None, &mut Stats::default())
                    .unwrap()
                    .1
                    .pixels
            };
            assert!(render(&mixed) == render(&generic));
        }
    }
}
