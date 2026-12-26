use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use vela_core::{Limits, Options};

#[derive(Parser)]
#[command(name="vela", display_name="VELA", disable_help_subcommand=true, version=vela_core::syntax::VERSION, about="Compile VELA to SVG, WAV and HTML")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Validate a work or library and optionally trace execution
    Check {
        #[command(flatten)]
        common: Common,
        /// Inspect representative frames with offline Chromium and report visual risks
        #[arg(long)]
        visual: bool,
        /// Write execution events as JSON Lines to stdout
        #[arg(long)]
        steps: bool,
        /// Save SVG snapshots during --steps
        #[arg(long, requires = "steps")]
        snapshot_dir: Option<PathBuf>,
    },
    /// Build SVG and optional WAV in build/, or use -o for SVG only
    Build {
        #[command(flatten)]
        common: Common,
        /// Write to release/ with -O2 by default
        #[arg(long, conflicts_with = "output")]
        release: bool,
        /// Write SVG only. Use - for stdout (default with stdin)
        #[arg(short, long, value_name = "SVG")]
        output: Option<PathBuf>,
        /// Ignore the incremental cache
        #[arg(long)]
        no_cache: bool,
        /// Write build statistics as JSON to stderr
        #[arg(long)]
        stats: bool,
    },
    /// Export WAV, HTML, MP4 or a set of media files
    Export {
        #[command(flatten)]
        common: Common,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long,value_parser=["wav","html","assets","mp4"])]
        format: Option<String>,
        /// MP4 frame rate, 1–240 (default 30)
        #[arg(long,value_parser=clap::value_parser!(u16).range(1..=240))]
        fps: Option<u16>,
        /// Start time in the source work, in seconds
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        start: f64,
        /// Output duration in seconds
        #[arg(long, allow_negative_numbers = true)]
        duration: Option<f64>,
    },
    /// Trace a compiled SVG element to its VELA source
    Locate {
        #[command(flatten)]
        input: Input,
        /// Use this manifest instead of the project map or adjacent .json
        #[arg(long)]
        manifest: Option<PathBuf>,
        /// Element id or xml:id, without the leading #
        #[arg(long, conflicts_with = "index")]
        id: Option<String>,
        /// Element preorder index, starting at 0 for the SVG root
        #[arg(long, allow_negative_numbers = true)]
        index: Option<isize>,
        /// Zero-based child indices relative to the selected element
        #[arg(long,num_args=1..,value_name="N",allow_negative_numbers=true)]
        path: Vec<isize>,
    },
    /// Format VELA source
    Fmt {
        #[command(flatten)]
        input: Input,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        compact: bool,
    },
    /// Reduce the token count of VELA source
    Optimize {
        #[command(flatten)]
        input: Input,
        #[command(flatten)]
        modules: Modules,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long, default_value = "o200k_base")]
        encoding: String,
    },
    /// Convert SVG to VELA source
    ImportSvg {
        #[command(flatten)]
        input: Input,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        compact: bool,
        #[arg(long,value_parser=["exact"],default_value="exact")]
        fidelity: String,
    },
    /// Remove this project's unmodified VELA build products
    Clean,
}

#[derive(Args, Debug)]
pub struct Input {
    /// Source file or - for stdin
    #[arg(default_value = "-")]
    pub input: PathBuf,
    #[arg(long)]
    pub json_errors: bool,
}
impl Input {
    pub fn stdin(&self) -> bool {
        self.input.as_os_str() == "-"
    }
    pub fn filename(&self) -> String {
        if self.stdin() {
            "<stdin>".into()
        } else {
            self.input.display().to_string()
        }
    }
}

#[derive(Args, Debug)]
pub struct Modules {
    /// Set the compile-time Math.random() seed
    #[arg(long,value_parser=clap::value_parser!(u64).range(0..(1u64<<53)))]
    seed: Option<u64>,
    /// Root directory for file imports (defaults to the entry's directory)
    #[arg(long, conflicts_with = "no_imports")]
    module_root: Option<PathBuf>,
    /// Disable file imports
    #[arg(long)]
    no_imports: bool,
}

