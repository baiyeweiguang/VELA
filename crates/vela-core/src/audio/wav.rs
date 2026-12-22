//! Decode a local RIFF/WAVE recording into the standard immutable sample graph.
use super::*;
use crate::builtins::TypedArray;

struct Recording<'a> {
    rate: u32,
    channels: usize,
    bytes: usize,
    float: bool,
    data: &'a [u8],
}

fn parse(wav: &[u8]) -> Option<Recording<'_>> {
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

impl Vm {
    pub(super) fn read_wav(&mut self, args: Vec<Value>, at: usize) -> Result<Value> {
        let (path, raw) =
            self.read_resource(&args, at, "audio", "E_AUDIO_PATH", "E_AUDIO_DISABLED")?;
        let invalid = || {
            let msg = format!("Expected a nonempty mono or stereo WAV with PCM 8/16/24/32 or finite float32 samples ('{path}')");
            Error::new(at, "E_AUDIO_FORMAT", msg)
        };
        let Recording {
            rate,
            channels,
            bytes,
            float,
            data,
        } = parse(&raw).ok_or_else(invalid)?;
        let count = data.len() / bytes;
        let frames = count / channels;
        if frames > self.limits.audio_frames {
            return Err(self.exceeded(at, "audio_frames", frames));
        }
        self.charge(at, count, count.saturating_mul(4))?;
        let mut decoded = Vec::with_capacity(count * 4);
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
                return Err(invalid());
            }
            decoded.extend_from_slice(&value.to_ne_bytes());
        }
        let info = json!({"path":path,"sha256":format!("{:x}",Sha256::digest(&raw)),"size":raw.len(),"format":"wav","sample_rate":rate,"channels":channels,"frames":frames});
        if let Some(prev) = self.audio_resources.iter().find(|r| r["path"] == path) {
            if *prev != info {
                return Err(Error::new(
                    at,
                    "E_AUDIO_PATH",
                    format!("Recording changed during compilation ('{path}')"),
                ));
            }
        } else {
            self.audio_resources.push(info)
        }
        let samples = Value::Typed(Rc::new(TypedArray {
            kind: 'f',
            data: decoded,
        }));
        invoke(
            self,
            "sample",
            vec![
                samples,
                Value::Num(rate as f64),
                Value::Num(channels as f64),
            ],
            Value::Undefined,
            at,
        )
    }
}

impl Wave {
    pub(crate) fn sample_property(&self, key: &str) -> Option<f64> {
        if self.op != "sample" {
            return None;
        }
        let frames = match self.data.as_ref()? {
            Samples::Table(rows) => rows.len(),
            Samples::Packed(buf, n) => buf.len() / n,
        } as f64;
        let rate = self.args[0].as_num()?;
        match key {
            "frames" => Some(frames),
            "channels" => Some(self.channels as f64),
            "duration" => Some(frames / rate),
            "sampleRate" => Some(rate),
            _ => None,
        }
    }
}
