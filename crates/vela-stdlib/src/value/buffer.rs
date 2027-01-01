use std::{
    ops::{Deref, Range},
    sync::Arc,
};

/// An immutable byte window. The range is checked once at construction.
#[derive(Debug)]
pub struct Window {
    storage: Arc<Vec<u8>>,
    range: Range<usize>,
}
impl From<Vec<u8>> for Window {
    fn from(data: Vec<u8>) -> Self {
        Self {
            range: 0..data.len(),
            storage: Arc::new(data),
        }
    }
}
impl Deref for Window {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.storage[self.range.clone()]
    }
}
impl AsRef<[u8]> for Window {
    fn as_ref(&self) -> &[u8] {
        self
    }
}
impl Window {
    pub fn storage(&self) -> &Arc<Vec<u8>> {
        &self.storage
    }
    pub fn offset(&self) -> usize {
        self.range.start
    }
}

/// Immutable host-order numeric data.
#[derive(Debug)]
pub struct TypedArray {
    pub kind: char,
    pub data: Window,
}
impl TypedArray {
    pub fn view(storage: Arc<Vec<u8>>, kind: char, offset: usize, count: usize) -> Option<Self> {
        if !matches!(kind, 'B' | 'H' | 'I' | 'f' | 'd') {
            return None;
        }
        let end = offset.checked_add(count.checked_mul(Self::element_width(kind))?)?;
        if end > storage.len() {
            return None;
        }
        Some(Self {
            kind,
            data: Window {
                storage,
                range: offset..end,
            },
        })
    }
    pub fn width(&self) -> usize {
        Self::element_width(self.kind)
    }
    fn element_width(kind: char) -> usize {
        match kind {
            'B' => 1,
            'd' => 8,
            'H' => 2,
            _ => 4,
        }
    }
    pub fn len(&self) -> usize {
        self.data.len() / self.width()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, i: usize) -> Option<f64> {
        let bytes = self
            .data
            .get(i.checked_mul(self.width())?..)?
            .get(..self.width())?;
        Some(match self.kind {
            'B' => bytes[0] as f64,
            'd' => f64::from_ne_bytes(bytes.try_into().ok()?),
            'f' => f32::from_ne_bytes(bytes.try_into().ok()?) as f64,
            'H' => u16::from_ne_bytes(bytes.try_into().ok()?) as f64,
            'I' => u32::from_ne_bytes(bytes.try_into().ok()?) as f64,
            _ => return None,
        })
    }
    pub fn values(&self) -> impl Iterator<Item = f64> + '_ {
        (0..self.len()).filter_map(|i| self.get(i))
    }
}
