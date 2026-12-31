use crate::*;

pub(crate) fn is_raise(primop: &str) -> bool {
    matches!(
        primop,
        "match_fail" | "raise" | "raw_raise" | "error" | "exit" | "throw"
    )
}

/// The timeout of `recv_wait_timeout` is a literal that BEAM accepts.
pub(crate) fn valid_timeout(args: &[Expr]) -> bool {
    match args {
        [Expr::Lit(Literal::Int(ms))] => (0..=MAX_TIMEOUT_MS as i64).contains(ms),
        [Expr::Lit(Literal::Atom(a))] => a == "infinity",
        _ => false,
    }
}

pub(crate) fn erlang_may_raise(name: &str, args: &[Expr]) -> bool {
    if !native_arities("erlang", name).contains(&args.len()) {
        return true;
    }
    match (name, args) {
        ("is_function", [_, arity]) => {
            return !matches!(arity, Expr::Lit(Literal::Int(n)) if *n >= 0);
        }
        ("is_record", [_, tag, size]) => {
            return !matches!(
                (tag, size),
                (Expr::Lit(Literal::Atom(_)), Expr::Lit(Literal::Int(_)))
            );
        }
        _ => {}
    }
    matches!(
        (name, args.len()),
        ("error", 1)
            | ("error", 2)
            | ("error", 3)
            | ("exit", 1)
            | ("throw", 1)
            | ("+", 2)
            | ("-", 2)
            | ("*", 2)
            | ("/", 2)
            | ("div", 2)
            | ("rem", 2)
            | ("band", 2)
            | ("bor", 2)
            | ("bxor", 2)
            | ("bsl", 2)
            | ("bsr", 2)
            | ("bnot", 1)
            | ("get_module_info", 1)
            | ("get_module_info", 2)
            | ("decode_packet", 3)
            | ("process_flag", 2 | 3)
            | ("bump_reductions" | "list_to_pid" | "term_to_iovec", 1)
            | ("is_builtin", 3)
            | ("system_flag", 2)
            | ("hibernate", 3)
            | ("iolist_size", 1)
            | ("term_to_binary", 1)
            | ("term_to_binary", 2)
            | ("binary_to_term", 1)
            | ("binary_to_term", 2)
            | ("+", 1)
            | ("-", 1)
            | ("float", 1)
            | ("trunc", 1)
            | ("round", 1)
            | ("floor", 1)
            | ("ceil", 1)
            | ("float_to_binary", 1)
            | ("float_to_binary", 2)
            | ("float_to_list", 1)
            | ("float_to_list", 2)
            | ("binary_to_float", 1)
            | ("list_to_float", 1)
            | ("spawn", 1)
            | ("spawn", 3)
            | ("spawn_link", 1)
            | ("spawn_link", 3)
            | ("spawn_opt", 2)
            | ("spawn_opt", 4)
            | ("spawn_monitor", 1 | 3)
            | ("make_fun", 3)
            | ("link", 1)
            | ("unlink", 1)
            | ("exit", 2)
            | ("!", 2)
            | ("send", 2)
            | ("send", 3)
            | ("node", 1)
            | ("function_exported", 3)
            | ("monitor", 2)
            | ("monitor", 3)
            | ("not", 1)
            | ("and", 2)
            | ("or", 2)
            | ("xor", 2)
            | ("demonitor", 1)
            | ("demonitor", 2)
            | ("system_info", 1)
            | ("statistics", 1)
            | ("is_process_alive", 1)
            | ("fun_info", 1)
            | ("fun_info", 2)
            | ("fun_info_mfa", 1)
            | ("send_after", 3)
            | ("send_after", 4)
            | ("start_timer", 3)
            | ("start_timer", 4)
            | ("cancel_timer" | "read_timer", 1 | 2)
            | ("match_spec_test", 3)
            | ("monotonic_time", 0)
            | ("monotonic_time", 1)
            | ("system_time", 0)
            | ("system_time", 1)
            | ("convert_time_unit", 3)
            | ("register", 2)
            | ("whereis", 1)
            | ("unregister", 1)
            | ("process_info", 1 | 2)
            | ("group_leader", 2)
            | ("alias" | "unalias", 1)
            | ("element", 2)
            | ("setelement", 3)
            | ("tuple_size", 1)
            | ("hd", 1)
            | ("tl", 1)
            | ("length", 1)
            | ("++", 2)
            | ("--", 2)
            | ("abs", 1)
            | ("map_size", 1)
            | ("map_get", 2)
            | ("is_map_key", 2)
            | ("byte_size", 1)
            | ("bit_size", 1)
            | ("binary_part", 2 | 3)
            | ("split_binary", 2)
            | ("list_to_tuple", 1)
            | ("tuple_to_list", 1)
            | ("binary_to_list", 1)
            | ("binary_to_list", 3)
            | ("list_to_binary", 1)
            | ("list_to_bitstring", 1)
            | ("iolist_to_binary", 1)
            | ("integer_to_binary", 1)
            | ("integer_to_binary", 2)
            | ("integer_to_list", 1)
            | ("integer_to_list", 2)
            | ("pid_to_list", 1)
            | ("phash2", 1)
            | ("phash2", 2)
            | ("module_loaded", 1)
            | ("ref_to_list", 1)
            | ("fun_to_list", 1)
            | ("port_to_list", 1)
            | ("binary_to_integer", 1)
            | ("binary_to_integer", 2)
            | ("list_to_integer", 1)
            | ("list_to_integer", 2)
            | ("atom_to_binary", 1)
            | ("atom_to_binary", 2)
            | ("atom_to_list", 1)
            | ("list_to_atom", 1)
            | ("list_to_existing_atom", 1)
            | ("binary_to_atom", 1)
            | ("binary_to_atom", 2)
            | ("binary_to_existing_atom", 1)
            | ("binary_to_existing_atom", 2)
            | ("apply", 2)
            | ("apply", 3)
            | ("raise", 3)
            | ("halt", 1 | 2)
            | ("iolist_to_iovec", 1)
            | ("md5" | "md5_final", 1)
            | ("md5_update", 2)
            | ("crc32" | "adler32", 1 | 2)
            | ("crc32_combine" | "adler32_combine", 3)
            | ("phash", 2)
            | ("external_size", 1 | 2)
            | (
                "append" | "subtract" | "append_element" | "delete_element",
                2
            )
            | ("insert_element", 3)
            | ("make_tuple", 2 | 3)
            | ("is_record", 2)
            | ("size" | "bitstring_to_list", 1)
            | ("time_offset", 1)
            | ("open_port", 2)
            | ("port_close", 1)
            | ("port_command", 2 | 3)
            | ("port_connect", 2)
            | ("port_info", 1 | 2)
            | ("posixtime_to_universaltime", 1)
            | ("universaltime_to_posixtime", 1)
            | ("universaltime_to_localtime", 1)
            | ("localtime_to_universaltime", 1 | 2)
            | ("nif_error", 1)
            | ("nif_error", 2)
    )
}