impl Modules {
    pub fn options(&self, input: &Input) -> Options {
        let root = if self.no_imports {
            None
        } else if self.module_root.is_some() || input.stdin() {
            self.module_root.clone()
        } else {
            Some(
                input
                    .input
                    .canonicalize()
                    .unwrap_or_else(|_| input.input.clone())
                    .parent()
                    .unwrap_or(std::path::Path::new("."))
                    .to_owned(),
            )
        };
        Options {
            filename: input.filename(),
            module_root: root,
            seed: self.seed,
            ..Default::default()
        }
    }
}

fn budget(text: &str, m: usize) -> Result<usize, String> {
    let (n, unit) = text.strip_suffix('M').map_or((text, 1), |n| (n, m));
    n.parse::<usize>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .ok_or_else(|| "Expected an integer with an optional M suffix".into())
}

#[derive(Args, Debug)]
pub struct Common {
    #[command(flatten)]
    pub input: Input,
    #[command(flatten)]
    modules: Modules,
    /// Run trusted JavaScript imports with this absolute Node.js executable
    #[arg(long, value_name = "EXECUTABLE")]
    pub node: Option<PathBuf>,
    #[arg(long,value_parser=["44100","48000"],default_value="48000")]
    sample_rate: String,
    /// Mix only this track (0–255). Repeat to select multiple tracks
    #[arg(long, value_name = "ID")]
    track: Vec<u8>,
    #[arg(long,value_parser=["error","hard"],default_value="error")]
    clip: String,
    #[arg(long)]
    strict_refs: bool,
    #[arg(long)]
    strict_svg: bool,
    #[arg(long,hide=true,value_parser=["rust","auto"])]
    backend: Option<String>,
    #[arg(long="3d-backend",hide=true,value_parser=["rust","auto"])]
    backend3d: Option<String>,
    /// Maximum number of 3D sampling threads (1 to 64)
    #[arg(long,value_name="N",value_parser=clap::value_parser!(u8).range(1..=64))]
    jobs: Option<u8>,
    #[arg(long)]
    no_numeric: bool,
    /// Decimal places for projected 3D coordinates
    #[arg(long,default_value_t=6,value_parser=clap::value_parser!(u8).range(0..=6))]
    projection_digits: u8,
    /// Original (0), compact (1), or adaptive interpolation (2)
    #[arg(short='O',long,value_parser=clap::value_parser!(u8).range(0..=2))]
    optimization: Option<u8>,
    /// -O2 tolerance in canvas units for 3D fitting or CSS px for verified circle tracks
    #[arg(long)]
    visual_error: Option<f64>,
    /// Optimize 2D polylines and reuse static shapes and styles
    #[arg(long)]
    optimize_2d: bool,
    #[arg(long,value_parser=["portable","chromium"],default_value="portable")]
    svg_target: String,
    /// Write a JSON compiler manifest to this file, or - for stdout
    #[arg(long)]
    pub manifest: Option<PathBuf>,
    /// Recheck protected fields from a previous manifest or a selective lock
    #[arg(long)]
    pub baseline: Option<PathBuf>,
    /// Optional step limit per verification pass (unlimited by default)
    #[arg(long,value_parser=|s:&str|budget(s,1_000_000))]
    max_verification_steps: Option<usize>,
    /// Override one numeric file input (repeat for multiple inputs)
    #[arg(long, value_name = "NAME=VALUE")]
    param: Vec<String>,
    /// Optional execution step limit (unlimited by default, 1M = 1,000,000 steps)
    #[arg(long,value_parser=|s:&str|budget(s,1_000_000))]
    max_steps: Option<usize>,
    /// Default 4096M (1M = 1,048,576 bytes)
    #[arg(long,value_parser=|s:&str|budget(s,1<<20))]
    max_allocation: Option<usize>,
    #[arg(long)]
    max_depth: Option<usize>,
    #[arg(long)]
    max_array: Option<usize>,
    #[arg(long)]
    max_string: Option<usize>,
    #[arg(long)]
    max_nodes: Option<usize>,
    #[arg(long)]
    max_output: Option<usize>,
    #[arg(long)]
    max_audio_events: Option<usize>,
    #[arg(long)]
    max_audio_samples: Option<usize>,
    #[arg(long)]
    max_audio_frames: Option<usize>,
    #[arg(long)]
    max_export_bytes: Option<usize>,
    #[arg(long)]
    max_modules: Option<usize>,
    #[arg(long)]
    max_module_depth: Option<usize>,
    #[arg(long)]
    max_source_bytes: Option<usize>,
}
impl Common {
    pub fn options(&self, release: bool) -> Result<Options, String> {
        let mut opts = self.modules.options(&self.input);
        opts.node = self.node.clone();
        opts.strict_verification = release;
        if let Some(n) = self.max_verification_steps {
            opts.verification_steps = n;
        }
        for pair in &self.param {
            let (name, raw) = pair.split_once('=').ok_or("Expected --param NAME=VALUE")?;
            let value = raw
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or("Expected a finite numeric input")?;
            if opts.params.insert(name.to_owned(), value).is_some() {
                return Err(format!("Duplicate parameter {name}"));
            }
        }
        opts.numeric = !self.no_numeric;
        opts.sample_rate = self.sample_rate.parse().unwrap();
        opts.tracks = self.track.iter().map(|&t| usize::from(t)).collect();
        opts.tracks.sort_unstable();
        opts.tracks.dedup();
        opts.clip = self.clip.clone();
        opts.strict_refs = self.strict_refs;
        opts.strict_svg = self.strict_svg;
        opts.projection_digits = self.projection_digits.into();
        if let Some(jobs) = self.jobs {
            opts.jobs = jobs.into()
        }
        opts.optimization = self.optimization.unwrap_or(if release { 2 } else { 0 });
        opts.optimize_2d = self.optimize_2d || release && opts.optimization != 0;
        opts.svg_target = self.svg_target.clone();
        if self
            .visual_error
            .is_some_and(|e| !e.is_finite() || e <= 0.0 || opts.optimization != 2)
        {
            return Err("--visual-error requires -O2 and a finite positive number".into());
        }
        opts.visual_error = self
            .visual_error
            .or_else(|| (opts.optimization == 2).then_some(0.15));
        if opts.optimize_2d && opts.optimization == 0 {
            return Err("--optimize-2d requires -O1 or -O2".into());
        }
        if opts.svg_target == "chromium" && (opts.optimization != 2 || !opts.optimize_2d) {
            return Err("--svg-target chromium requires -O2 --optimize-2d".into());
        }
        let d = Limits::default();
        opts.limits = Limits {
            steps: self.max_steps.unwrap_or(d.steps),
            allocation: self.max_allocation.unwrap_or(d.allocation),
            depth: self.max_depth.unwrap_or(d.depth),
            array: self.max_array.unwrap_or(d.array),
            string: self.max_string.unwrap_or(d.string),
            nodes: self.max_nodes.unwrap_or(d.nodes),
            output: self.max_output.unwrap_or(d.output),
            audio_events: self.max_audio_events.unwrap_or(d.audio_events),
            audio_samples: self.max_audio_samples.unwrap_or(d.audio_samples),
            audio_frames: self.max_audio_frames.unwrap_or(d.audio_frames),
            export_bytes: self.max_export_bytes.unwrap_or(d.export_bytes),
            modules: self.max_modules.unwrap_or(d.modules),
            module_depth: self.max_module_depth.unwrap_or(d.module_depth),
            source_bytes: self.max_source_bytes.unwrap_or(d.source_bytes),
        };
        Ok(opts)
    }
}
