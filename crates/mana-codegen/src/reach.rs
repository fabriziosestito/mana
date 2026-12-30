use crate::*;

#[derive(Clone, Debug)]
pub struct NativeFn {
    /// The `#[no_mangle]` symbol in the native crate of the package.
    pub symbol: String,
    pub may_gc: bool,
    pub may_raise: bool,
}

#[derive(Clone, Debug, Default)]
pub struct NativeManifest {
    pub fns: HashMap<(String, String, usize), NativeFn>,
    pub modules: HashSet<String>,
}

pub(crate) static NATIVE_MODULES: std::sync::OnceLock<NativeManifest> = std::sync::OnceLock::new();

/// Install the native-module manifest for this build. Call it once, before
/// compile.
pub fn set_native_manifest(m: NativeManifest) {
    let _ = NATIVE_MODULES.set(m);
}

pub(crate) fn is_native_module(m: &str) -> bool {
    NATIVE_MODULES
        .get()
        .is_some_and(|nm| nm.modules.contains(m))
}

pub(crate) fn native_fn(module: &str, name: &str, arity: usize) -> Option<&'static NativeFn> {
    NATIVE_MODULES
        .get()?
        .fns
        .get(&(module.to_string(), name.to_string(), arity))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Local(FunName),
    Remote(String, FunName),
    RemoteAnyArity(String, String),
    /// A function of the module that only the run knows, with its arity if the call
    /// shows it.
    AnyFunction(String, Option<usize>),
    /// The compiled function behind a native one of the same name.
    Compiled(String, FunName),
    /// A function of the generated module, if the build has it.
    Applications(String),
    /// Its function with this prefix for every application.
    AnyApplication(String),
}

/// The module that `mix mana.compile` generates. `rows/0` and `files/0` return
/// data for the runtime, `'start App'/0` names what the start of the
/// application calls, and `'env App'/0` names what its environment holds.
const APPLICATIONS: &str = "Elixir.Mana.Applications";

/// The prefix of the function that a call with the name of an application needs.
fn application_use(module: &str, name: &str) -> Option<&'static str> {
    if starts_application(module, name) {
        Some("start ")
    } else if reads_environment(module, name) {
        Some("env ")
    } else {
        None
    }
}

pub(crate) struct Reach {
    pub funs: HashSet<(String, FunName)>,
    /// Modules, and functions as `Module:Function/Arity`.
    pub missing: HashSet<String>,
    /// Native functions that a dynamic call can name. They need an entry in the
    /// export table.
    pub dyn_natives: BTreeSet<(String, FunName)>,
    pub servers: Vec<&'static Server>,
}

/// `logger` keeps the logger in a program that does not use it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reachable_funs(
    units: &[ModuleUnit],
    entry_mod: &str,
    entry: &FunName,
    poisoned: &HashMap<String, String>,
    seed_exports: &[String],
    project_modules: &[String],
    missing_report: Option<&Path>,
    logger: bool,
) -> CgResult<Reach> {
    let all: Vec<&ModuleUnit> = units.iter().collect();
    let silent: Vec<&ModuleUnit> = all
        .iter()
        .copied()
        .filter(|u| u.summary.name != LOGGER)
        .collect();
    let walk = |units: &[&ModuleUnit], mode: LoggerMode| {
        reach(
            units,
            entry_mod,
            entry,
            poisoned,
            seed_exports,
            project_modules,
            missing_report,
            mode,
        )
    };
    if !logger {
        if let Some(reach) = walk(&silent, LoggerMode::Silent)? {
            return Ok(reach);
        }
    }
    let mode = if logger {
        LoggerMode::Forced
    } else {
        LoggerMode::Used
    };
    Ok(walk(&all, mode)?.expect("only a silent program can turn out to log"))
}

#[derive(Clone, Copy, PartialEq)]
enum LoggerMode {
    /// The program has no logger. The walk ends without a result at the first
    /// function of the project or of a dependency that uses it.
    Silent,
    Used,
    /// The program starts the logger also if nothing calls it.
    Forced,
}

