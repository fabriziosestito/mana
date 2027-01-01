//! The match specifications of ets: patterns, guards and result terms.

use smallvec::SmallVec;

use super::heap::{Arg, Ctx, Heap, Mark, Ret, Root, Term};
use super::{
    AR_ABS, AR_ADD, AR_BAND, AR_BNOT, AR_BOR, AR_BSL, AR_BSR, AR_BXOR, AR_FDIV, AR_IDIV, AR_MUL,
    AR_NEG, AR_REM, AR_SUB, F2I_CEIL, F2I_FLOOR, F2I_ROUND, F2I_TRUNC,
};

/// A guard or a result term.
enum Expr {
    /// `'$_'`
    Object,
    /// `'$$'`
    AllVars,
    Var(i64),
    Lit(Root),
    Tuple(Vec<Expr>),
    Cons(Box<Expr>, Box<Expr>),
    Map(Vec<(Expr, Expr)>),
    Call(Op, Vec<Expr>),
}

pub(crate) struct Clause {
    head: Root,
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
pub(crate) fn parse_match_spec(heap: &Heap, spec: Term) -> Result<Vec<Clause>, ()> {
    let mut clauses = Vec::new();
    for clause in spec.as_list().ok_or(())? {
        let Some(&[head, guards, body]) = clause.as_tuple() else {
            return Err(());
        };
        let mut vars = Vec::new();
        match_vars(head, &mut vars)?;
        let parse_all = |list: Term| -> Result<Vec<Expr>, ()> {
            let exprs = list.as_list().ok_or(())?;
            exprs.iter().map(|&e| parse_expr(heap, e, &vars)).collect()
        };
        let guards = parse_all(guards)?;
        // The value of a body is its last expression.
        let body = parse_all(body)?.pop().ok_or(())?;
        clauses.push(Clause {
            head: heap.root(head),
            guards,
            body,
        });
    }
    Ok(clauses)
}

/// The number of a match variable such as '$1'. '$01' is not one. BEAM keeps the low
/// 32 bits of the number, and a negative result is not a variable.
fn match_var(t: Term) -> Option<i64> {
    let digits = t.as_atom()?.strip_prefix(b"$")?;
    if digits.is_empty() || (digits[0] == b'0' && digits.len() > 1) {
        return None;
    }
    let mut number = 0i32;
    for digit in digits {
        if !digit.is_ascii_digit() {
            return None;
        }
        number = (number.wrapping_mul(10)).wrapping_add((digit - b'0') as i32);
    }
    (number >= 0).then_some(number as i64)
}

fn is_any(t: Term) -> bool {
    t.as_atom() == Some(b"_")
}

/// Collects the variables of a pattern. Fails if a map key is one.
fn match_vars(pat: Term, out: &mut Vec<i64>) -> Result<(), ()> {
    if let Some(n) = match_var(pat) {
        out.push(n);
    } else if let Some(elems) = pat.as_tuple() {
        for &e in elems {
            match_vars(e, out)?;
        }
    } else if let Some(map) = pat.as_map() {
        for (key, value) in map.pairs() {
            if is_any(key) || match_var(key).is_some() {
                return Err(());
            }
            match_vars(value, out)?;
        }
    } else if let Some((head, tail)) = pat.as_cons() {
        match_vars(head, out)?;
        match_vars(tail, out)?;
    }
    Ok(())
}

/// Whether the pattern matches one term only.
fn is_ground(pat: Term) -> bool {
    if let Some(elems) = pat.as_tuple() {
        return elems.iter().all(|&e| is_ground(e));
    }
    if let Some((head, tail)) = pat.as_cons() {
        return is_ground(head) && is_ground(tail);
    }
    !is_any(pat) && match_var(pat).is_none() && pat.as_map().is_none()
}

/// The key of the only rows that can match.
pub(crate) fn ground_key<'h>(
    heap: &'h Heap,
    clauses: &[Clause],
    keypos: usize,
) -> Option<Term<'h>> {
    let [clause] = clauses else {
        return None;
    };
    let key = *heap.get(clause.head).as_tuple()?.get(keypos - 1)?;
    is_ground(key).then_some(key)
}

