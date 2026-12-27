//! Standalone CLI. Validation and all staging precede publishing or stdout.
mod args;
mod locate;
mod optimize;
pub use optimize::optimize;
mod project;
mod token_count;
mod video;
mod visual;
use args::{Cli, Command, Common, Input};
use clap::Parser;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use unicode_width::UnicodeWidthStr;
use vela_core::{media, syntax, Error, Options, Vm};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

struct Io<'a> {
    arguments_only: bool,
    input: &'a mut dyn Read,
    output: &'a mut dyn Write,
    errors: &'a mut dyn Write,
}

/// Run the command line using process streams and native OS paths.
pub fn run(args: impl IntoIterator<Item = impl Into<OsString>>) -> i32 {
    let mut io = Io {
        arguments_only: false,
        input: &mut io::stdin(),
        output: &mut io::stdout(),
        errors: &mut io::stderr(),
    };
    dispatch(&mut io, args)
}

/// Support redirected streams in-process, for example in a Python notebook.
pub fn execute(args: Vec<String>, mut stdin: &[u8]) -> (i32, Vec<u8>, Vec<u8>) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut io = Io {
        arguments_only: false,
        input: &mut stdin,
        output: &mut out,
        errors: &mut err,
    };
    let code = dispatch(&mut io, args);
    (code, out, err)
}

/// Reproduce CLI usage handling for callers that distinguish argument errors
/// from file errors, without consuming stdin or executing a user program.
pub fn arguments(args: Vec<String>) -> Option<(i32, Vec<u8>, Vec<u8>)> {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut io = Io {
        arguments_only: true,
        input: &mut io::empty(),
        output: &mut out,
        errors: &mut err,
    };
    let code = dispatch(&mut io, args);
    if code == 0 && out.is_empty() {
        None
    } else {
        Some((code, out, err))
    }
}

pub fn needs_stdin(args: Vec<String>) -> bool {
    match Cli::try_parse_from(std::iter::once("vela".to_owned()).chain(args)).map(|c| c.command) {
        Ok(
            Command::Check { common, .. }
            | Command::Build { common, .. }
            | Command::Export { common, .. },
        ) => common.input.stdin(),
        Ok(
            Command::Fmt { input, .. }
            | Command::Optimize { input, .. }
            | Command::ImportSvg { input, .. },
        ) => input.stdin(),
        _ => false,
    }
}

fn dispatch(io: &mut Io, args: impl IntoIterator<Item = impl Into<OsString>>) -> i32 {
    let args = std::iter::once(OsString::from("vela")).chain(args.into_iter().map(Into::into));
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) => {
            if e.use_stderr() {
                let _ = write!(io.errors, "{e}");
            } else {
                let rendered = e.to_string();
                if rendered.contains("Commands:\n") {
                    for line in rendered.lines() {
                        let _ = writeln!(
                            io.output,
                            "{}{}",
                            if line.starts_with("  ") { "  " } else { "" },
                            line
                        );
                    }
                } else {
                    let _ = write!(io.output, "{rendered}");
                }
            }
            return e.exit_code();
        }
    };
    match command(io, cli.command) {
        Ok(()) => 0,
        Err(e) if e.is::<Error>() => 1,
        Err(e) => {
            let _ = writeln!(io.errors, "vela: {e}");
            2
        }
    }
}

