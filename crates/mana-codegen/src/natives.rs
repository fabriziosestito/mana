use crate::*;

/// BIF modules where only the functions in `NATIVE_FUNS` are native. The rest
/// is compiled from the beam.
pub(crate) const PARTIAL_MODULES: &[&str] = &["maps", "io"];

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

/// What the runtime implements in each partial module.
pub(crate) const NATIVE_FUNS: &[(&str, &[(&str, &[usize])])] = &[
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
        "io",
        &[
            ("put_chars", &[1, 2]),
            ("printable_range", &[0]),
            ("nl", &[0, 1]),
            ("format", &[1, 2, 3]),
            ("fwrite", &[1, 2, 3]),
        ],
    ),
];