/// Whether each clause gives a tuple with the key of the row. This is the test
/// of BEAM for `select_replace`. None is a spec that has no clauses.
pub(crate) fn keeps_key(spec: Term, keypos: usize) -> Option<bool> {
    let mut all = true;
    for clause in spec.as_list()? {
        all &= clause_keeps_key(clause, keypos)?;
    }
    Some(all)
}

fn clause_keeps_key(clause: Term, keypos: usize) -> Option<bool> {
    let &[head, _, body] = clause.as_tuple()? else {
        return None;
    };
    let &[result] = &body.as_list()?[..] else {
        return Some(false);
    };
    if result.as_atom() == Some(b"$_") {
        return Some(true);
    }
    let (new, literal) = match result.as_tuple() {
        Some(&[new]) => (key_at(new, keypos), false),
        _ => (
            const_value(result).and_then(|value| key_at(value, keypos)),
            true,
        ),
    };
    let (Some(old), Some(new)) = (key_at(head, keypos), new) else {
        return Some(false);
    };
    let element = !literal
        && matches!(new.as_tuple(), Some(&[name, position, object])
            if name.as_atom() == Some(b"element")
                && position.as_size() == Some(keypos)
                && object.as_atom() == Some(b"$_"));
    Some(element || builds_match(old, new, literal))
}

fn key_at(row: Term, keypos: usize) -> Option<Term> {
    row.as_tuple()?.get(keypos - 1).copied()
}

/// The value of `{const, Value}`.
fn const_value(t: Term) -> Option<Term> {
    match t.as_option()? {
        (b"const", value) => Some(value),
        _ => None,
    }
}

/// Whether the expression gives the term that the pattern matched. In a
/// `literal`, a tuple and a variable stand for themselves. A map pattern does
/// not tell the other pairs of the map.
fn builds_match(pat: Term, expr: Term, literal: bool) -> bool {
    if let Some((expr_head, expr_tail)) = expr.as_cons() {
        return pat.as_cons().is_some_and(|(head, tail)| {
            builds_match(head, expr_head, literal) && builds_match(tail, expr_tail, literal)
        });
    }
    if let Some(elems) = expr.as_tuple() {
        if let (false, Some(value)) = (literal, const_value(expr)) {
            return builds_match(pat, value, true);
        }
        let fields = match elems {
            _ if literal => Some(elems),
            &[inner] => inner.as_tuple(),
            _ => None,
        };
        return match (pat.as_tuple(), fields) {
            (Some(pats), Some(fields)) => {
                pats.len() == fields.len()
                    && (pats.iter().zip(fields)).all(|(&p, &e)| builds_match(p, e, literal))
            }
            _ => false,
        };
    }
    if let Some(name) = expr.as_atom() {
        let special = matches!(name, b"_" | b"$_" | b"$$");
        return pat.is(expr) && !special && !(literal && match_var(expr).is_some());
    }
    expr.as_map().is_none() && pat.eq_exact(expr)
}

