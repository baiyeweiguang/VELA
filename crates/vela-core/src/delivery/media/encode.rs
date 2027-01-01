//! Encode time windows selected by the host.
use super::*;
use crate::Result;
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use vela_stdlib::audio::export::{self, export_error, wave, Clip, Pcm};
impl crate::Execution {
    /// Use the program's audio target directly. Keep rational host times
    /// exact up to the same absolute frame rounding used for CLI exports.
    pub(crate) fn window_wav(
        &mut self,
        program: &crate::Program,
        at: vela_stdlib::vector::Time,
        duration: vela_stdlib::vector::Time,
        blocks: Option<crate::audio::AudioBlocks>,
    ) -> Result<Vec<u8>> {
        let bytes = export::window(self, at, duration, blocks, |vm| {
            vm.run_program(crate::Output::AUDIO, program).map(|_| ())
        })?;
        if self.needs_delivery() {
            self.verify_delivery(None, Some(&bytes))?;
        }
        Ok(bytes)
    }
}

/// Timing and geometry shared by the video encoder and the manifest.
#[derive(serde::Serialize)]
pub struct VideoClip {
    format: &'static str,
    files: serde_json::Map<String, Json>,
    start: f64,
    pub duration: Option<f64>,
    requested_duration: Option<f64>,
    pub audio_frames: usize,
    sample_rate: Option<usize>,
    diagnostics: Vec<String>,
    pub fps: u16,
    pub video_frames: u64,
    pub width: u32,
    pub height: u32,
    encoded_width: u32,
    encoded_height: u32,
}

/// Source times are shared with WAV and HTML. One frame per instant in [start,end).
pub fn prepare_native_video(
    vm: &crate::Execution,
    [width, height]: [u32; 2],
    visual: &Json,
    start: f64,
    duration: Option<f64>,
    fps: u16,
) -> Result<(Vec<u8>, VideoClip)> {
    if !(1..=240).contains(&fps) {
        return Err(export_error("Expected 1 to 240 frames per second"));
    }
    let rate = vm.options.sample_rate;
    let clip = Clip::select(
        Pcm::from_track(&vm.audio),
        rate,
        visual,
        &vm.budget.limits,
        "mp4",
        start,
        duration,
    )?;
    let frames = (clip.duration.as_ref().unwrap() * BigInt::from(fps))
        .ceil()
        .to_integer()
        .to_u128()
        .unwrap_or(u128::MAX);
    if frames == 0 || frames > 72000 {
        return Err(export_error(
            "Use a shorter MP4 interval (at most 72000 frames)",
        ));
    }
    let wav = if clip.rate.is_some() {
        wave(clip.pcm, clip.frames, rate, &vm.budget.limits, 0, None)?
    } else {
        vec![]
    };
    let info = VideoClip {
        format: "mp4",
        files: Default::default(),
        start,
        duration: clip.duration_seconds(),
        requested_duration: duration,
        audio_frames: clip.frames,
        sample_rate: clip.rate,
        diagnostics: clip.diagnostics,
        fps,
        video_frames: frames as u64,
        width,
        height,
        encoded_width: width.next_multiple_of(2),
        encoded_height: height.next_multiple_of(2),
    };
    Ok((wav, info))
}
