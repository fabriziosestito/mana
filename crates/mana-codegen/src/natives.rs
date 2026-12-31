use crate::*;

/// BIF modules where only the functions in `NATIVE_FUNS` are native. The rest
/// is compiled from the beam.
pub(crate) const PARTIAL_MODULES: &[&str] = &[
    "maps",
    "io",
    "erts_internal",
    "file",
    "re",
    "unicode",
    "inet",
    "ets",
    "timer",
];

/// All that is compiled of a partial module that calls a driver of BEAM. The
/// other functions are unsupported.
const COMPILED_FUNS: &[(&str, &[(&str, &[usize])])] = &[(
    "inet",
    &[
        ("format_error", &[1]),
        ("ipv4_mapped_ipv6_address", &[1]),
        ("is_ip_address", &[1]),
        ("is_ipv4_address", &[1]),
        ("is_ipv6_address", &[1]),
        ("ntoa", &[1]),
        ("parse_address", &[1, 2]),
        ("parse_ipv4_address", &[1]),
        ("parse_ipv4strict_address", &[1]),
        ("parse_ipv6_address", &[1]),
        ("parse_ipv6strict_address", &[1]),
        ("parse_strict_address", &[1, 2]),
    ],
)];

/// A registered server that an application of BEAM starts. There is no such
/// application here, so the program starts it before the entry if it can reach
/// a function that calls it.
pub(crate) struct Server {
    pub behaviour: Behaviour,
    pub name: &'static str,
    /// The callback module, or the first handler of a `gen_event`.
    pub module: &'static str,
    /// The argument of `init/1`, an atom. `None` is `[]`.
    pub arg: Option<&'static str>,
    /// The functions that call the server.
    pub clients: &'static [(&'static str, &'static str, usize)],
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Behaviour {
    GenServer,
    GenEvent,
    /// `Module:start()` starts the server.
    Own,
}

impl Behaviour {
    /// The functions that start the server.
    pub(crate) fn start(self) -> &'static [(&'static str, &'static str, usize)] {
        match self {
            Behaviour::GenServer => &[("gen_server", "start", 4)],
            Behaviour::GenEvent => &[("gen_event", "start", 1), ("gen_event", "add_handler", 3)],
            Behaviour::Own => &[],
        }
    }

    pub(crate) fn callbacks(self) -> &'static [(&'static str, usize)] {
        match self {
            Behaviour::GenServer => &[("init", 1), ("handle_call", 3), ("handle_cast", 2)],
            Behaviour::GenEvent => &[("init", 1), ("handle_event", 2), ("handle_call", 2)],
            Behaviour::Own => &[("start", 0)],
        }
    }

    pub(crate) fn optional_callbacks(self) -> &'static [(&'static str, usize)] {
        match self {
            Behaviour::GenServer | Behaviour::GenEvent => &[("handle_info", 2), ("terminate", 2)],
            // For the logger, the runtime calls `ready` after the start of all
            // servers, and `flush` before the program ends.
            Behaviour::Own => &[("ready", 0), ("flush", 0)],
        }
    }
}

/// The module and the server of the logger. All of OTP calls it, so the program
/// contains it only if the project or a dependency uses it.
pub(crate) const LOGGER: &str = "logger";

/// The modules that make a program with the logger out of the one that names
/// them.
pub(crate) fn is_logger(module: &str) -> bool {
    matches!(module, LOGGER | "error_logger" | "Elixir.Logger")
        || module.starts_with("logger_")
        || module.starts_with("Elixir.Logger.")
}

/// The result of a function of `logger` in a program without the logger. Only OTP
/// and Elixir call it there.
pub(crate) fn silent_log(name: &str, arity: usize) -> Option<&'static str> {
    Some(match (name, arity) {
        ("allow", 2) => "false",
        // `ssl` logs unless this is the answer.
        ("compare_levels", 2) => "gt",
        ("get_module_level", 1) => "[]",
        ("get_process_metadata", 0) => "undefined",
        ("set_process_metadata" | "update_process_metadata", 1)
        | ("unset_process_metadata", 0)
        | ("log", 2..=4)
        | ("macro_log", 3..=5) => "ok",
        (
            "emergency" | "alert" | "critical" | "error" | "warning" | "notice" | "info" | "debug",
            1..=3,
        ) => "ok",
        _ => return None,
    })
}