#[allow(clippy::too_many_arguments)]
fn reach(
    units: &[&ModuleUnit],
    entry_mod: &str,
    entry: &FunName,
    poisoned: &HashMap<String, String>,
    seed_exports: &[String],
    project_modules: &[String],
    missing_report: Option<&Path>,
    logger: LoggerMode,
) -> CgResult<Option<Reach>> {
    let silent = logger == LoggerMode::Silent;
    let defs: HashMap<(&str, &FunName), &summary::FunSummary> = units
        .iter()
        .flat_map(|u| {
            u.summary
                .funs
                .iter()
                .map(move |f| ((u.summary.name.as_str(), &f.name), f))
        })
        .collect();
    let have_module: HashSet<&str> = units.iter().map(|u| u.summary.name.as_str()).collect();

    if !defs.contains_key(&(entry_mod, entry)) {
        if !have_module.contains(entry_mod) {
            return Err(format!(
                "entry module '{}' is not among the compiled modules ({})",
                entry_mod,
                have_module.iter().copied().collect::<Vec<_>>().join(", ")
            ));
        }
        let known: Vec<String> = units
            .iter()
            .find(|u| u.summary.name == entry_mod)
            .map(|u| {
                u.summary
                    .funs
                    .iter()
                    .map(|f| format!("{}/{}", f.name.name, f.name.arity))
                    .collect()
            })
            .unwrap_or_default();
        return Err(format!(
            "entry function {}/{} is not defined in module '{}' (defined: {})",
            entry.name,
            entry.arity,
            entry_mod,
            known.join(", ")
        ));
    }

    let mut seen: HashSet<(String, FunName)> = HashSet::new();
    let mut work = vec![(entry_mod.to_string(), entry.clone())];
    let module_names: HashSet<&str> = units.iter().map(|u| u.summary.name.as_str()).collect();
    let mod_by_name: HashMap<&str, &ModuleSummary> = units
        .iter()
        .map(|u| (u.summary.name.as_str(), &u.summary))
        .collect();
    let seed_set: HashSet<&str> = seed_exports.iter().map(|s| s.as_str()).collect();
    let project_set: HashSet<&str> = project_modules.iter().map(|s| s.as_str()).collect();
    let names_module =
        |a: &str| a.starts_with("Elixir.") || (project_set.contains(a) && !is_native_module(a));
    // The atoms of the project modules that make a call with an unknown name. Such an
    // atom can also name a module of OTP.
    let mut project_dyn: BTreeSet<String> = BTreeSet::new();
    let all_applications = |prefix: &str| -> Vec<(String, FunName)> {
        let generated = mod_by_name.get(APPLICATIONS).into_iter();
        generated
            .flat_map(|m| &m.exports)
            .filter(|f| f.name.starts_with(prefix))
            .map(|f| (APPLICATIONS.to_string(), f.clone()))
            .collect()
    };
    // Behaviour callback dispatch needs a finer rule.
    // TODO(behaviour-seeding): write that rule.
    let mut mentioned: BTreeSet<String> = BTreeSet::new();
    let mut missing_dyn: BTreeSet<String> = BTreeSet::new();
    let mut missing_funs: std::collections::BTreeMap<String, (String, FunName)> =
        std::collections::BTreeMap::new();
    let mut missing_modules: std::collections::BTreeMap<String, (String, FunName)> =
        Default::default();
    let mut mentioned_dyn: BTreeSet<String> = BTreeSet::new();
    let mut dyn_pairs: HashSet<(String, usize)> = HashSet::new();
    let mut dyn_any_names: HashSet<String> = HashSet::new();
    let mut tuple_heads: HashSet<String> = HashSet::new();
    let mut dyn_modules: HashSet<String> = HashSet::new();
    let mut module_atoms: HashMap<String, BTreeSet<String>> = HashMap::new();
    // The compiled body of a native function is not what a dynamic call runs.
    let mut seeded: HashSet<(String, FunName)> = units
        .iter()
        .flat_map(|u| {
            u.summary
                .exports
                .iter()
                .map(move |ex| (&u.summary.name, ex))
        })
        .filter(|(m, ex)| is_bif(m, &ex.name, ex.arity))
        .map(|(m, ex)| (m.clone(), ex.clone()))
        .collect();
    let mut atoms_seen: HashSet<&str> = HashSet::new();
    let mut project_atoms: BTreeSet<&str> = BTreeSet::new();
    let mut any_fun_dyn = false;
    let mut dyn_called: HashSet<(String, String)> = HashSet::new();
    let mut dyn_natives: BTreeSet<(String, FunName)> = BTreeSet::new();
    let mut servers: Vec<&'static Server> = Vec::new();
    let mut new_mentioned: Vec<String> = Vec::new();
    let mut new_dyn: Vec<String> = Vec::new();
    let mut new_pairs: Vec<(String, usize)> = Vec::new();
    let mut new_any_names: Vec<String> = Vec::new();
    let mut edges: Vec<(Edge, String, FunName)> = Vec::new();
    loop {
        'fun: {
            let Some((module, fname)) = work.pop() else {
                break 'fun;
            };
            if !seen.insert((module.clone(), fname.clone())) {
                break 'fun;
            }
            if seed_set.contains(module.as_str()) && mentioned.insert(module.clone()) {
                new_mentioned.push(module.clone());
            }
            if replacement(&module, &fname.name, fname.arity).is_some() {
                let callees = dynamic_edges(&module, &fname).into_iter();
                edges.extend(callees.map(|e| (e, module.clone(), fname.clone())));
                break 'fun;
            }
            let fun = defs[&(module.as_str(), &fname)];
            any_fun_dyn |= fun.fun_dyn;
            let in_project = project_set.contains(module.as_str());
            // Nothing starts the modules of the logger itself.
            let otp = !in_project && !is_logger(&module);
            if silent && otp && fun.edges.iter().any(needs_logger) {
                note_logger(&module, &fname);
                return Ok(None);
            }
            if silent && in_project {
                // The default `handle_info/2` of `use GenServer` logs this label.
                let default = |a: &String| a == "no_handle_info";
                let names_it = fun.atoms.iter().any(|a| is_logger(a));
                if (names_it || fun.edges.iter().any(uses_logger)) && !fun.atoms.iter().any(default)
                {
                    note_logger(&module, &fname);
                    return Ok(None);
                }
            }
            for a in &fun.atoms {
                atoms_seen.insert(a);
                if in_project {
                    project_atoms.insert(a);
                }
                if module_names.contains(a.as_str()) {
                    if mentioned.insert(a.clone()) {
                        new_mentioned.push(a.clone());
                    }
                } else if names_module(a) {
                    missing_dyn.insert(a.clone());
                }
                if in_project || module_names.contains(a.as_str()) {
                    module_atoms
                        .entry(module.clone())
                        .or_default()
                        .insert(a.clone());
                }
            }
            for (pm, pf) in &fun.arg_pairs {
                if let Some(prefix) = application_use(pm, pf) {
                    let edge = Edge::AnyApplication(prefix.into());
                    edges.push((edge, module.clone(), fname.clone()));
                }
                if is_bif_module(pm) || is_native_module(pm) {
                    dyn_called.insert((pm.clone(), pf.clone()));
                }
                if let Some(target) = mod_by_name.get(pm.as_str()) {
                    for df in &target.funs {
                        if df.name.name == *pf && seeded.insert((pm.clone(), df.name.clone())) {
                            work.push((pm.clone(), df.name.clone()));
                        }
                    }
                }
            }
            for h in &fun.tuple_heads {
                tuple_heads.insert(h.clone());
            }
            for p in fun
                .dyn_pairs
                .iter()
                .chain(&dynamic_callbacks(&module, &fname))
            {
                if dyn_pairs.insert(p.clone()) {
                    new_pairs.push(p.clone());
                }
            }
            for n in &fun.dyn_any_names {
                if dyn_any_names.insert(n.clone()) {
                    new_any_names.push(n.clone());
                }
            }
            if fun.fun_dyn {
                dyn_modules.insert(module.clone());
            }
            if dyn_modules.contains(&module) {
                if let Some(atoms) = module_atoms.get(&module) {
                    for a in atoms {
                        let of_project =
                            in_project && !is_native_module(a) && project_dyn.insert(a.clone());
                        if mentioned_dyn.insert(a.clone()) || of_project {
                            new_dyn.push(a.clone());
                        }
                    }
                }
            }
            while !(new_mentioned.is_empty()
                && new_dyn.is_empty()
                && new_pairs.is_empty()
                && new_any_names.is_empty())
            {
                for a in std::mem::take(&mut new_mentioned) {
                    let full = (mentioned_dyn.contains(&a) && names_module(&a))
                        || project_dyn.contains(&a)
                        || seed_set.contains(a.as_str());
                    let m = mod_by_name[a.as_str()];
                    for ex in &m.exports {
                        if ex.name == "module_info" {
                            continue;
                        }
                        if !(full
                            || dyn_pairs.contains(&(ex.name.clone(), ex.arity))
                            || dyn_any_names.contains(&ex.name))
                        {
                            continue;
                        }
                        if defs.contains_key(&(m.name.as_str(), ex))
                            && seeded.insert((m.name.clone(), ex.clone()))
                        {
                            work.push((m.name.clone(), ex.clone()));
                        }
                    }
                }
                for a in std::mem::take(&mut new_dyn) {
                    let named = names_module(&a) || project_dyn.contains(&a);
                    if !(named && mentioned.contains(&a)) {
                        continue;
                    }
                    let m = mod_by_name[a.as_str()];
                    for ex in &m.exports {
                        if ex.name == "module_info" {
                            continue;
                        }
                        if defs.contains_key(&(m.name.as_str(), ex))
                            && seeded.insert((m.name.clone(), ex.clone()))
                        {
                            work.push((m.name.clone(), ex.clone()));
                        }
                    }
                }
                for (pf, pa) in std::mem::take(&mut new_pairs) {
                    if pf == "module_info" {
                        continue;
                    }
                    let exn = FunName {
                        name: pf,
                        arity: pa,
                    };
                    for a in &mentioned {
                        let m = mod_by_name[a.as_str()];
                        if m.exports.contains(&exn)
                            && defs.contains_key(&(m.name.as_str(), &exn))
                            && seeded.insert((m.name.clone(), exn.clone()))
                        {
                            work.push((m.name.clone(), exn.clone()));
                        }
                    }
                }
                for pf in std::mem::take(&mut new_any_names) {
                    if pf == "module_info" {
                        continue;
                    }
                    for a in &mentioned {
                        let m = mod_by_name[a.as_str()];
                        for ex in &m.exports {
                            if ex.name == pf
                                && defs.contains_key(&(m.name.as_str(), ex))
                                && seeded.insert((m.name.clone(), ex.clone()))
                            {
                                work.push((m.name.clone(), ex.clone()));
                            }
                        }
                    }
                }
            }
            edges.extend(
                fun.edges
                    .iter()
                    .cloned()
                    .chain(dynamic_edges(&module, &fname))
                    .map(|e| (e, module.clone(), fname.clone())),
            );
        }
        for (edge, module, fname) in edges.drain(..) {
            let (tmod, tfun) = match edge {
                Edge::Local(f) => (module.clone(), f),
                Edge::Remote(m, _) | Edge::RemoteAnyArity(m, _) if silent && m == LOGGER => {
                    continue
                }
                Edge::Remote(m, f) if is_bif(&m, &f.name, f.arity) || is_native_module(&m) => {
                    continue
                }
                Edge::Remote(m, f) | Edge::Compiled(m, f) => (m, f),
                Edge::Applications(name) => {
                    let fun = FunName { name, arity: 0 };
                    if defs.contains_key(&(APPLICATIONS, &fun)) {
                        work.push((APPLICATIONS.to_string(), fun));
                    }
                    continue;
                }
                Edge::AnyApplication(prefix) => {
                    // They pass the argument of their caller on. The rest of OTP
                    // and Elixir reads the environment of its own applications.
                    let passes_on = matches!(
                        module.as_str(),
                        "application" | "application_controller" | "Elixir.Application"
                    );
                    if !passes_on && (prefix != "env " || project_set.contains(module.as_str())) {
                        work.extend(all_applications(&prefix));
                    }
                    continue;
                }
                Edge::AnyFunction(m, arity) => {
                    if is_native_module(&m) || silent && m == LOGGER {
                        continue;
                    }
                    if let Some(target) = mod_by_name.get(m.as_str()) {
                        let exports = target.exports.iter().filter(|ex| {
                            ex.name != "module_info"
                                && arity.is_none_or(|arity| arity == ex.arity)
                                && !is_bif(&m, &ex.name, ex.arity)
                                && defs.contains_key(&(m.as_str(), *ex))
                        });
                        work.extend(exports.map(|ex| (m.clone(), ex.clone())));
                    } else if !is_bif_module(&m) || is_partial_module(&m) {
                        missing_dyn.insert(m);
                    }
                    continue;
                }
                Edge::RemoteAnyArity(m, fa) => {
                    if let Some(prefix) = application_use(&m, &fa) {
                        work.extend(all_applications(prefix));
                    }
                    if is_bif_module(&m) || is_native_module(&m) {
                        dyn_called.insert((m.clone(), fa.clone()));
                    }
                    if let Some(target) = mod_by_name.get(m.as_str()) {
                        for df in &target.funs {
                            if df.name.name == fa && !is_bif(&m, &fa, df.name.arity) {
                                work.push((m.clone(), df.name.clone()));
                            }
                        }
                    } else if !(is_bif_module(&m) || is_native_module(&m)) || is_partial_module(&m)
                    {
                        missing_dyn.insert(m);
                    }
                    continue;
                }
            };
            if defs.contains_key(&(tmod.as_str(), &tfun)) {
                work.push((tmod, tfun));
            } else if have_module.contains(tmod.as_str()) {
                missing_funs
                    .entry(format!("{}:{}/{}", tmod, tfun.name, tfun.arity))
                    .or_insert_with(|| (module.clone(), fname.clone()));
            } else if let Some(parse_err) = poisoned.get(&tmod) {
                return Err(format!(
                    "module '{}' (required by {}:{}/{}) failed to parse: {}",
                    tmod, module, fname.name, fname.arity, parse_err
                ));
            } else {
                missing_modules
                    .entry(tmod)
                    .or_insert_with(|| (module.clone(), fname.clone()));
            }
        }
        if !work.is_empty() {
            continue;
        }
        let dynamic = |m: &str, name: &str, arity: usize| {
            let named = dyn_pairs.contains(&(name.to_string(), arity))
                || dyn_any_names.contains(name)
                || (any_fun_dyn && atoms_seen.contains(name));
            (named && atoms_seen.contains(m))
                || dyn_called.contains(&(m.to_string(), name.to_string()))
        };
        for (m, f) in native_funs().filter(|(m, f)| dynamic(m, &f.name, f.arity)) {
            if dyn_natives.insert((m.clone(), f.clone())) {
                edges.extend(
                    native_edges(&m, &f)
                        .into_iter()
                        .map(|e| (e, m.clone(), f.clone())),
                );
            }
        }
        for m in PARTIAL_MODULES {
            let Some(target) = mod_by_name.get(m) else {
                if atoms_seen.contains(m) && (any_fun_dyn || !dyn_pairs.is_empty()) {
                    missing_dyn.insert(m.to_string());
                }
                continue;
            };
            for ex in &target.exports {
                if ex.name != "module_info"
                    && dynamic(m, &ex.name, ex.arity)
                    && seeded.insert((m.to_string(), ex.clone()))
                {
                    work.push((m.to_string(), ex.clone()));
                }
            }
        }
        for server in SERVERS {
            if servers.iter().any(|s| s.name == server.name) || silent && server.name == LOGGER {
                continue;
            }
            let fun = |(module, name, arity): (&str, &str, usize)| {
                let name = name.to_string();
                (module.to_string(), FunName { name, arity })
            };
            let reached = server.clients.iter().copied().map(fun);
            let own = |(m, f): &(String, FunName)| {
                m == server.module && defs.contains_key(&(m.as_str(), f))
            };
            let forced = logger == LoggerMode::Forced && server.name == LOGGER;
            let Some((client, call)) = reached
                .into_iter()
                .find(|key| forced || seen.contains(key) || own(key))
            else {
                continue;
            };
            servers.push(server);
            let module = server.module;
            let callbacks = server.behaviour.callbacks().iter();
            let callbacks = callbacks.map(|&(name, arity)| (module, name, arity));
            for target in server.behaviour.start().iter().copied().chain(callbacks) {
                let (module, target) = fun(target);
                let edge = Edge::Remote(module, target);
                edges.push((edge, client.clone(), call.clone()));
            }
            for &(name, arity) in server.behaviour.optional_callbacks() {
                let (_, callback) = fun((module, name, arity));
                if defs.contains_key(&(module, &callback)) {
                    work.push((module.to_string(), callback));
                }
            }
        }
        if work.is_empty() && edges.is_empty() {
            break;
        }
    }
    servers.sort_by_key(|server| SERVERS.iter().position(|s| s.name == server.name));
    for h in &tuple_heads {
        if !module_names.contains(h.as_str()) {
            missing_dyn.insert(h.clone());
        }
    }
    match missing_report {
        Some(path) => {
            let mut report = String::new();
            for (m, (rm, rf)) in &missing_modules {
                report += &format!("called\t{}\t{}:{}/{}\n", m, rm, rf.name, rf.arity);
            }
            for m in &missing_dyn {
                report += &format!("dynamic\t{}\n", m);
            }
            for a in &project_atoms {
                if !module_names.contains(a) && !a.contains(['\t', '\n']) {
                    report += &format!("atom\t{}\n", a);
                }
            }
            for a in &project_dyn {
                if !module_names.contains(a.as_str()) && !a.contains(['\t', '\n']) {
                    report += &format!("module\t{}\n", a);
                }
            }
            let calls: BTreeSet<&(String, usize)> = dyn_pairs.iter().collect();
            for (name, arity) in calls {
                report += &format!("call\t{}\t{}\n", name, arity);
            }
            std::fs::write(path, report)
                .map_err(|e| format!("writing {}: {}", path.display(), e))?;
        }
        None => {
            for (m, (rm, rf)) in &missing_modules {
                eprintln!(
                    "manac: module '{}' (required by {}:{}/{}) is not among the compiled modules",
                    m, rm, rf.name, rf.arity
                );
            }
            for m in &missing_dyn {
                eprintln!(
                    "manac: note: dynamic module candidate '{}' is not compiled",
                    m
                );
            }
        }
    }
    for (f, (rm, rf)) in &missing_funs {
        eprintln!(
            "manac: warning: function {} (required by {}:{}/{}) is not defined",
            f, rm, rf.name, rf.arity
        );
    }
    let missing_set: HashSet<String> = missing_modules
        .keys()
        .chain(missing_funs.keys())
        .cloned()
        .chain(silent.then(|| LOGGER.to_string()))
        .collect();
    if std::env::var("MANA_DEBUG_SEED").is_ok() {
        eprintln!(
            "manac: seed debug: mentioned={} pairs={} seeded={} to_string1={} chars_int_seeded={}",
            mentioned.len(),
            dyn_pairs.len(),
            seeded.len(),
            dyn_pairs.contains(&("to_string".to_string(), 1)),
            seeded
                .iter()
                .any(|(m, _)| m == "Elixir.String.Chars.Integer"),
        );
    }
    Ok(Some(Reach {
        funs: seen,
        missing: missing_set,
        dyn_natives,
        servers,
    }))
}

