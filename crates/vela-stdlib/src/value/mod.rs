//! Shared value representation. Closures, lexical cells and executable code
//! remain private to the host. Native calls borrow the original identities.
mod buffer;
use crate::{
    number::{decimal, number},
    Result,
};
pub use buffer::TypedArray;
use indexmap::IndexMap;
use std::{cell::RefCell, collections::HashSet, fmt::Debug, rc::Rc};
use Value::*;
pub trait Types: Clone + Default + Debug + 'static {
    type Closure: Debug;
    type Fragment: Debug;
    type Collection: Debug;
    type Cursor: Debug;
    type Matrix: Debug;
    type Path: Debug;
    fn is_macro(f: &Self::Closure) -> bool;
    fn is_map(c: &Self::Collection) -> bool;
    fn matrix(values: Vec<f64>, at: usize) -> Result<Self::Matrix>;
    fn elements(m: &Self::Matrix) -> &[f64];
}
/// Logical names belong to one linked program. Address equality of the
/// scope is private to the VM. No pointer is ever encoded into a name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Label(std::sync::Arc<str>),
    Index(i64),
    Site(usize, usize, usize),
    Object(std::sync::Arc<Logical>),
    Placement,
}
#[derive(Clone, Debug)]
pub struct Logical(pub std::sync::Arc<()>, pub Vec<Part>);
impl PartialEq for Logical {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0) && self.1 == other.1
    }
}
impl Eq for Logical {}
impl std::hash::Hash for Logical {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.1.hash(h)
    }
}
/// Per-submission metadata. Never part of an SVG attribute or a cache payload.
#[derive(Clone, Debug)]
pub struct Placement {
    pub source: Option<std::sync::Arc<Logical>>,
    pub instance: std::sync::Arc<Logical>,
    pub keyed: bool,
}
#[derive(Debug, Default)]
pub enum Value<T: Types> {
    #[default]
    Undefined,
    Identity(std::sync::Arc<Logical>),
    Unset,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Units(Rc<Vec<u16>>),
    Array(Rc<RefCell<Vec<Value<T>>>>),
    Object(Rc<RefCell<IndexMap<String, Value<T>>>>),
    Function(Rc<T::Closure>),
    Fragment(Rc<T::Fragment>),
    Native(String),
    // Each read has a private language identity, even when a frozen
    // resource supplies the same backing storage to many executions.
    Bytes(Rc<std::sync::Arc<Vec<u8>>>),
    Collection(Rc<RefCell<T::Collection>>),
    Cursor(Rc<RefCell<T::Cursor>>),
    Typed(Rc<crate::TypedArray>),
    Matrix(Rc<T::Matrix>),
    Path2D(Rc<T::Path>),
    #[cfg(feature = "spatial")]
    Curve(Rc<crate::geometry::Curve>),
    #[cfg(feature = "media")]
    Wave(Rc<crate::audio::wave::Wave<Value<T>>>),
}
/// Runtime variants. The internal uninitialized sentinel cannot cross the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Undefined,
    Null,
    Bool,
    Number,
    String,
    Units,
    Array,
    Object,
    Collection,
    Cursor,
    Function,
    Native,
    Fragment,
    Identity,
    Bytes,
    Typed,
    Matrix,
    Path2D,
    Curve,
    Wave,
}

impl<T: Types> Value<T> {
    /// Classify in the defining crate, where Cargo selects the enum variants.
    pub fn runtime_kind(&self) -> Option<Kind> {
        Some(match self {
            Undefined => Kind::Undefined,
            Null => Kind::Null,
            Bool(_) => Kind::Bool,
            Num(_) => Kind::Number,
            Str(_) => Kind::String,
            Units(_) => Kind::Units,
            Array(_) => Kind::Array,
            Object(_) => Kind::Object,
            Collection(_) => Kind::Collection,
            Cursor(_) => Kind::Cursor,
            Function(_) => Kind::Function,
            Native(_) => Kind::Native,
            Fragment(_) => Kind::Fragment,
            Identity(_) => Kind::Identity,
            Bytes(_) => Kind::Bytes,
            Typed(_) => Kind::Typed,
            Matrix(_) => Kind::Matrix,
            Path2D(_) => Kind::Path2D,
            #[cfg(feature = "spatial")]
            Curve(_) => Kind::Curve,
            #[cfg(feature = "media")]
            Wave(_) => Kind::Wave,
            Unset => return None,
        })
    }
}