pub(crate) const SERVERS: &[Server] = &[
    // It also starts the process that stops the applications at `init:stop`.
    Server {
        behaviour: Behaviour::Own,
        name: "application_controller",
        module: "Elixir.Mana.Init",
        arg: None,
        clients: &[
            ("application_controller", "call", 1),
            ("application_controller", "call", 2),
            ("application_controller", "start_application_request", 2),
        ],
    },
    // `config/runtime.exs` can call it.
    Server {
        behaviour: Behaviour::Own,
        name: LOGGER,
        module: "Elixir.Mana.Logger",
        arg: None,
        clients: &[
            ("logger_config", "allow", 1),
            ("logger_config", "allow", 2),
            ("logger_config", "get", 1),
            ("logger_config", "get", 2),
            ("logger_config", "get", 3),
            ("logger_server", "call", 1),
        ],
    },
    // The task generates `start/0` if the program sets its config at the start.
    Server {
        behaviour: Behaviour::Own,
        name: "config",
        module: "Elixir.Mana.Config",
        arg: None,
        clients: &[("Elixir.Mana.Config", "start", 0)],
    },
    Server {
        behaviour: Behaviour::GenServer,
        name: "elixir_config",
        module: "elixir_config",
        arg: Some("elixir_config"),
        clients: &[
            ("elixir_config", "put", 2),
            ("elixir_config", "get_and_put", 2),
            ("elixir_config", "update", 2),
            ("elixir_config", "serial", 1),
        ],
    },
    Server {
        behaviour: Behaviour::GenServer,
        name: "file_server_2",
        module: "file_server",
        arg: None,
        clients: &[("file", "call", 2)],
    },
    // A program can replace the first handler and not call os:set_signal/2.
    Server {
        behaviour: Behaviour::GenEvent,
        name: "erl_signal_server",
        module: "erl_signal_handler",
        arg: None,
        clients: &[
            ("os", "set_signal", 2),
            ("gen_event", "add_handler", 3),
            ("gen_event", "add_sup_handler", 3),
            ("gen_event", "delete_handler", 3),
            ("gen_event", "swap_handler", 3),
            ("gen_event", "swap_sup_handler", 3),
        ],
    },
    Server {
        behaviour: Behaviour::Own,
        name: "elixir_sup",
        module: "Elixir.Mana.ElixirSup",
        arg: None,
        clients: &[("Elixir.PartitionSupervisor", "resize!", 2)],
    },
    Server {
        behaviour: Behaviour::Own,
        name: "kernel_safe_sup",
        module: "Elixir.Mana.KernelSafeSup",
        arg: None,
        clients: &[
            ("dets_server", "ensure_started", 0),
            ("disk_log_server", "ensure_started", 0),
        ],
    },
    Server {
        behaviour: Behaviour::GenServer,
        name: "timer_server",
        module: "timer",
        arg: None,
        clients: &[("timer", "req", 2)],
    },
];

/// The runtime function of a function of a compiled module that reads what the
/// closed world does not have. Its compiled body is not in the program. It may
/// collect.
pub(crate) fn replacement(module: &str, name: &str, arity: usize) -> Option<&'static str> {
    Some(match (module, name, arity) {
        // It parses a `.app` file.
        ("application_controller", "prim_consult", 1) => "mana_rt_app_consult",
        _ => return None,
    })
}

/// The runtime function of a NIF of a compiled module. It takes the arguments
/// as they are.
pub(crate) fn nif(module: &str, name: &str, arity: usize) -> Option<&'static str> {
    if let Some(symbol) = replacement(module, name, arity) {
        return Some(symbol);
    }
    Some(match (module, name, arity) {
        ("prim_file" | "prim_buffer", ..) => return file_nif(module, name),
        ("atomics", "get", 2) => "mana_rt_atomics_get",
        ("atomics", "put", 3) => "mana_rt_atomics_put",
        ("atomics", "add", 3) => "mana_rt_atomics_add",
        ("atomics", "add_get", 3) => "mana_rt_atomics_add_get",
        ("atomics", "exchange", 3) => "mana_rt_atomics_exchange",
        ("atomics", "compare_exchange", 4) => "mana_rt_atomics_compare_exchange",
        ("atomics", "info", 1) => "mana_rt_atomics_info",
        ("binary", "compile_pattern", 1) => "mana_rt_compile_pattern",
        ("binary", "part", 2) => "mana_rt_binary_part2",
        ("binary", "part", 3) => "mana_rt_binary_part",
        ("os", "env", 0) => "mana_rt_os_env",
        ("os", "getenv", 1) => "mana_rt_os_getenv",
        ("os", "getpid", 0) => "mana_rt_os_getpid",
        ("os", "putenv", 2) => "mana_rt_os_putenv",
        ("os", "set_signal", 2) => "mana_rt_set_signal",
        ("os", "timestamp", 0) => "mana_rt_timestamp",
        ("erts_debug", "flat_size", 1) => "mana_rt_flat_size",
        ("erts_debug", "same", 2) => "mana_rt_same",
        ("string", "list_to_float", 1) => "mana_rt_scan_float",
        ("unicode", "bin_is_7bit", 1) => "mana_rt_bin_is_7bit",
        _ => return None,
    })
}

