//! The part of a stacktrace that OTP and Elixir read to describe an error: the
//! function that raised, with its arguments. If it is not known, the first call of
//! the process, which is the last frame of a stacktrace on BEAM.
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
    /// The option `error_info` of `erlang:error/3`, or `NIL`.
    info: u64,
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
        info: NIL,
    });
}

/// Notes the call of `erlang:error/2,3` with `reason` and `args` in a function of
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
    options: u64,
) {
    let ctx = unsafe { &mut *ctx };
    let is_list = args == NIL || args & TAG_MASK == TAG_CONS;
    // An immediate does not tell one error from another.
    ctx.error_site = (!is_immediate(reason)).then_some(ErrorSite {
        reason,
        module,
        function,
        args: SiteArgs::Term(if is_list { args } else { arity }),
        info: error_info(options).unwrap_or(NIL),
    });
}

fn error_info(options: u64) -> Option<u64> {
    let key = atom_intern(b"error_info");
    list_elems(options)?
        .into_iter()
        .find(|&option| matches!(tuple_elems(option), Some(&[k, _]) if k == key))
}

/// Notes the function of the pending `undef`. OTP finds out from the frame that a
/// module does not have an optional callback.
pub(crate) fn note_undef(ctx: &mut ProcCtx, module: u64, function: u64, args: u64) {
    ctx.error_site = Some(ErrorSite {
        reason: ctx.exc_reason,
        module,
        function,
        args: SiteArgs::Term(args),
        info: NIL,
    });
}

/// What a handler that uses the stacktrace gets in its third variable: a list of
/// the class and the frames. Later, a collection or another exception can drop the
/// site. Must not collect.
#[no_mangle]
pub extern "C" fn mana_rt_catch(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut caught = vec![Promoted::immediate(ctx.exc_class)];
    caught.extend(pending_frame(ctx));
    shared_list(ctx, &caught).term()
}

/// The class in the third variable of a handler. The variable is the class itself
/// if the handler does not use the stacktrace.
#[no_mangle]
pub extern "C" fn mana_rt_caught_class(_: *mut ProcCtx, caught: u64) -> u64 {
    match caught & TAG_MASK {
        TAG_CONS => unsafe { *((caught & !TAG_MASK) as *const u64) },
        _ => caught,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_caught_stacktrace(_: *mut ProcCtx, caught: u64) -> u64 {
    match caught & TAG_MASK {
        TAG_CONS => unsafe { *((caught & !TAG_MASK) as *const u64).add(1) },
        _ => NIL,
    }
}

/// The stacktrace of the pending exception. Must not collect.
pub(crate) fn pending_stacktrace(ctx: &mut ProcCtx) -> Promoted {
    let frames: Vec<Promoted> = pending_frame(ctx).into_iter().collect();
    shared_list(ctx, &frames)
}

fn pending_frame(ctx: &mut ProcCtx) -> Option<Promoted> {
    let Some(site) = ctx.error_site.filter(|s| s.reason == ctx.exc_reason) else {
        // For these two, Elixir takes the first frame for the function.
        if ctx.exc_reason == known().undef || ctx.exc_reason == atom_intern(b"function_clause") {
            return None;
        }
        let [module, function, arity] = initial_call(cur_proc(ctx));
        let frame = [module, function, arity, Promoted::immediate(NIL)];
        return Some(shared_tuple(ctx, &frame));
    };
    let args = match site.args {
        SiteArgs::Term(args) => promote_term(ctx, args),
        SiteArgs::Terms(terms, len) => {
            let terms: Vec<Promoted> = terms[..len].iter().map(|&t| promote_term(ctx, t)).collect();
            shared_list(ctx, &terms)
        }
    };
    let atom = Promoted::immediate;
    let location = match site.info {
        NIL => atom(NIL),
        info => {
            let info = promote_term(ctx, info);
            shared_list(ctx, &[info])
        }
    };
    let frame = [atom(site.module), atom(site.function), args, location];
    Some(shared_tuple(ctx, &frame))
}
