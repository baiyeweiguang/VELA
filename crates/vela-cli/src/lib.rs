//! Standalone CLI. Validation and all staging precede publishing or stdout.
mod args;
mod locate;
pub use locate::locate;
mod optimize;
pub use optimize::optimize;
#[cfg(feature = "scene")]
mod native;
mod project;
mod token_count;
mod verification;
use args::{Cli, Command, Common, Input, Link};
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
use vela_core::{delivery::media, frontend, Error, Execution, Options};
#[cfg(feature = "media")]
use vela_stdlib::audio::export::{self, Pcm};

fn execution(options: Options) -> Execution {
    #[cfg(feature = "media")]
    {
        Execution::new(options)
    }
    #[cfg(not(feature = "media"))]
    {
        Execution::script(options)
    }
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

struct Io<'a> {
    arguments_only: bool,
    input: &'a mut dyn Read,
    output: &'a mut (dyn Write + Send),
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
        Ok(Command::Check { common, .. } | Command::Export { common, .. }) => {
            common.link.input.stdin()
        }
        Ok(Command::Build { common, .. }) => common.input.stdin(),
        Ok(
            Command::Run { input, .. }
            | Command::Fmt { input, .. }
            | Command::Optimize { input, .. }
            | Command::ImportSvg { input, .. },
        ) => input.stdin(),
        #[cfg(feature = "scene")]
        Ok(Command::Serve { .. }) => true,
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
        Ok(status) => i32::from(status),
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
fn report(io: &mut Io, vm: &Execution, error: &Error, level: &str, as_json: bool) {
    let mut d = vm.diagnostic(error);
    if as_json {
        d["level"] = level.into();
        diagnostic!(io, "{d}");
        return;
    }
    let file = d["file"].as_str().unwrap_or(&vm.options.filename);
    let line = d["line"].as_u64().unwrap_or(1);
    let col = d["column"].as_u64().unwrap_or(1);
    if let Some(short) = verification::local_failure(error, file) {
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
            item.get("name").and_then(Json::as_str).unwrap_or_default(),
            item.get("file").and_then(Json::as_str).unwrap_or(file),
            item.get("line").and_then(Json::as_u64).unwrap_or(line),
            item.get("column").and_then(Json::as_u64).unwrap_or(col)
        );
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
fn report_result<T>(
    io: &mut Io,
    vm: &Execution,
    result: vela_core::Result<T>,
    json: bool,
) -> Result<T> {
    result.map_err(|e| {
        report(io, vm, &e, "error", json);
        e.into()
    })
}

fn report_execution<T>(
    io: &mut Io,
    vm: &Execution,
    result: vela_core::Result<T>,
    json: bool,
) -> Result<T> {
    let value = report_result(io, vm, result, json)?;
    for warning in &vm.trace.warnings {
        report(io, vm, warning, "warning", json)
    }
    Ok(value)
}

enum Target {
    Check {
        steps: bool,
        dir: Option<PathBuf>,
    },
    Build {
        output: Option<PathBuf>,
        unit: bool,
    },
    Export {
        release: bool,
        output: Option<PathBuf>,
        no_cache: bool,
        stats: bool,
        format: Option<String>,
        viewport: Vec<u32>,
        roi: Vec<u32>,
        fps: Option<u16>,
        start: Option<f64>,
        duration: Option<f64>,
    },
}
fn command(io: &mut Io, command: Command) -> Result<u8> {
    match command {
        Command::Run {
            input,
            modules,
            limits,
            runtime,
            args,
        } => {
            if io.arguments_only {
                return Ok(0);
            }
            let mut opts = modules.options(&input);
            opts.limits = limits.get();
            runtime.apply(&mut opts);
            let text = String::from_utf8(read(io, &input)?)?;
            let mut vm = crate::execution(opts);
            let (program, _) = prepare(io, &mut vm, &input, &text, false, false)?;
            let result = vm.run_script(&program, args);
            let (status, stdout) = report_execution(io, &vm, result, input.json_errors)?;
            if !stdout.is_empty() {
                let written = io
                    .output
                    .write_all(&stdout)
                    .and_then(|()| io.output.flush())
                    .map_err(|e| Error::new(0, "E_STDOUT", format!("Cannot write stdout ({e})")));
                report_result(io, &vm, written, input.json_errors)?;
            }
            return Ok(status);
        }
        Command::Build {
            common,
            output,
            unit,
        } => {
            let opts = common.options();
            build(io, common, opts, None, Target::Build { output, unit })
        }
        Command::Link {
            entry,
            dependencies,
            output,
            json_errors,
            limits,
        } => link(io, entry, dependencies, output, json_errors, limits.get()),
        Command::Check {
            common,
            steps,
            snapshot_dir,
        } => observe(
            io,
            common,
            Target::Check {
                steps,
                dir: snapshot_dir,
            },
        ),
        Command::Export {
            common,
            release,
            no_cache,
            stats,
            output,
            format,
            viewport,
            roi,
            fps,
            start,
            duration,
        } => observe(
            io,
            common,
            Target::Export {
                release,
                no_cache,
                stats,
                output,
                format,
                viewport,
                roi,
                fps,
                start,
                duration,
            },
        ),
        #[cfg(feature = "scene")]
        Command::Serve { .. } => {
            if !io.arguments_only {
                let engine = vela_core::session::Engine::default();
                vela_core::session::serve(
                    &engine,
                    io::BufReader::new(&mut *io.input),
                    &mut *io.output,
                )?;
            }
            Ok(())
        }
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
        } => tool(io, input, output, |src| {
            frontend::format_source(src, compact)
        }),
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
            seed,
            encoding,
        } => {
            let mut opts = modules.options(&input);
            opts.seed = seed;
            if let Some(path) = output.as_deref().filter(|p| p.as_os_str() != "-") {
                opts.outputs.push(project::resolve(path)?);
            }
            tool(io, input, output, |src| {
                optimize::standalone(src, &encoding, opts)
            })
        }
    }?;
    Ok(0)
}

