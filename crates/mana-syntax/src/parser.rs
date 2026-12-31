use crate::ast::*;
use crate::byte_guard::move_into_pattern;
use crate::lexer::{tokenize, Tok};
use crate::receive::start_receive;

pub struct Parser {
    toks: Vec<(Tok, usize)>,
    pos: usize,
}

type PResult<T> = Result<T, String>;

pub fn parse_module(src: &str) -> PResult<Module> {
    let toks = tokenize(src)?;
    let mut p = Parser { toks, pos: 0 };
    p.parse_module()
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)].0
    }

    /// Lookahead: true if the next `( ... )` wraps a whole map pair, that is,
    /// if it holds a top-level `:=` or `=>` before it closes. This separates
    /// `( k := v -| ann )` from an annotation-wrapped key `( k -| ann ) := v`.
    fn pair_wrap_ahead(&self) -> bool {
        if *self.peek() != Tok::LParen {
            return false;
        }
        let mut depth = 0usize;
        for (t, _) in &self.toks[self.pos..] {
            match t {
                Tok::LParen | Tok::LBrace | Tok::LBracket | Tok::MapOpen | Tok::BinOpen => {
                    depth += 1
                }
                Tok::RParen | Tok::RBrace | Tok::RBracket | Tok::MapClose | Tok::BinClose => {
                    if depth <= 1 {
                        return false;
                    }
                    depth -= 1;
                }
                Tok::Assoc | Tok::ExactAssoc if depth == 1 => return true,
                Tok::Eof => return false,
                _ => {}
            }
        }
        false
    }

    fn line(&self) -> usize {
        self.toks[self.pos.min(self.toks.len() - 1)].1
    }

    fn bump(&mut self) -> Tok {
        let t = self.toks[self.pos.min(self.toks.len() - 1)].0.clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, t: Tok) -> PResult<()> {
        let got = self.bump();
        if got == t {
            Ok(())
        } else {
            Err(format!(
                "line {}: expected {}, found {}",
                self.line(),
                t,
                got
            ))
        }
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.bump();
            true
        } else {
            false
        }
    }

    fn err<T>(&self, msg: &str) -> PResult<T> {
        Err(format!("line {}: {}", self.line(), msg))
    }

    fn parse_module(&mut self) -> PResult<Module> {
        if self.eat(&Tok::LParen) {
            let mut module = self.parse_module()?;
            module.annotation = self.parse_annotation()?;
            self.expect(Tok::RParen)?;
            return Ok(module);
        }
        self.expect(Tok::Module)?;
        let name = self.parse_atom()?;
        self.expect(Tok::LBracket)?;
        let mut exports = Vec::new();
        if !self.eat(&Tok::RBracket) {
            loop {
                exports.push(self.parse_fname()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::RBracket)?;
        }
        self.expect(Tok::Attributes)?;
        self.expect(Tok::LBracket)?;
        let mut attributes = Vec::new();
        if !self.eat(&Tok::RBracket) {
            loop {
                let key = self.parse_atom()?;
                self.expect(Tok::Eq)?;
                let value = self.parse_expr()?;
                attributes.push((key, value));
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::RBracket)?;
        }
        let mut definitions = Vec::new();
        while *self.peek() != Tok::End {
            definitions.push(self.parse_def()?);
        }
        self.expect(Tok::End)?;
        Ok(Module {
            name,
            exports,
            attributes,
            definitions,
            annotation: Expr::Lit(Literal::Nil),
        })
    }

    fn parse_def(&mut self) -> PResult<(FunName, Fun)> {
        let fname = self.parse_fname()?;
        self.expect(Tok::Eq)?;
        let expr = self.parse_expr()?;
        match expr {
            Expr::Fun(f) => Ok((fname, *f)),
            _ => self.err("expected fun on right-hand side of definition"),
        }
    }

    fn parse_atom(&mut self) -> PResult<String> {
        match self.bump() {
            Tok::Atom(s) => Ok(s),
            other => Err(format!(
                "line {}: expected atom, found {}",
                self.line(),
                other
            )),
        }
    }

    fn parse_fname(&mut self) -> PResult<FunName> {
        if self.eat(&Tok::LParen) {
            let f = self.parse_fname()?;
            self.skip_annotation()?;
            self.expect(Tok::RParen)?;
            return Ok(f);
        }
        let name = self.parse_atom()?;
        self.expect(Tok::Slash)?;
        match self.bump() {
            Tok::Int(n) if n >= 0 => Ok(FunName {
                name,
                arity: n as usize,
            }),
            other => Err(format!(
                "line {}: expected arity, found {}",
                self.line(),
                other
            )),
        }
    }

    fn parse_annotation(&mut self) -> PResult<Expr> {
        if self.eat(&Tok::AnnoBar) {
            return self.parse_expr();
        }
        Ok(Expr::Lit(Literal::Nil))
    }

    fn skip_annotation(&mut self) -> PResult<()> {
        self.parse_annotation().map(drop)
    }

    fn parse_expr(&mut self) -> PResult<Expr> {
        match self.peek().clone() {
            Tok::LParen => {
                self.bump();
                if self.is_fname_ahead() {
                    let f = self.parse_fname_no_paren()?;
                    self.skip_annotation()?;
                    self.expect(Tok::RParen)?;
                    return Ok(Expr::FunRef {
                        module: None,
                        fun: f,
                    });
                }
                let mut e = self.parse_expr()?;
                let annotation = self.parse_annotation()?;
                self.expect(Tok::RParen)?;
                if let Expr::Fun(fun) = &mut e {
                    fun.name = fun.name.take().or_else(|| fun_name(&annotation));
                }
                Ok(e)
            }
            Tok::Int(n) => {
                self.bump();
                Ok(Expr::Lit(Literal::Int(n)))
            }
            Tok::BigInt(d) => {
                self.bump();
                Ok(Expr::Lit(Literal::Big(d)))
            }
            Tok::Float(f) => {
                self.bump();
                Ok(Expr::Lit(Literal::Float(f)))
            }
            Tok::Char(c) => {
                self.bump();
                Ok(Expr::Lit(Literal::Int(c)))
            }
            Tok::Atom(_) => {
                if self.is_fname_ahead() {
                    let f = self.parse_fname_no_paren()?;
                    return Ok(Expr::FunRef {
                        module: None,
                        fun: f,
                    });
                }
                let a = self.parse_atom()?;
                Ok(Expr::Lit(Literal::Atom(a)))
            }
            Tok::Str(s) => {
                self.bump();
                let mut e = Expr::Lit(Literal::Nil);
                for c in s.chars().rev() {
                    e = Expr::Cons(Box::new(Expr::Lit(Literal::Int(c as i64))), Box::new(e));
                }
                Ok(e)
            }
            Tok::Var(v) => {
                self.bump();
                Ok(Expr::Var(v))
            }
            Tok::LBrace => {
                self.bump();
                let items = self.parse_comma_exprs(Tok::RBrace)?;
                Ok(Expr::Tuple(items))
            }
            Tok::LBracket => self.parse_list(),
            Tok::BinOpen => {
                let segs = self.parse_binary(|p| Ok(Box::new(p.parse_expr()?)))?;
                Ok(Expr::Binary(segs))
            }
            Tok::MapOpen => {
                self.bump();
                let mut pairs = Vec::new();
                let mut update = None;
                if !self.eat(&Tok::MapClose) {
                    loop {
                        let wrapped = self.pair_wrap_ahead();
                        if wrapped {
                            self.expect(Tok::LParen)?;
                        }
                        let key = self.parse_expr()?;
                        let assoc = if self.eat(&Tok::Assoc) {
                            MapAssoc::Assoc
                        } else {
                            self.expect(Tok::ExactAssoc)?;
                            MapAssoc::Exact
                        };
                        let val = self.parse_expr()?;
                        if wrapped {
                            self.skip_annotation()?;
                            self.expect(Tok::RParen)?;
                        }
                        pairs.push((key, assoc, val));
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    if self.eat(&Tok::Bar) {
                        update = Some(Box::new(self.parse_expr()?));
                    }
                    self.expect(Tok::MapClose)?;
                }
                Ok(Expr::Map { pairs, update })
            }
            Tok::Lt => {
                self.bump();
                let items = self.parse_comma_exprs(Tok::Gt)?;
                Ok(Expr::Values(items))
            }
            Tok::Fun => {
                self.bump();
                if matches!(self.peek(), Tok::Atom(_)) {
                    let first = self.parse_atom()?;
                    if self.eat(&Tok::Colon) {
                        let name = self.parse_atom()?;
                        self.expect(Tok::Slash)?;
                        let arity = self.parse_arity()?;
                        return Ok(Expr::FunRef {
                            module: Some(first),
                            fun: FunName { name, arity },
                        });
                    }
                    self.expect(Tok::Slash)?;
                    let arity = self.parse_arity()?;
                    return Ok(Expr::FunRef {
                        module: None,
                        fun: FunName { name: first, arity },
                    });
                }
                self.expect(Tok::LParen)?;
                let mut params = Vec::new();
                if !self.eat(&Tok::RParen) {
                    loop {
                        let wrapped = self.eat(&Tok::LParen);
                        let v = match self.bump() {
                            Tok::Var(v) => v,
                            other => {
                                return Err(format!(
                                    "line {}: expected parameter, found {}",
                                    self.line(),
                                    other
                                ))
                            }
                        };
                        if wrapped {
                            self.skip_annotation()?;
                            self.expect(Tok::RParen)?;
                        }
                        params.push(v);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(Tok::RParen)?;
                }
                self.expect(Tok::Arrow)?;
                let body = self.parse_expr()?;
                Ok(Expr::Fun(Box::new(Fun {
                    name: None,
                    params,
                    body,
                })))
            }
            Tok::Let => {
                self.bump();
                let vars = self.parse_var_list()?;
                self.expect(Tok::Eq)?;
                let arg = self.parse_expr()?;
                self.expect(Tok::In)?;
                let body = self.parse_expr()?;
                Ok(bind(vars, arg, body))
            }
            Tok::Letrec => {
                self.bump();
                let mut defs = Vec::new();
                while *self.peek() != Tok::In {
                    defs.push(self.parse_def()?);
                }
                self.expect(Tok::In)?;
                let mut body = start_receive(&defs, self.parse_expr()?);
                if let Some((from, to)) = forwards(&defs) {
                    if !hides_label(&body, from, to) {
                        forward_label(&mut body, from, to);
                        return Ok(body);
                    }
                }
                Ok(Expr::LetRec {
                    defs,
                    body: Box::new(body),
                })
            }
            Tok::Apply => {
                self.bump();
                let target = self.parse_apply_target()?;
                let args = self.parse_call_args()?;
                Ok(Expr::Apply { target, args })
            }
            Tok::Call => {
                self.bump();
                let module = self.parse_call_pos()?;
                self.expect(Tok::Colon)?;
                let name = self.parse_call_pos()?;
                let args = self.parse_call_args()?;
                match (module, name) {
                    (Expr::Lit(Literal::Atom(module)), Expr::Lit(Literal::Atom(name))) => {
                        Ok(Expr::Call { module, name, args })
                    }
                    (module, name) => Ok(Expr::CallDyn {
                        module: Box::new(module),
                        name: Box::new(name),
                        args,
                    }),
                }
            }
            Tok::Catch => {
                // TODO(stacktraces): the handler omits the stacktrace.
                self.bump();
                let arg = self.parse_expr()?;
                let exit_a = || Expr::Lit(Literal::Atom("EXIT".into()));
                let handler = Expr::Case {
                    arg: Box::new(Expr::Var("_CatchClass".into())),
                    clauses: vec![
                        Clause {
                            patterns: vec![Pattern::Lit(Literal::Atom("throw".into()))],
                            guard: Expr::Lit(Literal::Atom("true".into())),
                            body: Expr::Var("_CatchReason".into()),
                        },
                        Clause {
                            patterns: vec![Pattern::Lit(Literal::Atom("exit".into()))],
                            guard: Expr::Lit(Literal::Atom("true".into())),
                            body: Expr::Tuple(vec![exit_a(), Expr::Var("_CatchReason".into())]),
                        },
                        Clause {
                            patterns: vec![Pattern::Var("_CatchOther".into())],
                            guard: Expr::Lit(Literal::Atom("true".into())),
                            body: Expr::Tuple(vec![
                                exit_a(),
                                Expr::Tuple(vec![
                                    Expr::Var("_CatchReason".into()),
                                    Expr::Lit(Literal::Nil),
                                ]),
                            ]),
                        },
                    ],
                };
                Ok(Expr::Try {
                    arg: Box::new(arg),
                    vars: vec!["_CatchVal".into()],
                    body: Box::new(Expr::Var("_CatchVal".into())),
                    evars: vec![
                        "_CatchClass".into(),
                        "_CatchReason".into(),
                        "_CatchStk".into(),
                    ],
                    handler: Box::new(handler),
                })
            }
            Tok::Primop => {
                self.bump();
                let name = self.parse_atom_expr()?;
                let args = self.parse_call_args()?;
                Ok(Expr::PrimOp { name, args })
            }
            Tok::Case => {
                self.bump();
                let arg = self.parse_expr()?;
                self.expect(Tok::Of)?;
                let mut clauses = Vec::new();
                while *self.peek() != Tok::End {
                    clauses.push(self.parse_clause()?);
                }
                self.expect(Tok::End)?;
                join_split_patterns(&mut clauses);
                clauses.iter_mut().for_each(move_into_pattern);
                Ok(Expr::Case {
                    arg: Box::new(arg),
                    clauses,
                })
            }
            Tok::Try => {
                self.bump();
                let arg = self.parse_expr()?;
                self.expect(Tok::Of)?;
                let vars = self.parse_var_list()?;
                self.expect(Tok::Arrow)?;
                let body = self.parse_expr()?;
                self.expect(Tok::Catch)?;
                let evars = self.parse_var_list()?;
                self.expect(Tok::Arrow)?;
                let handler = self.parse_expr()?;
                Ok(Expr::Try {
                    arg: Box::new(arg),
                    vars,
                    body: Box::new(body),
                    evars,
                    handler: Box::new(handler),
                })
            }
            Tok::Do => {
                self.bump();
                let first = self.parse_expr()?;
                let then = self.parse_expr()?;
                Ok(Expr::Do(Box::new(first), Box::new(then)))
            }
            other => Err(format!(
                "line {}: unsupported or unexpected token in expression: {}",
                self.line(),
                other
            )),
        }
    }

    fn is_fname_ahead(&self) -> bool {
        matches!(self.toks.get(self.pos).map(|t| &t.0), Some(Tok::Atom(_)))
            && matches!(self.toks.get(self.pos + 1).map(|t| &t.0), Some(Tok::Slash))
    }

    fn parse_fname_no_paren(&mut self) -> PResult<FunName> {
        let name = self.parse_atom()?;
        self.expect(Tok::Slash)?;
        let arity = self.parse_arity()?;
        Ok(FunName { name, arity })
    }

    fn parse_arity(&mut self) -> PResult<usize> {
        match self.bump() {
            Tok::Int(n) if n >= 0 => Ok(n as usize),
            other => Err(format!(
                "line {}: expected arity, found {}",
                self.line(),
                other
            )),
        }
    }

    fn parse_apply_target(&mut self) -> PResult<ApplyTarget> {
        if self.eat(&Tok::LParen) {
            let t = self.parse_apply_target()?;
            self.skip_annotation()?;
            self.expect(Tok::RParen)?;
            return Ok(t);
        }
        if self.is_fname_ahead() {
            return Ok(ApplyTarget::LocalFun(self.parse_fname_no_paren()?));
        }
        match self.bump() {
            Tok::Var(v) => Ok(ApplyTarget::Var(v)),
            other => Err(format!(
                "line {}: expected apply target, found {}",
                self.line(),
                other
            )),
        }
    }

    fn parse_call_pos(&mut self) -> PResult<Expr> {
        let e = self.parse_expr()?;
        Ok(e)
    }

    fn parse_atom_expr(&mut self) -> PResult<String> {
        if self.eat(&Tok::LParen) {
            let a = self.parse_atom_expr()?;
            self.skip_annotation()?;
            self.expect(Tok::RParen)?;
            return Ok(a);
        }
        self.parse_atom()
    }

    fn parse_call_args(&mut self) -> PResult<Vec<Expr>> {
        self.expect(Tok::LParen)?;
        self.parse_comma_exprs(Tok::RParen)
    }

    fn parse_comma_exprs(&mut self, close: Tok) -> PResult<Vec<Expr>> {
        let mut items = Vec::new();
        if self.eat(&close) {
            return Ok(items);
        }
        loop {
            items.push(self.parse_expr()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(close)?;
        Ok(items)
    }

    fn parse_list(&mut self) -> PResult<Expr> {
        let (heads, tail) = self.parse_list_items(Self::parse_expr)?;
        Ok(heads
            .into_iter()
            .rev()
            .fold(tail.unwrap_or(Expr::Lit(Literal::Nil)), |t, h| {
                Expr::Cons(Box::new(h), Box::new(t))
            }))
    }

    /// The elements of a list and its tail, if that is not `[]`. erlc prints a
    /// list as `[1|[2|[3|[]]]]`, so a call per tail overflows the stack.
    fn parse_list_items<T>(
        &mut self,
        parse: impl Fn(&mut Self) -> PResult<T>,
    ) -> PResult<(Vec<T>, Option<T>)> {
        self.expect(Tok::LBracket)?;
        let mut heads = Vec::new();
        let mut tail = None;
        let mut open = 1;
        while *self.peek() != Tok::RBracket {
            heads.push(parse(self)?);
            if self.eat(&Tok::Comma) {
                continue;
            }
            if !self.eat(&Tok::Bar) {
                break;
            }
            if !self.eat(&Tok::LBracket) {
                tail = Some(parse(self)?);
                break;
            }
            open += 1;
        }
        for _ in 0..open {
            self.expect(Tok::RBracket)?;
        }
        Ok((heads, tail))
    }

    fn parse_binary<V>(
        &mut self,
        parse_value: impl Fn(&mut Self) -> PResult<V>,
    ) -> PResult<Vec<BinSegment<V>>> {
        self.expect(Tok::BinOpen)?;
        let mut segs = Vec::new();
        if self.eat(&Tok::BinClose) {
            return Ok(segs);
        }
        loop {
            let wrapped = self.eat(&Tok::LParen);
            self.expect(Tok::SegOpen)?;
            let value = parse_value(self)?;
            self.expect(Tok::Gt)?;
            self.expect(Tok::LParen)?;
            let spec = self.parse_bin_spec()?;
            if wrapped {
                self.skip_annotation()?;
                self.expect(Tok::RParen)?;
            }
            segs.push(BinSegment { value, spec });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::BinClose)?;
        Ok(segs)
    }

    fn parse_bin_spec(&mut self) -> PResult<BinSpec> {
        let args = self.parse_comma_exprs(Tok::RParen)?;
        let [size, unit, ty, flags] = <[Expr; 4]>::try_from(args).map_err(|args| {
            format!(
                "line {}: bitstring segment spec has {} args, want 4",
                self.line(),
                args.len()
            )
        })?;
        Ok(BinSpec {
            size,
            unit,
            ty,
            flags,
        })
    }

    fn parse_var_list(&mut self) -> PResult<Vec<String>> {
        if self.eat(&Tok::Lt) {
            let mut vars = Vec::new();
            if self.eat(&Tok::Gt) {
                return Ok(vars);
            }
            loop {
                match self.bump() {
                    Tok::Var(v) => vars.push(v),
                    other => {
                        return Err(format!(
                            "line {}: expected variable, found {}",
                            self.line(),
                            other
                        ))
                    }
                }
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::Gt)?;
            Ok(vars)
        } else {
            match self.bump() {
                Tok::Var(v) => Ok(vec![v]),
                other => Err(format!(
                    "line {}: expected variable, found {}",
                    self.line(),
                    other
                )),
            }
        }
    }

    fn parse_clause(&mut self) -> PResult<Clause> {
        if self.eat(&Tok::LParen) {
            let c = self.parse_clause()?;
            self.skip_annotation()?;
            self.expect(Tok::RParen)?;
            return Ok(c);
        }
        let patterns = if self.eat(&Tok::Lt) {
            let mut ps = Vec::new();
            if !self.eat(&Tok::Gt) {
                loop {
                    ps.push(self.parse_pattern()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(Tok::Gt)?;
            }
            ps
        } else {
            vec![self.parse_pattern()?]
        };
        self.expect(Tok::When)?;
        let guard = self.parse_expr()?;
        self.expect(Tok::Arrow)?;
        let body = self.parse_expr()?;
        Ok(Clause {
            patterns,
            guard,
            body,
        })
    }

    fn parse_pattern(&mut self) -> PResult<Pattern> {
        let first = self.parse_pattern_primary()?;
        if self.eat(&Tok::Eq) {
            let second = self.parse_pattern()?;
            match (first, second) {
                (Pattern::Var(v), p) | (p, Pattern::Var(v)) => Ok(Pattern::Alias(v, Box::new(p))),
                _ => Err(format!(
                    "line {}: alias pattern without a variable side",
                    self.line()
                )),
            }
        } else {
            Ok(first)
        }
    }

    fn parse_pattern_primary(&mut self) -> PResult<Pattern> {
        match self.peek().clone() {
            Tok::Var(v) => {
                self.bump();
                Ok(Pattern::Var(v))
            }
            Tok::LParen => {
                self.bump();
                let pat = self.parse_pattern()?;
                self.skip_annotation()?;
                self.expect(Tok::RParen)?;
                Ok(pat)
            }
            Tok::Int(n) => {
                self.bump();
                Ok(Pattern::Lit(Literal::Int(n)))
            }
            Tok::BigInt(d) => {
                self.bump();
                Ok(Pattern::Lit(Literal::Big(d)))
            }
            Tok::Float(f) => {
                self.bump();
                Ok(Pattern::Lit(Literal::Float(f)))
            }
            Tok::Char(c) => {
                self.bump();
                Ok(Pattern::Lit(Literal::Int(c)))
            }
            Tok::Atom(_) => {
                let a = self.parse_atom()?;
                Ok(Pattern::Lit(Literal::Atom(a)))
            }
            Tok::LBrace => {
                self.bump();
                let mut items = Vec::new();
                if !self.eat(&Tok::RBrace) {
                    loop {
                        items.push(self.parse_pattern()?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(Tok::RBrace)?;
                }
                Ok(Pattern::Tuple(items))
            }
            Tok::LBracket => {
                let (heads, tail) = self.parse_list_items(Self::parse_pattern)?;
                Ok(heads
                    .into_iter()
                    .rev()
                    .fold(tail.unwrap_or(Pattern::Lit(Literal::Nil)), |t, h| {
                        Pattern::Cons(Box::new(h), Box::new(t))
                    }))
            }
            Tok::BinOpen => {
                let segs = self.parse_binary(|p| Ok(Box::new(p.parse_pattern()?)))?;
                Ok(Pattern::Binary(segs))
            }
            Tok::MapOpen => {
                self.bump();
                let mut pairs = Vec::new();
                if !self.eat(&Tok::MapClose) {
                    loop {
                        let wrapped = self.pair_wrap_ahead();
                        if wrapped {
                            self.expect(Tok::LParen)?;
                        }
                        let key = self.parse_expr()?;
                        if !self.eat(&Tok::ExactAssoc) {
                            self.expect(Tok::Assoc)?;
                        }
                        let val = self.parse_pattern()?;
                        if wrapped {
                            self.skip_annotation()?;
                            self.expect(Tok::RParen)?;
                        }
                        pairs.push((key, val));
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(Tok::MapClose)?;
                }
                Ok(Pattern::Map(pairs))
            }
            other => Err(format!(
                "line {}: unsupported token in pattern: {}",
                self.line(),
                other
            )),
        }
    }
}

/// A `receive` or a shared match continuation is a `letrec`, and a function
/// returns one value. So several values of a `letrec` become one tuple.
fn bind(vars: Vec<String>, mut arg: Expr, body: Expr) -> Expr {
    if vars.len() < 2 || !has_letrec_tail(&arg) {
        return Expr::Let {
            vars,
            arg: Box::new(arg),
            body: Box::new(body),
        };
    }
    values_to_tuple(&mut arg);
    Expr::Case {
        arg: Box::new(arg),
        clauses: vec![Clause {
            patterns: vec![Pattern::Tuple(vars.into_iter().map(Pattern::Var).collect())],
            guard: Expr::Lit(Literal::Atom("true".into())),
            body,
        }],
    }
}

/// `erlc` splits a binary pattern after a variable that is also the size of a later
/// segment. The clause then matches the rest of the binary, which can have any
/// number of bits, and a second `case` matches that rest. Both go on in the same
/// way without a match. This function makes one pattern again.
fn join_split_patterns(clauses: &mut [Clause]) {
    for i in 1..clauses.len() {
        let (clause, next) = clauses.split_at_mut(i);
        while join_split_pattern(&mut clause[i - 1], &next[0]) {}
    }
}

fn join_split_pattern(clause: &mut Clause, next: &Clause) -> bool {
    let is_true = |e: &Expr| *e == Expr::Lit(Literal::Atom("true".into()));
    let is_default =
        |c: &Clause| is_true(&c.guard) && c.patterns.iter().all(|p| matches!(p, Pattern::Var(_)));
    let Expr::Case { arg, clauses } = &mut clause.body else {
        return false;
    };
    let (Expr::Var(rest), [inner, default]) = (&**arg, &mut clauses[..]) else {
        return false;
    };
    let goes_on = matches!(
        &next.body,
        Expr::Apply { target: ApplyTarget::LocalFun(_), args } if args.is_empty()
    );
    if !goes_on
        || !is_true(&clause.guard)
        || !is_default(next)
        || !is_default(default)
        || default.body != next.body
        || mentions(&inner.guard, rest)
        || mentions(&inner.body, rest)
    {
        return false;
    }
    let [Pattern::Binary(segs)] = &mut inner.patterns[..] else {
        return false;
    };
    let Some(split) = clause
        .patterns
        .iter_mut()
        .find_map(|p| split_segments(p, rest))
    else {
        return false;
    };
    split.pop();
    split.append(segs);
    let (guard, body) = (
        inner.guard.clone(),
        std::mem::replace(&mut inner.body, Expr::Lit(Literal::Nil)),
    );
    clause.guard = guard;
    clause.body = body;
    true
}

/// The two labels if the `letrec` defines a label that only goes on to another one.
/// `erlc` puts such a label between the parts of a pattern that it splits into more
/// than two.
fn forwards(defs: &[(FunName, Fun)]) -> Option<(&FunName, &FunName)> {
    let [(from, Fun { params, body, .. })] = defs else {
        return None;
    };
    match body {
        Expr::Apply {
            target: ApplyTarget::LocalFun(to),
            args,
        } if params.is_empty() && args.is_empty() && is_label(from) && is_label(to) => {
            (from != to).then_some((from, to))
        }
        _ => None,
    }
}

fn is_label(name: &FunName) -> bool {
    name.name.starts_with("label^") && name.arity == 0
}

/// Whether `from` has a call where `to` is another label. The inliner of `erlc` copies
/// the labels of a function without new names.
fn hides_label(e: &Expr, from: &FunName, to: &FunName) -> bool {
    if let Expr::LetRec { defs, .. } = e {
        if defines(defs, from) {
            return false;
        }
        if defines(defs, to) {
            return calls_label(e, from);
        }
    }
    let mut hides = false;
    e.for_each_child(&mut |child| hides = hides || hides_label(child, from, to));
    hides
}

fn calls_label(e: &Expr, label: &FunName) -> bool {
    match e {
        Expr::LetRec { defs, .. } if defines(defs, label) => return false,
        Expr::Apply {
            target: ApplyTarget::LocalFun(name),
            ..
        } if name == label => return true,
        _ => {}
    }
    let mut calls = false;
    e.for_each_child(&mut |child| calls = calls || calls_label(child, label));
    calls
}

fn defines(defs: &[(FunName, Fun)], label: &FunName) -> bool {
    defs.iter().any(|(name, _)| name == label)
}

/// Replaces the calls of the label `from`. Then the parts of a pattern can have the
/// same label.
fn forward_label(e: &mut Expr, from: &FunName, to: &FunName) {
    if matches!(e, Expr::LetRec { defs, .. } if defines(defs, from)) {
        return;
    }
    if let Expr::Apply {
        target: ApplyTarget::LocalFun(name),
        ..
    } = e
    {
        if name == from {
            *name = to.clone();
        }
    }
    e.for_each_child_mut(&mut |child| forward_label(child, from, to));
    if let Expr::Case { clauses, .. } = e {
        join_split_patterns(clauses);
        clauses.iter_mut().for_each(move_into_pattern);
    }
}

/// The segments of the binary in `p` that end with `rest/bitstring`.
fn split_segments<'a>(
    p: &'a mut Pattern,
    rest: &str,
) -> Option<&'a mut Vec<BinSegment<Box<Pattern>>>> {
    match p {
        Pattern::Var(_) | Pattern::Lit(_) => None,
        Pattern::Alias(_, inner) => split_segments(inner, rest),
        Pattern::Tuple(items) => items.iter_mut().find_map(|p| split_segments(p, rest)),
        Pattern::Cons(head, tail) => {
            split_segments(head, rest).or_else(|| split_segments(tail, rest))
        }
        Pattern::Map(pairs) => pairs.iter_mut().find_map(|(_, p)| split_segments(p, rest)),
        Pattern::Binary(segs) => {
            let last = segs.last()?;
            let is_rest = matches!(&*last.value, Pattern::Var(v) if v == rest)
                && last.spec.size == Expr::Lit(Literal::Atom("all".into()))
                && last.spec.unit == Expr::Lit(Literal::Int(1));
            is_rest.then_some(segs)
        }
    }
}

pub(crate) fn mentions(e: &Expr, name: &str) -> bool {
    let mut found = match e {
        Expr::Var(v) => v == name,
        Expr::Apply {
            target: ApplyTarget::Var(v),
            ..
        } => v == name,
        Expr::Case { clauses, .. } => {
            let mut found = false;
            for p in clauses.iter().flat_map(|c| &c.patterns) {
                p.for_each_expr(&mut |e| found |= mentions(e, name));
            }
            found
        }
        _ => false,
    };
    e.for_each_child(&mut |e| found = found || mentions(e, name));
    found
}

/// The name in `[{'id',{_,_,Name}}]`.
fn fun_name(annotation: &Expr) -> Option<String> {
    let Expr::Cons(first, rest) = annotation else {
        return None;
    };
    match &**first {
        Expr::Tuple(pair) => match &pair[..] {
            [Expr::Lit(Literal::Atom(key)), Expr::Tuple(id)] if key == "id" => match &id[..] {
                [_, _, Expr::Lit(Literal::Atom(name))] => Some(name.clone()),
                _ => None,
            },
            _ => fun_name(rest),
        },
        _ => fun_name(rest),
    }
}

fn has_letrec_tail(e: &Expr) -> bool {
    match e {
        Expr::LetRec { .. } => true,
        Expr::Let { body, .. } | Expr::Do(_, body) => has_letrec_tail(body),
        Expr::Case { clauses, .. } => clauses.iter().any(|c| has_letrec_tail(&c.body)),
        _ => false,
    }
}

fn values_to_tuple(e: &mut Expr) {
    match e {
        Expr::Values(items) => *e = Expr::Tuple(std::mem::take(items)),
        Expr::Let { body, .. } | Expr::Do(_, body) => values_to_tuple(body),
        Expr::Case { clauses, .. } => clauses
            .iter_mut()
            .for_each(|c| values_to_tuple(&mut c.body)),
        Expr::LetRec { defs, body } => {
            defs.iter_mut()
                .for_each(|(_, fun)| values_to_tuple(&mut fun.body));
            values_to_tuple(body);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_module() {
        let src = r#"
module 'm' ['f'/1]
    attributes []
'f'/1 =
    ( fun (_0) ->
        case _0 of
          <0> when 'true' -> 'zero'
          <N> when 'true' ->
            let <_1> = call 'erlang':'-'(N, 1)
            in apply 'f'/1(_1)
        end
      -| [{'function',{'f',1}}] )
end
"#;
        let m = parse_module(src).expect("parse");
        assert_eq!(m.name, "m");
        assert_eq!(m.definitions.len(), 1);
        assert_eq!(
            m.definitions[0].0,
            FunName {
                name: "f".into(),
                arity: 1
            }
        );
    }

    #[test]
    fn keeps_the_annotations_of_a_fun_and_of_the_module() {
        let src = r#"
( module 'm' ['f'/0]
    attributes []
'f'/0 =
    ( fun () ->
        ( fun (_1) -> _1
          -| [{'id',{0,0,'-f/0-fun-0-'}}] )
      -| [{'function',{'f',0}}] )
end
-| [{'md5',340282366920938463463374607431768211455}] )
"#;
        let m = parse_module(src).expect("parse");
        assert_eq!(m.definitions[0].1.name, None);
        let Expr::Fun(fun) = &m.definitions[0].1.body else {
            panic!("no fun");
        };
        assert_eq!(fun.name.as_deref(), Some("-f/0-fun-0-"));
        assert!(matches!(m.annotation, Expr::Cons(..)));
    }

    #[test]
    fn letrec_with_two_values_returns_a_tuple() {
        let src = r#"
module 'm' ['f'/0]
    attributes []
'f'/0 =
    fun () ->
        let <A,B> =
            letrec 'l'/0 = fun () -> <1,2> in apply 'l'/0()
        in {B,A}
end
"#;
        let m = parse_module(src).expect("parse");
        let Expr::Case { arg, clauses } = &m.definitions[0].1.body else {
            panic!("no case");
        };
        let Expr::LetRec { defs, .. } = &**arg else {
            panic!("no letrec");
        };
        assert!(matches!(&defs[0].1.body, Expr::Tuple(items) if items.len() == 2));
        assert!(matches!(&clauses[0].patterns[..], [Pattern::Tuple(vars)] if vars.len() == 2));
    }

    #[test]
    fn parses_map_literals() {
        let src = r#"
module 'm' ['f'/1]
    attributes []
'f'/1 =
    fun (_0) ->
        case _0 of
          <~{'k' := V}~> when 'true' -> ~{'k' => V, 'x' => 1}~
          <M> when 'true' -> ~{'k' => 2 | M}~
        end
end
"#;
        let m = parse_module(src).expect("parse");
        assert_eq!(m.definitions.len(), 1);
    }

    #[test]
    fn parses_binary_literals() {
        let src = r#"
module 'm' ['f'/0]
    attributes []
'f'/0 =
    fun () ->
        case 'x' of
          <'exports_md5'> when 'true' ->
              #{#<125>(8,1,'integer',['unsigned'|['big']]),
                #<4>(8,1,'integer',['unsigned'|['big']])}#
          <#{#<V>(8,1,'integer',['unsigned'|['big']])}#> when 'true' -> V
          <_1> when 'true' -> 'nope'
        end
end
"#;
        let m = parse_module(src).expect("parse");
        assert_eq!(m.definitions.len(), 1);
    }

    /// `erlc +to_core` prints the first form, and `Mana.CoreText` the second.
    #[test]
    fn parses_nested_and_flat_lists() {
        let body = |list: &str| {
            let src = format!(
                "module 'm' ['f'/1]\n    attributes []\n'f'/1 =\n    fun (_0) -> \n\tcase _0 of\n\t  <{list}> when 'true' -> {list}\n\tend\nend"
            );
            parse_module(&src).map(|m| m.definitions[0].1.body.clone())
        };
        for (nested, flat) in [
            ("[1|[2|[3|[]]]]", "[1,2,3]"),
            ("[1|[2|T]]", "[1,2|T]"),
            ("[[1|[]]|[[]|[2|[]]]]", "[[1],[],2]"),
        ] {
            assert_eq!(body(nested).expect("parse"), body(flat).expect("parse"));
        }
        assert!(body("[1|[2|[]]").is_err());
        assert!(body("[1|[2|[]]]]").is_err());

        let long = format!("{}[]{}", "[1|".repeat(1000), "]".repeat(1000));
        assert!(body(&long).is_ok());
    }

    #[test]
    fn joins_a_split_binary_pattern() {
        let module = |used: &str| {
            format!(
                "module 'm' ['f'/1]
    attributes []
'f'/1 =
    fun (_0) ->
        letrec 'l'/0 = fun () -> 'none' in
        case _0 of
          <{{T,#{{#<N>(4,1,'integer',['unsigned'|['big']]),
              #<_1>('all',1,'binary',['unsigned'|['big']])}}#}}> when 'true' ->
              case _1 of
                <#{{#<X>(N,1,'integer',['unsigned'|['big']]),
                   #<_2>('all',1,'binary',['unsigned'|['big']])}}#> when 'true' ->
                    case _2 of
                      <#{{#<Y>(X,1,'integer',['unsigned'|['big']])}}#> when T -> {{X,Y,{used}}}
                      <_3> when 'true' -> apply 'l'/0()
                    end
                <_4> when 'true' -> apply 'l'/0()
              end
          <_5> when 'true' -> apply 'l'/0()
        end
end
"
            )
        };
        let segments = |used| {
            let m = parse_module(&module(used)).expect("parse");
            let Expr::LetRec { body, .. } = &m.definitions[0].1.body else {
                panic!("no letrec");
            };
            let Expr::Case { clauses, .. } = &**body else {
                panic!("no case");
            };
            assert_eq!(clauses.len(), 2);
            let [Pattern::Tuple(items)] = &clauses[0].patterns[..] else {
                panic!("no tuple");
            };
            let Pattern::Binary(segs) = &items[1] else {
                panic!("no binary");
            };
            (segs.len(), clauses[0].guard == Expr::Var("T".into()))
        };
        assert_eq!(segments("T"), (3, true));
        // The body needs the rest, so the pattern stays split.
        assert_eq!(segments("_1"), (2, false));
        assert_eq!(segments("_2"), (3, false));
    }

    #[test]
    fn joins_across_the_labels_of_erlc() {
        let src = "module 'm' ['f'/1]
    attributes []
'f'/1 =
    fun (_0) ->
        letrec 'label^0'/0 = fun () -> 'none' in
        case _0 of
          <#{#<N>(4,1,'integer',['unsigned'|['big']]),
             #<_1>('all',1,'binary',['unsigned'|['big']])}#> when 'true' ->
              letrec 'label^1'/0 = fun () -> apply 'label^0'/0() in
              case _1 of
                <#{#<X>(N,1,'integer',['unsigned'|['big']]),
                   #<_2>('all',1,'binary',['unsigned'|['big']])}#> when 'true' ->
                    case _2 of
                      <#{#<Y>(X,1,'integer',['unsigned'|['big']])}#> when 'true' -> {X,Y}
                      <_3> when 'true' -> apply 'label^1'/0()
                    end
                <_4> when 'true' -> apply 'label^1'/0()
              end
          <_5> when 'true' -> apply 'label^0'/0()
        end
end
";
        let m = parse_module(src).expect("parse");
        let Expr::LetRec { body, .. } = &m.definitions[0].1.body else {
            panic!("no letrec");
        };
        let Expr::Case { clauses, .. } = &**body else {
            panic!("no case");
        };
        assert!(matches!(&clauses[0].patterns[..], [Pattern::Binary(segs)] if segs.len() == 3));
        assert!(matches!(&clauses[0].body, Expr::Tuple(_)));
    }

    #[test]
    fn names_the_binary_segment_arguments() {
        let module = |spec: &str| {
            format!(
                "module 'm' ['f'/1]\n    attributes []\n'f'/1 =\n    fun (V) -> #{{#<V>({})}}#\nend\n",
                spec
            )
        };
        let m = parse_module(&module("8,1,'integer',['unsigned'|['big']]")).expect("parse");
        let Expr::Binary(segs) = &m.definitions[0].1.body else {
            panic!("not a binary: {:?}", m.definitions[0].1.body);
        };
        let spec = &segs[0].spec;
        assert_eq!(spec.size, Expr::Lit(Literal::Int(8)));
        assert_eq!(spec.unit, Expr::Lit(Literal::Int(1)));
        assert_eq!(spec.ty, Expr::Lit(Literal::Atom("integer".into())));
        assert!(matches!(spec.flags, Expr::Cons(..)));

        let err = parse_module(&module("8,1,'integer'")).unwrap_err();
        assert!(err.contains("has 3 args, want 4"), "{}", err);
    }
}