fn parse_expr(heap: &Heap, t: Term, vars: &[i64]) -> Result<Expr, ()> {
    if let Some(n) = match_var(t) {
        return vars.contains(&n).then_some(Expr::Var(n)).ok_or(());
    }
    if let Some(name) = t.as_atom() {
        return Ok(match name {
            b"$_" => Expr::Object,
            b"$$" => Expr::AllVars,
            _ => Expr::Lit(heap.root(t)),
        });
    }
    let parse_all = |elems: &[Term]| -> Result<Vec<Expr>, ()> {
        elems.iter().map(|&e| parse_expr(heap, e, vars)).collect()
    };
    if let Some(elems) = t.as_tuple() {
        let (&first, args) = elems.split_first().ok_or(())?;
        if let ([], Some(fields)) = (args, first.as_tuple()) {
            return Ok(Expr::Tuple(parse_all(fields)?));
        }
        let name = first.as_atom().ok_or(())?;
        if let (b"const", &[value]) = (name, args) {
            return Ok(Expr::Lit(heap.root(value)));
        }
        let op = Op::find(name, args.len()).ok_or(())?;
        return Ok(Expr::Call(op, parse_all(args)?));
    }
    if let Some((head, tail)) = t.as_cons() {
        return Ok(Expr::Cons(
            Box::new(parse_expr(heap, head, vars)?),
            Box::new(parse_expr(heap, tail, vars)?),
        ));
    }
    if let Some(map) = t.as_map() {
        let pairs = map.pairs();
        let pairs: Result<_, ()> = pairs
            .map(|(k, v)| Ok((parse_expr(heap, k, vars)?, parse_expr(heap, v, vars)?)))
            .collect();
        return Ok(Expr::Map(pairs?));
    }
    Ok(Expr::Lit(heap.root(t)))
}

/// Whether the term matches the pattern of a clause. This does not look at the
/// guards.
pub(crate) fn may_match(heap: &Heap, clauses: &[Clause], t: Term) -> bool {
    let mut vars = Vars::new();
    clauses.iter().any(|c| {
        vars.clear();
        match_term(heap.get(c.head), t, &mut vars)
    })
}

/// The result of the first clause that matches `object`. It is the only root that
/// this adds.
pub(crate) fn run_match_spec(heap: &mut Heap, clauses: &[Clause], object: Root) -> Option<Root> {
    let mark = heap.mark();
    let mut vars = Vars::new();
    for clause in clauses {
        heap.truncate(mark);
        if !bind(heap, clause, object, &mut vars) {
            continue;
        }
        let mut row = Row {
            object,
            vars: &vars,
            in_body: false,
        };
        let results = heap.mark();
        let holds = clause.guards.iter().all(|guard| {
            let value = eval(heap, guard, &row);
            let holds = value.and_then(|value| heap.get(value).as_bool()) == Some(true);
            heap.truncate(results);
            holds
        });
        if holds {
            row.in_body = true;
            // Most bodies only name a term that has a root.
            let result = match &clause.body {
                Expr::Object => object,
                Expr::Lit(literal) => *literal,
                body => eval(heap, body, &row).expect("an error in a body is a value"),
            };
            return Some(heap.keep(mark, heap.get(result)));
        }
    }
    heap.truncate(mark);
    None
}

/// Whether the pattern of the clause matches. Then it roots the values of the
/// variables and puts them in `vars`, in the order of the variables.
fn bind(heap: &Heap, clause: &Clause, object: Root, vars: &mut Vars<Root>) -> bool {
    let mut found = Vars::new();
    if !match_term(heap.get(clause.head), heap.get(object), &mut found) {
        return false;
    }
    found.sort_by_key(|&(n, _)| n);
    vars.clear();
    for &(n, value) in &found {
        vars.push((n, heap.root(value)));
    }
    true
}

struct Row<'a> {
    object: Root,
    /// In the order of the variables.
    vars: &'a [(i64, Root)],
    /// In a body, a call that fails has the value 'EXIT', and the rest goes on. In a
    /// guard, it makes the whole guard false.
    in_body: bool,
}

/// The value is the only root that this adds. None is an error in a guard, and adds
/// none.
#[inline]
fn eval(heap: &mut Heap, expr: &Expr, row: &Row) -> Option<Root> {
    match expr {
        Expr::Object => return Some(heap.root(heap.get(row.object))),
        Expr::Lit(literal) => return Some(heap.root(heap.get(*literal))),
        Expr::Var(n) => {
            let (_, value) = row.vars.iter().find(|(var, _)| var == n)?;
            return Some(heap.root(heap.get(*value)));
        }
        _ => {}
    }
    let mark = heap.mark();
    let value = eval_from(heap, expr, row, mark);
    if value.is_none() {
        heap.truncate(mark);
        if row.in_body {
            return Some(heap.root(Term::atom(b"EXIT")));
        }
    }
    value
}