fn note_logger(module: &str, fun: &FunName) {
    if std::env::var_os("MANA_DEBUG_LOOP").is_some() {
        let FunName { name, arity } = fun;
        eprintln!("manac: note: {module}:{name}/{arity} uses the logger");
    }
}

/// Whether the call has no answer in a program without the logger. Only a handler
/// formats a report.
fn needs_logger(edge: &Edge) -> bool {
    match edge {
        Edge::Remote(m, f) => {
            let format = matches!(f.name.as_str(), "format_otp_report" | "format_report");
            m == LOGGER && !format && silent_log(&f.name, f.arity).is_none()
        }
        Edge::RemoteAnyArity(m, _) => m == LOGGER,
        _ => false,
    }
}

fn uses_logger(edge: &Edge) -> bool {
    matches!(edge, Edge::Remote(m, _) | Edge::RemoteAnyArity(m, _) if is_logger(m))
}

pub(crate) fn collect_atom_arg_pairs(e: &Expr, out: &mut Vec<(String, String)>) {
    fn scan_args(args: &[Expr], out: &mut Vec<(String, String)>) {
        for w in args.windows(2) {
            if let (Expr::Lit(Literal::Atom(m)), Expr::Lit(Literal::Atom(fa))) = (&w[0], &w[1]) {
                out.push((m.clone(), fa.clone()));
            }
        }
    }
    match e {
        Expr::Lit(_) | Expr::Var(_) | Expr::FunRef { .. } => {}
        Expr::Tuple(items) | Expr::Values(items) => {
            items.iter().for_each(|i| collect_atom_arg_pairs(i, out))
        }
        Expr::Cons(h, t) => {
            collect_atom_arg_pairs(h, out);
            collect_atom_arg_pairs(t, out);
        }
        Expr::Fun(f) => collect_atom_arg_pairs(&f.body, out),
        Expr::Let { arg, body, .. } => {
            collect_atom_arg_pairs(arg, out);
            collect_atom_arg_pairs(body, out);
        }
        Expr::LetRec { defs, body } => {
            defs.iter()
                .for_each(|(_, f)| collect_atom_arg_pairs(&f.body, out));
            collect_atom_arg_pairs(body, out);
        }
        Expr::Apply { args, .. } | Expr::PrimOp { args, .. } => {
            scan_args(args, out);
            args.iter().for_each(|a| collect_atom_arg_pairs(a, out));
        }
        Expr::Call { args, .. } => {
            scan_args(args, out);
            args.iter().for_each(|a| collect_atom_arg_pairs(a, out));
        }
        Expr::CallDyn { module, name, args } => {
            scan_args(args, out);
            collect_atom_arg_pairs(module, out);
            collect_atom_arg_pairs(name, out);
            args.iter().for_each(|a| collect_atom_arg_pairs(a, out));
        }
        Expr::Case { arg, clauses } => {
            collect_atom_arg_pairs(arg, out);
            for c in clauses {
                collect_atom_arg_pairs(&c.guard, out);
                collect_atom_arg_pairs(&c.body, out);
            }
        }
        Expr::Try {
            arg, body, handler, ..
        } => {
            collect_atom_arg_pairs(arg, out);
            collect_atom_arg_pairs(body, out);
            collect_atom_arg_pairs(handler, out);
        }
        Expr::Do(a, b) => {
            collect_atom_arg_pairs(a, out);
            collect_atom_arg_pairs(b, out);
        }
        Expr::Binary(segs) => segs
            .iter()
            .for_each(|s| collect_atom_arg_pairs(&s.value, out)),
        Expr::Map { pairs, update } => {
            for (k, _, v) in pairs {
                collect_atom_arg_pairs(k, out);
                collect_atom_arg_pairs(v, out);
            }
            if let Some(u) = update {
                collect_atom_arg_pairs(u, out);
            }
        }
    }
}

