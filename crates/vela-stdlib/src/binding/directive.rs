use std::{fmt, ops::Deref};

macro_rules! opcodes {
    ($name:ident { $($op:ident => $text:literal),* $(,)? }) => {
        #[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $(#[serde(rename = $text)] $op,)*
        }
        impl $name {
            pub fn parse(text:&str)->Option<Self> {
                match text {
                    $($text => Some(Self::$op),)*
                    _ => None,
                }
            }
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$op => $text,)* }
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
        impl Deref for $name {
            type Target = str;
            fn deref(&self) -> &'static str { self.as_str() }
        }
        impl PartialEq<str> for $name {
            fn eq(&self, rhs: &str) -> bool { self.as_str() == rhs }
        }
    }
}

opcodes! { Directive {
    Duration => "duration!", Sound => "sound!", Emit => "emit!",
} }

impl Directive {
    pub fn decode(name: &str) -> Self {
        Self::parse(name).expect("validated directive")
    }
    pub fn event(self) -> bool {
        self == Self::Sound
    }
}
