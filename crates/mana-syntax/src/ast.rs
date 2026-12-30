#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub name: String,
    pub exports: Vec<FunName>,
    /// Each value is a literal.
    pub attributes: Vec<(String, Expr)>,
    pub definitions: Vec<(FunName, Fun)>,
    /// A literal, or nil without an annotation. `Mana.CoreDump` writes it.
    pub annotation: Expr,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FunName {
    pub name: String,
    pub arity: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fun {
    /// The name on BEAM, from the annotation `{'id',{_,_,Name}}`.
    pub name: Option<String>,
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

impl Expr {
    /// Calls `f` on the expressions directly in this one, without those in the
    /// patterns.
    pub fn for_each_child<'a>(&'a self, f: &mut impl FnMut(&'a Expr)) {
        match self {
            Expr::Var(_) | Expr::Lit(_) | Expr::FunRef { .. } => {}
            Expr::Tuple(items) | Expr::Values(items) => items.iter().for_each(f),
            Expr::Cons(a, b) | Expr::Do(a, b) => {
                f(a);
                f(b);
            }
            Expr::Fun(fun) => f(&fun.body),
            Expr::Let { arg, body, .. } => {
                f(arg);
                f(body);
            }
            Expr::LetRec { defs, body } => {
                defs.iter().for_each(|(_, fun)| f(&fun.body));
                f(body);
            }
            Expr::Apply { args, .. } | Expr::Call { args, .. } | Expr::PrimOp { args, .. } => {
                args.iter().for_each(f)
            }
            Expr::CallDyn { module, name, args } => {
                f(module);
                f(name);
                args.iter().for_each(f);
            }
            Expr::Case { arg, clauses } => {
                f(arg);
                for c in clauses {
                    f(&c.guard);
                    f(&c.body);
                }
            }
            Expr::Binary(segs) => {
                for s in segs {
                    f(&s.value);
                    s.spec.exprs().into_iter().for_each(&mut *f);
                }
            }
            Expr::Map { pairs, update } => {
                for (key, _, value) in pairs {
                    f(key);
                    f(value);
                }
                update.iter().for_each(|u| f(u));
            }
            Expr::Try {
                arg, body, handler, ..
            } => {
                f(arg);
                f(body);
                f(handler);
            }
        }
    }
}

impl Expr {
    /// Like `for_each_child`, also without the arguments of the binary segments,
    /// which hold no call.
    pub(crate) fn for_each_child_mut(&mut self, f: &mut impl FnMut(&mut Expr)) {
        match self {
            Expr::Var(_) | Expr::Lit(_) | Expr::FunRef { .. } => {}
            Expr::Tuple(items) | Expr::Values(items) => items.iter_mut().for_each(f),
            Expr::Cons(a, b) | Expr::Do(a, b) => {
                f(a);
                f(b);
            }
            Expr::Fun(fun) => f(&mut fun.body),
            Expr::Let { arg, body, .. } => {
                f(arg);
                f(body);
            }
            Expr::LetRec { defs, body } => {
                defs.iter_mut().for_each(|(_, fun)| f(&mut fun.body));
                f(body);
            }
            Expr::Apply { args, .. } | Expr::Call { args, .. } | Expr::PrimOp { args, .. } => {
                args.iter_mut().for_each(f)
            }
            Expr::CallDyn { module, name, args } => {
                f(module);
                f(name);
                args.iter_mut().for_each(f);
            }
            Expr::Case { arg, clauses } => {
                f(arg);
                for c in clauses {
                    f(&mut c.guard);
                    f(&mut c.body);
                }
            }
            Expr::Binary(segs) => segs.iter_mut().for_each(|s| f(&mut s.value)),
            Expr::Map { pairs, update } => {
                for (key, _, value) in pairs {
                    f(key);
                    f(value);
                }
                update.iter_mut().for_each(|u| f(u));
            }
            Expr::Try {
                arg, body, handler, ..
            } => {
                f(arg);
                f(body);
                f(handler);
            }
        }
    }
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

impl Pattern {
    /// Calls `f` on every expression in the pattern: the keys of the maps and
    /// the arguments of the binary segments. A match evaluates them.
    pub fn for_each_expr<'a>(&'a self, f: &mut impl FnMut(&'a Expr)) {
        match self {
            Pattern::Var(_) | Pattern::Lit(_) => {}
            Pattern::Alias(_, inner) => inner.for_each_expr(f),
            Pattern::Tuple(items) => items.iter().for_each(|p| p.for_each_expr(f)),
            Pattern::Cons(head, tail) => {
                head.for_each_expr(f);
                tail.for_each_expr(f);
            }
            Pattern::Binary(segs) => {
                for s in segs {
                    s.spec.exprs().into_iter().for_each(&mut *f);
                    s.value.for_each_expr(f);
                }
            }
            Pattern::Map(pairs) => {
                for (key, value) in pairs {
                    f(key);
                    value.for_each_expr(f);
                }
            }
        }
    }
}