pub(crate) fn collect_dyn_names(
    e: &Expr,
    pairs: &mut HashSet<(String, usize)>,
    dyn_any: &mut bool,
    heads: &mut HashSet<String>,
    any_names: &mut HashSet<String>,
) {
    match e {
        Expr::CallDyn {
            module: _,
            name,
            args,
        } => {
            match name.as_ref() {
                Expr::Lit(Literal::Atom(a)) => {
                    pairs.insert((a.clone(), args.len()));
                }
                _ => *dyn_any = true,
            }
            args.iter()
                .for_each(|a| collect_dyn_names(a, pairs, dyn_any, heads, any_names));
        }
        Expr::Call { module, name, args } => {
            if module == "erlang" && name == "apply" && args.len() == 3 {
                *dyn_any = true;
            }
            // make_fun(Mod, F, A) with a literal F and A is a callback-cache
            // shape (gen_server).
            if module == "erlang" && name == "make_fun" && args.len() == 3 {
                if let (Expr::Lit(Literal::Atom(fa)), Expr::Lit(Literal::Int(n))) =
                    (&args[1], &args[2])
                {
                    if *n >= 0 {
                        pairs.insert((fa.clone(), *n as usize));
                    }
                }
            }
            args.iter()
                .for_each(|a| collect_dyn_names(a, pairs, dyn_any, heads, any_names));
        }
        Expr::Lit(_) | Expr::Var(_) | Expr::FunRef { .. } => {}
        Expr::Tuple(items) | Expr::Values(items) => {
            // The args list is often extended at apply time. For example, the
            // banner {M, F, []} of Plug.Debugger is called with arity 5.
            if items.len() == 3 {
                if let (m, Expr::Lit(Literal::Atom(fa)), Some(_)) =
                    (&items[0], &items[1], static_list_len(&items[2]))
                {
                    match m {
                        Expr::Lit(Literal::Atom(m)) => {
                            any_names.insert(fa.clone());
                            heads.insert(m.clone());
                        }
                        Expr::Var(_) => {
                            any_names.insert(fa.clone());
                        }
                        _ => {}
                    }
                }
            }
            // {Module, Opts} child specs: Supervisor calls
            // Module.child_spec(Opts) dynamically.
            if items.len() == 2 {
                if let (Expr::Lit(Literal::Atom(m)), Expr::Lit(Literal::Nil))
                | (Expr::Lit(Literal::Atom(m)), Expr::Cons(..)) = (&items[0], &items[1])
                {
                    heads.insert(m.clone());
                    pairs.insert(("child_spec".to_string(), 1));
                }
            }
            items
                .iter()
                .for_each(|i| collect_dyn_names(i, pairs, dyn_any, heads, any_names))
        }
        Expr::Cons(h, t) => {
            collect_dyn_names(h, pairs, dyn_any, heads, any_names);
            collect_dyn_names(t, pairs, dyn_any, heads, any_names);
        }
        Expr::Fun(f) => collect_dyn_names(&f.body, pairs, dyn_any, heads, any_names),
        Expr::Let { arg, body, .. } => {
            collect_dyn_names(arg, pairs, dyn_any, heads, any_names);
            collect_dyn_names(body, pairs, dyn_any, heads, any_names);
        }
        Expr::LetRec { defs, body } => {
            defs.iter()
                .for_each(|(_, f)| collect_dyn_names(&f.body, pairs, dyn_any, heads, any_names));
            collect_dyn_names(body, pairs, dyn_any, heads, any_names);
        }
        Expr::Apply { args, .. } | Expr::PrimOp { args, .. } => args
            .iter()
            .for_each(|a| collect_dyn_names(a, pairs, dyn_any, heads, any_names)),
        Expr::Case { arg, clauses } => {
            collect_dyn_names(arg, pairs, dyn_any, heads, any_names);
            for c in clauses {
                collect_dyn_names(&c.guard, pairs, dyn_any, heads, any_names);
                collect_dyn_names(&c.body, pairs, dyn_any, heads, any_names);
            }
        }
        Expr::Try {
            arg, body, handler, ..
        } => {
            collect_dyn_names(arg, pairs, dyn_any, heads, any_names);
            collect_dyn_names(body, pairs, dyn_any, heads, any_names);
            collect_dyn_names(handler, pairs, dyn_any, heads, any_names);
        }
        Expr::Do(a, b) => {
            collect_dyn_names(a, pairs, dyn_any, heads, any_names);
            collect_dyn_names(b, pairs, dyn_any, heads, any_names);
        }
        Expr::Binary(segs) => segs
            .iter()
            .for_each(|s| collect_dyn_names(&s.value, pairs, dyn_any, heads, any_names)),
        Expr::Map { pairs: mp, update } => {
            for (k, _, v) in mp {
                collect_dyn_names(k, pairs, dyn_any, heads, any_names);
                collect_dyn_names(v, pairs, dyn_any, heads, any_names);
            }
            if let Some(u) = update {
                collect_dyn_names(u, pairs, dyn_any, heads, any_names);
            }
        }
    }
}