/// The runtime function of a BIF of a module other than `erlang` that takes the
/// arguments as they are.
pub(crate) fn module_bif(module: &str, name: &str, arity: usize) -> Option<&'static str> {
    Some(match (module, name, arity) {
        ("erts_internal", "map_next", 3) => "mana_rt_map_next",
        ("erts_internal", "cmp_term", 2) => "mana_rt_cmp_term",
        ("erts_internal", "list_to_integer", 2) => "mana_rt_scan_integer",
        ("erts_internal", "atomics_new", 2) => "mana_rt_atomics_new",
        ("erts_internal", "counters_new", 1) => "mana_rt_counters_new",
        ("erts_internal", "counters_get", 2) => "mana_rt_atomics_get",
        ("erts_internal", "counters_add", 3) => "mana_rt_atomics_add",
        ("erts_internal", "counters_put", 3) => "mana_rt_atomics_put",
        ("erts_internal", "counters_info", 1) => "mana_rt_counters_info",
        ("crypto", "strong_rand_bytes", 1) => "mana_rt_crypto_rand",
        ("crypto", "hash", 2) => "mana_rt_crypto_hash",
        ("crypto", "hash_xof", 3) => "mana_rt_crypto_hash_xof",
        ("crypto", "hash_init", 1) => "mana_rt_crypto_hash_init",
        ("crypto", "hash_update", 2) => "mana_rt_crypto_hash_update",
        ("crypto", "hash_final", 1) => "mana_rt_crypto_hash_final",
        ("crypto", "hash_info", 1) => "mana_rt_crypto_hash_info",
        ("crypto", "hash_equals", 2) => "mana_rt_crypto_hash_equals",
        ("crypto", "supports", 1) => "mana_rt_crypto_supports",
        ("crypto", "mac", 4) | ("crypto", "macN", 5) => "mana_rt_crypto_mac",
        ("crypto", "mac_init", 3) => "mana_rt_crypto_mac_init",
        ("crypto", "mac_update", 2) => "mana_rt_crypto_mac_update",
        ("crypto", "mac_final", 1) | ("crypto", "mac_finalN", 2) => "mana_rt_crypto_mac_final",
        ("crypto", "pbkdf2_hmac", 5) => "mana_rt_crypto_pbkdf2",
        ("crypto", "exor", 2) => "mana_rt_crypto_exor",
        ("inet", "gethostname", 0) => "mana_rt_gethostname",
        ("persistent_term", "put", 2) => "mana_rt_pt_put",
        ("persistent_term", "put_new", 2) => "mana_rt_pt_put_new",
        ("persistent_term", "get", 0) => "mana_rt_pt_get_all",
        ("persistent_term", "erase", 1) => "mana_rt_pt_erase",
        ("persistent_term", "info", 0) => "mana_rt_pt_info",
        _ => return None,
    })
}

/// The runtime function of a NIF of `prim_file` or `prim_buffer`.
fn file_nif(module: &str, name: &str) -> Option<&'static str> {
    if module == "prim_buffer" {
        return Some(match name {
            "new" => "mana_rt_prim_buffer_new",
            "size" => "mana_rt_prim_buffer_size",
            "wipe" => "mana_rt_prim_buffer_wipe",
            "try_lock" => "mana_rt_prim_buffer_try_lock",
            "unlock" => "mana_rt_prim_buffer_unlock",
            "write" => "mana_rt_prim_buffer_write",
            "skip" => "mana_rt_prim_buffer_skip",
            "copying_read" => "mana_rt_prim_buffer_read",
            "peek_head" => "mana_rt_prim_buffer_peek",
            "find_byte_index" => "mana_rt_prim_buffer_find",
            _ => return None,
        });
    }
    Some(match name {
        "open_nif" => "mana_rt_prim_file_open",
        "close_nif" => "mana_rt_prim_file_close",
        "read_nif" => "mana_rt_prim_file_read",
        "write_nif" => "mana_rt_prim_file_write",
        "pread_nif" => "mana_rt_prim_file_pread",
        "ipread_s32bu_p32bu_nif" => "mana_rt_prim_file_ipread",
        "pwrite_nif" => "mana_rt_prim_file_pwrite",
        "seek_nif" => "mana_rt_prim_file_seek",
        "sync_nif" => "mana_rt_prim_file_sync",
        "advise_nif" => "mana_rt_prim_file_advise",
        "allocate_nif" => "mana_rt_prim_file_allocate",
        "truncate_nif" => "mana_rt_prim_file_truncate",
        "read_handle_info_nif" => "mana_rt_prim_file_handle_info",
        "read_file_nif" => "mana_rt_prim_file_read_file",
        "read_info_nif" => "mana_rt_prim_file_info",
        "set_owner_nif" => "mana_rt_prim_file_set_owner",
        "set_permissions_nif" => "mana_rt_prim_file_set_permissions",
        "set_time_nif" => "mana_rt_prim_file_set_time",
        "list_dir_nif" => "mana_rt_prim_file_list_dir",
        "read_link_nif" => "mana_rt_prim_file_read_link",
        "make_hard_link_nif" => "mana_rt_prim_file_make_link",
        "make_soft_link_nif" => "mana_rt_prim_file_make_symlink",
        "rename_nif" => "mana_rt_prim_file_rename",
        "make_dir_nif" => "mana_rt_prim_file_make_dir",
        "del_file_nif" => "mana_rt_prim_file_delete",
        "del_dir_nif" => "mana_rt_prim_file_del_dir",
        "get_cwd_nif" => "mana_rt_prim_file_get_cwd",
        "set_cwd_nif" => "mana_rt_prim_file_set_cwd",
        "internal_name2native" => "mana_rt_prim_file_name2native",
        "internal_native2name" => "mana_rt_prim_file_native2name",
        "is_translatable" => "mana_rt_prim_file_is_translatable",
        "get_device_cwd_nif" | "altname_nif" => "mana_rt_prim_file_enotsup",
        _ => return None,
    })
}