macro_rules! diagnostic {
    ($io:ident,$($args:tt)*) => {{ let _=writeln!($io.errors,$($args)*); }};
}
fn read(io: &mut Io, input: &Input) -> Result<Vec<u8>> {
    if !input.stdin() {
        return Ok(fs::read(&input.input)?);
    }
    let mut data = vec![];
    io.input.read_to_end(&mut data)?;
    Ok(data)
}
fn report(io: &mut Io, vm: &Vm, error: &Error, level: &str, as_json: bool) {
    let mut d = vm.diagnostic(error);
    if as_json {
        d["level"] = level.into();
        diagnostic!(io, "{d}");
        return;
    }
    let file = d["file"].as_str().unwrap_or(&vm.options.filename);
    let line = d["line"].as_u64().unwrap_or(1);
    let col = d["column"].as_u64().unwrap_or(1);
    if let Some(short) = visual::local_failure(error, file) {
        diagnostic!(io, "{file}:{line}:{col}: {level}: {} {short}", error.code);
        return;
    }
    diagnostic!(
        io,
        "{file}:{line}:{col}: {level}: {} {}",
        error.code,
        error.message
    );
    if let Some(snippet) = d["snippet"].as_str() {
        let at = col.saturating_sub(d["snippet_column"].as_u64().unwrap_or(1)) as usize;
        let start = at.saturating_sub(60);
        let span = snippet
            .chars()
            .skip(start)
            .take(at - start + 80)
            .collect::<String>();
        let prefix = span
            .chars()
            .take(at - start)
            .collect::<String>()
            .replace('\t', "    ");
        diagnostic!(
            io,
            "  {}\n  {}^",
            span.replace('\t', "    "),
            " ".repeat(prefix.width())
        );
    }
    for key in ["imports", "calls"] {
        if let Some(frames) = d[key].as_array() {
            for (i, item) in frames.iter().enumerate() {
                let omitted = &d[format!("{key}_omitted")];
                if omitted["after"].as_u64() == Some(i as u64) {
                    diagnostic!(io, "  … {} {key} omitted", omitted["count"])
                }
                let path = item["file"].as_str().unwrap_or(file);
                let loc = format!("{path}:{}:{}", item["line"], item["column"]);
                if key == "imports" {
                    diagnostic!(io, "  import {loc}")
                } else {
                    diagnostic!(
                        io,
                        "  → {} ({loc})",
                        item["name"].as_str().unwrap_or_default()
                    )
                }
            }
        }
    }
    if let Some(item) = d["node"].as_object() {
        diagnostic!(
            io,
            "  → {} ({}:{}:{})",
            item["name"].as_str().unwrap_or_default(),
            item.get("file").and_then(Json::as_str).unwrap_or(file),
            item["line"],
            item["column"]
        );
    }
    if let Some(line) = d["javascript_stack"]
        .as_str()
        .and_then(|s| s.lines().find(|s| s.trim_start().starts_with("at ")))
    {
        diagnostic!(io, "  {}", line.trim())
    }
    if !d["frame"].is_null() && d["keyframe"].is_null() {
        diagnostic!(io, "  3D sample frame {}", d["frame"])
    }
    if !d["global_frame"].is_null() {
        diagnostic!(
            io,
            "  Track {}, audio event {}, local sample {}, global frame {}",
            d["track"],
            d["event_index"],
            d["sample_index"],
            d["global_frame"]
        )
    }
    if let Some(b) = d["bindings"].as_object() {
        let fields = b
            .iter()
            .map(|(k, v)| match v.as_str() {
                Some(s) => format!("{k}={s}"),
                None => format!("{k}={v}"),
            })
            .collect::<Vec<_>>();
        if !fields.is_empty() {
            diagnostic!(io, "  {}", fields.join("  "))
        }
    }
    if let Some(seed) = d["seed"].as_u64() {
        diagnostic!(io, "  Replay the random sequence with --seed {seed}")
    }
}
fn report_result<T>(io: &mut Io, vm: &Vm, result: vela_core::Result<T>, json: bool) -> Result<T> {
    result.map_err(|e| {
        report(io, vm, &e, "error", json);
        e.into()
    })
}

