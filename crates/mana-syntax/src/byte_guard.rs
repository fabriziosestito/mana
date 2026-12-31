//! Clauses that compare the byte of a binary with a constant in the guard, such as
//! `<<b, rest::binary>> when b === ?a`. Macros write lexers and encoders this way.

use crate::ast::*;
use crate::parser::mentions;

/// Puts the constant into the pattern. Codegen then selects the clause with a
/// jump, and makes no view of the rest for the clauses that do not match.
pub(crate) fn move_into_pattern(clause: &mut Clause) {
    let Expr::Call { module, name, args } = &clause.guard else {
        return;
    };
    let (Expr::Var(byte), Expr::Lit(value @ Literal::Int(0..=255))) = (match &args[..] {
        [value @ Expr::Lit(_), byte] => (byte, value),
        [byte, value] => (byte, value),
        _ => return,
    }) else {
        return;
    };
    if module != "erlang" || !matches!(&name[..], "=:=" | "==") {
        return;
    }
    let (byte, value) = (byte.clone(), value.clone());
    let mut used = false;
    for pattern in &clause.patterns {
        pattern.for_each_expr(&mut |e| used = used || mentions(e, &byte));
    }
    if used {
        return;
    }
    let segments = clause.patterns.iter_mut().filter_map(|p| match p {
        Pattern::Binary(segments) => Some(segments),
        _ => None,
    });
    let Some(segment) = segments
        .flatten()
        .find(|s| is_unsigned_byte(&s.spec) && matches!(&*s.value, Pattern::Var(v) if *v == byte))
    else {
        return;
    };
    *segment.value = Pattern::Lit(value.clone());
    clause.guard = Expr::Lit(Literal::Atom("true".into()));
    if mentions(&clause.body, &byte) {
        let body = std::mem::replace(&mut clause.body, Expr::Lit(Literal::Nil));
        clause.body = Expr::Let {
            vars: vec![byte],
            arg: Box::new(Expr::Lit(value)),
            body: Box::new(body),
        };
    }
}

fn is_unsigned_byte(spec: &BinSpec) -> bool {
    let is = |e: &Expr, n| *e == Expr::Lit(Literal::Int(n));
    let atom = |e: &Expr, a: &str| matches!(e, Expr::Lit(Literal::Atom(b)) if a == b);
    let unsigned = matches!(&spec.flags, Expr::Cons(sign, _) if atom(sign, "unsigned"));
    is(&spec.size, 8) && is(&spec.unit, 1) && atom(&spec.ty, "integer") && unsigned
}

#[cfg(test)]
mod tests {
    use super::*;

    const BYTE: &str = "#<B>(8,1,'integer',['unsigned'|['big']])";
    const REST: &str = "#<R>('all',8,'binary',['unsigned'|['big']])";

    fn first_clause(segments: &str, guard: &str, body: &str) -> Clause {
        let src = format!(
            "module 'm' ['f'/2]
    attributes []
'f'/2 =
    fun (_0,_1) ->
        case <_0,_1> of
          <#{{{segments}}}#,A> when {guard} -> {body}
          <_2,_3> when 'true' -> 'no'
        end
end
"
        );
        let module = crate::parse_module(&src).expect("parse");
        match &module.definitions[0].1.body {
            Expr::Case { clauses, .. } => clauses[0].clone(),
            other => panic!("{other:?}"),
        }
    }

    fn moves(segments: &str, guard: &str) -> bool {
        let clause = first_clause(segments, guard, "R");
        clause.guard == Expr::Lit(Literal::Atom("true".into()))
    }

    #[test]
    fn a_compared_byte_becomes_a_literal() {
        let both = format!("{BYTE},{REST}");
        for guard in [
            "call 'erlang':'=:='(B, 97)",
            "call 'erlang':'=:='(97, B)",
            "call 'erlang':'=='(B, 0)",
        ] {
            assert!(moves(&both, guard), "{guard}");
        }
        let clause = first_clause(&both, "call 'erlang':'=:='(B, 97)", "{B,R}");
        assert!(matches!(&clause.body, Expr::Let { vars, .. } if vars == &["B"]));
    }

    #[test]
    fn other_clauses_keep_their_guard() {
        let both = format!("{BYTE},{REST}");
        for guard in [
            "call 'erlang':'=:='(B, 256)",
            "call 'erlang':'=:='(B, 'a')",
            "call 'erlang':'=:='(B, A)",
            "call 'erlang':'=:='(A, 97)",
            "call 'erlang':'>'(B, 97)",
        ] {
            assert!(!moves(&both, guard), "{guard}");
        }
        let equal = "call 'erlang':'=:='(B, 97)";
        let signed = both.replacen("unsigned", "signed", 1);
        assert!(!moves(&signed, equal));
        assert!(!moves(&both.replacen("(8,", "(16,", 1), equal));
        let sized = format!("{BYTE},#<R>(B,8,'binary',['unsigned'|['big']])");
        assert!(!moves(&sized, equal));
    }
}
