//! Binary comprehensions over a zip generator.
//!
//! The loop that erlc emits for one drops every binary that it builds:
//!
//! ```text
//! do  #{#<Acc>('all',1,'binary',_),#<X>(8,1,'integer',_)}#
//!     apply 'bzip$^0'/3(Xs, Ys, Acc)
//! ```
//!
//! BEAM appends to `Acc` in place. A term is immutable here, so the loop must
//! pass the new binary on. For the same reason, erlc ends a generator that is
//! nested in the dropped expression with 'ok' and not with its accumulator.

use crate::*;

fn is_zip_loop(name: &FunName) -> bool {
    name.name.starts_with("bzip$^")
}

/// A shared continuation of a match. It is no loop and has no accumulator.
fn is_label(name: &FunName) -> bool {
    name.name.starts_with("label^")
}

/// Makes the zip loops in `defs` pass their accumulator on. It does nothing to
/// a loop that already does so.
pub(crate) fn thread_zip_loops(defs: &mut [(FunName, Fun)]) -> CgResult<()> {
    for (name, fun) in defs.iter_mut().filter(|(name, _)| is_zip_loop(name)) {
        let acc = accumulator(fun)?;
        thread(&mut fun.body, name, &acc)?;
    }
    Ok(())
}

fn accumulator(fun: &Fun) -> CgResult<String> {
    fun.params
        .last()
        .cloned()
        .ok_or_else(|| unexpected(&fun.body))
}

fn unexpected(e: &Expr) -> String {
    format!("unknown form of a binary comprehension over a zip generator: {e:.60?}")
}

fn is_call_with(e: &Expr, acc: &str) -> bool {
    matches!(e, Expr::Apply { target: ApplyTarget::LocalFun(_), args }
        if matches!(args.last(), Some(Expr::Var(v)) if v == acc))
}

fn raises(e: &Expr) -> bool {
    match e {
        Expr::PrimOp { name, .. } => is_raise(name),
        Expr::Call { module, name, .. } => module == "erlang" && name == "error",
        _ => false,
    }
}

fn thread(e: &mut Expr, name: &FunName, acc: &str) -> CgResult<()> {
    match e {
        Expr::Do(dropped, next) => {
            let calls_loop = matches!(next.as_ref(), Expr::Apply {
                target: ApplyTarget::LocalFun(f), ..
            } if f == name);
            if !calls_loop {
                return thread(next, name, acc);
            }
            let grown = format!("{acc}$grown");
            let Expr::Apply { args, .. } = next.as_mut() else {
                unreachable!("calls_loop checks the shape");
            };
            match args.last_mut() {
                Some(last @ Expr::Var(_)) if *last == Expr::Var(acc.into()) => {
                    *last = Expr::Var(grown.clone());
                }
                _ => return Err(unexpected(next)),
            }
            keep_accumulator(dropped, acc)?;
            *e = Expr::Let {
                vars: vec![grown],
                arg: dropped.clone(),
                body: next.clone(),
            };
            Ok(())
        }
        Expr::Case { clauses, .. } => clauses
            .iter_mut()
            .try_for_each(|c| thread(&mut c.body, name, acc)),
        Expr::Let { body, .. } => thread(body, name, acc),
        Expr::LetRec { defs, body } if defs.iter().all(|(f, _)| is_label(f)) => {
            defs.iter_mut()
                .try_for_each(|(_, f)| thread(&mut f.body, name, acc))?;
            thread(body, name, acc)
        }
        // Nothing reads the result of the comprehension.
        Expr::Lit(Literal::Atom(ok)) if ok == "ok" => Ok(()),
        Expr::Var(_) | Expr::Apply { .. } => Ok(()),
        e if raises(e) => Ok(()),
        other => Err(unexpected(other)),
    }
}

/// Changes `e`, which appends to `acc` and has no result, to return the binary.
fn keep_accumulator(e: &mut Expr, acc: &str) -> CgResult<()> {
    match e {
        Expr::Lit(Literal::Atom(ok)) if ok == "ok" => {
            *e = Expr::Var(acc.into());
            Ok(())
        }
        Expr::Binary(segs) if matches!(segs.first(), Some(s) if *s.value == Expr::Var(acc.into())) => {
            Ok(())
        }
        Expr::Case { clauses, .. } => clauses
            .iter_mut()
            .try_for_each(|c| keep_accumulator(&mut c.body, acc)),
        Expr::Let { body, .. } | Expr::Do(_, body) => keep_accumulator(body, acc),
        Expr::LetRec { defs, body } => {
            for (name, fun) in defs.iter_mut() {
                if is_label(name) {
                    keep_accumulator(&mut fun.body, acc)?;
                } else {
                    let own = accumulator(fun)?;
                    end_with_accumulator(&mut fun.body, &own)?;
                    if is_zip_loop(name) {
                        thread(&mut fun.body, name, &own)?;
                    }
                }
            }
            keep_accumulator(body, acc)
        }
        e if is_call_with(e, acc) || raises(e) => Ok(()),
        Expr::Apply {
            target: ApplyTarget::LocalFun(f),
            ..
        } if is_label(f) => Ok(()),
        other => Err(unexpected(other)),
    }
}

/// Makes a nested loop return its accumulator `acc` and not 'ok'.
fn end_with_accumulator(e: &mut Expr, acc: &str) -> CgResult<()> {
    match e {
        Expr::Lit(Literal::Atom(ok)) if ok == "ok" => {
            *e = Expr::Var(acc.into());
            Ok(())
        }
        Expr::Case { clauses, .. } => clauses
            .iter_mut()
            .try_for_each(|c| end_with_accumulator(&mut c.body, acc)),
        Expr::Let { body, .. } | Expr::Do(_, body) => end_with_accumulator(body, acc),
        Expr::LetRec { defs, body } if defs.iter().all(|(f, _)| is_label(f)) => {
            defs.iter_mut()
                .try_for_each(|(_, f)| end_with_accumulator(&mut f.body, acc))?;
            end_with_accumulator(body, acc)
        }
        Expr::Var(_) | Expr::Apply { .. } => Ok(()),
        e if raises(e) => Ok(()),
        other => Err(unexpected(other)),
    }
}