enum Target {
    Check {
        visual: bool,
        steps: bool,
        dir: Option<PathBuf>,
    },
    Build {
        release: bool,
        output: Option<PathBuf>,
        no_cache: bool,
        stats: bool,
    },
    Export {
        output: PathBuf,
        format: Option<String>,
        fps: Option<u16>,
        start: f64,
        duration: Option<f64>,
    },
}
fn command(io: &mut Io, command: Command) -> Result<()> {
    match command {
        Command::Build {
            common,
            release,
            output,
            no_cache,
            stats,
        } => build(
            io,
            common,
            Target::Build {
                release,
                output,
                no_cache,
                stats,
            },
        ),
        Command::Check {
            common,
            visual,
            steps,
            snapshot_dir,
        } => build(
            io,
            common,
            Target::Check {
                visual,
                steps,
                dir: snapshot_dir,
            },
        ),
        Command::Export {
            common,
            output,
            format,
            fps,
            start,
            duration,
        } => build(
            io,
            common,
            Target::Export {
                output,
                format,
                fps,
                start,
                duration,
            },
        ),
        Command::Clean | Command::Locate { .. } if io.arguments_only => Ok(()),
        Command::Clean => project::clean(),
        Command::Locate {
            input,
            manifest,
            id,
            index,
            path,
        } => {
            if input.stdin() {
                return Err("locate requires an SVG file".into());
            }
            let vm = tool_vm(&input, String::new());
            let result = locate::locate(&input.input, manifest, id, index, path)
                .map_err(|e| Error::new(0, "E_LOCATE", e.to_string()));
            let response = report_result(io, &vm, result, input.json_errors)?;
            writeln!(io.output, "{response}")?;
            Ok(())
        }
        Command::Fmt {
            input,
            compact,
            output,
        } => tool(io, input, output, |src| syntax::format_source(src, compact)),
        Command::ImportSvg {
            input,
            compact,
            output,
            ..
        } => tool(io, input, output, |src| {
            media::import_svg(src.as_bytes(), compact)
        }),
        Command::Optimize {
            input,
            output,
            modules,
            encoding,
        } => {
            let mut opts = modules.options(&input);
            if let Some(path) = output.as_deref().filter(|p| p.as_os_str() != "-") {
                opts.outputs.push(project::resolve(path)?);
            }
            tool(io, input, output, |src| {
                optimize::standalone(src, &encoding, opts)
            })
        }
    }
}

fn tool_vm(input: &Input, text: String) -> Vm {
    let mut vm = Vm::new(Options {
        filename: input.filename(),
        ..Default::default()
    });
    vm.sources
        .push(vela_core::Source::new(input.filename(), text));
    vm
}
fn tool(
    io: &mut Io,
    input: Input,
    output: Option<PathBuf>,
    action: impl FnOnce(&str) -> vela_core::Result<String>,
) -> Result<()> {
    let path = output.unwrap_or_else(|| "-".into());
    project::destinations(&input, &[&path], None, false)?;
    if io.arguments_only {
        return Ok(());
    }
    let vm = tool_vm(&input, String::from_utf8(read(io, &input)?)?);
    let data = report_result(io, &vm, action(&vm.sources[0].text), input.json_errors)?;
    let result = publish(io, &[File::new("source", path, data.as_bytes())]);
    report_result(io, &vm, result, input.json_errors)
}

struct File<'a> {
    kind: &'static str,
    path: PathBuf,
    data: &'a [u8],
}
impl<'a> File<'a> {
    fn new(kind: &'static str, path: PathBuf, data: &'a [u8]) -> Self {
        Self { kind, path, data }
    }
    fn info(&self) -> Json {
        json!({"path":self.path,"bytes":self.data.len(),"sha256":hash(self.data)})
    }
}
fn publish(io: &mut Io, files: &[File]) -> vela_core::Result<()> {
    let mut written = json!({});
    let mut write = || -> io::Result<()> {
        let mut staged = Vec::new();
        for f in files.iter().filter(|f| f.path.as_os_str() != "-") {
            let dir = f
                .path
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            fs::create_dir_all(dir)?;
            if f.path.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::IsADirectory,
                    f.path.display().to_string(),
                ));
            }
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            tmp.write_all(f.data)?;
            tmp.flush()?;
            staged.push((f, tmp));
        }
        for (f, tmp) in staged {
            tmp.persist(&f.path).map_err(|e| e.error)?;
            written[f.kind] = f.info();
        }
        for f in files.iter().filter(|f| f.path.as_os_str() == "-") {
            io.output.write_all(f.data)?;
        }
        Ok(())
    };

    write().map_err(|e| {
        let mut err = Error::new(0, "E_EXPORT_IO", format!("Export failed ({e})"));
        err.details.insert("written".into(), written);
        err
    })
}

