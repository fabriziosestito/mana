//! The applications of the program and their environment.
//!
//! There is no application controller. The boot module stores the data of the
//! `.app` files with `set_env(mana, app_specs, Binary)`, and this module reads
//! them when the program asks for an application.

use super::*;
use crate::etf::{etf_decode, EtfDec};

/// The values by `{App, Key}`.
static APP_ENV: Mutex<TermMap> = Mutex::new(TermMap::new());

#[no_mangle]
pub extern "C" fn mana_rt_app_set_env(ctx: *mut ProcCtx, app: u64, key: u64, val: u64) -> u64 {
    if app == atom_intern(b"mana") && key == atom_intern(b"current_app") {
        // The boot module calls the callback of this application next.
        let me = cur_proc(unsafe { &*ctx });
        me.origin.app.store(val, Ordering::Relaxed);
        return known().ok;
    }
    put_env(app, key, val, true);
    yield_if_full(unsafe { &mut *ctx });
    known().ok
}

/// Without `replace`, a value that is there stays.
fn put_env(app: u64, key: u64, val: u64, replace: bool) {
    let pair = [(2 << 8) | KIND_TUPLE, app, key];
    let pair = pair.as_ptr() as u64;
    let mut env = APP_ENV.lock();
    match env.get_mut(pair) {
        Some(old) if replace => *old = Block::copy(val),
        Some(_) => {}
        None => env.insert(pair, Block::copy(val)),
    }
}

fn delete_env(app: u64, key: u64) {
    let pair = [(2 << 8) | KIND_TUPLE, app, key];
    APP_ENV.lock().remove(pair.as_ptr() as u64);
}