/// A BIF may collect unless this list names it, so a missing entry costs a
/// frame and not a dangling term. An entry must not reach `alloc_nursery`
/// or a yield in the runtime. Floats and bignums do not collect: they fall back
/// to old space.
pub(crate) fn bif_may_gc(module: &str, name: &str, arity: usize) -> bool {
    if !is_bif(module, name, arity) {
        return false;
    }
    match module {
        "erlang" => !erlang_never_gc(name, arity),
        "math" => false,
        "maps" => !matches!((name, arity), ("get" | "is_key", 2)),
        "ets" => !matches!(
            (name, arity),
            ("new", 2)
                | ("insert", 2)
                | ("insert_new", 2)
                | ("delete", 1 | 2)
                | ("delete_object", 2)
                | (
                    "internal_delete_all" | "safe_fixtable" | "rename" | "setopts",
                    2
                )
                | ("update_element", 3 | 4)
                | ("member", 2)
                | ("whereis" | "first" | "last", 1)
                | ("next" | "prev", 2)
        ),
        "persistent_term" => !matches!((name, arity), ("get", 1 | 2) | ("put", 2)),
        "erts_internal" => (name, arity) != ("cmp_term", 2),
        _ => true,
    }
}

fn erlang_never_gc(name: &str, arity: usize) -> bool {
    matches!(
        (name, arity),
        ("+" | "-" | "*" | "/" | "div" | "rem", 2)
            | ("+" | "-", 1)
            | ("band" | "bor" | "bxor" | "bsl" | "bsr", 2)
            | (
                "bnot" | "abs" | "float" | "trunc" | "round" | "floor" | "ceil",
                1
            )
            | ("min" | "max" | "and" | "or" | "xor", 2)
            | ("not", 1)
            | ("<" | "=<" | ">" | ">=" | "==" | "/=" | "=:=" | "=/=", 2)
            | (
                "is_integer"
                    | "is_atom"
                    | "is_pid"
                    | "is_port"
                    | "is_reference"
                    | "is_list"
                    | "is_boolean"
                    | "is_tuple"
                    | "is_float"
                    | "is_number"
                    | "is_binary"
                    | "is_bitstring"
                    | "is_map",
                1
            )
            | ("is_function", 1 | 2)
            | ("is_record", 2 | 3)
            | ("is_map_key" | "map_get" | "element", 2)
            | (
                "map_size" | "tuple_size" | "byte_size" | "bit_size" | "length" | "hd" | "tl",
                1
            )
            | ("binary_to_float" | "list_to_float" | "iolist_size", 1)
            | ("binary_to_integer" | "list_to_integer" | "phash2", 1 | 2)
            | ("list_to_atom" | "list_to_existing_atom", 1)
            | ("binary_to_atom" | "binary_to_existing_atom", 1 | 2)
            | ("self" | "make_ref" | "node", 0)
            | ("!", 2)
            | ("send", 2 | 3)
            | ("node", 1)
            | ("link" | "unlink", 1)
            | ("monitor" | "exit" | "process_flag" | "register", 2)
            | ("demonitor", 1 | 2)
            | ("whereis" | "unregister", 1)
            | ("put", 2)
            | ("get" | "erase", 1)
            | ("send_after", 3 | 4)
            | ("cancel_timer", 1 | 2)
            | ("monotonic_time" | "system_time" | "unique_integer", 0 | 1)
            | ("convert_time_unit" | "function_exported", 3)
            | ("module_loaded", 1)
    )
}

