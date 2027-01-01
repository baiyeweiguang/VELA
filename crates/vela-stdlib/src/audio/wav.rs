//! RIFF/WAVE validation and PCM conversion, without file access.
use crate::TypedArray;
pub struct Recording<'a> {
    pub rate: u32,
    pub channels: usize,
    bytes: usize,
    float: bool,
    data: &'a [u8],
}

pub fn parse(wav: &[u8]) -> Option<Recording<'_>> {
    let word = |b: &[u8]| u16::from_le_bytes([b[0], b[1]]) as usize;
    let long = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    if wav.get(..4)? != b"RIFF"
        || wav.get(8..12)? != b"WAVE"
        || long(&wav[4..]) as usize != wav.len() - 8
    {
        return None;
    }
    let mut rest = &wav[12..];
    let (mut fmt, mut pcm) = (None, None);
    while !rest.is_empty() {
        let header = rest.get(..8)?;
        let len = long(&header[4..]) as usize;
        let payload = &rest[8..];
        let chunk = payload.get(..len)?;
        match &header[..4] {
            b"fmt " if fmt.is_none() => fmt = Some(chunk.get(..16)?),
            b"data" if pcm.is_none() => pcm = Some(chunk),
            b"fmt " | b"data" => return None,
            _ => {}
        }
        // Some writers omit the alignment byte after a final odd-length data chunk.
        rest = if &header[..4] == b"data" && len == payload.len() {
            &[]
        } else {
            payload.get(len.checked_add(len % 2)?..)?
        };
    }
    let (f, data) = (fmt?, pcm?);
    let channels = word(&f[2..]);
    let rate = long(&f[4..]);
    let bits = word(&f[14..]);
    let float = match (word(f), bits) {
        (1, 8 | 16 | 24 | 32) => false,
        (3, 32) => true,
        _ => return None,
    };
    let bytes = bits / 8;
    let stride = channels * bytes;
    if !(1..=2).contains(&channels)
        || rate == 0
        || word(&f[12..]) != stride
        || long(&f[8..]) != rate.checked_mul(stride as u32)?
        || data.is_empty()
        || data.len() % stride != 0
    {
        return None;
    }
    Some(Recording {
        rate,
        channels,
        bytes,
        float,
        data,
    })
}

impl Recording<'_> {
    pub fn samples(&self) -> usize {
        self.data.len() / self.bytes
    }
    pub fn decode(&self) -> Option<TypedArray> {
        let Self {
            bytes, float, data, ..
        } = *self;
        let mut decoded = Vec::with_capacity(self.samples() * 4);
        for x in data.chunks_exact(bytes) {
            let value = if float {
                f32::from_le_bytes(x.try_into().unwrap())
            } else if bytes == 1 {
                (x[0] as f32 - 128.) / 128.
            } else {
                let mut buf = [0; 4];
                buf[4 - bytes..].copy_from_slice(x);
                i32::from_le_bytes(buf) as f32 / 2147483648.
            };
            if !value.is_finite() {
                return None;
            }
            decoded.extend_from_slice(&value.to_ne_bytes());
        }
        Some(TypedArray {
            kind: 'f',
            data: decoded.into(),
        })
    }
}

/// Decode an authorized resource. The host retains the path, fingerprint
/// and file access policy. No paths are resolved by the signal engine.
pub fn import<H: super::schedule::Sampling>(
    vm: &mut H,
    bytes: &[u8],
    path: &str,
    at: usize,
) -> crate::Result<(crate::value::Value<H::T>, u32, usize, usize)> {
    use crate::{value::Value, Error};
    use std::rc::Rc;
    let invalid = || {
        let msg = format!("Expected a nonempty mono or stereo WAV with PCM 8/16/24/32 or finite float32 samples ('{path}')");
        Error::new(at, "E_AUDIO_FORMAT", msg)
    };
    let wav = parse(bytes).ok_or_else(invalid)?;
    let (rate, channels, count) = (wav.rate, wav.channels, wav.samples());
    let frames = count / channels;
    if frames > vm.budget().limits.audio_frames {
        return Err(vm.budget().exceeded(at, "audio_frames", frames));
    }
    vm.budget().charge(at, count, count.saturating_mul(4))?;
    let samples = Value::Typed(Rc::new(wav.decode().ok_or_else(invalid)?));
    Ok((samples, rate, channels, frames))
}