/// `eval`, but an error can leave roots after `mark`, which is the newest one.
fn eval_from(heap: &mut Heap, expr: &Expr, row: &Row, mark: Mark) -> Option<Root> {
    Some(match expr {
        Expr::Object | Expr::Lit(_) | Expr::Var(_) => unreachable!("`eval` has a value for it"),
        Expr::AllVars => {
            for &(_, value) in row.vars {
                heap.root(heap.get(value));
            }
            heap.list_from(mark)
        }
        Expr::Cons(head, tail) => {
            eval(heap, head, row)?;
            eval(heap, tail, row)?;
            heap.list_onto(mark)
        }
        Expr::Tuple(elems) => {
            for e in elems {
                eval(heap, e, row)?;
            }
            heap.tuple_from(mark)
        }
        Expr::Map(pairs) => {
            for e in pairs.iter().flat_map(|(k, v)| [k, v]) {
                eval(heap, e, row)?;
            }
            heap.map_from(mark)
        }
        Expr::Call(op @ (Op::Andalso | Op::Orelse), args) => {
            let stop = *op == Op::Orelse;
            let (last, init) = args.split_last()?;
            for e in init {
                let value = eval(heap, e, row)?;
                let value = heap.get(value).as_bool()?;
                heap.truncate(mark);
                if value == stop {
                    return Some(heap.root(Term::bool(stop)));
                }
            }
            eval(heap, last, row)?
        }
        Expr::Call(op, args) => {
            for e in args {
                eval(heap, e, row)?;
            }
            return call(heap, *op, mark);
        }
    })
}

/// Replaces the roots after `mark`, which are the arguments, with the result of a
/// function.
fn call(heap: &mut Heap, op: Op, mark: Mark) -> Option<Root> {
    if op != Op::BinaryPart {
        let value = call_in_place(heap, op, mark)?;
        return Some(heap.keep(mark, value));
    }
    if heap.count(mark) == 2 {
        let &[start, len] = heap.get(mark.root(1)).as_tuple()? else {
            return None;
        };
        heap.truncate(mark.after(1));
        heap.root(start);
        heap.root(len);
    }
    let part = heap.binary_part(mark.root(0), mark.root(1), mark.root(2))?;
    Some(heap.keep(mark, heap.get(part)))
}