pub(crate) fn compute_may_gc(
    units: &[ModuleUnit],
    reachable: &HashSet<(String, FunName)>,
) -> GcSet {
    let defs: HashMap<(&str, &FunName), &summary::FunSummary> = units
        .iter()
        .flat_map(|u| {
            u.summary
                .funs
                .iter()
                .map(move |f| ((u.summary.name.as_str(), &f.name), f))
        })
        .collect();
    let mut loops = tail_loops(units, reachable);
    // The body tells nothing about the runtime function.
    let replaced = |(m, f): &&(String, FunName)| replacement(m, &f.name, f.arity).is_some();
    loops.extend(reachable.iter().filter(replaced).cloned());
    let conds: HashMap<(String, FunName), (bool, Vec<(String, FunName)>)> = reachable
        .iter()
        .filter_map(|(m, f)| {
            let fs = defs.get(&(m.as_str(), f))?;
            let key = (m.clone(), f.clone());
            let base = fs.gc_base || loops.contains(&key);
            Some((key, (base, fs.gc_deps.clone())))
        })
        .collect();
    let conds = inject_native_conds(conds, true);
    let set = effect_fixpoint(conds);
    let set: GcSet = set
        .into_iter()
        .filter(|(m, _)| !is_native_module(m))
        .collect();
    if std::env::var_os("MANA_CHECK_ANALYSIS").is_some() {
        if let Some(mods) = all_asts(units) {
            let slow = compute_may_gc_slow(&mods, reachable, &loops);
            check_analysis_equal("may_gc", &set, &slow);
        }
    }
    set
}

pub(crate) fn compute_may_raise(
    units: &[ModuleUnit],
    reachable: &HashSet<(String, FunName)>,
) -> GcSet {
    let defs: HashMap<(&str, &FunName), &summary::FunSummary> = units
        .iter()
        .flat_map(|u| {
            u.summary
                .funs
                .iter()
                .map(move |f| ((u.summary.name.as_str(), &f.name), f))
        })
        .collect();
    let conds: HashMap<(String, FunName), (bool, Vec<(String, FunName)>)> = reachable
        .iter()
        .filter_map(|(m, f)| {
            let fs = defs.get(&(m.as_str(), f))?;
            Some((
                (m.clone(), f.clone()),
                (fs.raise_base, fs.raise_deps.clone()),
            ))
        })
        .collect();
    let mut conds = inject_native_conds(conds, false);
    let missing = missing_callees(&conds);
    conds.extend(missing.iter().map(|f| (f.clone(), (true, Vec::new()))));
    let set = effect_fixpoint(conds);
    let set: GcSet = set
        .into_iter()
        .filter(|(m, _)| !is_native_module(m))
        .collect();
    if std::env::var_os("MANA_CHECK_ANALYSIS").is_some() {
        if let Some(mods) = all_asts(units) {
            let slow = compute_may_raise_slow(&mods, reachable, missing);
            check_analysis_equal("may_raise", &set, &slow);
        }
    }
    set
}

/// The callees that are not in the program. A call of one raises `undef`.
fn missing_callees(conds: &HashMap<(String, FunName), (bool, Vec<(String, FunName)>)>) -> GcSet {
    conds
        .values()
        .flat_map(|(_, deps)| deps)
        .filter(|f| !conds.contains_key(f))
        .cloned()
        .collect()
}

pub(crate) fn inject_native_conds(
    mut conds: HashMap<(String, FunName), (bool, Vec<(String, FunName)>)>,
    gc: bool,
) -> HashMap<(String, FunName), (bool, Vec<(String, FunName)>)> {
    if NATIVE_MODULES.get().is_none() {
        return conds;
    }
    let mut extra: Vec<((String, FunName), bool)> = Vec::new();
    for (_, deps) in conds.values() {
        for (m, f) in deps {
            if is_native_module(m) {
                let v = native_fn(m, &f.name, f.arity).is_none_or(|nf| {
                    if gc {
                        nf.may_gc
                    } else {
                        nf.may_raise
                    }
                });
                extra.push(((m.clone(), f.clone()), v));
            }
        }
    }
    for (k, v) in extra {
        conds.entry(k).or_insert((v, Vec::new()));
    }
    conds
}