impl<T: Types> Value<T> {
    pub fn may_retain(&self) -> bool {
        self.library_name().is_some()
            || matches!(
                self,
                Self::Function(_)
                    | Self::Fragment(_)
                    | Self::Array(_)
                    | Self::Object(_)
                    | Self::Collection(_)
                    | Self::Cursor(_)
            )
    }
    pub fn bytes(data: impl Into<std::sync::Arc<Vec<u8>>>) -> Self {
        Self::Bytes(Rc::new(data.into()))
    }
    pub fn array(items: Vec<Value<T>>) -> Self {
        Self::Array(Rc::new(RefCell::new(items)))
    }
    pub fn object(items: IndexMap<String, Value<T>>) -> Self {
        Self::Object(Rc::new(RefCell::new(items)))
    }
    pub fn as_num(&self) -> Option<f64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<std::cell::Ref<'_, Vec<Value<T>>>> {
        match self {
            Self::Array(a) => Some(a.borrow()),
            _ => None,
        }
    }
    pub fn items(&self) -> Option<Vec<Self>> {
        match self {
            Self::Array(a) => Some(a.borrow().clone()),
            Self::Typed(a) => Some(a.values().map(Self::Num).collect()),
            _ => None,
        }
    }
    pub fn field(&self, k: &str) -> Self {
        match self {
            Self::Object(o) => o.borrow().get(k).cloned().unwrap_or_default(),
            _ => Self::Undefined,
        }
    }
    pub fn callable(&self) -> bool {
        match self {
            Self::Function(f) => !T::is_macro(f),
            Self::Native(n) => !matches!(
                n.as_str(),
                "Object" | "Map" | "Set" | "Array" | "Math" | "JSON" | "camera" | "Path2D"
            ),
            #[cfg(feature = "media")]
            Self::Wave(_) => true,
            _ => false,
        }
    }
    pub fn scalar(&self) -> Option<serde_json::Value> {
        match self {
            Self::Str(s) => Some(s.clone().into()),
            Self::Bool(b) => Some((*b).into()),
            Self::Null => Some(serde_json::Value::Null),
            Self::Num(n) if n.is_finite() => Some((*n).into()),
            _ => None,
        }
    }
}

