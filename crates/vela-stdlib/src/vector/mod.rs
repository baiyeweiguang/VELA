//! Numeric paths and frame buffers shared with 2D renderers.
pub mod image;
pub mod motion;
pub mod path;
pub mod ports;
pub mod svg;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
pub type Transform = [f64; 6];
pub const IDENTITY: Transform = [1., 0., 0., 1., 0., 0.];
pub type Color = [u8; 4];
pub type Result<T> = std::result::Result<T, Error>;

/// Compose the parent transform with an instance in local coordinates.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub enum Geometry {
    Rect(f64, f64, f64, f64),
    Circle(f64, f64, f64),
    Ellipse(f64, f64, f64, f64),
    Path(Arc<[Verb]>),
}
pub use crate::path::Verb;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub enum Paint {
    Solid(Color),
    // Keep the common case inline. Animated nodes can share immutable stops
    // and transforms without storing two full gradients on every draw.
    #[serde(untagged)]
    Gradient(Arc<Gradient>),
}
#[derive(Debug, Clone, Serialize, PartialEq)]
pub enum Gradient {
    Linear {
        start: [f64; 2],
        end: [f64; 2],
        stops: Arc<[(f64, Color)]>,
        transform: Transform,
    },
    Radial {
        center: [f64; 2],
        radius: f64,
        focal: [f64; 2],
        stops: Arc<[(f64, Color)]>,
        transform: Transform,
    },
}
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Stroke {
    pub paint: Paint,
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
    pub dash: Arc<[f64]>,
    pub dash_offset: f64,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum Cap {
    Butt,
    Round,
    Square,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum Join {
    Miter,
    Round,
    Bevel,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Time(pub i64, pub u64);
impl Default for Time {
    fn default() -> Self {
        Self(0, 1)
    }
}
impl Time {
    pub fn seconds(self) -> f64 {
        self.0 as f64 / self.1 as f64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct FrameSpec {
    #[serde(default)]
    pub at: Time,
    pub viewport_px: [u32; 2],
    pub roi_px: Option<[u32; 4]>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub pixels: Arc<[u8]>,
    pub size: [u32; 2],
    pub origin_px: [u32; 2],
}
impl Frame {
    pub fn from_region([x, y, w, h]: [u32; 4], pixels: impl Into<Arc<[u8]>>) -> Self {
        Self {
            pixels: pixels.into(),
            size: [w, h],
            origin_px: [x, y],
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Error {
    pub code: String,
    pub message: String,
    pub origin: usize,
    pub retryable: bool,
}
impl Error {
    pub fn new(code: &str, message: impl Into<String>, origin: usize) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            origin,
            retryable: matches!(code, "E_QUEUE_FULL" | "E_MEMORY_BUDGET"),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at byte {}: {}", self.code, self.origin, self.message)
    }
}
impl std::error::Error for Error {}

#[derive(Default, Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Stats(pub BTreeMap<String, u64>);
impl Stats {
    pub fn add(&mut self, key: &str, n: u64) {
        if let Some(value) = self.0.get_mut(key) {
            *value += n;
        } else {
            self.0.insert(key.to_owned(), n);
        }
    }
}

#[derive(Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
    poll: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}
impl CancelToken {
    pub fn new(poll: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            poll: Some(Arc::new(poll)),
            ..Self::default()
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    /// Read only the latched bit. Scheduler locks never cover a host callback.
    pub fn flagged(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn is_cancelled(&self) -> bool {
        if self.flagged() {
            return true;
        }
        if self.poll.as_ref().is_some_and(|f| f()) {
            self.cancel();
            return true;
        }
        false
    }
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::new("E_CANCELLED", "Request cancelled", 0))
        } else {
            Ok(())
        }
    }
}
impl FrameSpec {
    pub fn region(&self) -> Result<[u32; 4]> {
        let [w, h] = self.viewport_px;
        if self.at.1 == 0 {
            return Err(Error::new("E_TIME", "Expected a nonzero denominator", 0));
        }
        let r = self.roi_px.unwrap_or([0, 0, w, h]);
        let [x, y, rw, rh] = r;
        if rw == 0 || rh == 0 || rw > w || rh > h || x > w - rw || y > h - rh {
            return Err(Error::new(
                "E_REGION",
                "Expected a nonempty device rectangle inside the viewport",
                0,
            ));
        }
        if w > 1 << 22 || h > 1 << 22 || u64::from(rw) * u64::from(rh) > 1 << 26 {
            return Err(Error::new(
                "E_MEMORY_BUDGET",
                "Viewport extent or requested pixels exceed CPU limits",
                0,
            ));
        }
        Ok(r)
    }
}
fn finite(nums: &[f64]) -> bool {
    nums.iter().all(|n| n.is_finite())
}
impl Geometry {
    pub fn validate(&self, at: usize) -> Result<()> {
        use Verb::*;
        let ok = match self {
            Self::Rect(x, y, w, h) => {
                *w >= 0. && *h >= 0. && finite(&[*x, *y, *w, *h, x + w, y + h])
            }
            Self::Ellipse(x, y, a, b) => {
                *a >= 0. && *b >= 0. && finite(&[*x, *y, *a, *b, x + a, x - a, y + b, y - b])
            }
            Self::Circle(x, y, r) => *r >= 0. && finite(&[*x, *y, *r, x + r, x - r, y + r, y - r]),
            Self::Path(verbs) => {
                if !matches!(verbs.first(), Some(Move(..))) {
                    return Err(invalid(at, "A path must begin with Move"));
                }
                verbs
                    .iter()
                    .all(|v| v.visit(|_, points| finite(points.as_flattened())))
            }
        };
        if !ok {
            return Err(invalid(
                at,
                "Expected finite coordinates and nonnegative extents",
            ));
        }
        Ok(())
    }
}
fn invalid(at: usize, message: &str) -> Error {
    Error::new("E_SCENE", message, at)
}
impl Time {
    pub fn normalized(self) -> Result<Self> {
        if self.1 == 0 {
            return Err(Error::new("E_TIME", "Zero time denominator", 0));
        }
        let (mut a, mut b) = (self.1, self.0.unsigned_abs());
        while b > 0 {
            (a, b) = (b, a % b)
        }
        Ok(Self(
            (i128::from(self.0) / i128::from(a)) as i64,
            self.1 / a,
        ))
    }
    /// Exact start + index / rate. Does not accumulate rounded frame times.
    pub fn offset(self, index: u64, rate: u32) -> Result<Self> {
        let base = self.normalized()?;
        let err = || Error::new("E_TIME", "Invalid rate or time out of range", 0);
        if rate == 0 {
            return Err(err());
        }
        let n = i128::from(base.0) * i128::from(rate);
        let n = n
            .checked_add(
                i128::from(index)
                    .checked_mul(i128::from(base.1))
                    .ok_or_else(err)?,
            )
            .ok_or_else(err)?;
        let d = i128::from(base.1) * i128::from(rate);
        let (mut a, mut b) = (d, n.abs());
        while b > 0 {
            (a, b) = (b, a % b)
        }
        Ok(Self(
            (n / a).try_into().map_err(|_| err())?,
            (d / a).try_into().map_err(|_| err())?,
        ))
    }
    /// First sample whose timestamp is at or after this time.
    pub fn sample_index(self, rate: u32) -> Result<u64> {
        if rate == 0 || self.0 < 0 || self.1 == 0 {
            return Err(Error::new(
                "E_TIME",
                "Expected nonnegative time and positive rate",
                0,
            ));
        }
        (self.0 as u128 * u128::from(rate))
            .div_ceil(u128::from(self.1))
            .try_into()
            .map_err(|_| Error::new("E_TIME", "Sample index overflow", 0))
    }
}
impl Frame {
    pub fn rgba(&self) -> Result<Vec<u8>> {
        let [w, h] = self.size;
        if w == 0
            || h == 0
            || u64::from(w) * u64::from(h) > 1 << 26
            || self.pixels.len() != w as usize * h as usize * 4
        {
            return Err(Error::new("E_FRAME", "Invalid packed frame size", 0));
        }
        let mut out = self.pixels.to_vec();
        for px in out.chunks_exact_mut(4) {
            let a = u32::from(px[3]);
            for c in &mut px[..3] {
                *c = if a == 0 {
                    0
                } else {
                    ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8
                };
            }
        }
        Ok(out)
    }
}