pub(crate) fn all_asts(units: &[ModuleUnit]) -> Option<Vec<&Module>> {
    units.iter().map(|u| u.ast.as_ref()).collect()
}

pub(crate) fn effect_fixpoint(
    conds: HashMap<(String, FunName), (bool, Vec<(String, FunName)>)>,
) -> GcSet {
    let mut rdeps: HashMap<(String, FunName), Vec<(String, FunName)>> = HashMap::new();
    let mut set: GcSet = GcSet::new();
    let mut queue: Vec<(String, FunName)> = Vec::new();
    for (k, (base, deps)) in &conds {
        if *base {
            set.insert(k.clone());
            queue.push(k.clone());
        } else {
            for d in deps {
                rdeps.entry(d.clone()).or_default().push(k.clone());
            }
        }
    }
    while let Some(k) = queue.pop() {
        let Some(dependents) = rdeps.get(&k) else {
            continue;
        };
        for d in dependents {
            if !set.contains(d) {
                set.insert(d.clone());
                queue.push(d.clone());
            }
        }
    }
    set
}

pub(crate) fn check_analysis_equal(what: &str, fast: &GcSet, slow: &GcSet) {
    if fast != slow {
        for k in fast.symmetric_difference(slow) {
            eprintln!(
                "manac: {} MISMATCH {}:{}/{} fast={} slow={}",
                what,
                k.0,
                k.1.name,
                k.1.arity,
                fast.contains(k),
                slow.contains(k)
            );
        }
        panic!("manac: {} condensed fixpoint diverges from reference", what);
    }
}

/// Calls `f` on every tail call to a known function. A summary holds the
/// result, so it must not depend on the native manifest.
pub(crate) fn for_each_tail_call<'a>(e: &'a Expr, f: &mut impl FnMut(&'a Expr)) {
    match e {
        Expr::Let { body, .. } | Expr::LetRec { body, .. } => for_each_tail_call(body, f),
        Expr::Do(_, then) => for_each_tail_call(then, f),
        Expr::Case { clauses, .. } => clauses.iter().for_each(|c| for_each_tail_call(&c.body, f)),
        Expr::Try { body, handler, .. } => {
            for_each_tail_call(body, f);
            for_each_tail_call(handler, f);
        }
        Expr::Apply {
            target: ApplyTarget::LocalFun(_),
            ..
        } => f(e),
        Expr::Call { module, name, args }
            if !is_bif(module, name, args.len()) && !is_native_module(module) =>
        {
            f(e)
        }
        _ => {}
    }
}

/// `body` with each tail call replaced by its arguments. A tail call runs after
/// the frame is gone, so it alone does not call for one.
pub(crate) fn without_tail_calls(body: &Expr) -> Expr {
    let mut out = body.clone();
    fn strip(e: &mut Expr) {
        match e {
            Expr::Let { body, .. } => strip(body),
            Expr::Do(_, then) => strip(then),
            Expr::Case { clauses, .. } => clauses.iter_mut().for_each(|c| strip(&mut c.body)),
            Expr::Try { body, handler, .. } => {
                strip(body);
                strip(handler);
            }
            Expr::Apply {
                target: ApplyTarget::LocalFun(_),
                args,
            } => *e = Expr::Values(std::mem::take(args)),
            Expr::Call { module, name, args }
                if !is_bif(module, name, args.len()) && !is_native_module(module) =>
            {
                *e = Expr::Values(std::mem::take(args))
            }
            _ => {}
        }
    }
    strip(&mut out);
    out
}

/// The functions on a cycle of tail calls, plus those on a path between two
/// cycles. Such a loop can run forever, so it must reach `mana_rt_yield`, and
/// a yield can collect.
///
/// TODO(preempt): recursion outside tail position runs to its end unpreempted.
fn tail_loops(
    units: &[ModuleUnit],
    reachable: &HashSet<(String, FunName)>,
) -> HashSet<(String, FunName)> {
    let mut next: HashMap<(String, FunName), Vec<(String, FunName)>> = HashMap::new();
    for u in units {
        for f in &u.summary.funs {
            let key = (u.summary.name.clone(), f.name.clone());
            if !f.tail_calls.is_empty() && reachable.contains(&key) {
                next.insert(key, f.tail_calls.clone());
            }
        }
    }
    loop {
        let before = next.len();
        let live: HashSet<(String, FunName)> = next.keys().cloned().collect();
        next.retain(|_, to| to.iter().any(|t| live.contains(t)));
        let called: HashSet<(String, FunName)> = next.values().flatten().cloned().collect();
        next.retain(|k, _| called.contains(k));
        if next.len() == before {
            return next.into_keys().collect();
        }
    }
}

