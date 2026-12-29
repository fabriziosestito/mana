//! The part of a stacktrace that Elixir reads to describe an error: the function
//! that raised, with its arguments.
//!
//! TODO(stacktraces): the other frames, and the errors that are not a tuple.

use crate::*;

/// The function that raised `reason`. A collection and a switch to another
/// process drop it: its terms are in no root.
#[derive(Clone, Copy)]
pub(crate) struct ErrorSite {
    reason: u64,
    module: u64,
    function: u64,
    args: SiteArgs,
}

#[derive(Clone, Copy)]
enum SiteArgs {
    /// A list, or the arity if the arguments are not known.
    Term(u64),
    Terms([u64; 3], usize),
}

/// Notes that `module:function` with `args` raised the pending error.
pub(crate) fn note_error_site(ctx: &mut ProcCtx, module: &str, function: &str, args: &[u64]) {
    let mut terms = [NIL; 3];
    terms[..args.len()].copy_from_slice(args);
    ctx.error_site = Some(ErrorSite {
        reason: ctx.exc_reason,
        module: atom_intern(module.as_bytes()),
        function: atom_intern(function.as_bytes()),
        args: SiteArgs::Terms(terms, args.len()),
    });
}

/// Notes the call of `erlang:error/2` with `reason` and `args` in a function of
/// `arity`. The atom `none` or any other term that is not a list means that there
/// are no arguments.
#[no_mangle]
pub extern "C" fn mana_rt_note_error_args(
    ctx: *mut ProcCtx,
    reason: u64,
    module: u64,
    function: u64,
    args: u64,
    arity: u64,
) {
    let ctx = unsafe { &mut *ctx };
    let is_list = args == NIL || args & TAG_MASK == TAG_CONS;
    // An immediate does not tell one error from another.
    ctx.error_site = (!is_immediate(reason)).then_some(ErrorSite {
        reason,
        module,
        function,
        args: SiteArgs::Term(if is_list { args } else { arity }),
    });
}

/// Runs when a handler starts. A guard of the handler can fail, which replaces
/// the reason in `ctx`, before the handler asks for the stacktrace.
#[no_mangle]
pub extern "C" fn mana_rt_catch(ctx: *mut ProcCtx) {
    let ctx = unsafe { &mut *ctx };
    ctx.error_site = ctx.error_site.filter(|s| s.reason == ctx.exc_reason);
}

/// Must not collect.
#[no_mangle]
pub extern "C" fn mana_rt_build_stacktrace(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(site) = ctx.error_site else {
        return NIL;
    };
    let args = match site.args {
        SiteArgs::Term(args) => promote_term(ctx, args),
        SiteArgs::Terms(terms, len) => {
            let terms: Vec<Promoted> = terms[..len].iter().map(|&t| promote_term(ctx, t)).collect();
            shared_list(ctx, &terms)
        }
    };
    let atom = Promoted::immediate;
    let frame = [atom(site.module), atom(site.function), args, atom(NIL)];
    let frame = shared_tuple(ctx, &frame);
    shared_list(ctx, &[frame]).term()
}
