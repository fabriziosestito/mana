//! A receive that waits for one reference, such as the reply of a server. The
//! runtime starts it behind the messages that are older than the reference.

use std::collections::HashMap;

use crate::ast::*;

/// Puts `primop 'recv_start'(Key)` before the `receive` of `defs` if a message
/// must hold the value of the variable `Key` to match a clause. Every other
/// `letrec` stays as it is.
pub(crate) fn start_receive(defs: &[(FunName, Fun)], body: Expr) -> Expr {
    let Some(key) = awaited(defs) else {
        return body;
    };
    let start = Expr::PrimOp {
        name: "recv_start".into(),
        args: vec![Expr::Var(key.into())],
    };
    Expr::Do(Box::new(start), Box::new(body))
}

/// erlc writes a `receive` as a loop: it peeks at a message, and the last clause
/// goes to the next message.
fn awaited(defs: &[(FunName, Fun)]) -> Option<&str> {
    let [(_, Fun { params, body, .. })] = defs else {
        return None;
    };
    let Expr::Let { vars, arg, body } = body else {
        return None;
    };
    let ([ready, message], Expr::Case { arg: on, clauses }) = (&vars[..], &**body) else {
        return None;
    };
    if !params.is_empty() || !is_primop(arg, "recv_peek_message") || !is_var(on, ready) {
        return None;
    }
    let Expr::Case { arg: on, clauses } = &clauses.first()?.body else {
        return None;
    };
    let (last, clauses) = clauses.split_last()?;
    let goes_on = matches!(&last.body, Expr::Do(first, _) if is_primop(first, "recv_next"));
    if !is_var(on, message) || !goes_on {
        return None;
    }
    let keys: Vec<Vec<&str>> = clauses.iter().map(needed_keys).collect();
    let in_every = |key: &&str| keys.iter().all(|keys| keys.contains(key));
    let outer = |key: &&str| key != ready && key != message;
    keys.first()?.iter().copied().filter(outer).find(in_every)
}

/// The variables from outside the clause that a part of the message must be
/// equal to.
fn needed_keys(clause: &Clause) -> Vec<&str> {
    let mut parts = Vec::new();
    for pattern in &clause.patterns {
        pattern_vars(pattern, &mut parts);
    }
    let mut lets = HashMap::new();
    let mut equal = Vec::new();
    equalities(&clause.guard, &mut lets, &mut equal);
    let is_key = |part: &str, key: &str| {
        parts.contains(&part) && !parts.contains(&key) && !lets.contains_key(key)
    };
    let mut keys = Vec::new();
    for (a, b) in equal {
        if is_key(a, b) {
            keys.push(b);
        } else if is_key(b, a) {
            keys.push(a);
        }
    }
    keys
}

/// The pairs of variables that are equal with `=:=` if the guard holds.
fn equalities<'a>(
    guard: &'a Expr,
    lets: &mut HashMap<&'a str, &'a Expr>,
    out: &mut Vec<(&'a str, &'a str)>,
) {
    match guard {
        Expr::Let { vars, arg, body } => {
            if let [var] = &vars[..] {
                lets.insert(var, arg);
                equalities(body, lets, out);
            }
        }
        Expr::Var(v) => {
            if let Some(value) = lets.get(v.as_str()).copied() {
                equalities(value, lets, out);
            }
        }
        Expr::Call { module, name, args } if module == "erlang" => match (&name[..], &args[..]) {
            ("and", [a, b]) => {
                equalities(a, lets, out);
                equalities(b, lets, out);
            }
            ("=:=", [Expr::Var(a), Expr::Var(b)]) => out.push((a, b)),
            _ => {}
        },
        _ => {}
    }
}