pub(crate) fn compute_may_gc_slow(
    mods: &[&Module],
    reachable: &HashSet<(String, FunName)>,
    loops: &HashSet<(String, FunName)>,
) -> GcSet {
    let defs: HashMap<(&str, &FunName), &Fun> = mods
        .iter()
        .flat_map(|m| {
            m.definitions
                .iter()
                .map(move |(f, b)| ((m.name.as_str(), f), b))
        })
        .collect();
    let mut set: GcSet = GcSet::new();
    loop {
        let mut changed = false;
        for (m, f) in reachable {
            if set.contains(&(m.clone(), f.clone())) {
                continue;
            }
            let Some(fun) = defs.get(&(m.as_str(), f)) else {
                continue;
            };
            let mut letrec = HashSet::new();
            if loops.contains(&(m.clone(), f.clone()))
                || expr_may_gc(&fun.body, m, &set, &mut letrec)
            {
                set.insert((m.clone(), f.clone()));
                changed = true;
            }
        }
        if !changed {
            return set;
        }
    }
}

pub(crate) fn compute_may_raise_slow(
    mods: &[&Module],
    reachable: &HashSet<(String, FunName)>,
    missing: GcSet,
) -> GcSet {
    let defs: HashMap<(&str, &FunName), &Fun> = mods
        .iter()
        .flat_map(|m| {
            m.definitions
                .iter()
                .map(move |(f, b)| ((m.name.as_str(), f), b))
        })
        .collect();
    let mut set = missing;
    loop {
        let mut changed = false;
        for (m, f) in reachable {
            if set.contains(&(m.clone(), f.clone())) {
                continue;
            }
            let Some(fun) = defs.get(&(m.as_str(), f)) else {
                continue;
            };
            let mut letrec = HashSet::new();
            if expr_may_raise(&fun.body, m, &set, &mut letrec) {
                set.insert((m.clone(), f.clone()));
                changed = true;
            }
        }
        if !changed {
            return set;
        }
    }
}

pub(crate) fn clause_irrefutable(c: &Clause) -> bool {
    is_true_atom(&c.guard) && c.patterns.iter().all(|p| matches!(p, Pattern::Var(_)))
}

pub(crate) fn expr_may_raise(
    e: &Expr,
    cur_mod: &str,
    raise_set: &GcSet,
    letrec_bound: &mut HashSet<FunName>,
) -> bool {
    match e {
        Expr::Var(_) | Expr::Lit(_) | Expr::FunRef { .. } | Expr::Fun(_) => false,
        Expr::Tuple(items) | Expr::Values(items) => items
            .iter()
            .any(|i| expr_may_raise(i, cur_mod, raise_set, letrec_bound)),
        Expr::Cons(h, t) => {
            expr_may_raise(h, cur_mod, raise_set, letrec_bound)
                || expr_may_raise(t, cur_mod, raise_set, letrec_bound)
        }
        Expr::Let { arg, body, .. } => {
            expr_may_raise(arg, cur_mod, raise_set, letrec_bound)
                || expr_may_raise(body, cur_mod, raise_set, letrec_bound)
        }
        Expr::Do(a, b) => {
            expr_may_raise(a, cur_mod, raise_set, letrec_bound)
                || expr_may_raise(b, cur_mod, raise_set, letrec_bound)
        }
        Expr::LetRec { defs, body } => {
            let added: Vec<FunName> = defs
                .iter()
                .map(|(f, _)| f.clone())
                .filter(|f| letrec_bound.insert(f.clone()))
                .collect();
            let r = expr_may_raise(body, cur_mod, raise_set, letrec_bound);
            for f in added {
                letrec_bound.remove(&f);
            }
            r
        }
        Expr::Apply { target, args } => {
            let target_raises = match target {
                ApplyTarget::Var(_) => true,
                ApplyTarget::LocalFun(f) => {
                    letrec_bound.contains(f)
                        || raise_set.contains(&(cur_mod.to_string(), f.clone()))
                }
            };
            target_raises
                || args
                    .iter()
                    .any(|a| expr_may_raise(a, cur_mod, raise_set, letrec_bound))
        }
        Expr::Call { module, name, args } => {
            if is_native_module(module) {
                let nr = native_fn(module, name, args.len()).is_none_or(|nf| nf.may_raise);
                return nr
                    || args
                        .iter()
                        .any(|a| expr_may_raise(a, cur_mod, raise_set, letrec_bound));
            }
            if module != "erlang" && is_bif(module, name, args.len()) {
                return true;
            }
            let callee = if module == "erlang" {
                erlang_may_raise(name, args)
            } else {
                raise_set.contains(&(
                    module.clone(),
                    FunName {
                        name: name.clone(),
                        arity: args.len(),
                    },
                ))
            };
            callee
                || args
                    .iter()
                    .any(|a| expr_may_raise(a, cur_mod, raise_set, letrec_bound))
        }
        Expr::CallDyn { .. } => true,
        Expr::PrimOp { name, .. } if is_raise(name) => true,
        Expr::PrimOp { name, args } if name == "recv_wait_timeout" => !valid_timeout(args),
        Expr::PrimOp { args, .. } => args
            .iter()
            .any(|a| expr_may_raise(a, cur_mod, raise_set, letrec_bound)),
        Expr::Case { arg, clauses } => {
            let refutable = clauses.last().is_none_or(|c| !clause_irrefutable(c));
            refutable
                || expr_may_raise(arg, cur_mod, raise_set, letrec_bound)
                || clauses.iter().any(|c| {
                    expr_may_raise(&c.guard, cur_mod, raise_set, letrec_bound)
                        || expr_may_raise(&c.body, cur_mod, raise_set, letrec_bound)
                })
        }
        Expr::Try { body, handler, .. } => {
            expr_may_raise(body, cur_mod, raise_set, letrec_bound)
                || expr_may_raise(handler, cur_mod, raise_set, letrec_bound)
        }
        Expr::Binary(segs) => !binary_all_const(segs),
        Expr::Map { pairs, update } => {
            update.is_some()
                || pairs.iter().any(|(k, _, v)| {
                    expr_may_raise(k, cur_mod, raise_set, letrec_bound)
                        || expr_may_raise(v, cur_mod, raise_set, letrec_bound)
                })
        }
    }
}

