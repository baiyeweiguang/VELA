//! Native observations. Project path checks and atomic publication are shared
//! with other exports. Only the final compression step spawns an encoder.
use super::*;
use std::process::{Command, Stdio};
use vela_core::scene::{output, seconds, source_error, Frame, FrameSpec, SceneProgram, Stats};

#[allow(clippy::too_many_arguments)]
pub(super) fn write(
    io: &mut Io,
    vm: &mut Execution,
    source: &vela_core::Program,
    common: &Link,
    program_hash: Option<&str>,
    view: args::View,
    path: &Path,
    format: &str,
    start: f64,
    duration: Option<f64>,
    fps: u16,
) -> Result<()> {
    let as_json = common.input.json_errors;
    vm.options.svg_only = format != "mp4";
    let at = report_result(io, vm, seconds(start), as_json)?;
    let target = vela_core::Output::scene(at);
    let compiled = vm.run_program(
        if format == "svg" {
            target.preserve_svg()
        } else {
            target
        },
        source,
    );
    let program = report_result(io, vm, compiled, as_json)?;
    let text = source.source();
    let convert = |e| source_error(text, e);
    let mut stats = Stats::default();

    let result = (|| -> vela_core::Result<_> {
        let mut meta = json!({"format":format,"at":at,"backend":"cpu","precision":"ordered","verification":"not_run"});
        let (kind, data) = if format == "svg" {
            let svg = program.svg(at, &mut stats).map_err(convert)?;
            meta["backend"] = "vector".into();
            meta["precision"] = "static".into();
            ("svg", svg)
        } else {
            let (spec, frame) = program
                .frame(at, view.viewport, view.roi, &mut stats)
                .map_err(convert)?;
            meta["viewport_px"] = json!(spec.viewport_px);
            meta["roi_px"] = json!(spec.region().map_err(convert)?);
            if format == "png" {
                ("png", output::png(&frame).map_err(convert)?)
            } else {
                let [_, _, w, h] = spec.region().map_err(convert)?;
                let (wav, info) =
                    media::prepare_native_video(vm, [w, h], &vm.timing(), start, duration, fps)?;
                let bytes = encode(&program, frame, &spec, &info, &wav, text, vm, &mut stats)?;
                meta["clip"] = json!(info);
                meta["precision"] = "sampled-h264-yuv420p".into();
                ("mp4", bytes)
            }
        };
        if kind == "svg" && data.len() > vm.budget.limits.output {
            return Err(vm.budget.exceeded(0, "output", data.len()));
        }
        Ok((kind, data, meta))
    })();
    let (kind, data, mut info) = report_result(io, vm, result, as_json)?;
    for w in &vm.trace.warnings {
        report(io, vm, w, "warning", as_json)
    }
    if vm.has_artifact_claims() {
        let warning = Error::new(
            0,
            "W_ARTIFACT_SCOPE",
            "This observation does not verify whole-work artifact claims. Use vela check or export the full work",
        );
        report(io, vm, &warning, "warning", as_json);
    }
    let mut files = vec![File::new(kind, path.to_owned(), &data)];
    let manifest;
    if let Some(p) = &common.manifest {
        info["files"][kind] = files[0].info();
        let mut meta = if kind == "svg" {
            // The VM was bound at this exact instant. Reuse its expansion
            // frames and hash the delivered snapshot without running it again.
            let mut meta = vm.manifest(&data);
            manifest_source(vm, &common.input, program_hash, &mut meta);
            meta
        } else {
            json!({"source":common.input.filename(),"source_sha256":hash(text.as_bytes())})
        };
        meta["export"] = info;
        meta["stats"] = json!(stats);
        manifest = serde_json::to_vec_pretty(&meta)?;
        files.push(File::new("manifest", p.clone(), &manifest));
    }
    let total = files.iter().map(|f| f.data.len()).sum::<usize>();
    if total > vm.budget.limits.export_bytes {
        return report_result(
            io,
            vm,
            Err(vm.budget.exceeded(0, "export_bytes", total)),
            as_json,
        );
    }
    let result = publish(io, &files);
    report_result(io, vm, result, as_json)
}

#[allow(clippy::too_many_arguments)]
fn encode(
    program: &SceneProgram,
    first: Frame,
    spec: &FrameSpec,
    info: &media::VideoClip,
    wav: &[u8],
    text: &str,
    vm: &Execution,
    stats: &mut Stats,
) -> vela_core::Result<Vec<u8>> {
    let convert = |e| source_error(text, e);
    let io = |e: io::Error| Error::new(0, "E_EXPORT_IO", format!("FFmpeg export failed ({e})"));
    let dir = tempfile::tempdir().map_err(io)?;
    let video = dir.path().join("movie.mp4");
    let fps = u32::from(info.fps);
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{}x{}", info.width, info.height),
            "-framerate",
            &fps.to_string(),
            "-i",
            "pipe:0",
        ]);
    if !wav.is_empty() {
        fs::write(dir.path().join("audio.wav"), wav).map_err(io)?;
        ffmpeg.args(["-i", "audio.wav", "-c:a", "aac", "-b:a", "192k"]);
    }
    let mut child = ffmpeg
        .args([
            "-c:v",
            "libx264",
            "-crf",
            "15",
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p",
            "-movflags",
            "+faststart",
            "-fs",
            &vm.budget.limits.export_bytes.saturating_add(1).to_string(),
            "movie.mp4",
        ])
        .spawn()
        .map_err(io)?;
    let sent = (|| -> vela_core::Result<()> {
        let mut input = child.stdin.take().unwrap();
        for i in 0..info.video_frames {
            let at = spec.at.offset(i, fps).map_err(convert)?;
            let current;
            let frame = if i == 0 {
                &first
            } else {
                current = program
                    .frame(at, Some(spec.viewport_px), spec.roi_px, stats)
                    .map_err(convert)?
                    .1;
                &current
            };
            // Premultiplied RGB is exactly the color over opaque black.
            input.write_all(&frame.pixels).map_err(io)?;
        }
        Ok(())
    })();
    if sent.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(io)?;
    sent?;
    if !status.success() {
        return Err(Error::new(
            0,
            "E_EXPORT_IO",
            "FFmpeg could not encode H.264",
        ));
    }
    let size = fs::metadata(&video).map_err(io)?.len() as usize;
    if size > vm.budget.limits.export_bytes {
        return Err(vm.budget.exceeded(0, "export_bytes", size));
    }
    fs::read(video).map_err(io)
}
