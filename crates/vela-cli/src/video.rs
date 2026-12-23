//! Keep external encoders outside the compiler and away from user output paths.
use super::{fs, media, Error, Json, Vm};
use std::{env, process::Command};
use vela_core::Result;

pub fn render(
    vm: &Vm,
    svg: &[u8],
    visual: &Json,
    start: f64,
    duration: Option<f64>,
    fps: u16,
) -> Result<(Vec<u8>, Json)> {
    let (wav, info) = media::prepare_video(vm, svg, visual, start, duration, fps)?;
    let io = |e: std::io::Error| Error::new(0, "E_EXPORT_IO", format!("MP4 staging failed ({e})"));
    let dir = tempfile::tempdir().map_err(io)?;
    let path = dir.path();
    fs::write(path.join("scene.svg"), svg).map_err(io)?;
    if !wav.is_empty() {
        fs::write(path.join("audio.wav"), wav).map_err(io)?;
    }
    let python = env::var_os("VELA_PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let output = Command::new(python)
        .args(["-I", "-c", include_str!("video.py")])
        .arg(info.to_string())
        .arg(vm.limits.export_bytes.to_string())
        .current_dir(path)
        .output()
        .map_err(|e| {
            let msg = format!(
                "Cannot start Python for MP4 export ({e}). Set VELA_PYTHON to the interpreter path"
            );
            Error::new(0, "E_EXPORT_IO", msg)
        })?;
    let target = path.join("movie.mp4");
    if let Ok(metadata) = fs::metadata(&target) {
        if metadata.len() > vm.limits.export_bytes as u64 {
            return Err(vm.exceeded(0, "export_bytes", metadata.len() as usize));
        }
    }
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr);
        return Err(Error::new(
            0,
            "E_EXPORT_IO",
            format!(
                "MP4 export failed. {}",
                msg.trim().chars().take(2000).collect::<String>()
            ),
        ));
    }
    let bytes = fs::metadata(&target).map_err(io)?.len();
    if bytes == 0 {
        return Err(Error::new(
            0,
            "E_EXPORT_IO",
            "The MP4 encoder returned an empty file",
        ));
    }
    Ok((fs::read(target).map_err(io)?, info))
}