pub(crate) fn expr_may_gc(
    e: &Expr,
    cur_mod: &str,
    gc_set: &GcSet,
    letrec_bound: &mut HashSet<FunName>,
) -> bool {
    match e {
        Expr::Var(_) => false,
        Expr::Lit(Literal::Float(_)) => true,
        Expr::Lit(_) => false,
        Expr::Tuple(_)
        | Expr::Cons(..)
        | Expr::LetRec { .. }
        | Expr::Map { .. }
        | Expr::CallDyn { .. } => true,
        Expr::FunRef { module, fun } => module.is_none() && letrec_bound.contains(fun),
        Expr::Fun(fun) => has_captures(fun, letrec_bound),
        Expr::Binary(segs) => !binary_all_const(segs),
        Expr::Apply { target, args } => {
            let target_gc = match target {
                ApplyTarget::Var(_) => true,
                ApplyTarget::LocalFun(f) => {
                    letrec_bound.contains(f) || gc_set.contains(&(cur_mod.to_string(), f.clone()))
                }
            };
            target_gc
                || args
                    .iter()
                    .any(|a| expr_may_gc(a, cur_mod, gc_set, letrec_bound))
        }
        Expr::Call { module, name, args } => {
            if module == "erlang"
                && matches!(
                    (name.as_str(), args.len()),
                    ("error", 1) | ("error", 2) | ("error", 3) | ("exit", 1) | ("throw", 1)
                )
            {
                return args
                    .iter()
                    .any(|a| raise_arg_may_gc(a, cur_mod, gc_set, letrec_bound));
            }
            if is_native_module(module) {
                let ng = native_fn(module, name, args.len()).is_none_or(|nf| nf.may_gc);
                return ng
                    || args
                        .iter()
                        .any(|a| expr_may_gc(a, cur_mod, gc_set, letrec_bound));
            }
            if bif_may_gc(module, name, args.len()) {
                return true;
            }
            let callee_gc = module != "erlang"
                && gc_set.contains(&(
                    module.clone(),
                    FunName {
                        name: name.clone(),
                        arity: args.len(),
                    },
                ));
            callee_gc
                || args
                    .iter()
                    .any(|a| expr_may_gc(a, cur_mod, gc_set, letrec_bound))
        }
        Expr::PrimOp { name, args } if is_raise(name) => args
            .iter()
            .any(|a| raise_arg_may_gc(a, cur_mod, gc_set, letrec_bound)),
        Expr::PrimOp { name, .. } if name == "recv_wait_timeout" => true,
        Expr::PrimOp { args, .. } => args
            .iter()
            .any(|a| expr_may_gc(a, cur_mod, gc_set, letrec_bound)),
        Expr::Let { arg, body, .. } => {
            expr_may_gc(arg, cur_mod, gc_set, letrec_bound)
                || expr_may_gc(body, cur_mod, gc_set, letrec_bound)
        }
        Expr::Do(a, b) => {
            expr_may_gc(a, cur_mod, gc_set, letrec_bound)
                || expr_may_gc(b, cur_mod, gc_set, letrec_bound)
        }
        Expr::Try {
            arg, body, handler, ..
        } => {
            expr_may_gc(arg, cur_mod, gc_set, letrec_bound)
                || expr_may_gc(body, cur_mod, gc_set, letrec_bound)
                || expr_may_gc(handler, cur_mod, gc_set, letrec_bound)
        }
        Expr::Case { arg, clauses } => {
            expr_may_gc(arg, cur_mod, gc_set, letrec_bound)
                || clauses
                    .iter()
                    .any(|c| c.patterns.iter().any(pattern_may_gc))
                || clauses.iter().any(|c| {
                    expr_may_gc(&c.guard, cur_mod, gc_set, letrec_bound)
                        || expr_may_gc(&c.body, cur_mod, gc_set, letrec_bound)
                })
        }
        Expr::Values(items) => items
            .iter()
            .any(|i| expr_may_gc(i, cur_mod, gc_set, letrec_bound)),
    }
}

