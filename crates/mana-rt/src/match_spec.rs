//! The match specifications of ets: patterns, guards and result terms.

use super::*;

/// A guard or a result term.
enum Expr {
    /// `'$_'`
    Object,
    /// `'$$'`
    AllVars,
    Var(i64),
    /// An index into the root frame.
    Lit(usize),
    Tuple(Vec<Expr>),
    Cons(Box<Expr>, Box<Expr>),
    Map(Vec<(Expr, Expr)>),
    Call(Op, Vec<Expr>),
}

pub(crate) struct Clause {
    head: usize,
    guards: Vec<Expr>,
    body: Expr,
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    IsAtom,
    IsFloat,
    IsInteger,
    IsList,
    IsNumber,
    IsPid,
    IsPort,
    IsReference,
    IsTuple,
    IsMap,
    IsMapKey,
    IsBinary,
    IsBoolean,
    IsFunction,
    IsRecord,
    Not,
    And,
    Or,
    Xor,
    Andalso,
    Orelse,
    /// An operation of `mana_rt_arith`.
    Arith(u64),
    Plus,
    Compare(Order),
    /// A rounding of `mana_rt_f2i`.
    Round(u64),
    Float,
    Min,
    Max,
    Element,
    MapGet,
    MapSize,
    TupleSize,
    ByteSize,
    BitSize,
    Size,
    Length,
    Hd,
    Tl,
    BinaryPart,
    Node,
    SelfPid,
}

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    ExactEq,
    ExactNe,
}

/// The functions that a match specification of ets can call. The boolean
/// operators with any number of operands are in `Op::find`.
const OPS: &[(&[u8], usize, Op)] = &[
    (b"is_atom", 1, Op::IsAtom),
    (b"is_float", 1, Op::IsFloat),
    (b"is_integer", 1, Op::IsInteger),
    (b"is_list", 1, Op::IsList),
    (b"is_number", 1, Op::IsNumber),
    (b"is_pid", 1, Op::IsPid),
    (b"is_port", 1, Op::IsPort),
    (b"is_reference", 1, Op::IsReference),
    (b"is_tuple", 1, Op::IsTuple),
    (b"is_map", 1, Op::IsMap),
    (b"is_map_key", 2, Op::IsMapKey),
    (b"is_binary", 1, Op::IsBinary),
    (b"is_bitstring", 1, Op::IsBinary),
    (b"is_boolean", 1, Op::IsBoolean),
    (b"is_function", 1, Op::IsFunction),
    (b"is_function", 2, Op::IsFunction),
    (b"is_record", 3, Op::IsRecord),
    (b"not", 1, Op::Not),
    (b"xor", 2, Op::Xor),
    (b"+", 1, Op::Plus),
    (b"-", 1, Op::Arith(AR_NEG)),
    (b"abs", 1, Op::Arith(AR_ABS)),
    (b"bnot", 1, Op::Arith(AR_BNOT)),
    (b"+", 2, Op::Arith(AR_ADD)),
    (b"-", 2, Op::Arith(AR_SUB)),
    (b"*", 2, Op::Arith(AR_MUL)),
    (b"/", 2, Op::Arith(AR_FDIV)),
    (b"div", 2, Op::Arith(AR_IDIV)),
    (b"rem", 2, Op::Arith(AR_REM)),
    (b"band", 2, Op::Arith(AR_BAND)),
    (b"bor", 2, Op::Arith(AR_BOR)),
    (b"bxor", 2, Op::Arith(AR_BXOR)),
    (b"bsl", 2, Op::Arith(AR_BSL)),
    (b"bsr", 2, Op::Arith(AR_BSR)),
    (b"<", 2, Op::Compare(Order::Lt)),
    (b"=<", 2, Op::Compare(Order::Le)),
    (b">", 2, Op::Compare(Order::Gt)),
    (b">=", 2, Op::Compare(Order::Ge)),
    (b"==", 2, Op::Compare(Order::Eq)),
    (b"/=", 2, Op::Compare(Order::Ne)),
    (b"=:=", 2, Op::Compare(Order::ExactEq)),
    (b"=/=", 2, Op::Compare(Order::ExactNe)),
    (b"trunc", 1, Op::Round(F2I_TRUNC)),
    (b"round", 1, Op::Round(F2I_ROUND)),
    (b"floor", 1, Op::Round(F2I_FLOOR)),
    (b"ceil", 1, Op::Round(F2I_CEIL)),
    (b"float", 1, Op::Float),
    (b"min", 2, Op::Min),
    (b"max", 2, Op::Max),
    (b"element", 2, Op::Element),
    (b"map_get", 2, Op::MapGet),
    (b"map_size", 1, Op::MapSize),
    (b"tuple_size", 1, Op::TupleSize),
    (b"byte_size", 1, Op::ByteSize),
    (b"bit_size", 1, Op::BitSize),
    (b"size", 1, Op::Size),
    (b"length", 1, Op::Length),
    (b"hd", 1, Op::Hd),
    (b"tl", 1, Op::Tl),
    (b"binary_part", 2, Op::BinaryPart),
    (b"binary_part", 3, Op::BinaryPart),
    (b"node", 0, Op::Node),
    (b"node", 1, Op::Node),
    (b"self", 0, Op::SelfPid),
];

