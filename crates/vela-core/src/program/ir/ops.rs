//! The spellings are kept for diagnostics and portable program fingerprints.
//! Interpreter dispatch uses the compact discriminants.
use std::{fmt, ops::Deref};

macro_rules! opcodes {
    ($name:ident { $($op:ident => $text:literal),* $(,)? }) => {
        #[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $(#[serde(rename = $text)] $op,)*
        }
        impl $name {
            pub(super) fn decode(text: &str) -> Self {
                match text {
                    $($text => Self::$op,)*
                    _ => unreachable!("unexpected parsed {} {text}", stringify!($name)),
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

opcodes! { LoopKind {
    For => "for", ForOf => "of", While => "while", Do => "do",
} }

pub use vela_stdlib::binding::Directive;
opcodes! { Op {
    Add => "+", Sub => "-", Mul => "*", Div => "/", Rem => "%", Pow => "**",
    Shl => "<<", Shr => ">>", Ushr => ">>>", BitAnd => "&", BitOr => "|", BitXor => "^",
    And => "&&", Or => "||", Coalesce => "??",
    IdentityEq => "==", Eq => "===", Ne => "!==", Lt => "<", Le => "<=", Gt => ">", Ge => ">=",
    Not => "!", BitNot => "~", Typeof => "typeof", Inc => "++", Dec => "--",
    Assign => "=", AddAssign => "+=", SubAssign => "-=", MulAssign => "*=", DivAssign => "/=",
    RemAssign => "%=", PowAssign => "**=", ShlAssign => "<<=", ShrAssign => ">>=",
    UshrAssign => ">>>=", BitAndAssign => "&=", BitOrAssign => "|=", BitXorAssign => "^=",
    AndAssign => "&&=", OrAssign => "||=", CoalesceAssign => "??=",
} }

impl Op {
    /// Value operation in a compound assignment. Plain assignment never
    /// evaluates the left side as a value.
    pub fn compound(self) -> Option<Self> {
        use Op::*;
        Some(match self {
            AddAssign => Add,
            SubAssign => Sub,
            MulAssign => Mul,
            DivAssign => Div,
            RemAssign => Rem,
            PowAssign => Pow,
            ShlAssign => Shl,
            ShrAssign => Shr,
            UshrAssign => Ushr,
            BitAndAssign => BitAnd,
            BitOrAssign => BitOr,
            BitXorAssign => BitXor,
            AndAssign => And,
            OrAssign => Or,
            CoalesceAssign => Coalesce,
            _ => return None,
        })
    }
}