pub(crate) fn raise_arg_may_gc(
    e: &Expr,
    cur_mod: &str,
    gc_set: &GcSet,
    letrec_bound: &mut HashSet<FunName>,
) -> bool {
    match e {
        Expr::Var(_) | Expr::Lit(_) | Expr::FunRef { .. } | Expr::Fun(_) => false,
        Expr::Tuple(items) | Expr::Values(items) => items
            .iter()
            .any(|i| raise_arg_may_gc(i, cur_mod, gc_set, letrec_bound)),
        Expr::Cons(h, t) => {
            raise_arg_may_gc(h, cur_mod, gc_set, letrec_bound)
                || raise_arg_may_gc(t, cur_mod, gc_set, letrec_bound)
        }
        other => expr_may_gc(other, cur_mod, gc_set, letrec_bound),
    }
}

pub(crate) fn cond_may_raise(
    e: &Expr,
    cur_mod: &str,
    letrec_bound: &mut HashSet<FunName>,
    base: &mut bool,
    deps: &mut BTreeSet<(String, FunName)>,
) {
    match e {
        Expr::Var(_) | Expr::Lit(_) | Expr::FunRef { .. } | Expr::Fun(_) => {}
        Expr::Tuple(items) | Expr::Values(items) => items
            .iter()
            .for_each(|i| cond_may_raise(i, cur_mod, letrec_bound, base, deps)),
        Expr::Cons(h, t) => {
            cond_may_raise(h, cur_mod, letrec_bound, base, deps);
            cond_may_raise(t, cur_mod, letrec_bound, base, deps);
        }
        Expr::Let { arg, body, .. } => {
            cond_may_raise(arg, cur_mod, letrec_bound, base, deps);
            cond_may_raise(body, cur_mod, letrec_bound, base, deps);
        }
        Expr::Do(a, b) => {
            cond_may_raise(a, cur_mod, letrec_bound, base, deps);
            cond_may_raise(b, cur_mod, letrec_bound, base, deps);
        }
        Expr::LetRec { defs, body } => {
            let added: Vec<FunName> = defs
                .iter()
                .map(|(f, _)| f.clone())
                .filter(|f| letrec_bound.insert(f.clone()))
                .collect();
            cond_may_raise(body, cur_mod, letrec_bound, base, deps);
            for f in added {
                letrec_bound.remove(&f);
            }
        }
        Expr::Apply { target, args } => {
            match target {
                ApplyTarget::Var(_) => *base = true,
                ApplyTarget::LocalFun(f) => {
                    if letrec_bound.contains(f) {
                        *base = true;
                    } else {
                        deps.insert((cur_mod.to_string(), f.clone()));
                    }
                }
            }
            args.iter()
                .for_each(|a| cond_may_raise(a, cur_mod, letrec_bound, base, deps));
        }
        Expr::Call { module, name, args } => {
            if module != "erlang" && is_bif(module, name, args.len()) {
                *base = true;
                return;
            }
            if module == "erlang" {
                if erlang_may_raise(name, args) {
                    *base = true;
                }
            } else {
                deps.insert((
                    module.clone(),
                    FunName {
                        name: name.clone(),
                        arity: args.len(),
                    },
                ));
            }
            args.iter()
                .for_each(|a| cond_may_raise(a, cur_mod, letrec_bound, base, deps));
        }
        Expr::CallDyn { .. } => *base = true,
        Expr::PrimOp { name, .. } if is_raise(name) => *base = true,
        Expr::PrimOp { name, args } if name == "recv_wait_timeout" => {
            if !valid_timeout(args) {
                *base = true;
            }
        }
        Expr::PrimOp { args, .. } => args
            .iter()
            .for_each(|a| cond_may_raise(a, cur_mod, letrec_bound, base, deps)),
        Expr::Case { arg, clauses } => {
            if clauses.last().is_none_or(|c| !clause_irrefutable(c)) {
                *base = true;
            }
            cond_may_raise(arg, cur_mod, letrec_bound, base, deps);
            for c in clauses {
                cond_may_raise(&c.guard, cur_mod, letrec_bound, base, deps);
                cond_may_raise(&c.body, cur_mod, letrec_bound, base, deps);
            }
        }
        Expr::Try { body, handler, .. } => {
            cond_may_raise(body, cur_mod, letrec_bound, base, deps);
            cond_may_raise(handler, cur_mod, letrec_bound, base, deps);
        }
        Expr::Binary(segs) => {
            if !binary_all_const(segs) {
                *base = true;
            }
        }
        Expr::Map { pairs, update } => {
            if update.is_some() {
                *base = true;
            }
            for (k, _, v) in pairs {
                cond_may_raise(k, cur_mod, letrec_bound, base, deps);
                cond_may_raise(v, cur_mod, letrec_bound, base, deps);
            }
        }
    }
}