impl Op {
    fn find(name: &[u8], arity: usize) -> Option<Op> {
        match name {
            b"and" if arity > 0 => return Some(Op::And),
            b"or" if arity > 0 => return Some(Op::Or),
            b"andalso" if arity > 0 => return Some(Op::Andalso),
            b"orelse" if arity > 0 => return Some(Op::Orelse),
            _ => {}
        }
        let known = OPS.iter().find(|(n, a, _)| *n == name && *a == arity);
        known.map(|&(_, _, op)| op)
    }
}

/// Reads a match spec. Roots every term that it keeps.
pub(crate) fn parse_match_spec(roots: &mut Roots, spec: u64) -> Result<Vec<Clause>, ()> {
    let mut clauses = Vec::new();
    for clause in list_elems(spec).ok_or(())? {
        let Some(&[head, guards, body]) = tuple_elems(clause) else {
            return Err(());
        };
        let mut vars = Vec::new();
        match_vars(head, &mut vars)?;
        let mut parse_all = |list: u64| -> Result<Vec<Expr>, ()> {
            let exprs = list_elems(list).ok_or(())?;
            exprs.iter().map(|&e| parse_expr(roots, e, &vars)).collect()
        };
        let guards = parse_all(guards)?;
        // The value of a body is its last expression.
        let body = parse_all(body)?.pop().ok_or(())?;
        clauses.push(Clause {
            head: roots.push(head),
            guards,
            body,
        });
    }
    Ok(clauses)
}