/// A function that never collects, with the roots after `mark` as its arguments.
fn call_in_place<'h>(heap: &'h Heap, op: Op, mark: Mark) -> Option<Term<'h>> {
    let args: SmallVec<[Term; 4]> = heap.since(mark).collect();
    let a = args.first().copied().unwrap_or(Term::NIL);
    let b = args.get(1).copied().unwrap_or(Term::NIL);
    let test = |v: bool| -> Option<Term<'h>> { Some(Term::bool(v)) };
    let size = |n: usize| -> Option<Term<'h>> { Some(Term::size(n)) };
    match op {
        Op::IsAtom => test(a.as_atom().is_some()),
        Op::IsFloat => test(a.is_float()),
        Op::IsInteger => test(a.is_integer()),
        Op::IsList => test(a.is_nil() || a.as_cons().is_some()),
        Op::IsNumber => test(a.is_number()),
        Op::IsPid => test(a.as_pid().is_some()),
        Op::IsPort => test(a.is_port()),
        Op::IsReference => test(a.is_reference()),
        Op::IsTuple => test(a.as_tuple().is_some()),
        Op::IsMap => test(a.as_map().is_some()),
        Op::IsMapKey => test(b.as_map()?.get(a).is_some()),
        Op::IsBinary => test(a.as_bytes().is_some()),
        Op::IsBoolean => test(a.as_bool().is_some()),
        Op::IsFunction if args.len() == 1 => test(a.fun_arity().is_some()),
        Op::IsFunction => {
            if !b.is_integer() || b.compare(Term::size(0), true).is_lt() {
                return None;
            }
            test(
                a.fun_arity()
                    .is_some_and(|arity| b.as_size() == Some(arity)),
            )
        }
        Op::IsRecord => {
            b.as_atom()?;
            let size = args[2].as_small()?;
            let fields = a.as_tuple();
            test(
                fields
                    .is_some_and(|f| f.len() as i64 == size && f.first().is_some_and(|f| f.is(b))),
            )
        }
        Op::Not => test(!a.as_bool()?),
        Op::Xor => test(a.as_bool()? != b.as_bool()?),
        Op::And | Op::Or => {
            let values: Vec<bool> = args.iter().map(|t| t.as_bool()).collect::<Option<_>>()?;
            test(if op == Op::And {
                values.iter().all(|&v| v)
            } else {
                values.iter().any(|&v| v)
            })
        }
        Op::Andalso | Op::Orelse => unreachable!("they do not evaluate every operand"),
        Op::Arith(code) => heap.arith(code, a, b),
        Op::Plus => a.is_number().then_some(a),
        Op::Compare(order) => test(match order {
            Order::Lt => a.compare(b, false).is_lt(),
            Order::Le => a.compare(b, false).is_le(),
            Order::Gt => a.compare(b, false).is_gt(),
            Order::Ge => a.compare(b, false).is_ge(),
            Order::Eq => a.equal(b),
            Order::Ne => !a.equal(b),
            Order::ExactEq => a.eq_exact(b),
            Order::ExactNe => !a.eq_exact(b),
        }),
        Op::Round(mode) => heap.round(mode, a),
        Op::Float => heap.to_float(a),
        Op::Min if b.compare(a, false).is_lt() => Some(b),
        Op::Max if b.compare(a, false).is_gt() => Some(b),
        Op::Min | Op::Max => Some(a),
        Op::Element => {
            let i = usize::try_from(a.as_small()? - 1).ok()?;
            b.as_tuple()?.get(i).copied()
        }
        Op::MapGet => b.as_map()?.get(a),
        Op::MapSize => size(a.as_map()?.size()),
        Op::TupleSize => size(a.as_tuple()?.len()),
        Op::ByteSize => size(a.as_bytes()?.len()),
        Op::BitSize => size(a.as_bytes()?.len() * 8),
        Op::Size => match a.as_tuple() {
            Some(elems) => size(elems.len()),
            None => size(a.as_bytes()?.len()),
        },
        Op::Length => size(a.list_len()?),
        Op::Hd => Some(a.as_cons()?.0),
        Op::Tl => Some(a.as_cons()?.1),
        Op::BinaryPart => unreachable!("it can collect"),
        Op::Node if args.is_empty() => Some(Term::this_node()),
        Op::Node => a.node(),
        Op::SelfPid => Some(Term::pid(heap.current())),
    }
}

/// The variables of a pattern with their values. Most patterns have few.
type Vars<T> = SmallVec<[(i64, T); 4]>;

fn match_term<'h>(pat: Term<'h>, val: Term<'h>, vars: &mut Vars<Term<'h>>) -> bool {
    if pat.as_atom().is_some() {
        if is_any(pat) {
            return true;
        }
        let Some(n) = match_var(pat) else {
            return pat.is(val);
        };
        // A variable that occurs twice must match the same term.
        if let Some(&(_, bound)) = vars.iter().find(|&&(var, _)| var == n) {
            return bound.eq_exact(val);
        }
        vars.push((n, val));
        return true;
    }
    if let (Some(pats), Some(vals)) = (pat.as_tuple(), val.as_tuple()) {
        return pats.len() == vals.len()
            && (pats.iter().zip(vals)).all(|(&p, &v)| match_term(p, v, vars));
    }
    if let (Some(pats), Some(map)) = (pat.as_map(), val.as_map()) {
        return (pats.pairs())
            .all(|(key, value)| map.get(key).is_some_and(|v| match_term(value, v, vars)));
    }
    if let (Some((pat_head, pat_tail)), Some((head, tail))) = (pat.as_cons(), val.as_cons()) {
        return match_term(pat_head, head, vars) && match_term(pat_tail, tail, vars);
    }
    pat.eq_exact(val)
}