pub(crate) fn cond_may_gc(
    e: &Expr,
    cur_mod: &str,
    letrec_bound: &mut HashSet<FunName>,
    base: &mut bool,
    deps: &mut BTreeSet<(String, FunName)>,
) {
    match e {
        Expr::Var(_) => {}
        Expr::Lit(Literal::Float(_)) => *base = true,
        Expr::Lit(_) => {}
        Expr::Tuple(_)
        | Expr::Cons(..)
        | Expr::LetRec { .. }
        | Expr::Map { .. }
        | Expr::CallDyn { .. } => *base = true,
        Expr::FunRef { module, fun } => {
            if module.is_none() && letrec_bound.contains(fun) {
                *base = true;
            }
        }
        Expr::Fun(fun) => {
            if has_captures(fun, letrec_bound) {
                *base = true;
            }
        }
        Expr::Binary(segs) => {
            if !binary_all_const(segs) {
                *base = true;
            }
        }
        Expr::Apply { target, args } => {
            match target {
                ApplyTarget::Var(_) => *base = true,
                ApplyTarget::LocalFun(f) => {
                    if letrec_bound.contains(f) {
                        *base = true;
                    } else {
                        deps.insert((cur_mod.to_string(), f.clone()));
                    }
                }
            }
            args.iter()
                .for_each(|a| cond_may_gc(a, cur_mod, letrec_bound, base, deps));
        }
        Expr::Call { module, name, args } => {
            if module == "erlang"
                && matches!(
                    (name.as_str(), args.len()),
                    ("error", 1) | ("error", 2) | ("error", 3) | ("exit", 1) | ("throw", 1)
                )
            {
                args.iter()
                    .for_each(|a| cond_raise_arg_may_gc(a, cur_mod, letrec_bound, base, deps));
                return;
            }
            if bif_may_gc(module, name, args.len()) {
                *base = true;
                return;
            }
            if module != "erlang" {
                deps.insert((
                    module.clone(),
                    FunName {
                        name: name.clone(),
                        arity: args.len(),
                    },
                ));
            }
            args.iter()
                .for_each(|a| cond_may_gc(a, cur_mod, letrec_bound, base, deps));
        }
        Expr::PrimOp { name, args } if is_raise(name) => args
            .iter()
            .for_each(|a| cond_raise_arg_may_gc(a, cur_mod, letrec_bound, base, deps)),
        Expr::PrimOp { name, .. } if name == "recv_wait_timeout" => *base = true,
        Expr::PrimOp { args, .. } => args
            .iter()
            .for_each(|a| cond_may_gc(a, cur_mod, letrec_bound, base, deps)),
        Expr::Let { arg, body, .. } => {
            cond_may_gc(arg, cur_mod, letrec_bound, base, deps);
            cond_may_gc(body, cur_mod, letrec_bound, base, deps);
        }
        Expr::Do(a, b) => {
            cond_may_gc(a, cur_mod, letrec_bound, base, deps);
            cond_may_gc(b, cur_mod, letrec_bound, base, deps);
        }
        Expr::Try {
            arg, body, handler, ..
        } => {
            cond_may_gc(arg, cur_mod, letrec_bound, base, deps);
            cond_may_gc(body, cur_mod, letrec_bound, base, deps);
            cond_may_gc(handler, cur_mod, letrec_bound, base, deps);
        }
        Expr::Case { arg, clauses } => {
            cond_may_gc(arg, cur_mod, letrec_bound, base, deps);
            if clauses
                .iter()
                .any(|c| c.patterns.iter().any(pattern_may_gc))
            {
                *base = true;
            }
            for c in clauses {
                cond_may_gc(&c.guard, cur_mod, letrec_bound, base, deps);
                cond_may_gc(&c.body, cur_mod, letrec_bound, base, deps);
            }
        }
        Expr::Values(items) => items
            .iter()
            .for_each(|i| cond_may_gc(i, cur_mod, letrec_bound, base, deps)),
    }
}

pub(crate) fn cond_raise_arg_may_gc(
    e: &Expr,
    cur_mod: &str,
    letrec_bound: &mut HashSet<FunName>,
    base: &mut bool,
    deps: &mut BTreeSet<(String, FunName)>,
) {
    match e {
        Expr::Var(_) | Expr::Lit(_) | Expr::FunRef { .. } | Expr::Fun(_) => {}
        Expr::Tuple(items) | Expr::Values(items) => items
            .iter()
            .for_each(|i| cond_raise_arg_may_gc(i, cur_mod, letrec_bound, base, deps)),
        Expr::Cons(h, t) => {
            cond_raise_arg_may_gc(h, cur_mod, letrec_bound, base, deps);
            cond_raise_arg_may_gc(t, cur_mod, letrec_bound, base, deps);
        }
        other => cond_may_gc(other, cur_mod, letrec_bound, base, deps),
    }
}
