//! Committed samples and source locations used by tracing and verification.
use serde::Serialize;
#[derive(Serialize, Debug)]
pub struct AudioEvent {
    pub index: usize,
    pub at: usize,
    pub file: usize,
    pub track: usize,
    pub start: usize,
    pub frames: usize,
    pub channels: Option<usize>,
    pub calls: Vec<(String, usize)>,
    #[serde(default)]
    pub call_files: Vec<usize>,
    #[serde(skip)]
    pub pcm: Vec<f32>,
    /// Absolute origin of the stored segment. The schedule stays intact.
    #[serde(skip)]
    pub pcm_start: usize,
}

impl AudioEvent {
    pub(crate) fn pcm_end(&self) -> usize {
        self.pcm_start + self.channels.map_or(0, |n| self.pcm.len() / n)
    }
    pub fn contributes(&self, frame: usize, channel: usize) -> bool {
        (self.pcm_start..self.pcm_end()).contains(&frame)
            && self
                .channels
                .is_some_and(|n| self.pcm[(frame - self.pcm_start) * n + channel % n] != 0.)
    }
}

#[derive(Default)]
pub struct Record {
    pub events: Vec<AudioEvent>,
    pub pcm: Vec<u8>,
    pub sample_calls: usize,
    pub first_frame: usize,
    pub sampled_frames: usize,
    pub reused_frames: usize,
    pub windowed: bool,
    pub sampling: bool,
    pub last_frame: Option<usize>,
    pub peak: f64,
    pub peak_position: usize,
    pub clipped_frames: usize,
    pub optimized_events: usize,
    pub cache_hits: usize,
}
use serde_json::{json, Value as Json};
impl Record {
    pub fn trace(&self, kind: &str, e: &mut Json) {
        if kind == "sound" {
            if let Some(event) = self.events.last() {
                e["event_index"] = json!(event.index);
                e["track"] = json!(event.track);
                e["start_frame"] = json!(event.start);
                e["frames"] = json!(event.frames);
                e["channels"] = json!(event.channels);
                e["status"] = json!(if event.channels.is_some() {
                    "sampled"
                } else {
                    "skipped"
                });
            }
        }
    }
}