impl<T: Types> Value<T> {
    /// Keep isolated UTF-16 units through indexing and slicing. Concatenation
    /// can later combine a high/low pair into a single Unicode scalar.
    pub fn from_units(units: Vec<u16>) -> Self {
        match String::from_utf16(&units) {
            Ok(s) => Str(s),
            Err(_) => Units(Rc::new(units)),
        }
    }
    pub fn units(&self) -> Vec<u16> {
        match self {
            Str(s) => s.encode_utf16().collect(),
            Units(v) => v.as_ref().clone(),
            _ => self.text().encode_utf16().collect(),
        }
    }
    pub fn string_len(&self) -> usize {
        match self {
            Str(s) => s.chars().count(),
            Units(v) => char::decode_utf16(v.iter().copied()).count(),
            _ => 0,
        }
    }
    pub fn truth(&self) -> bool {
        match self {
            Undefined | Unset | Null => false,
            Bool(b) => *b,
            Num(n) => *n != 0. && !n.is_nan(),
            Str(s) => !s.is_empty(),
            Units(s) => !s.is_empty(),
            _ => true,
        }
    }
    pub fn equal(&self, other: &Value<T>) -> bool {
        match (self, other) {
            (Undefined, Undefined) | (Null, Null) | (Unset, Unset) => true,
            (Identity(a), Identity(b)) => a == b,
            (Bool(a), Bool(b)) => a == b,
            (Num(a), Num(b)) => a == b,
            (Str(a), Str(b)) | (Native(a), Native(b)) => a == b,
            (Units(a), Units(b)) => a == b,
            _ => self.identity().is_some_and(|a| Some(a) == other.identity()),
        }
    }
    pub fn weak_owner(&self) -> Option<std::rc::Weak<dyn std::any::Any>> {
        fn owner<V: 'static>(v: &Rc<V>) -> std::rc::Weak<dyn std::any::Any> {
            Rc::downgrade(v) as std::rc::Weak<dyn std::any::Any>
        }
        Some(match self {
            Object(o) => owner(o),
            Array(a) => owner(a),
            Collection(c) => owner(c),
            Cursor(c) => owner(c),
            Matrix(m) => owner(m),
            Path2D(p) => owner(p),
            Function(f) => owner(f),
            Fragment(f) => owner(f),
            Bytes(b) => owner(b),
            Typed(t) => owner(t),
            #[cfg(feature = "spatial")]
            Curve(c) => owner(c),
            #[cfg(feature = "media")]
            Wave(w) => owner(w),
            _ => return None,
        })
    }
    pub fn identity(&self) -> Option<usize> {
        Some(match self {
            Object(o) => Rc::as_ptr(o) as usize,
            Array(a) => Rc::as_ptr(a) as usize,
            Collection(c) => Rc::as_ptr(c) as usize,
            Cursor(c) => Rc::as_ptr(c) as usize,
            Matrix(m) => Rc::as_ptr(m) as usize,
            Path2D(p) => Rc::as_ptr(p) as usize,
            Function(f) => Rc::as_ptr(f) as usize,
            Fragment(f) => Rc::as_ptr(f) as usize,
            Bytes(b) => Rc::as_ptr(b) as usize,
            Typed(t) => Rc::as_ptr(t) as usize,
            #[cfg(feature = "spatial")]
            Curve(c) => Rc::as_ptr(c) as usize,
            #[cfg(feature = "media")]
            Wave(w) => Rc::as_ptr(w) as usize,
            _ => return None,
        })
    }
    pub fn same_value_zero(&self, b: &Value<T>) -> bool {
        self.equal(b) || matches!((self,b),(Num(x),Num(y)) if x.is_nan()&&y.is_nan())
    }
    pub fn number(&self) -> f64 {
        match self {
            Num(x) => *x,
            Bool(b) => u8::from(*b) as f64,
            Null => 0.,
            Str(s) => number(s),
            Array(_) => number(&self.text()),
            _ => f64::NAN,
        }
    }
    pub fn text(&self) -> String {
        fn render<T: Types>(v: &Value<T>, active: &mut HashSet<usize>) -> String {
            match v {
                Num(x) => decimal(*x),
                Bool(b) => b.to_string(),
                Null => "null".into(),
                Undefined | Unset => "undefined".into(),
                Str(s) => s.clone(),
                Units(s) => String::from_utf16_lossy(s),
                Array(a) => {
                    let id = Rc::as_ptr(a) as usize;
                    if !active.insert(id) {
                        return String::new();
                    }
                    let mut out = String::new();
                    for (i, v) in a.borrow().iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        if !matches!(v, Null | Undefined) {
                            out.push_str(&stacker::maybe_grow(64 * 1024, 1024 * 1024, || {
                                render(v, active)
                            }));
                        }
                    }
                    active.remove(&id);
                    out
                }
                Collection(c) => {
                    if T::is_map(&c.borrow()) {
                        "[object Map]".into()
                    } else {
                        "[object Set]".into()
                    }
                }
                _ => "[object Object]".into(),
            }
        }
        render(self, &mut HashSet::new())
    }
}

// Host objects live behind Rc. Cloning a value never clones a closure,
// path index or fragment, and their opaque types need not implement Clone.
impl<T: Types> Clone for Value<T> {
    fn clone(&self) -> Self {
        match self {
            Undefined => Undefined,
            Identity(a) => Identity(a.clone()),
            Unset => Unset,
            Null => Null,
            Bool(b) => Bool(*b),
            Num(n) => Num(*n),
            Str(v) => Str(v.clone()),
            Units(v) => Units(v.clone()),
            Array(v) => Array(v.clone()),
            Object(v) => Object(v.clone()),
            Function(v) => Function(v.clone()),
            Fragment(v) => Fragment(v.clone()),
            Native(v) => Native(v.clone()),
            Bytes(v) => Bytes(v.clone()),
            Collection(v) => Collection(v.clone()),
            Cursor(v) => Cursor(v.clone()),
            Typed(v) => Typed(v.clone()),
            Matrix(v) => Matrix(v.clone()),
            Path2D(v) => Path2D(v.clone()),
            #[cfg(feature = "spatial")]
            Curve(v) => Curve(v.clone()),
            #[cfg(feature = "media")]
            Wave(v) => Wave(v.clone()),
        }
    }
}

impl<T: Types> Value<T> {
    pub fn library_name(&self) -> Option<&str> {
        match self {
            #[cfg(feature = "media")]
            Self::Wave(w) => Some(&w.name),
            _ => None,
        }
    }
    pub fn captured(&self) -> Option<&[Self]> {
        match self {
            #[cfg(feature = "media")]
            Self::Wave(w) => Some(&w.args),
            _ => None,
        }
    }
    pub fn cache_inputs(&self) -> Option<(String, Vec<Self>)> {
        match self {
            #[cfg(feature = "media")]
            Self::Wave(w) => w.cache_inputs(),
            _ => None,
        }
    }
}