/// The BIFs of `erlang` that take their arguments as they are to a function of
/// the runtime.
pub(crate) fn runtime_bif(name: &str, arity: usize) -> Option<&'static str> {
    Some(match (name, arity) {
        ("iolist_to_iovec", 1) => "mana_rt_iolist_to_iovec",
        ("term_to_iovec", 1) => "mana_rt_term_to_iovec",
        ("bump_reductions", 1) => "mana_rt_bump_reductions",
        ("is_builtin", 3) => "mana_rt_is_builtin",
        ("list_to_pid", 1) => "mana_rt_list_to_pid",
        ("process_flag", 3) => "mana_rt_process_flag3",
        ("display_string", 1) => "mana_rt_display_string1",
        ("display_string", 2) => "mana_rt_display_string",
        ("md5", 1) => "mana_rt_md5",
        ("open_port", 2) => "mana_rt_open_port",
        ("port_close", 1) => "mana_rt_port_close",
        ("port_command", 2) => "mana_rt_port_command",
        ("port_command", 3) => "mana_rt_port_command3",
        ("port_connect", 2) => "mana_rt_port_connect",
        ("port_info", 1) => "mana_rt_port_info",
        ("port_info", 2) => "mana_rt_port_info2",
        ("ports", 0) => "mana_rt_ports",
        ("processes", 0) => "mana_rt_processes",
        ("registered", 0) => "mana_rt_registered",
        ("process_info", 1) => "mana_rt_process_info1",
        ("process_info", 2) => "mana_rt_process_info2",
        ("group_leader", 0) => "mana_rt_group_leader",
        ("group_leader", 2) => "mana_rt_set_group_leader",
        ("read_timer", 1) => "mana_rt_read_timer",
        ("read_timer", 2) => "mana_rt_read_timer2",
        ("match_spec_test", 3) => "mana_rt_match_spec_test",
        ("spawn_monitor", 3) => "mana_rt_spawn_monitor_mfa",
        ("unalias", 1) => "mana_rt_unalias",
        ("is_port", 1) => "mana_rt_is_port",
        ("append", 2) => "mana_rt_append",
        ("subtract", 2) => "mana_rt_subtract",
        ("append_element", 2) => "mana_rt_append_element",
        ("insert_element", 3) => "mana_rt_insert_element",
        ("delete_element", 2) => "mana_rt_delete_element",
        ("make_tuple", 3) => "mana_rt_make_tuple",
        ("is_record", 2) => "mana_rt_is_record2",
        ("size", 1) => "mana_rt_size",
        ("binary_part", 2) => "mana_rt_binary_part2",
        ("bitstring_to_list", 1) => "mana_rt_binary_to_list",
        ("external_size", 2) => "mana_rt_external_size",
        ("phash", 2) => "mana_rt_phash",
        ("crc32", 2) => "mana_rt_crc32",
        ("crc32_combine", 3) => "mana_rt_crc32_combine",
        ("adler32", 2) => "mana_rt_adler32",
        ("adler32_combine", 3) => "mana_rt_adler32_combine",
        ("md5_init", 0) => "mana_rt_md5_init",
        ("md5_update", 2) => "mana_rt_md5_update",
        ("md5_final", 1) => "mana_rt_md5_final",
        ("erase", 0) => "mana_rt_pd_erase_all",
        ("get_keys", 1) => "mana_rt_pd_keys_of",
        ("date", 0) => "mana_rt_date",
        ("time", 0) => "mana_rt_time",
        ("now", 0) => "mana_rt_now",
        ("timestamp", 0) => "mana_rt_timestamp",
        ("time_offset", 1) => "mana_rt_time_offset",
        ("localtime", 0) => "mana_rt_localtime",
        ("universaltime", 0) => "mana_rt_universaltime",
        ("posixtime_to_universaltime", 1) => "mana_rt_posixtime_to_universaltime",
        ("universaltime_to_posixtime", 1) => "mana_rt_universaltime_to_posixtime",
        ("universaltime_to_localtime", 1) => "mana_rt_universaltime_to_localtime",
        ("localtime_to_universaltime", 2) => "mana_rt_localtime_to_universaltime",
        _ => return None,
    })
}

pub(crate) fn is_bif(module: &str, name: &str, arity: usize) -> bool {
    if COMPILED_FUNS.iter().any(|(m, _)| *m == module) {
        return !arities(COMPILED_FUNS, module, name).contains(&arity);
    }
    if is_partial_module(module) {
        return native_arities(module, name).contains(&arity);
    }
    BIF_MODULES.contains(&module)
}

pub(crate) fn is_partial_module(module: &str) -> bool {
    PARTIAL_MODULES.contains(&module)
}

pub(crate) fn is_bif_module(module: &str) -> bool {
    BIF_MODULES.contains(&module)
}

type FunTable = [(&'static str, &'static [(&'static str, &'static [usize])])];

fn arities(table: &FunTable, module: &str, name: &str) -> &'static [usize] {
    table
        .iter()
        .find(|(m, _)| *m == module)
        .and_then(|(_, funs)| funs.iter().find(|(n, _)| *n == name))
        .map_or(&[], |(_, arities)| arities)
}

pub(crate) fn native_arities(module: &str, name: &str) -> &'static [usize] {
    arities(NATIVE_FUNS, module, name)
}