fn build(io: &mut Io, common: Common, target: Target) -> Result<()> {
    let input = &common.input;
    let as_json = input.json_errors;
    let mut opts = common.options(matches!(target, Target::Build { release: true, .. }))?;
    let mut project = None;
    let mut files = vec![];
    let mut output_paths = Vec::new();
    let mut svg_path = None;
    let mut export = None;
    let mut snapshot_dir = None;
    let visual = matches!(target, Target::Check { visual: true, .. });
    let mut stats = None;
    match target {
        Target::Check { steps, dir, .. } => {
            opts.check = true;
            opts.steps = steps;
            opts.snapshots = dir.is_some();
            snapshot_dir = dir;
            if steps {
                output_paths.push(PathBuf::from("-"))
            }
        }
        Target::Build {
            release,
            output,
            no_cache,
            stats: print_stats,
        } => {
            if release && input.stdin() {
                return Err("--release requires a source file".into());
            }
            if print_stats {
                stats = Some(no_cache)
            }
            if output.is_some() || input.stdin() {
                let out = output.unwrap_or_else(|| "-".into());
                output_paths.push(out.clone());
                svg_path = Some(out);
                opts.svg_only = true;
                if !input.stdin() && !no_cache {
                    if let Ok(p) = project::Project::new(&input.input, false) {
                        if p.can_read_cache() {
                            opts.cache = Some(p.directory)
                        }
                    }
                }
            } else {
                let p = project::Project::new(&input.input, release)?;
                if !io.arguments_only {
                    p.check()?;
                }
                if !no_cache {
                    opts.cache = Some(p.directory.clone())
                }
                output_paths.push(p.mapping.clone());
                export = Some((p.prefix.clone(), "assets".to_owned(), 0.0, None, None));
                project = Some(p)
            }
        }
        Target::Export {
            output,
            format,
            fps,
            start,
            duration,
        } => {
            if output.as_os_str() == "-" {
                return Err("export requires an output file path".into());
            }
            let explicit = format.is_some();
            let format = format.unwrap_or_else(|| {
                output
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase()
            });
            if !explicit && !matches!(format.as_str(), "html" | "wav" | "mp4") {
                return Err("Use a .wav, .html or .mp4 extension or specify --format".into());
            }
            if format == "assets" && (start != 0.0 || duration.is_some()) {
                return Err(
                    "The assets format exports the entire work. Omit --start and --duration".into(),
                );
            }
            if fps.is_some() && format != "mp4" {
                return Err("--fps is only supported for MP4".into());
            }
            export = Some((output, format, start, duration, fps));
        }
    }
    if let Some((path, fmt, ..)) = &export {
        if fmt == "assets" {
            for ext in ["svg", "wav"] {
                output_paths.push(project::append(path, ext))
            }
        } else {
            output_paths.push(path.clone())
        }
    }
    if let Some(m) = &common.manifest {
        if !io.arguments_only {
            project::reserved(m)?;
            if let Some(p) = &project {
                if m.as_os_str() != "-"
                    && project::resolve(m)?
                        .starts_with(project::resolve(&p.directory.join("objects"))?)
                {
                    return Err(
                        "The manifest cannot overwrite build records or intermediate files".into(),
                    );
                }
            }
        }
        output_paths.push(m.clone());
    }
    opts.outputs = project::destinations(
        input,
        &output_paths
            .iter()
            .map(PathBuf::as_path)
            .collect::<Vec<_>>(),
        common.node.as_deref(),
        project.is_some() || io.arguments_only,
    )?;
    if io.arguments_only {
        return Ok(());
    }
    if let Some(p) = &project {
        opts.outputs.push(p.directory.join(project::RECORD));
        if opts.cache.is_some() {
            opts.outputs.push(p.directory.join("dep-graph.bin"))
        }
    }
    if let Some(path) = &common.baseline {
        let resolved = project::resolve(path)?;
        if opts.outputs.contains(&resolved) {
            return Err("Cannot overwrite verification baseline".into());
        }
        if fs::metadata(path)?.len() > 32 << 20 {
            return Err("Verification baseline exceeds 32 MiB".into());
        }
        opts.baseline = Some(serde_json::from_slice(&fs::read(path)?)?);
    }
    let text = String::from_utf8(read(io, input)?)?;
    let mut vm = Vm::new(opts);
    // Only an explicitly requested visual report file may contain image
    // evidence. A failed check still fails, even without a browser.
    let evidence_file = visual
        && common
            .manifest
            .as_ref()
            .is_some_and(|p| p.as_os_str() != "-");
    let result = if export.is_some() || evidence_file {
        vm.compile_for_export(&text)
    } else {
        vm.compile(&text)
    };
    if vm.options.steps {
        let mut events = std::mem::take(&mut vm.events);
        if let Some(dir) = snapshot_dir {
            let mut number = 0;
            for (index, data) in &vm.snapshots {
                if events[*index]["kind"] == "document" {
                    // Whole-document optimization replaces the last node
                    // snapshot without emitting an extra frame.
                    if !["style_rules", "paths_2d", "reuse_bytes_saved"]
                        .iter()
                        .any(|key| vm.svg_stats.get(*key).is_some_and(|&n| n != 0))
                    {
                        continue;
                    }
                } else {
                    number += 1;
                }
                let path = dir.join(format!("{number:06}.svg"));
                let dest = project::resolve(&path)?;
                if path.is_symlink()
                    || vm.options.outputs.contains(&dest)
                    || !input.stdin() && input.input.canonicalize()? == dest
                    || common
                        .node
                        .as_ref()
                        .and_then(|p| p.canonicalize().ok())
                        .as_ref()
                        == Some(&dest)
                {
                    return Err(format!(
                        "Snapshot path conflicts with an input or output file ({})",
                        path.display()
                    )
                    .into());
                }
                if path.is_file() {
                    let mut buf = [0u8; 64];
                    let n = fs::File::open(&path)?.read(&mut buf)?;
                    if !buf[..n].trim_ascii_start().starts_with(b"<") {
                        return Err(format!(
                            "Refusing to replace a non-XML file with a snapshot ({})",
                            path.display()
                        )
                        .into());
                    }
                }
                if let Some(event) = events.get_mut(*index) {
                    event["snapshot"] = json!(&path)
                }
                let result = publish(io, &[File::new("snapshot", path, data)]);
                report_result(io, &vm, result, as_json)?;
            }
        }
        for event in events {
            writeln!(io.output, "{event}")?
        }
    }
    let svg = report_result(io, &vm, result, as_json)?;
    for warning in &vm.warnings {
        report(io, &vm, warning, "warning", as_json)
    }
    if vm.options.svg_only {
        if let Some(first) = vm.audio.events.first() {
            let mut warn = Error::new(
                first.at,
                "W_AUDIO_OMITTED",
                "SVG contains visuals only. Use vela export to include audio",
            );
            warn.file = Some(first.file);
            warn.stack = first.calls.clone();
            report(io, &vm, &warn, "warning", as_json)
        }
    }
    let mut failed_check = None;
    if evidence_file {
        match vm.verify_compiled_media(&svg) {
            Err(e) if visual::has_objects(&e) => {
                report(io, &vm, &e, "error", as_json);
                failed_check = Some(e);
            }
            other => report_result(io, &vm, other, as_json)?,
        }
    }
    if vm.options.check && !as_json && failed_check.is_none() {
        visual::proof_summary(io, vm.verification_claims())?;
    }
    let mut meta = if visual || project.is_some() || common.manifest.is_some() {
        vm.manifest(&svg)
    } else {
        json!({})
    };
    meta["source"] = json!(input.filename());
    if let Some(err) = &failed_check {
        meta["visual"] = visual::evidence(&svg, &err.details["verification"]);
    } else if visual {
        let value = visual::inspect(&svg, &meta, evidence_file);
        meta["visual"] = report_result(io, &vm, value, as_json)?;
        visual::summary(io, &meta["visual"], as_json)?;
    }
    let extra;
    if let Some(path) = svg_path {
        files.push(File::new("svg", path, &svg));
    }
    if let Some((path, format, start, duration, fps)) = export {
        if matches!(format.as_str(), "html" | "mp4")
            && vm.nodes.iter().any(|n| n.name == "!raw-svg")
        {
            return report_result(io,&vm,Err(Error::new(0,"E_EXPORT_UNSUPPORTED","Synchronized playback does not support unstructured SVG or external stylesheets. Export the original assets instead")),as_json);
        }
        meta["timing"] = media::timing(&vm.nodes);
        let result = if format == "mp4" {
            video::render(
                &vm,
                &svg,
                &meta["timing"],
                start,
                duration,
                fps.unwrap_or(30),
            )
        } else if project.is_some() && vm.options.cache.is_some() {
            let r = media::encode_assets(&mut vm, &svg, &meta["timing"]);
            meta["incremental"] = vm.cache_stats.clone();
            r
        } else {
            media::encode(
                &svg,
                &vm.audio.pcm,
                vm.options.sample_rate,
                &meta["timing"],
                &vm.limits,
                &format,
                start,
                duration,
            )
        };
        let (data, mut info) = report_result(io, &vm, result, as_json)?;
        if vm.needs_delivery() {
            let warnings = vm.warnings.len();
            let svg_asset = (format == "assets").then_some(svg.as_slice());
            let wav_asset = (matches!(format.as_str(), "assets" | "wav") && !data.is_empty())
                .then_some(data.as_slice());
            let verdict = vm.verify_delivery(svg_asset, wav_asset);
            report_result(io, &vm, verdict, as_json)?;
            for w in &vm.warnings[warnings..] {
                report(io, &vm, w, "warning", as_json)
            }
            meta["verification"] = vm.manifest(&svg)["verification"].take();
            if vm.options.cache.is_some() {
                meta["incremental"] = vm.cache_stats.clone()
            }
        }
        extra = data;
        if format == "assets" {
            files.push(File::new("svg", project::append(&path, "svg"), &svg));
            if !extra.is_empty() {
                files.push(File::new("wav", project::append(&path, "wav"), &extra))
            }
        } else {
            files.push(File::new(
                match format.as_str() {
                    "wav" => "wav",
                    "mp4" => "mp4",
                    _ => "html",
                },
                path,
                &extra,
            ));
        }
        for f in &files {
            info["files"][f.kind] = f.info()
        }
        meta["export"] = info;
    }
    let manifest;
    if let Some(path) = common.manifest {
        manifest = serde_json::to_vec_pretty(&meta)?;
        files.push(File::new("manifest", path, &manifest));
    }
    let total = files.iter().map(|f| f.data.len()).sum::<usize>();
    if total > vm.limits.export_bytes {
        return report_result(io, &vm, Err(vm.exceeded(0, "export_bytes", total)), as_json);
    }
    let mapping;
    if let Some(p) = &project {
        mapping = project::source_map(&meta)?;
        files.push(File::new("source_map", p.mapping.clone(), &mapping));
    }
    let result = publish(io, &files);
    report_result(io, &vm, result, as_json)?;
    if let Some(error) = failed_check {
        return Err(error.into());
    }
    if let Some(p) = &project {
        p.record(&files)?;
        if vm.options.cache.is_some() {
            let result = vm.save_cache();
            report_result(io, &vm, result, as_json)?;
        }
    }
    if let Some(disabled) = stats {
        diagnostic!(
            io,
            "{}",
            if disabled {
                json!({"disabled":true})
            } else {
                vm.cache_stats.clone()
            }
        )
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(args: &[&str], data: &[u8]) -> (i32, Vec<u8>, Vec<u8>) {
        execute(args.iter().map(|s| s.to_string()).collect(), data)
    }

    #[test]
    fn standalone_build_and_export_accept_piped_source() {
        let source = b"!vela 0.6;svg {circle 1 2 3;!sound 1ms $(s=>.125);}";
        let (status, svg, warning) = command(&["build", "-", "--json-errors"], source);
        assert_eq!(status, 0);
        assert_eq!(
            serde_json::from_slice::<Json>(&warning).unwrap()["code"],
            "W_AUDIO_OMITTED"
        );
        assert!(String::from_utf8(svg).unwrap().contains("<circle "));
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("clip.wav");
        let (status, out, err) = command(&["export", "-", "-o", target.to_str().unwrap()], source);
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(&err));
        assert!(out.is_empty());
        let wave = fs::read(target).unwrap();
        assert_eq!(&wave[..4], b"RIFF");
        assert_eq!(wave.len(), 44 + 48 * 4);
    }

    #[test]
    fn staging_failure_preserves_previous_output() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("scene.svg");
        let blocked = dir.path().join("blocked");
        fs::create_dir(&blocked).unwrap();
        fs::write(&output, b"existing").unwrap();
        let (status, out, err) = command(
            &[
                "build",
                "-",
                "-o",
                output.to_str().unwrap(),
                "--manifest",
                blocked.to_str().unwrap(),
                "--json-errors",
            ],
            b"!vela 0.6;svg;",
        );
        assert_eq!(status, 1);
        assert!(out.is_empty());
        assert_eq!(
            serde_json::from_slice::<Json>(&err).unwrap()["code"],
            "E_EXPORT_IO"
        );
        assert_eq!(fs::read(output).unwrap(), b"existing");
    }
}
