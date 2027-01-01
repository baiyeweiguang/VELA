use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use vela_core::{Limits, Options};

#[derive(Parser)]
#[command(name="vela", display_name="VELA", disable_help_subcommand=true, version=vela_core::frontend::VERSION, about="Compile VELA programs, run scripts and export media")]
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
        /// Write execution events as JSON Lines to stdout
        #[arg(long)]
        steps: bool,
        /// Save SVG snapshots during --steps
        #[arg(long, requires = "steps")]
        snapshot_dir: Option<PathBuf>,
    },
    /// Call an exported main(args) in a .vela script or linked .vprog
    Run {
        #[command(flatten)]
        input: Input,
        #[command(flatten)]
        modules: Modules,
        #[command(flatten)]
        limits: ProgramLimits,
        #[command(flatten)]
        runtime: Runtime,
        /// Strings passed to main, after --
        #[arg(last = true, value_name = "ARG")]
        args: Vec<String>,
    },
    /// Compile a reusable scene or script
    Build {
        #[command(flatten)]
        common: Link,
        /// Compile only this .vela file and leave its imports for vela link
        #[arg(long, conflicts_with = "no_imports")]
        unit: bool,
        /// Program (.vprog) or - for stdout
        #[arg(short, long, value_name = "PROGRAM")]
        output: Option<PathBuf>,
    },
    /// Link compiled units into a program, with the entry first
    Link {
        #[arg(value_name = "ENTRY")]
        entry: PathBuf,
        #[arg(value_name = "UNIT")]
        dependencies: Vec<PathBuf>,
        /// Linked program (.vprog) or - for stdout
        #[arg(short, long, value_name = "PROGRAM")]
        output: PathBuf,
        #[arg(long)]
        json_errors: bool,
        #[command(flatten)]
        limits: ProgramLimits,
    },
    /// Export by extension. Without -o, write project SVG and optional WAV
    Export {
        #[command(flatten)]
        common: Common,
        /// Write project assets under release/ with -O2 by default
        #[arg(long, conflicts_with = "output")]
        release: bool,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Ignore the incremental cache
        #[arg(long)]
        no_cache: bool,
        /// Write incremental statistics as JSON to stderr
        #[arg(long)]
        stats: bool,
        #[arg(long,value_parser=["png","svg","wav","html","assets","mp4"])]
        format: Option<String>,
        /// Native pixel dimensions, e.g. 1920,1080
        #[arg(long, value_delimiter = ',', value_name = "WIDTH,HEIGHT")]
        viewport: Vec<u32>,
        /// Device-pixel region within the viewport
        #[arg(long, value_delimiter = ',', value_name = "X,Y,WIDTH,HEIGHT")]
        roi: Vec<u32>,
        /// Native MP4 frame rate, 1–240 (default 30). Requires FFmpeg
        #[arg(long,value_parser=clap::value_parser!(u16).range(1..=240))]
        fps: Option<u16>,
        /// Absolute seconds. For SVG, request a single pose (including zero)
        #[arg(long, allow_negative_numbers = true)]
        start: Option<f64>,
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
        /// Set the compile-time Math.random() seed
        #[arg(long,value_parser=clap::value_parser!(u64).range(0..(1u64<<53)))]
        seed: Option<u64>,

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
    /// Run the shared incremental scene engine over JSON Lines
    #[cfg(feature = "scene")]
    Serve {
        /// Read requests from stdin and write responses to stdout
        #[arg(long, required = true)]
        stdio: bool,
    },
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
    /// Limit concurrent module compilations (1 for serial, default automatic)
    #[arg(short = 'j', long, default_value_t = 0)]
    jobs: usize,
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
            jobs: self.jobs,
            filename: input.filename(),
            module_root: root,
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
pub struct Link {
    #[command(flatten)]
    pub input: Input,
    #[command(flatten)]
    modules: Modules,
    /// Write a JSON compiler manifest to this file, or - for stdout
    #[arg(long)]
    pub manifest: Option<PathBuf>,
    #[command(flatten)]
    limits: ProgramLimits,
}

#[derive(Args, Debug)]
pub struct ProgramLimits {
    #[arg(long)]
    max_export_bytes: Option<usize>,
    #[arg(long)]
    max_modules: Option<usize>,
    #[arg(long)]
    max_module_depth: Option<usize>,
    #[arg(long)]
    max_source_bytes: Option<usize>,
}

impl ProgramLimits {
    pub fn get(&self) -> Limits {
        let d = Limits::default();
        Limits {
            export_bytes: self.max_export_bytes.unwrap_or(d.export_bytes),
            modules: self.max_modules.unwrap_or(d.modules),
            module_depth: self.max_module_depth.unwrap_or(d.module_depth),
            source_bytes: self.max_source_bytes.unwrap_or(d.source_bytes),
            ..d
        }
    }
}

impl Link {
    pub fn options(&self) -> Options {
        let mut opts = self.modules.options(&self.input);
        opts.limits = self.limits.get();
        opts
    }
}

#[derive(Args, Debug)]
pub struct Common {
    #[command(flatten)]
    pub link: Link,
    #[command(flatten)]
    runtime: Runtime,
    /// Read-only state for this observation
    #[arg(long, value_name = "JSON")]
    state: Option<String>,
    /// Read-only camera properties for this observation
    #[arg(long, value_name = "JSON")]
    camera: Option<String>,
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
    /// Decimal places for projected 3D coordinates
    #[arg(long,default_value_t=6,value_parser=clap::value_parser!(u8).range(0..=6))]
    projection_digits: u8,
    /// SVG encoding level. 0 keeps original paths, 1 and 2 compact projected paths and paint
    #[arg(short='O',long,value_parser=clap::value_parser!(u8).range(0..=2))]
    optimization: Option<u8>,
    /// Compact authored 2D paths and reuse static shapes and styles with -O1 or -O2
    #[arg(long)]
    optimize_2d: bool,
    #[arg(long,value_parser=["portable","chromium"],default_value="portable")]
    svg_target: String,
    /// Recheck protected fields from a previous manifest or a selective lock
    #[arg(long)]
    pub baseline: Option<PathBuf>,
    /// Override one numeric file input (repeat for multiple inputs)
    #[arg(long, value_name = "NAME=VALUE")]
    param: Vec<String>,
    #[arg(long)]
    max_nodes: Option<usize>,
    #[arg(long)]
    max_audio_events: Option<usize>,
    #[arg(long)]
    max_audio_samples: Option<usize>,
    #[arg(long)]
    max_audio_frames: Option<usize>,
}

#[derive(Args, Debug)]
pub struct Runtime {
    /// Set the Math.random() seed
    #[arg(long,value_parser=clap::value_parser!(u64).range(0..(1u64<<53)))]
    seed: Option<u64>,
    #[arg(long)]
    no_numeric: bool,
    /// Optional step limit per verification pass (unlimited by default)
    #[arg(long,value_parser=|s:&str|budget(s,1_000_000))]
    max_verification_steps: Option<usize>,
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
    max_output: Option<usize>,
}
impl Runtime {
    pub fn apply(&self, opts: &mut Options) {
        opts.seed = self.seed;
        opts.numeric = !self.no_numeric;
        if let Some(n) = self.max_verification_steps {
            opts.verification_steps = n;
        }
        let d = &opts.limits;
        opts.limits = Limits {
            steps: self.max_steps.unwrap_or(d.steps),
            allocation: self.max_allocation.unwrap_or(d.allocation),
            depth: self.max_depth.unwrap_or(d.depth),
            array: self.max_array.unwrap_or(d.array),
            string: self.max_string.unwrap_or(d.string),
            output: self.max_output.unwrap_or(d.output),
            ..opts.limits
        };
    }
}
impl Common {
    pub fn options(&self, release: bool) -> Result<Options, String> {
        let mut opts = self.link.options();
        self.runtime.apply(&mut opts);
        opts.inputs.state = self
            .state
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| format!("--state expects a JSON object ({e})"))?;
        opts.inputs.camera = self
            .camera
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| format!("--camera expects a JSON object ({e})"))?;
        opts.strict_verification = release;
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
        opts.sample_rate = self.sample_rate.parse().unwrap();
        opts.tracks = self.track.iter().map(|&t| usize::from(t)).collect();
        opts.tracks.sort_unstable();
        opts.tracks.dedup();
        opts.clip = self.clip.clone();
        opts.strict_refs = self.strict_refs;
        opts.strict_svg = self.strict_svg;
        opts.projection_digits = self.projection_digits.into();
        opts.optimization = self.optimization.unwrap_or(if release { 2 } else { 0 });
        opts.optimize_2d = self.optimize_2d || release && opts.optimization != 0;
        opts.svg_target = self.svg_target.clone();
        if opts.optimize_2d && opts.optimization == 0 {
            return Err("--optimize-2d requires -O1 or -O2".into());
        }
        if opts.svg_target == "chromium" && (opts.optimization != 2 || !opts.optimize_2d) {
            return Err("--svg-target chromium requires -O2 --optimize-2d".into());
        }
        let d = Limits::default();
        opts.limits = Limits {
            nodes: self.max_nodes.unwrap_or(d.nodes),
            audio_events: self.max_audio_events.unwrap_or(d.audio_events),
            audio_samples: self.max_audio_samples.unwrap_or(d.audio_samples),
            audio_frames: self.max_audio_frames.unwrap_or(d.audio_frames),
            ..opts.limits
        };
        Ok(opts)
    }
}

#[derive(Default)]
pub(super) struct View {
    pub(super) viewport: Option<[u32; 2]>,
    #[cfg(feature = "scene")]
    pub(super) roi: Option<[u32; 4]>,
}
impl View {
    pub fn new(
        viewport: Vec<u32>,
        roi: Vec<u32>,
        format: &str,
        duration: Option<f64>,
    ) -> super::Result<Self> {
        if (!roi.is_empty() || !viewport.is_empty() && format != "svg")
            && !matches!(format, "png" | "mp4")
        {
            return Err("Use --viewport with SVG, PNG or MP4. Use --roi with PNG or MP4".into());
        }
        if matches!(format, "png" | "svg") && duration.is_some() {
            return Err("Use --start for a single instant".into());
        }
        Ok(Self {
            viewport: if viewport.is_empty() {
                None
            } else {
                Some(
                    viewport
                        .try_into()
                        .map_err(|_| "Expected --viewport width,height")?,
                )
            },
            #[cfg(feature = "scene")]
            roi: if roi.is_empty() {
                None
            } else {
                Some(
                    roi.try_into()
                        .map_err(|_| "Expected --roi x,y,width,height")?,
                )
            },
        })
    }
}