/// The native functions of the runtime and of the native packages.
pub(crate) fn native_funs() -> impl Iterator<Item = (String, FunName)> {
    let runtime = NATIVE_FUNS.iter().flat_map(|(module, funs)| {
        funs.iter()
            .flat_map(move |(name, arities)| arities.iter().map(move |&a| (*module, *name, a)))
    });
    let packages = NATIVE_MODULES.get().into_iter().flat_map(|manifest| {
        manifest
            .fns
            .keys()
            .map(|(module, name, arity)| (module.as_str(), name.as_str(), *arity))
    });
    runtime.chain(packages).map(|(module, name, arity)| {
        let name = name.to_string();
        (module.to_string(), FunName { name, arity })
    })
}

/// Codegen lowers these calls to `io:put_chars(io_lib:format(Format, Args))`.
pub(crate) fn is_io_format(module: &str, name: &str, arity: usize) -> bool {
    module == "io" && matches!(name, "format" | "fwrite") && matches!(arity, 1..=3)
}

pub(crate) fn io_lib_format() -> FunName {
    FunName {
        name: "format".into(),
        arity: 2,
    }
}

/// The runtime writes to these devices itself.
const STANDARD_DEVICES: &[&str] = &["standard_io", "standard_error", "user"];

/// These functions take a device first. For a device that is a process, they
/// call the compiled function of the same name, which speaks the I/O protocol.
pub(crate) fn takes_device(module: &str, name: &str, arity: usize) -> bool {
    matches!(
        (module, name, arity),
        ("io", "put_chars", 2)
            | ("io", "nl", 1)
            | ("io", "format" | "fwrite", 3)
            | ("file", "write", 2)
    )
}

pub(crate) fn is_standard_device(e: &Expr) -> bool {
    matches!(e, Expr::Lit(Literal::Atom(a)) if STANDARD_DEVICES.contains(&a.as_str()))
}

/// The compiled functions that a native one calls.
pub(crate) fn native_edges(module: &str, fun: &FunName) -> Vec<Edge> {
    let mut out = Vec::new();
    if is_io_format(module, &fun.name, fun.arity) {
        out.push(Edge::Remote("io_lib".into(), io_lib_format()));
    }
    if takes_device(module, &fun.name, fun.arity) {
        out.push(Edge::Compiled(module.into(), fun.clone()));
    }
    if module == "code"
        && matches!(
            (fun.name.as_str(), fun.arity),
            ("lib_dir" | "priv_dir" | "where_is_file", 1)
        )
    {
        out.push(Edge::Applications("files".into()));
    }
    out
}

/// The functions that start the applications that the first argument names.
pub(crate) fn starts_application(module: &str, name: &str) -> bool {
    matches!(module, "application" | "Elixir.Application")
        && matches!(
            name,
            "start" | "start_boot" | "ensure_started" | "ensure_all_started"
        )
}

/// The functions that read the environment of the application that the first
/// argument names.
pub(crate) fn reads_environment(module: &str, name: &str) -> bool {
    match module {
        "application" | "application_controller" | "Elixir.Application" => matches!(
            name,
            "get_env" | "get_all_env" | "fetch_env" | "fetch_env!" | "compile_env" | "compile_env!"
        ),
        LOGGER | "Elixir.Logger" => name == "add_handlers",
        _ => false,
    }
}

/// The callees of a dynamic call that no other rule finds: the layers of a raw
/// file, and the states of a `gen_statem`.
pub(crate) fn dynamic_edges(module: &str, fun: &FunName) -> Vec<Edge> {
    let callees: &[(&str, &str, usize)] = match (module, fun.name.as_str(), fun.arity) {
        ("raw_file_io", "open", 2) => &[
            ("raw_file_io_list", "open_layer", 3),
            ("raw_file_io_compressed", "open_layer", 3),
            ("raw_file_io_delayed", "open_layer", 3),
        ],
        ("raw_file_io_delayed", "open_layer", 3) => &[
            ("raw_file_io_delayed", "init", 1),
            ("raw_file_io_delayed", "callback_mode", 0),
            ("raw_file_io_delayed", "opening", 3),
            ("raw_file_io_delayed", "opened", 3),
            ("raw_file_io_delayed", "terminate", 3),
        ],
        ("application_controller", "prim_consult", 1) => {
            return vec![Edge::Applications("files".into())]
        }
        ("application_controller", ..) => return vec![Edge::Applications("rows".into())],
        // The default handler. Only data names it.
        ("Elixir.Mana.Logger", "start", 0) => &[("logger_std_h", "log", 2)],
        // The device calls the function that the request names.
        ("io", "fread", 2 | 3) => &[("io_lib", "fread", 3)],
        _ => &[],
    };
    let edge = |&(module, name, arity): &(&str, &str, usize)| {
        let name = name.to_string();
        Edge::Remote(module.to_string(), FunName { name, arity })
    };
    callees.iter().map(edge).collect()
}

/// The callbacks that a function calls through a variable, in any module.
pub(crate) fn dynamic_callbacks(module: &str, fun: &FunName) -> Vec<(String, usize)> {
    let callbacks: &[(&str, usize)] = match (module, fun.name.as_str()) {
        ("gen_event", "server_update") => &[("handle_event", 2), ("handle_info", 2)],
        ("logger_olp", "try_callback_call" | "notify") => &[
            ("handle_call", 3),
            ("handle_cast", 2),
            ("handle_info", 2),
            ("handle_load", 2),
            ("notify", 2),
            ("reset_state", 1),
            ("terminate", 2),
        ],
        ("logger_server", "call_h") => &[
            ("adding_handler", 1),
            ("changing_config", 2),
            ("changing_config", 3),
            ("removing_handler", 1),
        ],
        // The environment of `logger` names the translators.
        ("Elixir.Logger.Utils", "translator") => &[("translate", 4)],
        _ => &[],
    };
    let owned = |&(name, arity): &(&str, usize)| (name.to_string(), arity);
    callbacks.iter().map(owned).collect()
}

