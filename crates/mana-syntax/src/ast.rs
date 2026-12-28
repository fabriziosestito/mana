#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub name: String,
    pub exports: Vec<FunName>,
    pub behaviours: Vec<String>,
    pub definitions: Vec<(FunName, Fun)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FunName {
    pub name: String,
    pub arity: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fun {
    pub params: Vec<String>,
    pub body: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Int(i64),
    Big(String),
    Float(f64),
    Atom(String),
    Nil,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BinSegment<V> {
    pub value: V,
    pub spec: BinSpec,
}

/// The arguments of a segment, `#<Value>(Size, Unit, Type, Flags)`, as
/// `erlc +to_core` prints them.
#[derive(Debug, Clone, PartialEq)]
pub struct BinSpec {
    /// An integer, a variable, `'all'`, or `'undefined'` for a utf segment.
    pub size: Expr,
    /// An integer, or `'undefined'` for a utf segment.
    pub unit: Expr,
    /// An atom: `'integer'`, `'binary'`, `'float'`, `'utf8'`, and so on.
    pub ty: Expr,
    /// A list of atoms: signedness, then endianness.
    pub flags: Expr,
}

impl BinSpec {
    pub fn exprs(&self) -> [&Expr; 4] {
        [&self.size, &self.unit, &self.ty, &self.flags]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Var(String),
    Lit(Literal),
    Tuple(Vec<Expr>),
    Cons(Box<Expr>, Box<Expr>),
    Values(Vec<Expr>),
    Fun(Box<Fun>),
    FunRef {
        module: Option<String>,
        fun: FunName,
    },
    Let {
        vars: Vec<String>,
        arg: Box<Expr>,
        body: Box<Expr>,
    },
    LetRec {
        defs: Vec<(FunName, Fun)>,
        body: Box<Expr>,
    },
    Apply {
        target: ApplyTarget,
        args: Vec<Expr>,
    },
    Call {
        module: String,
        name: String,
        args: Vec<Expr>,
    },
    CallDyn {
        module: Box<Expr>,
        name: Box<Expr>,
        args: Vec<Expr>,
    },
    PrimOp {
        name: String,
        args: Vec<Expr>,
    },
    Case {
        arg: Box<Expr>,
        clauses: Vec<Clause>,
    },
    Binary(Vec<BinSegment<Box<Expr>>>),
    Map {
        pairs: Vec<(Expr, MapAssoc, Expr)>,
        update: Option<Box<Expr>>,
    },
    Try {
        arg: Box<Expr>,
        vars: Vec<String>,
        body: Box<Expr>,
        evars: Vec<String>,
        handler: Box<Expr>,
    },
    Do(Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ApplyTarget {
    LocalFun(FunName),
    Var(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    pub patterns: Vec<Pattern>,
    pub guard: Expr,
    pub body: Expr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapAssoc {
    Assoc,
    Exact,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Var(String),
    Lit(Literal),
    Tuple(Vec<Pattern>),
    Cons(Box<Pattern>, Box<Pattern>),
    Alias(String, Box<Pattern>),
    Binary(Vec<BinSegment<Box<Pattern>>>),
    Map(Vec<(Expr, Pattern)>),
}