/// The number of a match variable such as '$1'.
fn match_var(t: u64) -> Option<i64> {
    if t & TAG_MASK != TAG_ATOM {
        return None;
    }
    let digits = atom_bytes(t).strip_prefix(b"$")?;
    if digits.is_empty() || !digits.iter().all(|c| c.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(digits).unwrap().parse().ok()
}

fn is_any(t: u64) -> bool {
    t & TAG_MASK == TAG_ATOM && atom_bytes(t) == b"_"
}

/// Collects the variables of a pattern. Fails if a map key is one.
fn match_vars(pat: u64, out: &mut Vec<i64>) -> Result<(), ()> {
    if let Some(n) = match_var(pat) {
        out.push(n);
    } else if let Some(elems) = tuple_elems(pat) {
        for &e in elems {
            match_vars(e, out)?;
        }
    } else if let Some((p, n)) = map_parts(pat) {
        for i in 0..n {
            let (key, value) = unsafe { (*p.add(1 + i), *p.add(1 + n + i)) };
            if is_any(key) || match_var(key).is_some() {
                return Err(());
            }
            match_vars(value, out)?;
        }
    } else if pat & TAG_MASK == TAG_CONS {
        let p = (pat & !TAG_MASK) as *const u64;
        match_vars(unsafe { *p }, out)?;
        match_vars(unsafe { *p.add(1) }, out)?;
    }
    Ok(())
}

/// Whether the pattern matches one term only.
fn is_ground(pat: u64) -> bool {
    if let Some(elems) = tuple_elems(pat) {
        return elems.iter().all(|&e| is_ground(e));
    }
    if pat & TAG_MASK == TAG_CONS {
        let p = (pat & !TAG_MASK) as *const u64;
        return unsafe { is_ground(*p) && is_ground(*p.add(1)) };
    }
    !is_any(pat) && match_var(pat).is_none() && map_parts(pat).is_none()
}

/// The key of the only rows that can match.
pub(crate) fn ground_key(roots: &Roots, clauses: &[Clause], keypos: usize) -> Option<u64> {
    let [clause] = clauses else {
        return None;
    };
    let key = *tuple_elems(roots.get(clause.head))?.get(keypos - 1)?;
    is_ground(key).then_some(key)
}

/// Whether each clause gives a tuple with the key of the row. This is the test
/// of BEAM for `select_replace`. None is a spec that has no clauses.
pub(crate) fn keeps_key(spec: u64, keypos: usize) -> Option<bool> {
    let keeps = |clause: u64| -> Option<bool> {
        let &[head, _, body] = tuple_elems(clause)? else {
            return None;
        };
        let &[result] = &list_elems(body)?[..] else {
            return Some(false);
        };
        if result == atom_intern(b"$_") {
            return Some(true);
        }
        let key = |t: u64| tuple_elems(t)?.get(keypos - 1).copied();
        let (new, literal) = match tuple_elems(result) {
            Some(&[new]) => (key(new), false),
            _ => (
                option_pair(result).and_then(const_value).and_then(key),
                true,
            ),
        };
        let (Some(old), Some(new)) = (key(head), new) else {
            return Some(false);
        };
        let small = ((keypos as u64) << 3) | TAG_SMALL;
        let element = !literal
            && tuple_elems(new) == Some(&[atom_intern(b"element"), small, atom_intern(b"$_")]);
        Some(element || builds_match(old, new, literal))
    };
    let clauses = list_elems(spec)?;
    let all: Option<Vec<bool>> = clauses.into_iter().map(keeps).collect();
    Some(all?.iter().all(|&keeps| keeps))
}

fn const_value(pair: (&[u8], u64)) -> Option<u64> {
    (pair.0 == b"const").then_some(pair.1)
}

/// Whether the expression gives the term that the pattern matched. In a
/// `literal`, a tuple and a variable stand for themselves. A map pattern does
/// not tell the other pairs of the map.
fn builds_match(pat: u64, expr: u64, literal: bool) -> bool {
    if expr & TAG_MASK == TAG_CONS {
        if pat & TAG_MASK != TAG_CONS {
            return false;
        }
        let cell = |t: u64| unsafe {
            let p = (t & !TAG_MASK) as *const u64;
            (*p, *p.add(1))
        };
        let ((h, t), (eh, et)) = (cell(pat), cell(expr));
        return builds_match(h, eh, literal) && builds_match(t, et, literal);
    }
    if let Some(elems) = tuple_elems(expr) {
        if let (false, Some(value)) = (literal, option_pair(expr).and_then(const_value)) {
            return builds_match(pat, value, true);
        }
        let fields = match elems {
            _ if literal => Some(elems),
            &[inner] => tuple_elems(inner),
            _ => None,
        };
        return match (tuple_elems(pat), fields) {
            (Some(pats), Some(fields)) => {
                pats.len() == fields.len()
                    && (pats.iter().zip(fields)).all(|(&p, &e)| builds_match(p, e, literal))
            }
            _ => false,
        };
    }
    if expr & TAG_MASK == TAG_ATOM {
        let special = matches!(atom_bytes(expr), b"_" | b"$_" | b"$$");
        return pat == expr && !special && !(literal && match_var(expr).is_some());
    }
    map_parts(expr).is_none() && mana_rt_eq_exact(pat, expr) == 1
}

fn parse_expr(roots: &mut Roots, t: u64, vars: &[i64]) -> Result<Expr, ()> {
    if let Some(n) = match_var(t) {
        return vars.contains(&n).then_some(Expr::Var(n)).ok_or(());
    }
    if t & TAG_MASK == TAG_ATOM {
        return Ok(match atom_bytes(t) {
            b"$_" => Expr::Object,
            b"$$" => Expr::AllVars,
            _ => Expr::Lit(roots.push(t)),
        });
    }
    if let Some(elems) = tuple_elems(t) {
        let (&first, args) = elems.split_first().ok_or(())?;
        if let ([], Some(fields)) = (args, tuple_elems(first)) {
            let fields: Result<_, _> = (fields.iter())
                .map(|&e| parse_expr(roots, e, vars))
                .collect();
            return Ok(Expr::Tuple(fields?));
        }
        if first & TAG_MASK != TAG_ATOM {
            return Err(());
        }
        let name = atom_bytes(first);
        if let (b"const", &[value]) = (name, args) {
            return Ok(Expr::Lit(roots.push(value)));
        }
        let op = Op::find(name, args.len()).ok_or(())?;
        let args: Result<_, _> = (args.iter()).map(|&e| parse_expr(roots, e, vars)).collect();
        return Ok(Expr::Call(op, args?));
    }
    if t & TAG_MASK == TAG_CONS && t != NIL {
        let p = (t & !TAG_MASK) as *const u64;
        let (h, tl) = unsafe { (*p, *p.add(1)) };
        return Ok(Expr::Cons(
            Box::new(parse_expr(roots, h, vars)?),
            Box::new(parse_expr(roots, tl, vars)?),
        ));
    }
    if let Some((p, n)) = map_parts(t) {
        let mut pairs = Vec::with_capacity(n);
        for i in 0..n {
            let (k, v) = unsafe { (*p.add(1 + i), *p.add(1 + n + i)) };
            pairs.push((parse_expr(roots, k, vars)?, parse_expr(roots, v, vars)?));
        }
        return Ok(Expr::Map(pairs));
    }
    Ok(Expr::Lit(roots.push(t)))
}

/// Whether the term matches the pattern of a clause. This does not allocate a
/// term, and it does not look at the guards.
pub(crate) fn may_match(roots: &Roots, clauses: &[Clause], t: u64) -> bool {
    let mut vars = Vec::new();
    clauses.iter().any(|c| {
        vars.clear();
        match_term(roots.get(c.head), t, &mut vars)
    })
}

/// The result of the first clause that matches the term at `object` in the root
/// frame. The result is not rooted.
pub(crate) fn run_match_spec(roots: &mut Roots, clauses: &[Clause], object: usize) -> Option<u64> {
    let base = roots.len();
    let result = clauses.iter().find_map(|clause| {
        roots.truncate(base);
        let mut found = Vec::new();
        if !match_term(roots.get(clause.head), roots.get(object), &mut found) {
            return None;
        }
        found.sort_by_key(|&(n, _)| n);
        let vars: Vec<(i64, usize)> = (found.into_iter())
            .map(|(n, v)| (n, roots.push(v)))
            .collect();
        let row = Row {
            object,
            vars: &vars,
        };
        let holds = (clause.guards.iter()).all(|g| eval(roots, g, &row) == Some(known().true_a));
        holds.then(|| eval(roots, &clause.body, &row).unwrap_or_else(|| atom_intern(b"EXIT")))
    });
    roots.truncate(base);
    result
}

/// Indexes into the root frame.
struct Row<'a> {
    object: usize,
    /// In the order of the variables.
    vars: &'a [(i64, usize)],
}