pub(crate) fn collect_atoms(e: &Expr, out: &mut BTreeSet<String>) {
    fn pat_atoms(p: &Pattern, out: &mut BTreeSet<String>) {
        match p {
            Pattern::Lit(Literal::Atom(a)) => {
                out.insert(a.clone());
            }
            Pattern::Lit(_) | Pattern::Var(_) => {}
            Pattern::Alias(_, inner) => pat_atoms(inner, out),
            Pattern::Tuple(ps) => ps.iter().for_each(|p| pat_atoms(p, out)),
            Pattern::Cons(h, t) => {
                pat_atoms(h, out);
                pat_atoms(t, out);
            }
            Pattern::Binary(segs) => segs.iter().for_each(|s| pat_atoms(&s.value, out)),
            Pattern::Map(pairs) => pairs.iter().for_each(|(k, v)| {
                collect_atoms(k, out);
                pat_atoms(v, out);
            }),
        }
    }
    match e {
        Expr::Lit(Literal::Atom(a)) => {
            out.insert(a.clone());
        }
        Expr::Lit(_) | Expr::Var(_) | Expr::FunRef { .. } => {}
        Expr::Tuple(items) | Expr::Values(items) => {
            items.iter().for_each(|i| collect_atoms(i, out))
        }
        Expr::Cons(h, t) => {
            collect_atoms(h, out);
            collect_atoms(t, out);
        }
        Expr::Fun(f) => collect_atoms(&f.body, out),
        Expr::Let { arg, body, .. } => {
            collect_atoms(arg, out);
            collect_atoms(body, out);
        }
        Expr::LetRec { defs, body } => {
            defs.iter().for_each(|(_, f)| collect_atoms(&f.body, out));
            collect_atoms(body, out);
        }
        Expr::Apply { args, .. } => args.iter().for_each(|a| collect_atoms(a, out)),
        Expr::Call { args, .. } | Expr::PrimOp { args, .. } => {
            args.iter().for_each(|a| collect_atoms(a, out))
        }
        Expr::CallDyn { module, name, args } => {
            collect_atoms(module, out);
            collect_atoms(name, out);
            args.iter().for_each(|a| collect_atoms(a, out));
        }
        Expr::Case { arg, clauses } => {
            collect_atoms(arg, out);
            for c in clauses {
                c.patterns.iter().for_each(|p| pat_atoms(p, out));
                collect_atoms(&c.guard, out);
                collect_atoms(&c.body, out);
            }
        }
        Expr::Try {
            arg, body, handler, ..
        } => {
            collect_atoms(arg, out);
            collect_atoms(body, out);
            collect_atoms(handler, out);
        }
        Expr::Do(a, b) => {
            collect_atoms(a, out);
            collect_atoms(b, out);
        }
        Expr::Binary(segs) => segs.iter().for_each(|s| collect_atoms(&s.value, out)),
        Expr::Map { pairs, update } => {
            for (k, _, v) in pairs {
                collect_atoms(k, out);
                collect_atoms(v, out);
            }
            if let Some(u) = update {
                collect_atoms(u, out);
            }
        }
    }
}

