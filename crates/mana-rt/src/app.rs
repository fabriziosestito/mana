//! What `application_controller` of OTP reads outside of the closed world on
//! BEAM. The controller, the masters and `application` are compiled.
//!
//! `mix mana.compile` generates the module `Mana.Applications`. It holds the
//! rows of the table `ac_tab` for the applications that run from the start, and
//! the data of the `.app` files.

use super::*;
use crate::etf::{etf_decode, EtfDec};

/// The data of a `.app` file. The terms never move.
struct AppFile {
    name: u64,
    /// The directory on the machine of the build, a binary.
    dir: u64,
    props: u64,
}

/// The term that a function of `Mana.Applications` returns in the external term
/// format. The program contains the function if it can use the term.
fn embedded(ctx: &mut ProcCtx, function: &[u8]) -> Option<u64> {
    let module = atom_intern(b"Elixir.Mana.Applications");
    let function = atom_intern(function);
    exports().get(&(module, function, 0))?;
    let binary = mana_rt_apply3(ctx, module, function, NIL);
    let bytes = bin_bytes(ctx, binary).to_vec();
    let mut dec = EtfDec {
        buf: &bytes,
        pos: 1,
    };
    let (mut heap, []) = Heap::enter(ctx.into(), []);
    let term = etf_decode(&mut heap, &mut dec, false).expect("the generated module has valid data");
    Some(unsafe { heap.ret(term).raw() })
}

/// Creates the table of the controller. `application:get_env` reads it in a
/// program that has no controller too.
pub(crate) fn seed_ac_tab(ctx: &mut ProcCtx) {
    let tab = atom_intern(b"ac_tab");
    add_public_table(Term::atom(b"ac_tab"));
    if let Some(rows) = embedded(ctx, b"rows") {
        ets_insert_raw(ctx, tab, rows);
    }
}

/// Nothing may allocate a term from the nursery or suspend while it holds this
/// lock.
static APP_FILES: Mutex<Option<Vec<AppFile>>> = Mutex::new(None);

/// Reads `[{App, Dir, Props}]` at the first use. `name` is an atom.
fn with_app_file<T>(ctx: &mut ProcCtx, name: u64, f: impl FnOnce(&AppFile) -> T) -> Option<T> {
    if APP_FILES.lock().is_none() {
        let files = embedded(ctx, b"files").map(|t| Block::copy(t).leak());
        let files = files.and_then(list_elems).unwrap_or_default();
        let files = files.into_iter().filter_map(|t| match tuple_elems(t) {
            Some(&[name, dir, props]) => Some(AppFile { name, dir, props }),
            _ => None,
        });
        let files = files.collect();
        APP_FILES.lock().get_or_insert(files);
    }
    let files = APP_FILES.lock();
    files.iter().flatten().find(|file| file.name == name).map(f)
}

/// The directory of an application, a binary that never moves.
pub(crate) fn app_dir(ctx: &mut ProcCtx, app: u64) -> Option<u64> {
    with_app_file(ctx, app, |file| file.dir)
}

/// The application that the `.app` file belongs to.
fn app_of_file(path: u64) -> Option<u64> {
    let mut text = Vec::new();
    chardata_flatten(path, &mut text).ok()?;
    let name = text.rsplit(|&b| b == b'/').next()?;
    Some(atom_intern(name.strip_suffix(b".app")?))
}

/// `code:where_is_file/1`. The program has no other files than `.app` files.
#[no_mangle]
pub extern "C" fn mana_rt_code_where_is_file(ctx: *mut ProcCtx, file: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let app = app_of_file(file);
    let Some((app, dir)) = app.and_then(|app| Some((app, app_dir(ctx, app)?))) else {
        return atom_intern(b"non_existing");
    };
    let path = [bin_bytes(ctx, dir), b"/ebin/", atom_bytes(app), b".app"].concat();
    bytes_to_charlist(ctx, &path)
}

/// `application_controller:prim_consult/1`
#[no_mangle]
pub extern "C" fn mana_rt_app_consult(ctx: *mut ProcCtx, path: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let app = app_of_file(path);
    let file = app.and_then(|app| Some((app, with_app_file(ctx, app, |file| file.props)?)));
    let Some((app, props)) = file else {
        let reason = [atom_error(), atom_intern(b"enoent")].map(Promoted::immediate);
        return shared_tuple(ctx, &reason).term();
    };
    let props = promote_term(ctx, props);
    let fields = [atom_intern(b"application"), app].map(Promoted::immediate);
    let spec = shared_tuple(ctx, &[fields[0], fields[1], props]);
    let specs = shared_list(ctx, &[spec]);
    shared_tuple(ctx, &[Promoted::immediate(known().ok), specs]).term()
}