/// None is an error: it makes a guard false and a result 'EXIT'. The value is
/// not rooted.
fn eval(roots: &mut Roots, expr: &Expr, row: &Row) -> Option<u64> {
    let base = roots.len();
    let value = eval_unscoped(roots, expr, row, base);
    roots.truncate(base);
    value
}

fn eval_unscoped(roots: &mut Roots, expr: &Expr, row: &Row, base: usize) -> Option<u64> {
    Some(match expr {
        Expr::Object => roots.get(row.object),
        Expr::Var(n) => {
            let (_, i) = row.vars.iter().find(|(var, _)| var == n)?;
            roots.get(*i)
        }
        Expr::Lit(i) => roots.get(*i),
        Expr::AllVars => {
            let list = roots.push(NIL);
            for &(_, i) in row.vars.iter().rev() {
                let v = roots.get(i);
                roots.prepend(list, v);
            }
            roots.get(list)
        }
        Expr::Cons(head, tail) => {
            for e in [head, tail] {
                let v = eval(roots, e, row)?;
                roots.push(v);
            }
            roots.cons(base, base + 1)
        }
        Expr::Tuple(elems) => {
            for e in elems {
                let v = eval(roots, e, row)?;
                roots.push(v);
            }
            let t = alloc_nursery(roots.ctx, 1 + elems.len());
            unsafe {
                *t = ((elems.len() as u64) << 8) | KIND_TUPLE;
                for i in 0..elems.len() {
                    *t.add(1 + i) = roots.get(base + i);
                }
            }
            t as u64
        }
        Expr::Map(pairs) => {
            for e in pairs.iter().flat_map(|(k, v)| [k, v]) {
                let v = eval(roots, e, row)?;
                roots.push(v);
            }
            let n = pairs.len();
            let m = alloc_nursery(roots.ctx, 1 + 2 * n);
            unsafe {
                *m = ((n as u64) << 8) | KIND_MAP;
                for i in 0..n {
                    *m.add(1 + i) = roots.get(base + 2 * i);
                    *m.add(1 + n + i) = roots.get(base + 2 * i + 1);
                }
            }
            mana_rt_map_norm(m as u64)
        }
        Expr::Call(op @ (Op::Andalso | Op::Orelse), args) => {
            let stop = *op == Op::Orelse;
            let (last, init) = args.split_last()?;
            for e in init {
                if as_bool(eval(roots, e, row)?)? == stop {
                    return Some(bool_term(stop));
                }
            }
            eval(roots, last, row)?
        }
        Expr::Call(op, args) => {
            for e in args {
                let v = eval(roots, e, row)?;
                roots.push(v);
            }
            return call(roots, *op, base);
        }
    })
}

