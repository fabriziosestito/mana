use crate::*;

/// BIF modules where only the functions in `NATIVE_FUNS` are native. The rest
/// is compiled from the beam.
pub(crate) const PARTIAL_MODULES: &[&str] = &["maps", "io", "erts_internal"];

/// A registered gen_server that an application of BEAM starts. There is no such
/// application here, so the program starts it before the entry if it can reach
/// a function that calls it.
pub(crate) struct Server {
    pub name: &'static str,
    pub module: &'static str,
    /// The argument of `init/1`, an atom. `None` is `[]`.
    pub arg: Option<&'static str>,
    /// The module and the functions that call the server.
    pub clients: (&'static str, &'static [(&'static str, usize)]),
}

pub(crate) const SERVERS: &[Server] = &[Server {
    name: "elixir_config",
    module: "elixir_config",
    arg: Some("elixir_config"),
    clients: (
        "elixir_config",
        &[("put", 2), ("get_and_put", 2), ("update", 2), ("serial", 1)],
    ),
}];

pub(crate) fn is_bif(module: &str, name: &str, arity: usize) -> bool {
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

pub(crate) fn native_arities(module: &str, name: &str) -> &'static [usize] {
    NATIVE_FUNS
        .iter()
        .find(|(m, _)| *m == module)
        .and_then(|(_, funs)| funs.iter().find(|(n, _)| *n == name))
        .map_or(&[], |(_, arities)| arities)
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
    module == "io"
        && matches!(
            (name, arity),
            ("put_chars", 2) | ("nl", 1) | ("format" | "fwrite", 3)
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
    out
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
            ("phash2", &[1, 2]),
            ("iolist_size", &[1]),
            ("decode_packet", &[3]),
            ("byte_size", &[1]),
            ("bit_size", &[1]),
            ("binary_part", &[3]),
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
            ("length", &[1]),
            ("++", &[2]),
            ("--", &[2]),
            ("display", &[1]),
            ("raise", &[3]),
            ("self", &[0]),
            ("spawn", &[1, 3]),
            ("make_ref", &[0]),
            ("link", &[1]),
            ("unlink", &[1]),
            ("monitor", &[2, 3]),
            ("demonitor", &[1, 2]),
            ("spawn_link", &[1, 3]),
            ("spawn_monitor", &[1]),
            ("process_flag", &[2]),
            ("system_flag", &[2]),
            ("exit", &[1, 2]),
            ("!", &[2]),
            ("send", &[2, 3]),
            ("apply", &[2, 3]),
            ("spawn_opt", &[2, 4]),
            ("put", &[2]),
            ("get", &[0, 1]),
            ("erase", &[1]),
            ("register", &[2]),
            ("whereis", &[1]),
            ("unregister", &[1]),
            ("process_info", &[2]),
            ("send_after", &[3, 4]),
            ("start_timer", &[3, 4]),
            ("cancel_timer", &[1, 2]),
            ("monotonic_time", &[0, 1]),
            ("system_time", &[0, 1]),
            ("convert_time_unit", &[3]),
            ("get_module_info", &[1, 2]),
            ("module_loaded", &[1]),
            ("unique_integer", &[0, 1]),
            ("get_keys", &[0]),
            ("hibernate", &[0, 3]),
            ("is_record", &[3]),
            ("fun_info", &[1, 2]),
            ("fun_info_mfa", &[1]),
            ("is_process_alive", &[1]),
            ("make_fun", &[3]),
            ("function_exported", &[3]),
            ("system_info", &[1]),
            ("memory", &[0]),
            ("statistics", &[1]),
            ("garbage_collect", &[0, 1]),
            ("is_port", &[1]),
            ("node", &[0, 1]),
            ("nodes", &[0, 1]),
            ("is_alive", &[0]),
            ("error", &[1, 2, 3]),
            ("throw", &[1]),
            ("nif_error", &[1, 2]),
            ("halt", &[0, 1, 2]),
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
        ],
    ),
    (
        "zlib",
        &[
            ("open", &[0]),
            ("close", &[1]),
            ("inflateInit", &[1, 2]),
            ("deflateInit", &[2, 6]),
            ("deflate", &[2, 3]),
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
            ("info", &[1]),
            ("whereis", &[1]),
            ("first", &[1]),
            ("last", &[1]),
            ("next", &[2]),
            ("prev", &[2]),
            ("tab2list", &[1]),
            ("select", &[2]),
            ("match_delete", &[2]),
            ("insert", &[2]),
            ("insert_new", &[2]),
            ("lookup", &[2]),
            ("match", &[2]),
            ("lookup_element", &[3, 4]),
            ("delete", &[1, 2]),
            ("take", &[2]),
            ("member", &[2]),
            ("delete_object", &[2]),
            ("select_count", &[2]),
            ("select_delete", &[2]),
        ],
    ),
    (
        "application",
        &[
            ("get_env", &[2, 3]),
            ("set_env", &[3, 4]),
            ("get_key", &[2]),
            ("get_all_key", &[1]),
            ("get_application", &[0, 1]),
        ],
    ),
    (
        "code",
        &[
            ("root_dir", &[0]),
            ("lib_dir", &[0, 1]),
            ("priv_dir", &[1]),
            ("ensure_modules_loaded", &[1]),
            ("ensure_loaded", &[1]),
            ("is_loaded", &[1]),
        ],
    ),
    (
        "persistent_term",
        &[("put", &[2]), ("get", &[1, 2]), ("info", &[0])],
    ),
    (
        "unicode",
        &[
            ("characters_to_binary", &[1, 2, 3]),
            ("characters_to_list", &[1, 2]),
            ("characters_to_nfc_list", &[1]),
        ],
    ),
    (
        "crypto",
        &[
            ("strong_rand_bytes", &[1]),
            ("hash", &[2]),
            ("mac", &[4]),
            ("exor", &[2]),
            ("pbkdf2_hmac", &[5]),
            ("hash_equals", &[2]),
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
            ("start", &[0]),
            ("start_link", &[0]),
            ("seconds", &[1]),
            ("minutes", &[1]),
            ("hours", &[1]),
            ("tc", &[1, 2]),
        ],
    ),
    (
        "file",
        &[
            ("read_file", &[1, 2]),
            ("write_file", &[2, 3]),
            ("open", &[2]),
            ("close", &[1]),
            ("read", &[2]),
            ("write", &[2]),
            ("position", &[2]),
            ("delete", &[1]),
            ("rename", &[2]),
            ("make_dir", &[1]),
            ("make_symlink", &[2]),
            ("del_dir", &[1]),
            ("list_dir", &[1]),
            ("list_dir_all", &[1]),
            ("read_file_info", &[1, 2]),
            ("read_link_info", &[1, 2]),
            ("copy", &[2]),
            ("get_cwd", &[0]),
            ("sendfile", &[5]),
        ],
    ),
    (
        "prim_file",
        &[
            ("read_file", &[1, 2]),
            ("write_file", &[2, 3]),
            ("open", &[2]),
            ("close", &[1]),
            ("read", &[2]),
            ("write", &[2]),
            ("position", &[2]),
            ("delete", &[1]),
            ("rename", &[2]),
            ("make_dir", &[1]),
            ("make_symlink", &[2]),
            ("del_dir", &[1]),
            ("list_dir", &[1]),
            ("list_dir_all", &[1]),
            ("read_file_info", &[1, 2]),
            ("read_link_info", &[1, 2]),
            ("copy", &[2]),
            ("get_cwd", &[0]),
        ],
    ),
    // The functions that return `ok` on BEAM, and the two that codegen gives
    // another result.
    (
        "logger",
        &[
            ("allow", &[2]),
            ("get_process_metadata", &[0]),
            ("log", &[2, 3, 4]),
            ("macro_log", &[3, 4, 5]),
            ("alert", &[1, 2, 3]),
            ("critical", &[1, 2, 3]),
            ("debug", &[1, 2, 3]),
            ("emergency", &[1, 2, 3]),
            ("error", &[1, 2, 3]),
            ("info", &[1, 2, 3]),
            ("notice", &[1, 2, 3]),
            ("warning", &[1, 2, 3]),
            ("add_handler", &[3]),
            ("add_handlers", &[1]),
            ("add_handler_filter", &[3]),
            ("add_primary_filter", &[2]),
            ("remove_handler", &[1]),
            ("remove_handler_filter", &[2]),
            ("remove_primary_filter", &[1]),
            ("set_application_level", &[2]),
            ("set_handler_config", &[2, 3]),
            ("set_module_level", &[2]),
            ("set_primary_config", &[1, 2]),
            ("set_process_metadata", &[1]),
            ("unset_application_level", &[1]),
            ("unset_module_level", &[0, 1]),
            ("unset_process_metadata", &[0]),
            ("update_formatter_config", &[2, 3]),
            ("update_handler_config", &[2, 3]),
            ("update_primary_config", &[1]),
            ("update_process_metadata", &[1]),
        ],
    ),
    ("erts_internal", &[("map_next", &[3]), ("cmp_term", &[2])]),
    ("init", &[("get_arguments", &[0]), ("get_argument", &[1])]),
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
