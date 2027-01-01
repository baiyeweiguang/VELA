//! Exact facts for verification. Decode the final file independently of
//! the encoder and retain the authored locations of contributing events.
use super::Record;
use crate::host::Options;
use num_bigint::BigInt;
use num_rational::BigRational as Q;
use serde_json::{json, Value as Json};
type Check<T> = Result<T, String>;
fn int(x: impl Into<BigInt>) -> Q {
    Q::from_integer(x.into())
}
pub struct Wav<'a> {
    bytes: &'a [u8],
    pub frames: usize,
    pub rate: u32,
    pub peak: u32,
}
pub fn wav(b: &[u8]) -> Check<Wav<'_>> {
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    if b.len() < 44
        || &b[0..4] != b"RIFF"
        || u32_at(4) as usize != b.len() - 8
        || &b[8..24] != b"WAVEfmt \x10\0\0\0\x01\0\x02\0"
        || &b[32..40] != b"\x04\0\x10\0data"
        || u32_at(40) as usize != b.len() - 44
        || !b.len().is_multiple_of(4)
        || !matches!(u32_at(24), 44100 | 48000)
        || u32_at(28) != 4 * u32_at(24)
    {
        return Err("Expected a complete VELA stereo PCM16 WAV".into());
    }
    let peak = b[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b).unsigned_abs() as u32)
        .max()
        .unwrap_or(0);
    Ok(Wav {
        bytes: b,
        frames: (b.len() - 44) / 4,
        rate: u32_at(24),
        peak,
    })
}

impl Wav<'_> {
    pub fn field(&self, name: &str) -> Check<Q> {
        Ok(match name {
            "wav.channels" => int(2),
            "wav.frames" => int(self.frames),
            "wav.sampleRate" => int(self.rate),
            "wav.peak" => int(self.peak) / int(32768),
            "wav.duration" => int(self.frames) / int(self.rate),
            _ => return Err(format!("Unknown WAV field {name}")),
        })
    }
    pub fn sample(&self, i: usize, c: usize) -> Check<Q> {
        if i >= self.frames || c >= 2 {
            return Err("WAV sample outside frame or channel range".into());
        }
        let p = 44 + i * 4 + c * 2;
        Ok(int(i16::from_le_bytes([self.bytes[p], self.bytes[p + 1]])) / int(32768))
    }
}
pub enum Fact {
    Count(usize),
    Peak(f64),
    Flag(bool),
}
impl Record {
    /// Version-one evidence distinguishes two schedules even when they
    /// produce identical samples. Final WAV claims still decode delivered bytes.
    pub fn proof_digests(&self, opts: &Options, digest: fn(&[u8]) -> String) -> (String, String) {
        let events: Vec<_> = self
            .events
            .iter()
            .map(|e| (e.track, e.start, e.frames))
            .collect();
        let schedule = (opts.sample_rate, &opts.tracks, &events);
        let process = (
            opts.sample_rate,
            &opts.tracks,
            &events,
            self.peak.to_bits(),
            self.peak_position,
            self.first_frame,
            self.clipped_frames,
            self.pcm.len(),
            opts.svg_only,
        );
        (
            digest(&serde_json::to_vec(&process).unwrap()),
            digest(&serde_json::to_vec(&schedule).unwrap()),
        )
    }

    pub fn fact(&self, name: &str, opts: &Options) -> Check<Option<Fact>> {
        if name == "audio.eventCount" {
            return Ok(Some(Fact::Count(self.events.len())));
        }
        let value = match name {
            "preClipPeak" | "mix.preClipPeak" => Fact::Peak(self.peak),
            "mix.peakFrame" => Fact::Count(self.peak_position / 2),
            "mix.peakChannel" => Fact::Count(self.peak_position % 2),
            "mix.clippedFrames" => Fact::Count(self.clipped_frames),
            "mix.frames" => Fact::Count(self.pcm.len() / 8),
            _ => return Ok(None),
        };
        if opts.svg_only {
            return Err("No mix in SVG-only mode".into());
        }
        Ok(Some(value))
    }
    pub fn event_field(&self, i: usize, field: &str, opts: &Options) -> Check<Fact> {
        let e = self
            .events
            .get(i)
            .ok_or("Event index outside the schedule")?;
        Ok(Fact::Count(match field {
            ".endFrame" => e.start + e.frames,
            ".selected" => {
                return Ok(Fact::Flag(
                    opts.tracks.is_empty() || opts.tracks.contains(&e.track),
                ))
            }
            ".track" => e.track,
            ".startFrame" => e.start,
            ".frames" => e.frames,
            _ => return Err(format!("Unsupported event field {field}")),
        }))
    }
    pub fn witness(&self, opts: &Options, position: impl Fn(usize, usize) -> Json) -> Json {
        let frame = self.peak_position / 2;
        let channel = self.peak_position % 2;
        let events: Vec<_> = self
            .events
            .iter()
            .filter(|e| opts.tracks.is_empty() || opts.tracks.contains(&e.track))
            .filter(|e| e.contributes(frame, channel))
            .take(32)
            .map(|e| json!({"index":e.index,"track":e.track,"source":position(e.file,e.at)}))
            .collect();
        json!({"peak":self.peak,"frame":frame,"channel":channel,"events":events})
    }
}