/// A compiled specification is `{mana_match_spec, Spec}`.
pub(crate) const COMPILED: &[u8] = b"mana_match_spec";

pub(crate) fn compiled_spec(t: Term) -> Option<Term> {
    match t.as_option()? {
        (COMPILED, spec) => Some(spec),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_match_spec_compile(ctx: Ctx, spec: Arg) -> Ret {
    let (mut heap, [spec]) = Heap::enter(ctx, [spec]);
    if !parse_match_spec(&heap, heap.get(spec)).is_ok_and(|clauses| !clauses.is_empty()) {
        return heap.badarg();
    }
    let compiled = heap.tuple(&[Term::atom(COMPILED).into(), spec.into()]);
    heap.ret(compiled)
}

#[no_mangle]
pub extern "C" fn mana_rt_is_compiled_ms(ctx: Ctx, t: Arg) -> Ret {
    let (heap, [t]) = Heap::enter(ctx, [t]);
    Term::bool(compiled_spec(heap.get(t)).is_some()).into()
}

/// `ets:match_spec_run_r/3`: the results in reverse order, before `acc`.
#[no_mangle]
pub extern "C" fn mana_rt_match_spec_run(ctx: Ctx, list: Arg, compiled: Arg, acc: Arg) -> Ret {
    let (mut heap, [list, compiled, acc]) = Heap::enter(ctx, [list, compiled, acc]);
    let first = heap.mark();
    let Some(terms) = heap.get(list).as_list() else {
        return heap.badarg();
    };
    let count = terms.len();
    for t in terms {
        heap.root(t);
    }
    let Some(spec) = compiled_spec(heap.get(compiled)) else {
        return heap.badarg();
    };
    let Ok(clauses) = parse_match_spec(&heap, spec) else {
        return heap.badarg();
    };
    let results = heap.mark();
    for i in 0..count {
        if let Some(v) = run_match_spec(&mut heap, &clauses, first.root(i)) {
            heap.prepend(acc, v);
            heap.truncate(results);
        }
    }
    heap.ret(acc)
}

/// `erlang:match_spec_test/3`, for the type `table`.
#[no_mangle]
pub extern "C" fn mana_rt_match_spec_test(ctx: Ctx, term: Arg, spec: Arg, kind: Arg) -> Ret {
    let (mut heap, [term, spec, kind]) = Heap::enter(ctx, [term, spec, kind]);
    if heap.get(kind).as_atom() != Some(b"table") {
        return heap.badarg();
    }
    let clauses = parse_match_spec(&heap, heap.get(spec));
    let Some(clauses) = clauses.ok().filter(|clauses| !clauses.is_empty()) else {
        let text = heap.byte_list(b"invalid match specification");
        let error = Term::atom(b"error");
        let reason = heap.tuple(&[error.into(), text.into()]);
        let reasons = heap.root(Term::NIL);
        heap.prepend(reasons, reason);
        let result = heap.tuple(&[error.into(), reasons.into()]);
        return heap.ret(result);
    };
    let result = match run_match_spec(&mut heap, &clauses, term) {
        Some(result) => result,
        None => heap.root(Term::bool(false)),
    };
    let nil = Term::NIL.into();
    let result = heap.tuple(&[Term::atom(b"ok").into(), result.into(), nil, nil]);
    heap.ret(result)
}