/// What codegen supports in each BIF module. A call of another function is
/// unsupported, also if codegen has a case for it.
pub(crate) const NATIVE_FUNS: &[(&str, &[(&str, &[usize])])] = &[
    (
        "erlang",
        &[
            ("+", &[1, 2]),
            ("-", &[1, 2]),
            ("*", &[2]),
            ("div", &[2]),
            ("rem", &[2]),
            ("<", &[2]),
            ("=<", &[2]),
            (">", &[2]),
            (">=", &[2]),
            ("==", &[2]),
            ("/=", &[2]),
            ("=:=", &[2]),
            ("=/=", &[2]),
            ("/", &[2]),
            ("band", &[2]),
            ("bor", &[2]),
            ("bxor", &[2]),
            ("bnot", &[1]),
            ("bsl", &[2]),
            ("bsr", &[2]),
            ("float", &[1]),
            ("trunc", &[1]),
            ("round", &[1]),
            ("floor", &[1]),
            ("ceil", &[1]),
            ("float_to_binary", &[1, 2]),
            ("float_to_list", &[1, 2]),
            ("binary_to_float", &[1]),
            ("list_to_float", &[1]),
            ("abs", &[1]),
            ("min", &[2]),
            ("max", &[2]),
            ("and", &[2]),
            ("or", &[2]),
            ("xor", &[2]),
            ("not", &[1]),
            ("is_integer", &[1]),
            ("is_atom", &[1]),
            ("is_pid", &[1]),
            ("is_reference", &[1]),
            ("is_list", &[1]),
            ("is_boolean", &[1]),
            ("is_tuple", &[1]),
            ("is_float", &[1]),
            ("is_function", &[1, 2]),
            ("is_number", &[1]),
            ("is_binary", &[1]),
            ("is_bitstring", &[1]),
            ("is_map", &[1]),
            ("term_to_binary", &[1, 2]),
            ("binary_to_term", &[1, 2]),
            ("term_to_iovec", &[1]),
            ("bump_reductions", &[1]),
            ("is_builtin", &[3]),
            ("list_to_pid", &[1]),
            ("external_size", &[1, 2]),
            ("phash", &[2]),
            ("phash2", &[1, 2]),
            ("iolist_size", &[1]),
            ("decode_packet", &[3]),
            ("byte_size", &[1]),
            ("bit_size", &[1]),
            ("size", &[1]),
            ("binary_part", &[2, 3]),
            ("binary_to_integer", &[1, 2]),
            ("list_to_integer", &[1, 2]),
            ("integer_to_binary", &[1, 2]),
            ("integer_to_list", &[1, 2]),
            ("pid_to_list", &[1]),
            ("ref_to_list", &[1]),
            ("fun_to_list", &[1]),
            ("port_to_list", &[1]),
            ("list_to_tuple", &[1]),
            ("tuple_to_list", &[1]),
            ("split_binary", &[2]),
            ("list_to_atom", &[1]),
            ("list_to_existing_atom", &[1]),
            ("atom_to_list", &[1]),
            ("binary_to_list", &[1, 3]),
            ("bitstring_to_list", &[1]),
            ("list_to_binary", &[1]),
            ("list_to_bitstring", &[1]),
            ("iolist_to_binary", &[1]),
            ("atom_to_binary", &[1, 2]),
            ("binary_to_atom", &[1, 2]),
            ("binary_to_existing_atom", &[1, 2]),
            ("map_size", &[1]),
            ("map_get", &[2]),
            ("is_map_key", &[2]),
            ("element", &[2]),
            ("tuple_size", &[1]),
            ("hd", &[1]),
            ("tl", &[1]),
            ("setelement", &[3]),
            ("append_element", &[2]),
            ("insert_element", &[3]),
            ("delete_element", &[2]),
            ("make_tuple", &[2, 3]),
            ("length", &[1]),
            ("++", &[2]),
            ("--", &[2]),
            ("append", &[2]),
            ("subtract", &[2]),
            ("display", &[1]),
            ("display_string", &[1, 2]),
            ("raise", &[3]),
            ("self", &[0]),
            ("spawn", &[1, 3]),
            ("make_ref", &[0]),
            ("link", &[1]),
            ("unlink", &[1]),
            ("monitor", &[2, 3]),
            ("demonitor", &[1, 2]),
            ("spawn_link", &[1, 3]),
            ("spawn_monitor", &[1, 3]),
            ("process_flag", &[2, 3]),
            ("system_flag", &[2]),
            ("exit", &[1, 2]),
            ("!", &[2]),
            ("send", &[2, 3]),
            ("apply", &[2, 3]),
            ("spawn_opt", &[2, 4]),
            ("put", &[2]),
            ("get", &[0, 1]),
            ("erase", &[0, 1]),
            ("register", &[2]),
            ("whereis", &[1]),
            ("unregister", &[1]),
            ("process_info", &[1, 2]),
            ("processes", &[0]),
            ("registered", &[0]),
            ("group_leader", &[0, 2]),
            ("alias", &[0, 1]),
            ("unalias", &[1]),
            ("send_after", &[3, 4]),
            ("start_timer", &[3, 4]),
            ("cancel_timer", &[1, 2]),
            ("read_timer", &[1, 2]),
            ("match_spec_test", &[3]),
            ("monotonic_time", &[0, 1]),
            ("system_time", &[0, 1]),
            ("convert_time_unit", &[3]),
            ("get_module_info", &[1, 2]),
            ("module_loaded", &[1]),
            ("unique_integer", &[0, 1]),
            ("get_keys", &[0, 1]),
            ("hibernate", &[0, 3]),
            ("is_record", &[2, 3]),
            ("fun_info", &[1, 2]),
            ("fun_info_mfa", &[1]),
            ("is_process_alive", &[1]),
            ("make_fun", &[3]),
            ("function_exported", &[3]),
            ("system_info", &[1]),
            ("memory", &[0, 1]),
            ("statistics", &[1]),
            ("garbage_collect", &[0, 1]),
            ("yield", &[0]),
            ("is_port", &[1]),
            ("node", &[0, 1]),
            ("nodes", &[0, 1]),
            ("is_alive", &[0]),
            ("error", &[1, 2, 3]),
            ("throw", &[1]),
            ("nif_error", &[1, 2]),
            ("halt", &[0, 1, 2]),
            ("iolist_to_iovec", &[1]),
            ("md5", &[1]),
            ("md5_init", &[0]),
            ("md5_update", &[2]),
            ("md5_final", &[1]),
            ("crc32", &[1, 2]),
            ("crc32_combine", &[3]),
            ("adler32", &[1, 2]),
            ("adler32_combine", &[3]),
            ("open_port", &[2]),
            ("port_close", &[1]),
            ("port_command", &[2, 3]),
            ("port_connect", &[2]),
            ("port_info", &[1, 2]),
            ("ports", &[0]),
            ("date", &[0]),
            ("time", &[0]),
            ("now", &[0]),
            ("timestamp", &[0]),
            ("time_offset", &[0, 1]),
            ("localtime", &[0]),
            ("universaltime", &[0]),
            ("posixtime_to_universaltime", &[1]),
            ("universaltime_to_posixtime", &[1]),
            ("universaltime_to_localtime", &[1]),
            ("localtime_to_universaltime", &[1, 2]),
            ("dt_spread_tag", &[1]),
            ("dt_restore_tag", &[1]),
        ],
    ),
    (
        "maps",
        &[
            ("get", &[2]),
            ("find", &[2]),
            ("put", &[3]),
            ("is_key", &[2]),
            ("remove", &[2]),
            ("merge", &[2]),
            ("from_list", &[1]),
            ("keys", &[1]),
            ("values", &[1]),
            ("update", &[3]),
            ("take", &[2]),
            ("with", &[2]),
            ("without", &[2]),
            ("update_with", &[3, 4]),
            ("merge_with", &[3]),
            ("from_keys", &[2]),
        ],
    ),
    (
        "re",
        &[
            ("version", &[0]),
            ("run", &[2, 3]),
            ("compile", &[1, 2]),
            ("import", &[1]),
            ("inspect", &[2]),
        ],
    ),
    (
        "math",
        &[
            ("sqrt", &[1]),
            ("pow", &[2]),
            ("log", &[1]),
            ("log2", &[1]),
            ("log10", &[1]),
            ("exp", &[1]),
            ("sin", &[1]),
            ("cos", &[1]),
            ("tan", &[1]),
            ("asin", &[1]),
            ("acos", &[1]),
            ("atan", &[1]),
            ("atan2", &[2]),
            ("fmod", &[2]),
            ("pi", &[0]),
            ("floor", &[1]),
            ("ceil", &[1]),
            ("sinh", &[1]),
            ("cosh", &[1]),
            ("tanh", &[1]),
            ("asinh", &[1]),
            ("acosh", &[1]),
            ("atanh", &[1]),
            ("erf", &[1]),
            ("erfc", &[1]),
            ("tau", &[0]),
        ],
    ),
    (
        "zlib",
        &[
            ("open", &[0]),
            ("close", &[1]),
            ("inflateInit", &[1, 2]),
            ("deflateInit", &[1, 2, 6]),
            ("deflate", &[2, 3]),
            ("inflate", &[2]),
            ("safeInflate", &[2]),
            ("inflateReset", &[1]),
            ("deflateReset", &[1]),
            ("inflateEnd", &[1]),
            ("deflateEnd", &[1]),
            ("gzip", &[1]),
            ("gunzip", &[1]),
            ("compress", &[1]),
            ("zip", &[1]),
            ("uncompress", &[1]),
            ("unzip", &[1]),
        ],
    ),
    (
        "ets",
        &[
            ("new", &[2]),
            ("give_away", &[3]),
            ("info", &[1, 2]),
            ("internal_request_all", &[0]),
            ("rename", &[2]),
            ("setopts", &[2]),
            ("safe_fixtable", &[2]),
            ("whereis", &[1]),
            ("first", &[1]),
            ("last", &[1]),
            ("next", &[2]),
            ("prev", &[2]),
            ("first_lookup", &[1]),
            ("last_lookup", &[1]),
            ("next_lookup", &[2]),
            ("prev_lookup", &[2]),
            ("slot", &[2]),
            ("insert", &[2]),
            ("insert_new", &[2]),
            ("lookup", &[2]),
            ("lookup_element", &[3, 4]),
            ("update_element", &[3, 4]),
            ("update_counter", &[3, 4]),
            ("member", &[2]),
            ("take", &[2]),
            ("delete", &[1, 2]),
            ("delete_object", &[2]),
            ("internal_delete_all", &[2]),
            ("match", &[1, 2, 3]),
            ("match_object", &[1, 2, 3]),
            ("select", &[1, 2, 3]),
            ("select_reverse", &[1, 2, 3]),
            ("select_count", &[2]),
            ("select_replace", &[2]),
            ("internal_select_delete", &[2]),
            ("match_spec_compile", &[1]),
            ("match_spec_run_r", &[3]),
            ("is_compiled_ms", &[1]),
        ],
    ),
    (
        "code",
        &[
            ("root_dir", &[0]),
            ("lib_dir", &[0, 1]),
            ("priv_dir", &[1]),
            ("where_is_file", &[1]),
            ("ensure_modules_loaded", &[1]),
            ("ensure_loaded", &[1]),
            ("is_loaded", &[1]),
            ("which", &[1]),
        ],
    ),
    (
        "persistent_term",
        &[
            ("put", &[2]),
            ("put_new", &[2]),
            ("get", &[0, 1, 2]),
            ("erase", &[1]),
            ("info", &[0]),
        ],
    ),
    (
        "unicode",
        &[
            ("characters_to_binary", &[1, 2, 3]),
            ("characters_to_list", &[1, 2]),
        ],
    ),
    (
        "crypto",
        &[
            ("strong_rand_bytes", &[1]),
            ("hash", &[2]),
            ("hash_xof", &[3]),
            ("hash_init", &[1]),
            ("hash_update", &[2]),
            ("hash_final", &[1]),
            ("hash_info", &[1]),
            ("hash_equals", &[2]),
            ("supports", &[1]),
            ("mac", &[4]),
            ("macN", &[5]),
            ("mac_init", &[3]),
            ("mac_update", &[2]),
            ("mac_final", &[1]),
            ("mac_finalN", &[2]),
            ("exor", &[2]),
            ("pbkdf2_hmac", &[5]),
        ],
    ),
    (
        "gen_tcp",
        &[
            ("connect", &[3, 4]),
            ("listen", &[2]),
            ("accept", &[1, 2]),
            ("recv", &[2, 3]),
            ("send", &[2]),
            ("close", &[1]),
            ("shutdown", &[2]),
            ("controlling_process", &[2]),
        ],
    ),
    (
        "inet",
        &[
            ("setopts", &[2]),
            ("peername", &[1]),
            ("sockname", &[1]),
            ("port", &[1]),
            ("getstat", &[1, 2]),
            ("getopts", &[2]),
            ("gethostname", &[0]),
        ],
    ),
    (
        "init",
        &[
            ("get_arguments", &[0]),
            ("get_argument", &[1]),
            ("get_plain_arguments", &[0]),
            ("stop", &[0, 1]),
        ],
    ),
    (
        "io",
        &[
            ("put_chars", &[1, 2]),
            ("printable_range", &[0]),
            ("nl", &[0, 1]),
            ("format", &[1, 2, 3]),
            ("fwrite", &[1, 2, 3]),
        ],
    ),
    (
        "timer",
        &[
            // On BEAM it starts the server under `kernel_sup`.
            ("start", &[0]),
        ],
    ),
    (
        "file",
        &[
            ("read_file", &[1, 2]),
            ("write_file", &[2]),
            ("write", &[2]),
            ("sendfile", &[5]),
        ],
    ),
    (
        "erts_internal",
        &[
            ("map_next", &[3]),
            ("cmp_term", &[2]),
            ("list_to_integer", &[2]),
            ("atomics_new", &[2]),
            ("counters_new", &[1]),
            ("counters_get", &[2]),
            ("counters_add", &[3]),
            ("counters_put", &[3]),
            ("counters_info", &[1]),
        ],
    ),
    (
        "net_kernel",
        &[("dflag_unicode_io", &[1]), ("monitor_nodes", &[1, 2])],
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codegen_supports_every_native_fun() {
        let context = Context::create();
        let (gc_set, raise_set) = (GcSet::default(), GcSet::default());
        let cg = Cg::new(&context, "m", &gc_set, &raise_set);
        for (module, funs) in NATIVE_FUNS {
            for (name, arities) in *funs {
                for &arity in *arities {
                    let fun = FunName {
                        name: name.to_string(),
                        arity,
                    };
                    cg.export_natives(&BTreeSet::from([(module.to_string(), fun)]))
                        .unwrap();
                    assert!(
                        cg.module.get_function("mana_rt_unsupported").is_none(),
                        "{module}:{name}/{arity}"
                    );
                }
            }
        }
        cg.module.verify().unwrap();
    }
}