pub(crate) fn as_bool(t: u64) -> Option<bool> {
    match t {
        t if t == known().true_a => Some(true),
        t if t == known().false_a => Some(false),
        _ => None,
    }
}

fn small(n: usize) -> u64 {
    ((n as u64) << 3) | TAG_SMALL
}

/// Calls a function with the terms from `base` on in the root frame.
fn call(roots: &mut Roots, op: Op, base: usize) -> Option<u64> {
    let args: Vec<u64> = (base..roots.len()).map(|i| roots.get(i)).collect();
    let a = args.first().copied().unwrap_or(NIL);
    let b = args.get(1).copied().unwrap_or(NIL);
    let int = |t: u64| (t & TAG_MASK == TAG_SMALL).then_some(t as i64 >> 3);
    let header = |t: u64| (t & TAG_MASK == TAG_BOXED).then(|| unsafe { *(t as *const u64) } & 0xff);
    let is_integer = |t: u64| int(t).is_some() || header(t) == Some(KIND_BIGNUM);
    let test = |v: bool| Some(bool_term(v));
    // The functions of the runtime that raise.
    let raising = |v: u64| (v != EXC_SENTINEL).then_some(v);
    match op {
        Op::IsAtom => test(a & TAG_MASK == TAG_ATOM),
        Op::IsFloat => test(header(a) == Some(KIND_FLOAT)),
        Op::IsInteger => test(is_integer(a)),
        Op::IsList => test(a == NIL || a & TAG_MASK == TAG_CONS),
        Op::IsNumber => test(is_integer(a) || header(a) == Some(KIND_FLOAT)),
        Op::IsPid => test(pid_id(a).is_some()),
        Op::IsPort => test(port_id(a).is_some()),
        Op::IsReference => test(a & 0xF == REF_TAG4),
        Op::IsTuple => test(tuple_elems(a).is_some()),
        Op::IsMap => test(map_parts(a).is_some()),
        Op::IsMapKey => {
            let (p, n) = map_parts(b)?;
            test(map_index(p, n, a).is_ok())
        }
        Op::IsBinary => test(bin_parts(a).is_some()),
        Op::IsBoolean => test(as_bool(a).is_some()),
        Op::IsFunction if args.len() == 1 => test(fun_arity(a).is_some()),
        Op::IsFunction => {
            let arity = usize::try_from(int(b)?).ok()?;
            test(fun_arity(a) == Some(arity))
        }
        Op::IsRecord => {
            let size = usize::try_from(int(args[2])?).ok()?;
            let fields = tuple_elems(a);
            test(fields.is_some_and(|f| f.len() == size && f.first() == Some(&b)))
        }
        Op::Not => test(!as_bool(a)?),
        Op::Xor => test(as_bool(a)? != as_bool(b)?),
        Op::And | Op::Or => {
            let values: Vec<bool> = args.iter().map(|&t| as_bool(t)).collect::<Option<_>>()?;
            test(if op == Op::And {
                values.iter().all(|&v| v)
            } else {
                values.iter().any(|&v| v)
            })
        }
        Op::Andalso | Op::Orelse => unreachable!("they do not evaluate every operand"),
        Op::Arith(code) => raising(mana_rt_arith(roots.ctx, code, a, b)),
        Op::Plus => (type_rank(a) == 0).then_some(a),
        Op::Compare(order) => test(match order {
            Order::Lt => compare_terms(a, b, false).is_lt(),
            Order::Le => compare_terms(a, b, false).is_le(),
            Order::Gt => compare_terms(a, b, false).is_gt(),
            Order::Ge => compare_terms(a, b, false).is_ge(),
            Order::Eq => compare_terms(a, b, false).is_eq(),
            Order::Ne => compare_terms(a, b, false).is_ne(),
            Order::ExactEq => mana_rt_eq_exact(a, b) == 1,
            Order::ExactNe => mana_rt_eq_exact(a, b) != 1,
        }),
        Op::Round(mode) => raising(mana_rt_f2i(roots.ctx, mode, a)),
        Op::Float => raising(mana_rt_to_float(roots.ctx, a)),
        Op::Min if compare_terms(b, a, false).is_lt() => Some(b),
        Op::Max if compare_terms(b, a, false).is_gt() => Some(b),
        Op::Min | Op::Max => Some(a),
        Op::Element => {
            let i = usize::try_from(int(a)? - 1).ok()?;
            tuple_elems(b)?.get(i).copied()
        }
        Op::MapGet => {
            let (p, n) = map_parts(b)?;
            let i = map_index(p, n, a).ok()?;
            Some(unsafe { *p.add(1 + n + i) })
        }
        Op::MapSize => Some(small(map_parts(a)?.1)),
        Op::TupleSize => Some(small(tuple_elems(a)?.len())),
        Op::ByteSize => Some(small(bin_parts(a)?.1)),
        Op::BitSize => Some(small(bin_parts(a)?.1 * 8)),
        Op::Size => match tuple_elems(a) {
            Some(elems) => Some(small(elems.len())),
            None => Some(small(bin_parts(a)?.1)),
        },
        Op::Length => Some(small(proper_list_len(a, usize::MAX)?)),
        Op::Hd | Op::Tl => {
            let cell = (a & TAG_MASK == TAG_CONS).then_some((a & !TAG_MASK) as *const u64)?;
            Some(unsafe { *cell.add((op == Op::Tl) as usize) })
        }
        Op::BinaryPart => {
            let (start, len) = match args.get(2) {
                Some(&len) => (b, len),
                None => match tuple_elems(b)? {
                    &[start, len] => (start, len),
                    _ => return None,
                },
            };
            raising(mana_rt_binary_part(roots.ctx, a, start, len))
        }
        Op::Node if args.is_empty() => Some(node_name()),
        Op::Node => raising(mana_rt_node1(roots.ctx, a)),
        Op::SelfPid => Some(make_pid(roots.ctx.current)),
    }
}