fn env_value(app: u64, key: u64) -> Option<u64> {
    let pair = [(2 << 8) | KIND_TUPLE, app, key];
    APP_ENV.lock().get(pair.as_ptr() as u64)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_get_env(
    ctx: *mut ProcCtx,
    app: u64,
    key: u64,
    miss: u64,
    wrap_ok: u64,
) -> u64 {
    match env_value(app, key) {
        Some(v) if wrap_ok != 0 => pair_term(unsafe { &mut *ctx }, b"ok", v),
        Some(v) => v,
        None => miss,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_app_unset_env(ctx: *mut ProcCtx, app: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let app_copy = stable(app);
    let app = app_copy.term();
    let key_copy = stable(key);
    let key = key_copy.term();
    // The first use of the applications completes the environment.
    with_apps(ctx, |_| ());
    delete_env(app, key);
    known().ok
}

#[no_mangle]
pub extern "C" fn mana_rt_app_unset_env3(ctx: *mut ProcCtx, app: u64, key: u64, _: u64) -> u64 {
    mana_rt_app_unset_env(ctx, app, key)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_set_envs1(ctx: *mut ProcCtx, config: u64) -> u64 {
    mana_rt_app_set_envs(ctx, config, NIL)
}

/// `set_env([{App, [{Key, Value}]}], Options)`
#[no_mangle]
pub extern "C" fn mana_rt_app_set_envs(ctx: *mut ProcCtx, config: u64, _: u64) -> u64 {
    let pairs = |t: u64| -> Option<Vec<(u64, u64)>> {
        let items = list_elems(t)?;
        let pair = |t: u64| match tuple_elems(t) {
            Some(&[k, v]) if k & TAG_MASK == TAG_ATOM => Some((k, v)),
            _ => None,
        };
        items.into_iter().map(pair).collect()
    };
    let config: Option<Vec<_>> = pairs(config).and_then(|apps| {
        let apps = apps.into_iter();
        apps.map(|(app, env)| Some((app, pairs(env)?))).collect()
    });
    let Some(config) = config else {
        return raise_badarg(unsafe { &mut *ctx });
    };
    for (app, env) in config {
        for (key, value) in env {
            mana_rt_app_set_env(ctx, app, key, value);
        }
    }
    known().ok
}

fn env_pairs(app: u64) -> Vec<(u64, u64)> {
    let env = APP_ENV.lock();
    let pairs = env
        .iter()
        .filter_map(|(key, value)| match tuple_elems(key) {
            Some(&[a, key]) if a == app => Some((key, value)),
            _ => None,
        });
    pairs.collect()
}

/// `[{Key, Value}]`
fn env_list(ctx: &mut ProcCtx, app: u64) -> Promoted {
    let pairs: Vec<Promoted> = env_pairs(app)
        .into_iter()
        .map(|(key, value)| tuple(ctx, &[key, value]))
        .collect();
    shared_list(ctx, &pairs)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_get_all_env(ctx: *mut ProcCtx, app: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let app_copy = stable(app);
    let app = app_copy.term();
    with_apps(ctx, |_| ());
    env_list(ctx, app).term()
}

#[no_mangle]
pub extern "C" fn mana_rt_app_get_all_env0(ctx: *mut ProcCtx) -> u64 {
    match own_app(unsafe { &*ctx }) {
        Some(app) => mana_rt_app_get_all_env(ctx, app),
        None => NIL,
    }
}

/// The keys of an application and their defaults, in the order of
/// `application:get_all_key/1`.
const KEYS: [(&[u8], Default); 13] = [
    (b"description", Default::Empty),
    (b"id", Default::Empty),
    (b"vsn", Default::Empty),
    (b"modules", Default::Empty),
    (b"maxP", Default::Atom(b"infinity")),
    (b"maxT", Default::Atom(b"infinity")),
    (b"registered", Default::Empty),
    (b"included_applications", Default::Empty),
    (b"optional_applications", Default::Empty),
    (b"applications", Default::Empty),
    (b"env", Default::Empty),
    (b"mod", Default::Empty),
    (b"start_phases", Default::Atom(b"undefined")),
];

enum Default {
    Empty,
    Atom(&'static [u8]),
}

enum Run {
    Stopped,
    /// A process calls the callback module.
    Starting,
    /// With the process that called the callback module, if there is one.
    Running(Option<usize>),
}

struct App {
    name: u64,
    /// The directory on the machine of the build, a binary.
    dir: Option<u64>,
    /// The values in the order of `KEYS`.
    values: Vec<u64>,
    /// Whether a start calls the callback module.
    callback: bool,
    loaded: bool,
    run: Run,
}

impl App {
    /// The application keeps pointers into `props`, which must never be freed.
    fn new(name: u64, props: &[u64]) -> App {
        let value = |(key, default): &(&[u8], Default)| {
            let mut pairs = props.iter().filter_map(|&t| option_pair(t));
            match (pairs.find(|(k, _)| k == key), default) {
                (Some((_, value)), _) => value,
                (None, Default::Empty) => NIL,
                (None, Default::Atom(name)) => atom_intern(name),
            }
        };
        App {
            name,
            dir: None,
            values: KEYS.iter().map(value).collect(),
            callback: true,
            loaded: false,
            run: Run::Stopped,
        }
    }

    fn value(&self, key: &[u8]) -> Option<u64> {
        let i = KEYS.iter().position(|(k, _)| *k == key)?;
        Some(self.values[i])
    }

    fn list(&self, key: &[u8]) -> Vec<u64> {
        self.value(key).and_then(list_elems).unwrap_or_default()
    }

    /// Puts the values of the `.app` file into the environment.
    fn set_default_env(&self, replace: bool) {
        for pair in self.list(b"env") {
            if let Some(&[key, value]) = tuple_elems(pair) {
                put_env(self.name, key, value, replace);
            }
        }
    }
}

struct Apps {
    all: Vec<App>,
    /// The names of the running applications, oldest first.
    started: Vec<u64>,
}

impl Apps {
    fn find(&mut self, name: u64) -> Option<&mut App> {
        self.all.iter_mut().find(|app| app.name == name)
    }

    fn loaded(&mut self, name: u64) -> Option<&mut App> {
        self.find(name).filter(|app| app.loaded)
    }

    fn set_running(&mut self, name: u64, master: Option<usize>) {
        if let Some(app) = self.find(name) {
            app.run = Run::Running(master);
            self.started.push(name);
        }
    }

    fn set_stopped(&mut self, name: u64) {
        if let Some(app) = self.find(name) {
            app.run = Run::Stopped;
        }
        self.started.retain(|&app| app != name);
    }

    /// Loads the application if it is not loaded.
    fn load(&mut self, name: u64) -> Result<&mut App, Failure> {
        let app = self.find(name).ok_or(Failure::NoFile(name))?;
        if !app.loaded {
            app.loaded = true;
            app.set_default_env(true);
        }
        Ok(app)
    }
}

/// Nothing may allocate a term from the nursery or suspend while it holds this
/// lock.
static APPS: Mutex<Option<Apps>> = Mutex::new(None);

/// The first use of the applications can collect, and the caller can pass any
/// term as a name. The caller holds the copy while it uses the term.
fn stable(t: u64) -> Block {
    Block::copy(t)
}

fn with_apps<T>(ctx: &mut ProcCtx, f: impl FnOnce(&mut Apps) -> T) -> T {
    if APPS.lock().is_none() {
        let apps = read_specs(ctx);
        APPS.lock().get_or_insert(apps);
    }
    f(APPS.lock().as_mut().expect("the applications are there"))
}

/// Reads `[{App, Started, Callback, Dir, Props}]`.
fn read_specs(ctx: &mut ProcCtx) -> Apps {
    let mut apps = Apps {
        all: Vec::new(),
        started: Vec::new(),
    };
    let Some(specs) = env_value(atom_intern(b"mana"), atom_intern(b"app_specs")) else {
        return apps;
    };
    let bytes = bin_bytes(ctx, specs).to_vec();
    let mut dec = EtfDec {
        buf: &bytes,
        pos: 1,
    };
    let specs = etf_decode(ctx, &mut dec, false).expect("the boot module has valid data");
    let specs = Block::copy(specs).leak();
    for spec in list_elems(specs).unwrap_or_default() {
        let Some(&[name, started, callback, dir, props]) = tuple_elems(spec) else {
            continue;
        };
        let mut app = App::new(name, &list_elems(props).unwrap_or_default());
        app.callback = callback == known().true_a;
        app.dir = Some(dir);
        app.loaded = started == known().true_a;
        if app.loaded {
            app.set_default_env(false);
            app.run = Run::Running(None);
            apps.started.push(name);
        }
        apps.all.push(app);
    }
    apps
}

/// The directory of an application, a binary that is never freed.
pub(crate) fn app_dir(ctx: &mut ProcCtx, app: u64) -> Option<u64> {
    with_apps(ctx, |apps| apps.find(app)?.dir)
}

fn atom(name: &[u8]) -> Promoted {
    Promoted::immediate(atom_intern(name))
}

/// A tuple of terms that are not in the nursery.
fn tuple(ctx: &mut ProcCtx, fields: &[u64]) -> Promoted {
    let fields: Vec<Promoted> = fields.iter().map(|&t| promote_term(ctx, t)).collect();
    shared_tuple(ctx, &fields)
}

fn error(ctx: &mut ProcCtx, reason: Promoted) -> Promoted {
    shared_tuple(ctx, &[Promoted::immediate(atom_error()), reason])
}

/// Why `load`, `start` or `stop` fails.
enum Failure {
    NoFile(u64),
    /// `{Tag, App}`
    State(&'static [u8], u64),
    Callback(Promoted),
}

impl Failure {
    fn reason(self, ctx: &mut ProcCtx) -> Promoted {
        match self {
            Failure::NoFile(name) if !is_atom(name) => {
                tuple(ctx, &[atom_intern(b"bad_application"), name])
            }
            Failure::NoFile(name) => {
                let file = [atom_bytes(name), b".app"].concat();
                let text = shared_byte_list(ctx, b"no such file or directory");
                let file = shared_byte_list(ctx, &file);
                shared_tuple(ctx, &[text, file])
            }
            Failure::State(tag, name) => tuple(ctx, &[atom_intern(tag), name]),
            Failure::Callback(reason) => reason,
        }
    }
}

fn outcome(ctx: &mut ProcCtx, result: Result<(), Failure>) -> u64 {
    match result {
        Ok(()) => known().ok,
        Err(failure) => {
            let reason = failure.reason(ctx);
            error(ctx, reason).term()
        }
    }
}

fn is_atom(t: u64) -> bool {
    t & TAG_MASK == TAG_ATOM
}

#[no_mangle]
pub extern "C" fn mana_rt_app_load(ctx: *mut ProcCtx, app: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if is_atom(app) {
        let result = with_apps(ctx, |apps| match apps.loaded(app) {
            Some(_) => Err(Failure::State(b"already_loaded", app)),
            None => apps.load(app).map(|_| ()),
        });
        return outcome(ctx, result);
    }
    let spec = match tuple_elems(app) {
        Some(&[tag, name, props]) if tag == atom_intern(b"application") && is_atom(name) => {
            list_elems(props).map(|_| (name, Block::copy(props).leak()))
        }
        _ => None,
    };
    let Some((name, props)) = spec else {
        let app = promote_term(ctx, app);
        let reason = shared_tuple(ctx, &[atom(b"bad_application"), app]);
        return error(ctx, reason).term();
    };
    let result = with_apps(ctx, |apps| {
        if apps.loaded(name).is_some() {
            return Err(Failure::State(b"already_loaded", name));
        }
        let app = App::new(name, &list_elems(props).unwrap_or_default());
        apps.all.retain(|app| app.name != name);
        apps.all.push(app);
        apps.load(name).map(|_| ())
    });
    outcome(ctx, result)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_unload(ctx: *mut ProcCtx, name: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let name_copy = stable(name);
    let name = name_copy.term();
    let result = with_apps(ctx, |apps| {
        let Some(app) = apps.loaded(name) else {
            return Err(Failure::State(b"not_loaded", name));
        };
        if !matches!(app.run, Run::Stopped) {
            return Err(Failure::State(b"running", name));
        }
        app.loaded = false;
        for (key, _) in env_pairs(name) {
            delete_env(name, key);
        }
        Ok(())
    });
    outcome(ctx, result)
}

/// `[{App, Description, Version}]`
fn app_infos(ctx: &mut ProcCtx, infos: Vec<[u64; 3]>) -> u64 {
    let infos: Vec<Promoted> = infos.iter().map(|info| tuple(ctx, info)).collect();
    shared_list(ctx, &infos).term()
}

fn app_info(app: &App) -> [u64; 3] {
    let value = |key| app.value(key).unwrap_or(NIL);
    [app.name, value(b"description"), value(b"vsn")]
}

#[no_mangle]
pub extern "C" fn mana_rt_app_loaded_applications(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let infos = with_apps(ctx, |apps| {
        let loaded = apps.all.iter().filter(|app| app.loaded);
        loaded.map(app_info).collect()
    });
    app_infos(ctx, infos)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_which_applications(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let infos = with_apps(ctx, |apps| {
        let info = |&name: &u64| apps.all.iter().find(|app| app.name == name).map(app_info);
        apps.started.iter().rev().filter_map(info).collect()
    });
    app_infos(ctx, infos)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_which_applications1(ctx: *mut ProcCtx, _timeout: u64) -> u64 {
    mana_rt_app_which_applications(ctx)
}

fn own_app(ctx: &ProcCtx) -> Option<u64> {
    app_of(cur_proc(ctx))
}

fn app_of(p: &Process) -> Option<u64> {
    Some(p.origin.app.load(Ordering::Relaxed)).filter(|&app| app != 0)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_get_application0(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let app = own_app(ctx);
    ok_or_undefined(ctx, app)
}

/// The argument is a pid or a module.
#[no_mangle]
pub extern "C" fn mana_rt_app_get_application(ctx: *mut ProcCtx, of: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let of_copy = stable(of);
    let of = of_copy.term();
    let app = if let Some(pid) = pid_id(of) {
        proc_ref(ctx.global, pid).and_then(|cell| app_of(unsafe { &*cell.0.get() }))
    } else {
        with_apps(ctx, |apps| {
            let mut loaded = apps.all.iter().filter(|app| app.loaded);
            let app = loaded.find(|app| app.list(b"modules").contains(&of));
            app.map(|app| app.name)
        })
    };
    ok_or_undefined(ctx, app)
}

/// `value` is not in the nursery.
fn ok_or_undefined(ctx: &mut ProcCtx, value: Option<u64>) -> u64 {
    match value {
        Some(value) => tuple(ctx, &[known().ok, value]).term(),
        None => known().undefined,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_app_get_key(ctx: *mut ProcCtx, name: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let name_copy = stable(name);
    let name = name_copy.term();
    let key = if is_atom(key) { atom_bytes(key) } else { b"" };
    let value = with_apps(ctx, |apps| apps.loaded(name)?.value(key));
    if value.is_some() && key == b"env" {
        let env = env_list(ctx, name);
        return ok_or_undefined(ctx, Some(env.term()));
    }
    ok_or_undefined(ctx, value)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_get_key1(ctx: *mut ProcCtx, key: u64) -> u64 {
    match own_app(unsafe { &*ctx }) {
        Some(app) => mana_rt_app_get_key(ctx, app, key),
        None => known().undefined,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_app_get_all_key(ctx: *mut ProcCtx, name: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let name_copy = stable(name);
    let name = name_copy.term();
    let values = with_apps(ctx, |apps| Some(apps.loaded(name)?.values.clone()));
    let Some(values) = values else {
        return known().undefined;
    };
    let mut pairs = Vec::with_capacity(KEYS.len());
    for ((key, _), value) in KEYS.iter().zip(values) {
        let value = match *key {
            b"env" => env_list(ctx, name),
            _ => promote_term(ctx, value),
        };
        pairs.push(shared_tuple(ctx, &[atom(key), value]));
    }
    let list = shared_list(ctx, &pairs);
    ok_or_undefined(ctx, Some(list.term()))
}

/// What the start of an application does next.
enum Step {
    Done(Result<(), Failure>),
    /// Another process starts it.
    Wait,
    Call {
        module: u64,
        args: u64,
    },
}

fn start_step(apps: &mut Apps, name: u64) -> Step {
    let app = match apps.load(name) {
        Ok(app) => app,
        Err(failure) => return Step::Done(Err(failure)),
    };
    match app.run {
        Run::Running(_) => return Step::Done(Err(Failure::State(b"already_started", name))),
        Run::Starting => return Step::Wait,
        Run::Stopped => {}
    }
    let needs = app.list(b"applications");
    let optional = app.list(b"optional_applications");
    for dep in needs {
        if !apps.started.contains(&dep) {
            // An optional application that the program does not have is no error.
            if !(optional.contains(&dep) && apps.find(dep).is_none()) {
                return Step::Done(Err(Failure::State(b"not_started", dep)));
            }
        }
    }
    let app = apps.find(name).expect("the application is loaded");
    let callback = app.value(b"mod").filter(|_| app.callback);
    if let Some(&[module, args]) = callback.and_then(tuple_elems) {
        app.run = Run::Starting;
        return Step::Call { module, args };
    }
    apps.set_running(name, None);
    Step::Done(Ok(()))
}

fn start(ctx: &mut ProcCtx, name: u64) -> Result<(), Failure> {
    let mut waited = false;
    loop {
        match with_apps(ctx, |apps| start_step(apps, name)) {
            Step::Done(Err(Failure::State(b"already_started", _))) if waited => return Ok(()),
            Step::Done(result) => return result,
            Step::Call { module, args } => {
                let master = spawn_master(ctx, name, module, args);
                let result = ask(ctx, master, b"start");
                return match result {
                    Some(ok) if ok == known().ok => Ok(()),
                    Some(reason) => Err(Failure::Callback(promote_term(ctx, reason))),
                    None => {
                        with_apps(ctx, |apps| apps.set_stopped(name));
                        Err(Failure::Callback(atom(b"killed")))
                    }
                };
            }
            Step::Wait => {
                waited = true;
                drain_ingress(cur_proc(ctx));
                park(ctx, Some(Instant::now() + Duration::from_millis(1)), || {
                    true
                });
            }
        }
    }
}

fn check_start_type(kind: u64) -> Result<(), Failure> {
    if is_one_of(kind, &[b"permanent", b"transient", b"temporary"]) {
        return Ok(());
    }
    // The culprit can be young, and nothing collects before its use.
    Err(Failure::State(b"invalid_restart_type", kind))
}

#[no_mangle]
pub extern "C" fn mana_rt_app_start(ctx: *mut ProcCtx, name: u64) -> u64 {
    mana_rt_app_start2(ctx, name, atom_intern(b"temporary"))
}

/// TODO(app-types): the end of a permanent application does not end the
/// program.
#[no_mangle]
pub extern "C" fn mana_rt_app_start2(ctx: *mut ProcCtx, name: u64, kind: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let name_copy = stable(name);
    let name = name_copy.term();
    let result = check_start_type(kind).and_then(|()| start(ctx, name));
    outcome(ctx, result)
}

#[no_mangle]
pub extern "C" fn mana_rt_app_ensure_started(ctx: *mut ProcCtx, name: u64) -> u64 {
    mana_rt_app_ensure_started2(ctx, name, atom_intern(b"temporary"))
}

#[no_mangle]
pub extern "C" fn mana_rt_app_ensure_started2(ctx: *mut ProcCtx, name: u64, kind: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let name_copy = stable(name);
    let name = name_copy.term();
    let result = match check_start_type(kind).and_then(|()| start(ctx, name)) {
        Err(Failure::State(b"already_started", _)) => Ok(()),
        result => result,
    };
    outcome(ctx, result)
}

/// Starts the applications that `name` needs and then `name`.
fn ensure_tree(ctx: &mut ProcCtx, name: u64, started: &mut Vec<u64>) -> Result<(), (u64, Failure)> {
    let needs = with_apps(ctx, |apps| {
        let app = apps.load(name).map_err(|failure| (name, failure))?;
        if matches!(app.run, Run::Running(_)) {
            return Ok(None);
        }
        let mut needs = app.list(b"applications");
        let optional = app.list(b"optional_applications");
        needs.retain(|dep| !optional.contains(dep) || apps.find(*dep).is_some());
        Ok(Some(needs))
    })?;
    let Some(needs) = needs else {
        return Ok(());
    };
    for dep in needs {
        ensure_tree(ctx, dep, started)?;
    }
    match start(ctx, name) {
        Ok(()) => started.push(name),
        Err(Failure::State(b"already_started", _)) => {}
        Err(failure) => return Err((name, failure)),
    }
    Ok(())
}

#[no_mangle]
pub extern "C" fn mana_rt_app_ensure_all_started(ctx: *mut ProcCtx, names: u64) -> u64 {
    mana_rt_app_ensure_all_started2(ctx, names, atom_intern(b"temporary"))
}

#[no_mangle]
pub extern "C" fn mana_rt_app_ensure_all_started2(ctx: *mut ProcCtx, names: u64, kind: u64) -> u64 {
    mana_rt_app_ensure_all_started3(ctx, names, kind, atom_intern(b"serial"))
}

/// The mode `concurrent` also starts one application after the other.
#[no_mangle]
pub extern "C" fn mana_rt_app_ensure_all_started3(
    ctx: *mut ProcCtx,
    names: u64,
    kind: u64,
    mode: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let names = if is_atom(names) {
        Some(vec![names])
    } else {
        list_elems(names).filter(|names| names.iter().all(|&name| is_atom(name)))
    };
    let valid = check_start_type(kind).is_ok() && is_one_of(mode, &[b"serial", b"concurrent"]);
    let Some(names) = names.filter(|_| valid) else {
        return raise_badarg(ctx);
    };
    let mut started = Vec::new();
    for name in names {
        if let Err((app, failure)) = ensure_tree(ctx, name, &mut started) {
            let reason = failure.reason(ctx);
            // A stop can collect.
            let kept = Block::copy(reason.term());
            for &name in started.iter().rev() {
                let _ = stop(ctx, name);
            }
            let reason = shared_tuple(ctx, &[Promoted::immediate(app), Promoted::from(&kept)]);
            return error(ctx, reason).term();
        }
    }
    let started: Vec<Promoted> = started.into_iter().map(Promoted::immediate).collect();
    let started = shared_list(ctx, &started);
    ok_or_undefined(ctx, Some(started.term()))
}

fn stop(ctx: &mut ProcCtx, name: u64) -> Result<(), Failure> {
    let master = with_apps(ctx, |apps| match apps.find(name).map(|app| &app.run) {
        Some(Run::Running(master)) => Ok(*master),
        _ => Err(Failure::State(b"not_started", name)),
    })?;
    match master {
        Some(master) => {
            ask(ctx, master, b"stop");
        }
        None => with_apps(ctx, |apps| apps.set_stopped(name)),
    }
    Ok(())
}

#[no_mangle]
pub extern "C" fn mana_rt_app_stop(ctx: *mut ProcCtx, name: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let name_copy = stable(name);
    let name = name_copy.term();
    let result = stop(ctx, name);
    outcome(ctx, result)
}

/// Starts the process that owns an application with a callback module.
fn spawn_master(ctx: &mut ProcCtx, name: u64, module: u64, args: u64) -> usize {
    let (global, home) = (ctx.global, ctx.sched_id);
    let coro = make_native_coroutine(global, home, move |ctx| {
        run_master(ctx, name, module, args);
        known().normal
    });
    let origin = Origin {
        module: atom_intern(b"application_master"),
        function: atom_intern(b"init"),
        arity: 4,
        app: AtomicU64::new(name),
        ..Origin::fun(Some(ctx.current))
    };
    let id = register_process(global, Process::new(home, coro, None, origin));
    ctx.run_q.push_back(id);
    id
}

/// Sends `{Request, From, Ref}` and waits for `{Ref, Reply}`. None is the
/// death of the process.
fn ask(ctx: &mut ProcCtx, master: usize, request: &[u8]) -> Option<u64> {
    let monitor = monitor_process(ctx, Some(master), None, MonitorOpts::new());
    let me = make_pid(ctx.current);
    let message = tuple(ctx, &[atom_intern(request), me, monitor]);
    push_and_wake(ctx, master, message);
    await_reply(ctx, monitor, |t| t.len() == 2 && t[0] == monitor).map(|reply| reply[1])
}

/// The result of a callback, as `catch` gives it.
fn call(ctx: &mut ProcCtx, module: u64, function: &[u8], args: u64) -> u64 {
    let value = mana_rt_apply3(ctx, module, atom_intern(function), args);
    if value != EXC_SENTINEL {
        return value;
    }
    let reason = ctx.exc_reason;
    let reason = promote_term(ctx, reason);
    if ctx.exc_class == atom_intern(b"throw") {
        return reason.term();
    }
    let reason = if ctx.exc_class == atom_error() {
        shared_tuple(ctx, &[reason, Promoted::immediate(NIL)])
    } else {
        reason
    };
    shared_tuple(ctx, &[atom(b"EXIT"), reason]).term()
}

/// The body of the process that owns an application: it calls the callback
/// module, holds the link to the top supervisor, and ends with it.
fn run_master(ctx: &mut ProcCtx, name: u64, module: u64, args: u64) {
    mana_rt_trap_exit(ctx, known().true_a);
    let (from, tag) = next_request(ctx);
    let normal = known().normal;
    let start_args = {
        let args = promote_term(ctx, args);
        shared_list(ctx, &[Promoted::immediate(normal), args])
    };
    let mut roots = Roots::new(ctx);
    let start_args = roots.push(start_args.term());
    let list = roots.get(start_args);
    let result = call(roots.ctx, module, b"start", list);
    let result = roots.push(result);
    let (top, state) = match tuple_elems(roots.get(result)) {
        Some(&[ok, pid]) if ok == known().ok => (pid_id(pid), NIL),
        Some(&[ok, pid, state]) if ok == known().ok => (pid_id(pid), state),
        _ => (None, NIL),
    };
    let Some(top) = top else {
        let (args, value) = (roots.get(start_args), roots.get(result));
        let mfa = tuple(roots.ctx, &[module, atom_intern(b"start"), args]);
        let value = promote_term(roots.ctx, value);
        let reason = match tuple_elems(value.term()) {
            Some(&[tag, reason]) if tag == atom_error() => tuple(roots.ctx, &[reason, mfa.term()]),
            _ => {
                let pair = shared_tuple(roots.ctx, &[mfa, value]);
                shared_tuple(roots.ctx, &[atom(b"bad_return"), pair])
            }
        };
        with_apps(roots.ctx, |apps| apps.set_stopped(name));
        reply(roots.ctx, from, tag, reason);
        return;
    };
    let state = roots.push(state);
    let me = roots.ctx.current;
    with_apps(roots.ctx, |apps| apps.set_running(name, Some(me)));
    reply(roots.ctx, from, tag, atom(b"ok"));
    let request = loop {
        match next_event(roots.ctx, top) {
            Event::Stop(from, tag) => break Some((from, tag)),
            Event::Ended => break None,
        }
    };
    // The result, or None if the module has no such function.
    let callback = |roots: &mut Roots, function: &[u8]| {
        if !exports().contains_key(&(module, atom_intern(function), 1)) {
            return None;
        }
        let arg = roots.get(state);
        let arg = promote_term(roots.ctx, arg);
        let args = shared_list(roots.ctx, &[arg]).term();
        Some(call(roots.ctx, module, function, args))
    };
    if let Some(new) = callback(&mut roots, b"prep_stop") {
        roots.set(state, new);
    }
    if request.is_some() {
        mana_rt_exit2(roots.ctx, make_pid(top), atom_intern(b"shutdown"));
        while !matches!(next_event(roots.ctx, top), Event::Ended) {}
    }
    callback(&mut roots, b"stop");
    with_apps(roots.ctx, |apps| apps.set_stopped(name));
    if let Some((from, tag)) = request {
        reply(roots.ctx, from, tag, atom(b"ok"));
    }
}

fn reply(ctx: &mut ProcCtx, to: usize, tag: u64, reply: Promoted) {
    let message = shared_tuple(ctx, &[Promoted::immediate(tag), reply]);
    push_and_wake(ctx, to, message);
}

enum Event {
    /// The caller and the tag of its reply.
    Stop(usize, u64),
    /// The top supervisor is dead.
    Ended,
}

/// The first request. The caller sends it before it waits.
fn next_request(ctx: &mut ProcCtx) -> (usize, u64) {
    loop {
        wait_for_message(ctx);
        let message = cur_proc(ctx).private.pop_front();
        if let Some(&[_, from, tag]) = message.and_then(tuple_elems) {
            if let Some(from) = pid_id(from) {
                return (from, tag);
            }
        }
    }
}

fn next_event(ctx: &mut ProcCtx, top: usize) -> Event {
    loop {
        wait_for_message(ctx);
        let message = cur_proc(ctx).private.pop_front();
        let Some(&[tag, from, arg]) = message.and_then(tuple_elems) else {
            continue;
        };
        match (atom_bytes(tag), pid_id(from)) {
            (b"stop", Some(from)) => return Event::Stop(from, arg),
            (b"EXIT", Some(from)) if from == top => return Event::Ended,
            _ => {}
        }
    }
}
