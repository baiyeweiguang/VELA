//! Track cuts, exact boundaries and signed 16-bit stereo WAV delivery.
use super::schedule::{Sampling, Track};
use crate::host::Resources;
use crate::{clock::seconds, host::Limits, Error, Result};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use serde_json::{json, Value as Json};
pub fn export_error(message: impl Into<String>) -> Error {
    Error::new(0, "E_EXPORT_TIME", message)
}
pub fn budget(limits: &Limits, metric: &str, n: usize) -> Result<()> {
    let limit = limits.get(metric).unwrap_or(0);
    if n <= limit {
        return Ok(());
    }
    let option = format!("--max-{}", metric.replace('_', "-"));
    let mut e = Error::new(
        0,
        "E_BUDGET",
        format!("Budget exceeded for {metric}, used {n}, limit {limit} ({option})"),
    );
    e.details.insert(
        "budget".into(),
        json!({"metric":metric,"used":n,"limit":limit,"option":option}),
    );
    Err(e)
}
fn valid(t: f64, name: &str) -> Result<f64> {
    if !(0.0..=3.4e38).contains(&t) {
        return Err(export_error(format!(
            "{name} must be a finite nonnegative time in seconds"
        )));
    }
    Ok(t)
}

/// A window retains the natural timeline length for duration inference and
/// trim/pad diagnostics, even when no sampled frame falls inside it.
#[derive(Clone, Copy)]
pub struct Pcm<'a> {
    pub bytes: &'a [u8],
    pub origin: usize,
    pub frames: usize,
}
impl<'a> Pcm<'a> {
    pub fn full(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            origin: 0,
            frames: bytes.len() / 8,
        }
    }
    pub fn from_track<H: Sampling>(audio: &'a Track<H>) -> Self {
        if !audio.windowed {
            return Self::full(&audio.pcm);
        }
        Self {
            bytes: &audio.pcm,
            origin: audio.first_frame,
            frames: audio
                .events
                .iter()
                .map(|e| e.start + e.frames)
                .max()
                .unwrap_or(0),
        }
    }
}

pub struct Clip<'a> {
    pub start: f64,
    pub duration: Option<BigRational>,
    pub frames: usize,
    pub rate: Option<usize>,
    pub pcm: &'a [u8],
    pub diagnostics: Vec<String>,
}

impl<'a> Clip<'a> {
    pub fn duration_seconds(&self) -> Option<f64> {
        self.duration.as_ref().and_then(ToPrimitive::to_f64)
    }

    pub fn select(
        source: Pcm<'a>,
        rate: usize,
        visual: &Json,
        limits: &Limits,
        format: &str,
        start: f64,
        duration: Option<f64>,
    ) -> Result<Self> {
        let Pcm {
            bytes: pcm,
            origin,
            frames,
        } = source;
        if pcm.len() % 8 != 0 || !matches!(rate, 44_100 | 48_000) {
            return Err(export_error(
                "Expected stereo float32 PCM at 44100 or 48000 Hz",
            ));
        }
        valid(start, "start")?;
        let audio_end = BigRational::new(frames.into(), rate.into());
        let known = matches!(visual["kind"].as_str(), Some("static" | "finite"));
        let visual_end = visual["end"].as_f64().map(seconds);
        let declared = visual["declared"] == true && visual_end.is_some();
        let length = if declared {
            visual_end
        } else {
            known.then(|| audio_end.clone().max(visual_end.unwrap_or_default()))
        };
        let mut clip = Self {
            start,
            duration: length,
            frames,
            rate: (frames > 0).then_some(rate),
            pcm,
            diagnostics: vec![],
        };
        if format == "assets" {
            if start != 0.0 || duration.is_some() {
                return Err(export_error(
                    "The assets format exports the entire work. Omit --start and --duration",
                ));
            }
            if !declared || pcm.is_empty() {
                return Ok(clip);
            }
        }
        let first_time = seconds(start);
        let last_time = if let Some(t) = duration {
            valid(t, "duration")?;
            valid(start + t, "start + duration")?;
            &first_time + seconds(t)
        } else if format == "wav" && !declared {
            if frames == 0 {
                return Err(export_error(
                    "Specify duration to export a silent WAV from a work without audio",
                ));
            }
            audio_end
        } else {
            let end = clip.duration.as_ref().ok_or_else(|| {
                export_error(format!(
                    "Specify duration to export an animation with infinite or unknown length to {}",
                    format.to_ascii_uppercase()
                ))
            })?;
            valid(end.to_f64().unwrap_or(f64::INFINITY), "end")?;
            if end.is_zero() && frames == 0 && visual["kind"] == "static" {
                if format == "mp4" {
                    return Err(export_error(
                        "Specify --duration to export a static image to MP4",
                    ));
                }
                return Ok(clip);
            }
            end.clone()
        };
        if last_time <= first_time {
            return Err(export_error("Export duration must be positive"));
        }
        // Only PCM boundaries are quantized. A video frame remains eligible
        // exactly while start + i/fps is before the requested end.
        clip.duration = Some(&last_time - &first_time);
        if frames == 0 && format != "wav" {
            return Ok(clip);
        }
        if &last_time * BigInt::from(rate) >= BigRational::from_integer(BigInt::from(1u64 << 53)) {
            return Err(export_error(
                "Export time exceeds the exact sample frame range",
            ));
        }
        let frame = |t| crate::audio::frame_at(t, rate);
        let first = frame(first_time);
        let last = frame(last_time);
        let count = last.saturating_sub(first);
        if count == 0 && format != "mp4" {
            return Err(export_error(
                "The export interval is shorter than one audio frame",
            ));
        }
        budget(limits, "audio_frames", count)?;
        clip.frames = count;
        clip.rate = (count > 0).then_some(rate);
        if format != "mp4" {
            clip.duration = Some(BigRational::new(count.into(), rate.into()));
        }
        let offset = |frame: usize| frame.saturating_sub(origin).min(pcm.len() / 8) * 8;
        clip.pcm = &pcm[offset(first)..offset(last)];
        if clip.pcm.len() / 8 != last.min(frames) - first.min(frames) {
            return Err(export_error(
                "Export interval falls outside the sampled audio window",
            ));
        }
        if last < frames {
            clip.diagnostics
                .push(format!("Trimmed {} trailing frames", frames - last))
        }
        if clip.pcm.len() / 8 < count {
            clip.diagnostics.push(format!(
                "Padded the end with {} silent frames",
                count - clip.pcm.len() / 8
            ))
        }
        Ok(clip)
    }
}