fn match_term(pat: u64, val: u64, vars: &mut Vec<(i64, u64)>) -> bool {
    if pat & TAG_MASK == TAG_ATOM {
        if is_any(pat) {
            return true;
        }
        let Some(n) = match_var(pat) else {
            return pat == val;
        };
        // A variable that occurs twice must match the same term.
        if let Some(&(_, bound)) = vars.iter().find(|&&(var, _)| var == n) {
            return mana_rt_eq_exact(bound, val) == 1;
        }
        vars.push((n, val));
        return true;
    }
    if let (Some(pats), Some(vals)) = (tuple_elems(pat), tuple_elems(val)) {
        return pats.len() == vals.len()
            && (pats.iter().zip(vals)).all(|(&p, &v)| match_term(p, v, vars));
    }
    if let (Some((pp, pn)), Some((vp, vn))) = (map_parts(pat), map_parts(val)) {
        return (0..pn).all(|i| unsafe {
            map_index(vp, vn, *pp.add(1 + i))
                .is_ok_and(|j| match_term(*pp.add(1 + pn + i), *vp.add(1 + vn + j), vars))
        });
    }
    if pat & TAG_MASK == TAG_CONS && val & TAG_MASK == TAG_CONS {
        let (pp, vp) = (
            (pat & !TAG_MASK) as *const u64,
            (val & !TAG_MASK) as *const u64,
        );
        return unsafe { match_term(*pp, *vp, vars) && match_term(*pp.add(1), *vp.add(1), vars) };
    }
    mana_rt_eq_exact(pat, val) == 1
}