fn tool_vm(input: &Input, text: String) -> Execution {
    let mut vm = crate::execution(Options {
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
    project::destinations(&input, &[&path], false)?;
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

fn observe(io: &mut Io, common: Common, target: Target) -> Result<()> {
    let opts = common.options(matches!(target, Target::Export { release: true, .. }))?;
    build(io, common.link, opts, common.baseline, target)
}

fn link(
    io: &mut Io,
    entry: PathBuf,
    dependencies: Vec<PathBuf>,
    output: PathBuf,
    json_errors: bool,
    limits: vela_core::Limits,
) -> Result<()> {
    if output.as_os_str() != "-" && output.extension().is_none_or(|s| s != "vprog") {
        return Err("link writes a .vprog program".into());
    }
    let mut vm = crate::execution(Options {
        filename: entry.display().to_string(),
        limits,
        ..Default::default()
    });
    if dependencies.len() > vm.budget.limits.modules {
        return report_result(
            io,
            &vm,
            Err(vm.budget.exceeded(0, "modules", dependencies.len())),
            json_errors,
        );
    }
    let mut units = Vec::new();
    let mut total = 0usize;
    for path in std::iter::once(entry).chain(dependencies) {
        let input = Input {
            input: path,
            json_errors,
        };
        if input.stdin() {
            return Err("link expects compiled unit files".into());
        }
        project::destinations(&input, &[&output], io.arguments_only)?;
        if io.arguments_only {
            continue;
        }
        let mut bytes = Vec::new();
        let remaining = vm.budget.limits.export_bytes - total;
        let file = fs::File::open(&input.input)?;
        if !file.metadata()?.is_file() {
            return Err("link expects regular files".into());
        }
        file.take(remaining.saturating_add(1) as u64)
            .read_to_end(&mut bytes)?;
        total += bytes.len();
        if total > vm.budget.limits.export_bytes {
            return report_result(
                io,
                &vm,
                Err(vm.budget.exceeded(0, "export_bytes", total)),
                json_errors,
            );
        }
        units.push(String::from_utf8(bytes)?);
    }
    if io.arguments_only {
        return Ok(());
    }
    let result = vm
        .link_units(&units)
        .and_then(|p| vm.run_program(vela_core::Output::PROGRAM, &p));
    let linked = report_result(io, &vm, result, json_errors)?;
    let result = publish(io, &[File::new("program", output, &linked)]);
    report_result(io, &vm, result, json_errors)
}

fn prepare(
    io: &mut Io,
    vm: &mut Execution,
    input: &Input,
    text: &str,
    building: bool,
    digest: bool,
) -> Result<(vela_core::Program, Option<String>)> {
    let archive =
        text.starts_with("VELA/") || input.input.extension().is_some_and(|e| e == "vprog");
    let result = if archive {
        if building {
            return Err("build expects VELA source".into());
        }
        vm.load_program(text)
    } else {
        vm.prepare(text)
    };
    let program = report_result(io, vm, result, input.json_errors)?;
    Ok((program, (archive && digest).then(|| hash(text.as_bytes()))))
}

// Both full documents and sampled SVGs point at the exact input bytes.
// Embedded module names are logical names, independent of the archive path.
fn manifest_source(vm: &Execution, input: &Input, digest: Option<&str>, meta: &mut Json) {
    meta["source"] = json!(input.filename());
    if let Some(digest) = digest {
        meta["program_sha256"] = digest.into();
        if let Some(rows) = meta["sources"].as_array_mut() {
            for (row, source) in rows.iter_mut().zip(&vm.sources) {
                row["file"] = json!(source.name);
            }
        }
    }
}

fn build(
    io: &mut Io,
    common: Link,
    mut opts: Options,
    baseline: Option<PathBuf>,
    target: Target,
) -> Result<()> {
    let input = &common.input;
    let as_json = input.json_errors;
    let mut project = None;
    let mut files = vec![];
    let mut output_paths = Vec::new();
    let mut program_path = None;
    let mut compile_unit = false;
    let mut export = None;
    let mut view = args::View::default();
    let mut snapshot_dir = None;
    let mut stats = None;
    match target {
        Target::Check { steps, dir } => {
            opts.check = true;
            opts.steps = steps;
            opts.snapshots = dir.is_some();
            snapshot_dir = dir;
            if steps {
                output_paths.push(PathBuf::from("-"))
            }
        }
        Target::Build { output, unit } => {
            if unit && (input.stdin() || input.input.extension().is_none_or(|e| e != "vela")) {
                return Err("build --unit requires a named .vela file".into());
            }
            compile_unit = unit;
            let path = if let Some(path) = output {
                if path.as_os_str() != "-" && path.extension().is_none_or(|ext| ext != "vprog") {
                    return Err("build writes a .vprog program. Use export for media".into());
                }
                path
            } else if input.stdin() {
                "-".into()
            } else {
                let p = project::Project::new(&input.input, false)?;
                let path = project::append(&p.prefix, "vprog");
                if !io.arguments_only {
                    p.check_program()?;
                }
                project = Some(p);
                path
            };
            output_paths.push(path.clone());
            program_path = Some(path);
        }
        Target::Export {
            release,
            output,
            no_cache,
            stats: print_stats,
            format,
            viewport,
            roi,
            fps,
            start,
            duration,
        } => {
            if release && input.stdin() {
                return Err("--release requires a source file".into());
            }
            if print_stats {
                stats = Some(no_cache)
            }
            let output = if let Some(path) = output {
                path
            } else if input.stdin() {
                PathBuf::from("-")
            } else {
                if format.as_deref().is_some_and(|f| f != "assets")
                    || start.is_some()
                    || duration.is_some()
                    || fps.is_some()
                    || !viewport.is_empty()
                    || !roi.is_empty()
                {
                    return Err("Specify -o for an individual file or clip".into());
                }
                let p = project::Project::new(&input.input, release)?;
                if !io.arguments_only {
                    p.check()?;
                }
                if !no_cache {
                    opts.cache = Some(p.directory.clone())
                }
                output_paths.push(p.mapping.clone());
                let path = p.prefix.clone();
                project = Some(p);
                path
            };
            let stdout = output.as_os_str() == "-";
            let format = format.unwrap_or_else(|| {
                if project.is_some() {
                    "assets".into()
                } else if stdout {
                    "svg".into()
                } else {
                    output
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_ascii_lowercase()
                }
            });
            if stdout && format != "svg" {
                return Err("Specify an output file for this format".into());
            }
            if !matches!(
                format.as_str(),
                "html" | "wav" | "mp4" | "png" | "svg" | "assets"
            ) {
                return Err(
                    "Use a .png, .svg, .wav, .html or .mp4 extension or specify --format".into(),
                );
            }
            if format == "assets" && (start.is_some() || duration.is_some()) {
                return Err(
                    "The assets format exports the entire work. Omit --start and --duration".into(),
                );
            }
            if fps.is_some() && format != "mp4" {
                return Err("--fps is only supported for MP4".into());
            }
            if project.is_none()
                && format == "svg"
                && start.is_none()
                && !input.stdin()
                && !no_cache
            {
                if let Ok(p) = project::Project::new(&input.input, false) {
                    if p.can_read_cache() {
                        opts.cache = Some(p.directory)
                    }
                }
            }
            view = args::View::new(viewport, roi, &format, duration)?;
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
    if let Some(path) = &baseline {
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
    opts.inputs.viewport = view.viewport;
    let mut vm = crate::execution(opts);
    let mut program_hash = None;
    let result = if compile_unit {
        vm.compile_unit(&text)
    } else {
        let (program, digest) = prepare(
            io,
            &mut vm,
            input,
            &text,
            program_path.is_some(),
            project.is_some() || common.manifest.is_some(),
        )?;
        program_hash = digest;
        if let Some((_path, format, start, _duration, _fps)) = &export {
            #[cfg(feature = "media")]
            if matches!(format.as_str(), "wav" | "mp4" | "html") {
                let window = vm.audio_window(start.unwrap_or_default(), *_duration, None);
                report_result(io, &vm, window, as_json)?;
            }
            if matches!(format.as_str(), "png" | "mp4") || format == "svg" && start.is_some() {
                #[cfg(feature = "scene")]
                return native::write(
                    io,
                    &mut vm,
                    &program,
                    &common,
                    program_hash.as_deref(),
                    view,
                    _path,
                    format,
                    start.unwrap_or_default(),
                    *_duration,
                    _fps.unwrap_or(30),
                );
                // A library has no canvas. Preserve its normal initialization and module diagnostic.
                #[cfg(not(feature = "scene"))]
                if !program.is_library() {
                    return report_result(
                        io,
                        &vm,
                        Err(Error::new(
                            0,
                            "E_UNSUPPORTED",
                            "This export requires a build with the scene feature",
                        )),
                        as_json,
                    );
                }
            }
            vm.options.svg_only = format == "svg";
            vm.run_program(
                if format == "wav" {
                    vela_core::Output::AUDIO
                } else {
                    vela_core::Output::EXPORT
                },
                &program,
            )
        } else if program_path.is_some() {
            vm.run_program(vela_core::Output::PROGRAM, &program)
        } else {
            vm.run_program(vela_core::Output::SVG, &program)
        }
    };
    if vm.options.steps {
        let mut events = std::mem::take(&mut vm.trace.events);
        if let Some(dir) = snapshot_dir {
            let mut number = 0;
            for (index, data) in &vm.trace.snapshots {
                if events[*index]["kind"] == "document" {
                    // Whole-document optimization replaces the last node
                    // snapshot without emitting an extra frame.
                    if !["style_rules", "paths_2d", "reuse_bytes_saved"]
                        .iter()
                        .any(|key| vm.document.svg_stats.get(*key).is_some_and(|&n| n != 0))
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
    let svg = report_execution(io, &vm, result, as_json)?;
    if vm.options.svg_only && vm.audio.initialized() {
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
    if vm.options.check && !as_json {
        verification::proof_summary(io, vm.verification_claims())?;
    }
    let mut meta = if program_path.is_none() && (project.is_some() || common.manifest.is_some()) {
        vm.manifest(&svg)
    } else {
        json!({})
    };
    manifest_source(&vm, input, program_hash.as_deref(), &mut meta);
    let extra;
    if let Some(path) = &program_path {
        files.push(File::new("program", path.clone(), &svg));
        meta["program"] = files[0].info();
    }
    if let Some((path, format, _start, _duration, _)) = export {
        if format == "html" && vm.document.nodes.iter().any(|n| n.name == "!raw-svg") {
            return report_result(io,&vm,Err(Error::new(0,"E_EXPORT_UNSUPPORTED","Synchronized playback requires structured SVG. Export the original asset instead")),as_json);
        }
        meta["timing"] = vm.timing();
        let result = if format == "svg" {
            Ok((
                vec![],
                json!({"format":"svg","files":{},"precision":"exact"}),
            ))
        } else {
            #[cfg(feature = "media")]
            {
                let start = _start.unwrap_or_default();
                let duration = _duration;
                if project.is_some() && vm.options.cache.is_some() {
                    let r = export::encode_assets(&mut vm, &svg, &meta["timing"]);
                    meta["incremental"] = vm.cache_stats.clone();
                    r
                } else {
                    export::encode(
                        &svg,
                        Pcm::from_track(&vm.audio),
                        vm.options.sample_rate,
                        &meta["timing"],
                        &vm.budget.limits,
                        &format,
                        start,
                        duration,
                        None,
                        media::validate_player,
                    )
                }
            }
            #[cfg(not(feature = "media"))]
            Err(Error::new(
                0,
                "E_UNSUPPORTED",
                "This export requires a media host",
            ))
        };
        let (data, mut info) = report_result(io, &vm, result, as_json)?;
        if let Some(intervals) = vm.document.svg_stats.get("sampled_intervals") {
            info["precision"] = "sampled".into();
            info["sampled_intervals"] = json!(intervals);
        }
        if vm.needs_delivery() {
            let warnings = vm.trace.warnings.len();
            let svg_asset = matches!(format.as_str(), "svg" | "assets").then_some(svg.as_slice());
            let wav_asset = (matches!(format.as_str(), "assets" | "wav") && !data.is_empty())
                .then_some(data.as_slice());
            let verdict = vm.verify_delivery(svg_asset, wav_asset);
            report_result(io, &vm, verdict, as_json)?;
            for w in &vm.trace.warnings[warnings..] {
                report(io, &vm, w, "warning", as_json)
            }
            meta["verification"] = vm.verification_report().unwrap_or_default();
            if vm.options.cache.is_some() {
                meta["incremental"] = vm.cache_stats.clone()
            }
        }
        extra = data;
        if format == "svg" {
            files.push(File::new("svg", path, &svg));
        } else if format == "assets" {
            files.push(File::new("svg", project::append(&path, "svg"), &svg));
            if !extra.is_empty() {
                files.push(File::new("wav", project::append(&path, "wav"), &extra))
            }
        } else {
            files.push(File::new(
                match format.as_str() {
                    "wav" => "wav",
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
    if total > vm.budget.limits.export_bytes {
        return report_result(
            io,
            &vm,
            Err(vm.budget.exceeded(0, "export_bytes", total)),
            as_json,
        );
    }
    let mapping;
    if let Some(p) = project.as_ref().filter(|_| program_path.is_none()) {
        mapping = project::source_map(&meta)?;
        files.push(File::new("source_map", p.mapping.clone(), &mapping));
    }
    let result = publish(io, &files);
    report_result(io, &vm, result, as_json)?;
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
    fn stdout_failure_supersedes_the_script_status() {
        let mut input = &br#"vela! 0.9;import {println} from "std:io";
            export function main(){println(42);return 17;}"#[..];
        let mut errors = Vec::new();
        let mut io = Io {
            arguments_only: false,
            input: &mut input,
            output: &mut &mut [0u8; 1][..],
            errors: &mut errors,
        };
        assert_eq!(dispatch(&mut io, ["run", "--json-errors"]), 1);
        assert_eq!(
            serde_json::from_slice::<Json>(&errors).unwrap()["code"],
            "E_STDOUT"
        );
    }

    #[cfg(feature = "media")]
    #[test]
    fn standalone_build_and_export_accept_piped_source() {
        let source = b"vela! 0.6; import {pcm as toPCM} from \"std:audio\";svg! {circle! 1 2 3;sound! $(toPCM('1ms',s=>.125));}";
        let (status, svg, warning) = command(&["export", "-", "--json-errors"], source);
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

    #[cfg(feature = "media")]
    #[test]
    fn projected_attribute_budget_reports_its_source_shape() {
        // The inputs fit the string budget, the projected path exceeds it.
        let source = b"vela! 0.9; import * as d from \"std:3d\";
svg! { d.scene! camera=$({eye:[0,0,10],mode:\"ortho\",fx:10,fy:10,cx:50,cy:50}) {
  d.line! $({x1:-1.1234,y1:1.1234,z1:0,x2:1.1234,y2:1.1234,z2:0});
} }";
        let mut args = vec!["check", "-", "--max-string", "10"];
        let (status, _, err) = command(&args, source);
        assert_eq!(status, 1);
        assert!(String::from_utf8_lossy(&err).contains("→ line (<stdin>:3:3)"));
        args.push("--json-errors");
        let (status, _, err) = command(&args, source);
        assert_eq!(status, 1);
        let diag: Json = serde_json::from_slice(&err).unwrap();
        assert_eq!(diag["code"], "E_BUDGET");
        assert_eq!(diag["budget"]["metric"], "string");
        assert_eq!(diag["node"]["file"], "<stdin>");
        assert_eq!(diag["node"]["line"], 3);
        assert_eq!(diag["node"]["column"], 3);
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
                "export",
                "-",
                "-o",
                output.to_str().unwrap(),
                "--manifest",
                blocked.to_str().unwrap(),
                "--json-errors",
            ],
            b"vela! 0.6;svg!;",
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