pub(crate) fn static_list_len(e: &Expr) -> Option<usize> {
    match e {
        Expr::Lit(Literal::Nil) => Some(0),
        Expr::Cons(_, t) => static_list_len(t).map(|n| n + 1),
        _ => None,
    }
}

/// The edges for the first argument of a function that takes applications.
fn named_applications(prefix: &str, names: &Expr) -> Vec<Edge> {
    match names {
        Expr::Lit(Literal::Atom(name)) => vec![Edge::Applications(format!("{prefix}{name}"))],
        Expr::Lit(Literal::Nil) => Vec::new(),
        Expr::Cons(name, rest) => {
            let mut edges = named_applications(prefix, name);
            edges.extend(named_applications(prefix, rest));
            edges
        }
        _ => vec![Edge::AnyApplication(prefix.into())],
    }
}

pub(crate) fn collect_edges(e: &Expr, out: &mut Vec<Edge>, letrec_bound: &mut HashSet<FunName>) {
    match e {
        Expr::Var(_) | Expr::Lit(_) => {}
        Expr::FunRef { module, fun } => match module {
            Some(m) => {
                out.push(Edge::Remote(m.clone(), fun.clone()));
                out.extend(native_edges(m, fun));
                if let Some(prefix) = application_use(m, &fun.name) {
                    out.push(Edge::AnyApplication(prefix.into()));
                }
            }
            None => {
                if !letrec_bound.contains(fun) {
                    out.push(Edge::Local(fun.clone()));
                }
            }
        },
        Expr::Tuple(items) | Expr::Values(items) => items
            .iter()
            .for_each(|i| collect_edges(i, out, letrec_bound)),
        Expr::Cons(h, t) => {
            collect_edges(h, out, letrec_bound);
            collect_edges(t, out, letrec_bound);
        }
        Expr::Fun(f) => collect_edges(&f.body, out, letrec_bound),
        Expr::Let { arg, body, .. } => {
            collect_edges(arg, out, letrec_bound);
            collect_edges(body, out, letrec_bound);
        }
        Expr::LetRec { defs, body } => {
            let added: Vec<FunName> = defs
                .iter()
                .map(|(f, _)| f.clone())
                .filter(|f| letrec_bound.insert(f.clone()))
                .collect();
            defs.iter()
                .for_each(|(_, f)| collect_edges(&f.body, out, letrec_bound));
            collect_edges(body, out, letrec_bound);
            for f in added {
                letrec_bound.remove(&f);
            }
        }
        Expr::Apply { target, args } => {
            if let ApplyTarget::LocalFun(f) = target {
                if !letrec_bound.contains(f) {
                    out.push(Edge::Local(f.clone()));
                }
            }
            args.iter()
                .for_each(|a| collect_edges(a, out, letrec_bound));
        }
        Expr::Call { module, name, args } => {
            let fun = FunName {
                name: name.clone(),
                arity: args.len(),
            };
            let standard = args.first().is_some_and(is_standard_device);
            out.extend(
                native_edges(module, &fun)
                    .into_iter()
                    .filter(|e| !(standard && matches!(e, Edge::Compiled(..)))),
            );
            out.push(Edge::Remote(module.clone(), fun));
            // Each element is a call of the function with its name in the callback module.
            if module == "xmerl" && name.starts_with("export") {
                let mut atoms = BTreeSet::new();
                args.iter().for_each(|a| collect_atoms(a, &mut atoms));
                atoms.retain(|a| a.starts_with("xmerl_"));
                out.extend(atoms.into_iter().map(|a| Edge::AnyFunction(a, None)));
            }
            if let Some(prefix) = application_use(module, name) {
                // `application:get_env(Key)` reads that of the calling process.
                let own =
                    (module.as_str(), name.as_str(), args.len()) == ("application", "get_env", 1);
                match args.first() {
                    Some(names) if !own => out.extend(named_applications(prefix, names)),
                    _ => out.push(Edge::AnyApplication(prefix.into())),
                }
            }
            let mfa_args = match (module.as_str(), name.as_str(), args.len()) {
                ("erlang", "spawn", 3)
                | ("erlang", "spawn_link", 3)
                | ("erlang", "spawn_monitor", 3)
                | ("erlang", "spawn_opt", 4)
                | ("erlang", "apply", 3) => Some((&args[0], &args[1], &args[2])),
                _ => None,
            };
            if let Some((m, fa, alist)) = mfa_args {
                if let (Expr::Lit(Literal::Atom(m)), Expr::Lit(Literal::Atom(fa))) = (m, fa) {
                    match static_list_len(alist) {
                        // A native function must be in the export table for this.
                        Some(n) if !is_bif_module(m) => out.push(Edge::Remote(
                            m.clone(),
                            FunName {
                                name: fa.clone(),
                                arity: n,
                            },
                        )),
                        _ => out.push(Edge::RemoteAnyArity(m.clone(), fa.clone())),
                    }
                } else if let Expr::Lit(Literal::Atom(m)) = m {
                    out.push(Edge::AnyFunction(m.clone(), static_list_len(alist)));
                }
            }
            args.iter()
                .for_each(|a| collect_edges(a, out, letrec_bound));
        }
        Expr::CallDyn { module, name, args } => {
            out.push(Edge::Remote(
                "erlang".into(),
                FunName {
                    name: "apply".into(),
                    arity: 3,
                },
            ));
            if let (Expr::Lit(Literal::Atom(m)), false) =
                (module.as_ref(), matches!(name.as_ref(), Expr::Lit(_)))
            {
                out.push(Edge::AnyFunction(m.clone(), Some(args.len())));
            }
            collect_edges(module, out, letrec_bound);
            collect_edges(name, out, letrec_bound);
            args.iter()
                .for_each(|a| collect_edges(a, out, letrec_bound));
        }
        Expr::PrimOp { args, .. } => args
            .iter()
            .for_each(|a| collect_edges(a, out, letrec_bound)),
        Expr::Case { arg, clauses } => {
            collect_edges(arg, out, letrec_bound);
            for c in clauses {
                for p in &c.patterns {
                    p.for_each_expr(&mut |x| collect_edges(x, out, letrec_bound));
                }
                collect_edges(&c.guard, out, letrec_bound);
                collect_edges(&c.body, out, letrec_bound);
            }
        }
        Expr::Binary(segs) => {
            for s in segs {
                collect_edges(&s.value, out, letrec_bound);
                s.spec
                    .exprs()
                    .into_iter()
                    .for_each(|x| collect_edges(x, out, letrec_bound));
            }
        }
        Expr::Map { pairs, update } => {
            for (k, _, v) in pairs {
                collect_edges(k, out, letrec_bound);
                collect_edges(v, out, letrec_bound);
            }
            if let Some(u) = update {
                collect_edges(u, out, letrec_bound);
            }
        }
        Expr::Try {
            arg, body, handler, ..
        } => {
            collect_edges(arg, out, letrec_bound);
            collect_edges(body, out, letrec_bound);
            collect_edges(handler, out, letrec_bound);
        }
        Expr::Do(a, b) => {
            collect_edges(a, out, letrec_bound);
            collect_edges(b, out, letrec_bound);
        }
    }
}

pub(crate) fn is_true_atom(e: &Expr) -> bool {
    matches!(e, Expr::Lit(Literal::Atom(a)) if a == "true")
}