/// A compiled specification is `{mana_match_spec, Spec}`.
pub(crate) const COMPILED: &[u8] = b"mana_match_spec";

pub(crate) fn compiled_spec(t: u64) -> Option<u64> {
    match option_pair(t)? {
        (COMPILED, spec) => Some(spec),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_match_spec_compile(ctx: *mut ProcCtx, spec: u64) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let spec = roots.push(spec);
    let term = roots.get(spec);
    if parse_match_spec(&mut roots, term).is_err() {
        return raise_badarg(roots.ctx);
    }
    let term = roots.get(spec);
    pair_term(roots.ctx, COMPILED, term)
}

#[no_mangle]
pub extern "C" fn mana_rt_is_compiled_ms(_ctx: *mut ProcCtx, t: u64) -> u64 {
    bool_term(compiled_spec(t).is_some())
}

/// `ets:match_spec_run_r/3`: the results in reverse order, before `acc`.
#[no_mangle]
pub extern "C" fn mana_rt_match_spec_run(
    ctx: *mut ProcCtx,
    list: u64,
    compiled: u64,
    acc: u64,
) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let acc = roots.push(acc);
    let (Some(terms), Some(spec)) = (list_elems(list), compiled_spec(compiled)) else {
        return raise_badarg(roots.ctx);
    };
    let first = roots.len();
    for &t in &terms {
        roots.push(t);
    }
    let Ok(clauses) = parse_match_spec(&mut roots, spec) else {
        return raise_badarg(roots.ctx);
    };
    for i in first..first + terms.len() {
        if let Some(v) = run_match_spec(&mut roots, &clauses, i) {
            roots.prepend(acc, v);
        }
    }
    roots.get(acc)
}

/// `erlang:match_spec_test/3`, for the type `table`.
#[no_mangle]
pub extern "C" fn mana_rt_match_spec_test(
    ctx: *mut ProcCtx,
    term: u64,
    spec: u64,
    kind: u64,
) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    if kind != atom_intern(b"table") {
        return raise_badarg(roots.ctx);
    }
    let term = roots.push(term);
    if tuple_elems(roots.get(term)).is_none() {
        return raise_badarg(roots.ctx);
    }
    let Ok(clauses) = parse_match_spec(&mut roots, spec) else {
        let text = shared_byte_list(roots.ctx, b"invalid match specification");
        let error = Promoted::immediate(atom_error());
        let reason = shared_tuple(roots.ctx, &[error, text]);
        let reasons = shared_list(roots.ctx, &[reason]);
        return shared_tuple(roots.ctx, &[error, reasons]).term();
    };
    let result = run_match_spec(&mut roots, &clauses, term);
    let result = roots.push(result.unwrap_or(known().false_a));
    let t = alloc_nursery(roots.ctx, 5);
    unsafe {
        *t = (4 << 8) | KIND_TUPLE;
        *t.add(1) = known().ok;
        *t.add(2) = roots.get(result);
        *t.add(3) = NIL;
        *t.add(4) = NIL;
    }
    t as u64
}