/// The variables that the pattern binds. Each holds the message or a part of it.
fn pattern_vars<'a>(pattern: &'a Pattern, out: &mut Vec<&'a str>) {
    match pattern {
        Pattern::Var(v) => out.push(v),
        Pattern::Lit(_) => {}
        Pattern::Tuple(items) => items.iter().for_each(|p| pattern_vars(p, out)),
        Pattern::Cons(head, tail) => {
            pattern_vars(head, out);
            pattern_vars(tail, out);
        }
        Pattern::Alias(v, inner) => {
            out.push(v);
            pattern_vars(inner, out);
        }
        Pattern::Binary(segs) => segs.iter().for_each(|s| pattern_vars(&s.value, out)),
        Pattern::Map(pairs) => pairs.iter().for_each(|(_, p)| pattern_vars(p, out)),
    }
}

fn is_primop(e: &Expr, op: &str) -> bool {
    matches!(e, Expr::PrimOp { name, .. } if name == op)
}

fn is_var(e: &Expr, var: &str) -> bool {
    matches!(e, Expr::Var(v) if v == var)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key of a receive with these clauses, as erlc prints them.
    fn key_of(clauses: &str) -> Option<String> {
        let src = format!(
            "module 'm' ['f'/2]
    attributes []
'f'/2 =
    fun (R,S) ->
        letrec 'recv$^0'/0 =
            fun () ->
                let <_9,_8> = primop 'recv_peek_message'()
                in case _9 of
                     <'true'> when 'true' ->
                       case _8 of
                         {clauses}
                         ( <Other> when 'true' ->
                             do primop 'recv_next'() apply 'recv$^0'/0()
                           -| ['compiler_generated'] )
                       end
                     <'false'> when 'true' ->
                       let <_7> = primop 'recv_wait_timeout'('infinity')
                       in case _7 of
                            <'true'> when 'true' -> 'true'
                            <'false'> when 'true' -> apply 'recv$^0'/0()
                          end
                   end
        in apply 'recv$^0'/0()
end
"
        );
        let module = crate::parse_module(&src).expect("parse");
        let Expr::LetRec { body, .. } = &module.definitions[0].1.body else {
            panic!("no letrec");
        };
        match &**body {
            Expr::Do(start, _) => match &**start {
                Expr::PrimOp { name, args } if name == "recv_start" => match &args[..] {
                    [Expr::Var(key)] => Some(key.clone()),
                    _ => panic!("{args:?}"),
                },
                other => panic!("{other:?}"),
            },
            _ => None,
        }
    }

    const REPLY: &str = "<{_1,X}> when call 'erlang':'=:='(_1, R) ->
        do primop 'remove_message'() X";

    fn guarded(guard: &str) -> String {
        format!("<{{_2,_3}}> when {guard} -> do primop 'remove_message'() 'x'")
    }

    #[test]
    fn every_clause_needs_the_key() {
        assert_eq!(key_of(REPLY).as_deref(), Some("R"));
        for guard in [
            "call 'erlang':'=:='(R, _3)",
            "let <_4> = call 'erlang':'=:='(_2, S)
             in let <_5> = call 'erlang':'=:='(_3, R)
                in call 'erlang':'and'(_4, _5)",
        ] {
            let clauses = format!("{REPLY}\n{}", guarded(guard));
            assert_eq!(key_of(&clauses).as_deref(), Some("R"), "{guard}");
        }
    }

    #[test]
    fn a_clause_without_the_key_scans_everything() {
        assert_eq!(key_of(""), None);
        for guard in [
            "'true'",
            "call 'erlang':'=:='(_2, S)",
            "call 'erlang':'=:='(R, S)",
            "call 'erlang':'=:='(_2, _3)",
            "call 'erlang':'=:='(_2, _8)",
            "call 'erlang':'=='(_2, R)",
            "call 'erlang':'=/='(_2, R)",
            "let <_4> = call 'erlang':'=:='(_2, R)
             in let <_5> = call 'erlang':'is_atom'(_3)
                in call 'erlang':'or'(_4, _5)",
            "let <_4> = call 'erlang':'=:='(_2, R) in call 'erlang':'not'(_4)",
            "let <R> = call 'erlang':'self'() in call 'erlang':'=:='(_2, R)",
        ] {
            let clauses = format!("{REPLY}\n{}", guarded(guard));
            assert_eq!(key_of(&clauses), None, "{guard}");
        }
    }
}