pub fn wave(
    pcm: &[u8],
    frames: usize,
    rate: usize,
    limits: &Limits,
    other: usize,
    mut cache: Option<&mut dyn Resources>,
) -> Result<Vec<u8>> {
    let size = frames.saturating_mul(4);
    budget(
        limits,
        "export_bytes",
        size.saturating_add(44).saturating_add(other),
    )?;
    if size > u32::MAX as usize - 36 {
        return Err(Error::new(0, "E_BUDGET", "WAV exceeds the RIFF size limit"));
    }
    let mut out = Vec::with_capacity(44 + size);
    out.extend(b"RIFF");
    out.extend((36 + size as u32).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    out.extend((rate as u32).to_le_bytes());
    out.extend((4 * rate as u32).to_le_bytes());
    out.extend(b"\x04\0\x10\0data");
    out.extend((size as u32).to_le_bytes());
    // The signed 16-bit conversion is independent of the absolute offset
    // and rate. Reuse the same block when only another track has changed.
    for chunk in pcm.chunks(65536) {
        if let Some(vm) = cache.as_deref_mut() {
            if let Some(bytes) = vm.product_get("wav", chunk) {
                if bytes.len() == chunk.len() / 2 {
                    out.extend_from_slice(&bytes);
                    continue;
                }
            }
        }
        let start = out.len();
        for bytes in chunk.chunks_exact(4) {
            let sample = f32::from_le_bytes(bytes.try_into().unwrap()) as f64;
            let value = (sample * 32768.0 + 0.5).floor() as i16;
            out.extend(value.to_le_bytes());
        }
        if let Some(vm) = cache.as_deref_mut() {
            vm.product_put("wav", chunk, out[start..].to_owned());
        }
    }
    out.resize(44 + size, 0);
    Ok(out)
}

pub fn wav(pcm: &[u8], rate: usize) -> Result<Vec<u8>> {
    if pcm.len() % 8 != 0 || !matches!(rate, 44_100 | 48_000) {
        return Err(export_error(
            "Expected stereo float32 PCM at 44100 or 48000 Hz",
        ));
    }
    wave(pcm, pcm.len() / 8, rate, &Limits::default(), 0, None)
}

/// Only a full project build may publish reusable PCM16 chunks.
pub fn encode_assets<H: Sampling>(
    vm: &mut H,
    svg: &[u8],
    visual: &Json,
) -> Result<(Vec<u8>, Json)> {
    let pcm = std::mem::take(&mut vm.track_mut().pcm);
    let limits = vm.budget().limits.clone();
    let rate = vm.options().sample_rate;
    let result = encode(
        svg,
        Pcm::full(&pcm),
        rate,
        visual,
        &limits,
        "assets",
        0.,
        None,
        Some(vm),
        |_| unreachable!("assets have no player"),
    );
    vm.track_mut().pcm = pcm;
    result
}

#[allow(clippy::too_many_arguments)]
pub fn encode(
    svg: &[u8],
    pcm: Pcm,
    rate: usize,
    visual: &Json,
    limits: &Limits,
    format: &str,
    start: f64,
    duration: Option<f64>,
    cache: Option<&mut dyn Resources>,
    validate: impl FnOnce(&[u8]) -> Result<(u32, u32)>,
) -> Result<(Vec<u8>, Json)> {
    let size = if format == "html" {
        Some(validate(svg)?)
    } else {
        None
    };
    let clip = Clip::select(pcm, rate, visual, limits, format, start, duration)?;
    let bytes = match format {
        "assets" if pcm.bytes.is_empty() => {
            budget(limits, "export_bytes", svg.len())?;
            vec![]
        }
        "assets" | "wav" => wave(
            clip.pcm,
            clip.frames,
            rate,
            limits,
            if format == "assets" { svg.len() } else { 0 },
            cache,
        )?,
        "html" => super::player::html(svg, size.unwrap(), &clip, limits)?,
        _ => {
            return Err(Error::new(
                0,
                "E_EXPORT_UNSUPPORTED",
                "Export format must be assets, wav or html",
            ))
        }
    };
    let info = json!({"format":format,"files":{},"start":clip.start,"duration":clip.duration_seconds(),"requested_duration":duration,
       "audio_frames":clip.frames,"sample_rate":clip.rate,"diagnostics":clip.diagnostics});
    Ok((bytes, info))
}

/// Upper bound for a validated window, including one boundary frame,
/// interleaved samples, mixer scratch and the PCM16 WAV.
pub fn window_bytes(duration: crate::vector::Time, rate: usize) -> usize {
    if duration.1 == 0 || duration.0 <= 0 {
        return usize::MAX;
    }
    let frames = (duration.0 as u128 * rate as u128).div_ceil(duration.1 as u128);
    usize::try_from(frames)
        .unwrap_or(usize::MAX)
        .saturating_add(1)
        .saturating_mul(24)
        .saturating_add(44)
}

/// Charge the exact window before executing the program. The host runs its
/// existing entry point once and verifies any delivery contracts afterwards.
pub fn window<H: Sampling>(
    vm: &mut H,
    at: crate::vector::Time,
    duration: crate::vector::Time,
    blocks: Option<H::Store>,
    run: impl FnOnce(&mut H) -> Result<()>,
) -> Result<Vec<u8>> {
    let seconds = |t: crate::vector::Time| {
        if t.1 == 0 {
            return Err(export_error("Zero time denominator"));
        }
        Ok(BigRational::new(t.0.into(), t.1.into()))
    };
    let rate = vm.options().sample_rate;
    let frames = vm
        .track_mut()
        .select(seconds(at)?, Some(seconds(duration)?), rate, blocks)?
        .ok_or_else(|| export_error("Expected an audio duration"))?;
    if frames == 0 {
        return Err(export_error(
            "The export interval is shorter than one audio frame",
        ));
    }
    budget(&vm.budget().limits, "audio_frames", frames)?;
    run(vm)?;
    let limits = vm.budget().limits.clone();
    wave(&vm.track().pcm, frames, rate, &limits, 0, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scratch_includes_one_rounding_frame_and_the_header() {
        use crate::vector::Time;
        assert_eq!(window_bytes(Time(1, 3), 48_000), 16_001 * 24 + 44);
        assert_eq!(window_bytes(Time(1, 7), 48_000), 6_859 * 24 + 44);
        assert_eq!(window_bytes(Time(i64::MAX, 1), 48_000), usize::MAX);
        assert_eq!(window_bytes(Time(1, 0), 48_000), usize::MAX);
    }

    #[test]
    fn adjacent_windows_share_one_sample_grid() {
        let mut pcm = Vec::new();
        for i in 0..4410 {
            let x = i as f32 / 5000.0;
            pcm.extend_from_slice(&x.to_le_bytes());
            pcm.extend_from_slice(&(-x).to_le_bytes());
        }
        let visual = json!({"kind":"static","end":null});
        let mut result = vec![];
        for (start, duration) in [(0., 0.004), (0.004, 0.051), (0.055, 0.045)] {
            let (wave, _) = encode(
                &[],
                Pcm::full(&pcm),
                44100,
                &visual,
                &Limits::default(),
                "wav",
                start,
                Some(duration),
                None,
                |_| unreachable!(),
            )
            .unwrap();
            result.extend_from_slice(&wave[44..]);
        }
        assert_eq!(result, wav(&pcm, 44100).unwrap()[44..]);
    }

    #[test]
    fn measure_encoded_stereo_and_reject_truncated_or_misaligned_data() {
        let pcm: Vec<_> = [0.5f32, -0.5, 0., 0.25]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let bytes = wav(&pcm, 48000).unwrap();
        let w = crate::audio::observe::wav(&bytes).unwrap();
        assert_eq!((w.frames, w.rate, w.peak), (2, 48000, 16384));
        assert_eq!(
            w.sample(0, 1).unwrap(),
            BigRational::new((-1).into(), 2.into())
        );
        assert!(w.sample(0, 2).is_err());
        assert!(w.sample(2, 0).is_err());
        assert!(crate::audio::observe::wav(&bytes[..bytes.len() - 1]).is_err());
        assert!(wav(&pcm[1..], 48000).is_err());
    }
}
