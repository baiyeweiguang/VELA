//! Source offsets are zero-based Unicode scalar indices, local to each file.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Program {
    pub version: String,
    #[serde(default)]
    pub contracts: super::Contracts,
    pub imports: Vec<Import>,
    pub exports: Vec<String>,
    pub block: Block,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Import {
    pub path: String,
    pub at: usize,
    pub names: Vec<(String, String, usize)>, // imported, local, position
}

#[derive(Debug, serde::Serialize, serde::Deserialize, Default)]
pub struct Block {
    pub code: Vec<Stmt>,
}

// Blocks form the recursive edge in the statement tree. The parser grows
// the stack as needed; copying or unwinding a deep tree needs the same guard.
impl Clone for Block {
    fn clone(&self) -> Self {
        stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || Self {
            code: self.code.clone(),
        })
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if !self.code.is_empty() {
            stacker::maybe_grow(128 * 1024, 2 * 1024 * 1024, || self.code.clear());
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Stmt {
    pub at: usize,
    pub kind: StmtKind,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum StmtKind {
    Raw(String),
    Declare {
        mutable: bool,
        bindings: Vec<(Expr, Option<Expr>)>,
    },
    Function {
        name: String,
        params: Vec<Expr>,
        body: Block,
        is_macro: bool,
    },
    Block(Block),
    Seed(Option<Expr>),
    If(Expr, Block, Option<Block>),
    Switch(Expr, Vec<(Option<Expr>, usize)>, Block),
    Loop {
        kind: String,
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        update: Vec<Expr>,
        body: Block,
    }, // "for", "while", "do", "of"
    Break,
    Continue,
    Return(Option<Expr>),
    Expr(Expr),
    Element(String, Vec<Field>, Option<Block>),
    Setting(String, Vec<Field>, Option<Block>), // "!space3d", "!timeline", "!sound" etc
    Literal(String, String, Expr),              // kind without !, target, value
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum Field {
    Arg(Expr),
    Named(String, usize, Expr),
    Spread(Expr),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Expr {
    pub at: usize,
    pub kind: ExprKind,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum ExprKind {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Units(Vec<u16>),
    Id(String),
    New(String, Vec<Expr>),
    Array(Vec<Expr>),
    Object(Vec<(Option<Expr>, Expr)>), // None for spread
    Template(Vec<Expr>),               // starts and ends with string literals
    Lambda(String, Vec<Expr>, Body),
    Get(Box<Expr>, Box<Expr>, bool),  // optional
    Call(Box<Expr>, Vec<Expr>, bool), // optional
    Chain(Box<Expr>),
    Spread(Box<Expr>),
    Group(Box<Expr>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Choose(Box<Expr>, Box<Expr>, Box<Expr>),
    Assign(String, Box<Expr>, Box<Expr>),
    Update(String, Box<Expr>, bool), // prefix
    ArrayPattern(Vec<Option<Expr>>),
    ObjectPattern(Vec<(Option<Expr>, Expr)>),
    Rest(Box<Expr>),
    Default(Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum Body {
    Block(Block),
    Expr(Box<Expr>),
}

impl Expr {
    pub fn binding_names(&self) -> Vec<&str> {
        use ExprKind::*;
        match &self.kind {
            Id(name) => vec![name],
            Default(x, _) | Rest(x) => x.binding_names(),
            ArrayPattern(items) => items
                .iter()
                .flatten()
                .flat_map(Expr::binding_names)
                .collect(),
            ObjectPattern(items) => items.iter().flat_map(|(_, x)| x.binding_names()).collect(),
            _ => Vec::new(),
        }
    }
}

impl Stmt {
    pub fn binding_names(&self) -> Vec<&str> {
        match &self.kind {
            StmtKind::Declare { bindings, .. } => bindings
                .iter()
                .flat_map(|(x, _)| x.binding_names())
                .collect(),
            StmtKind::Function { name, .. } => vec![name],
            _ => Vec::new(),
        }
    }
}
