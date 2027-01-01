//! LLVM codegen for Core Erlang.
//!
//! The mana-rt crate docs explain the term representation. The `mana-abi`
//! crate defines its tags and kinds. A term is an i64 word here.
//!
//! # Modules
//!
//! `lib.rs` holds the `Cg` struct, the re-export of the shared `mana-abi`
//! constants, and shared small types. `driver.rs` holds `compile_program`, the
//! object cache, and the action key. `effects.rs` holds the may-GC and
//! may-raise analysis and its condensers. `reach.rs` holds reachability and
//! the native manifest. `natives.rs` holds the functions of the partly native
//! modules. `summary.rs` holds the analysis
//! summaries (`<cache>/summary/`). The `cg/` directory holds the code
//! emitters: `abi.rs`, `statics.rs`, `frame.rs`, `exc.rs`, `module.rs`,
//! `expr.rs`, `closure.rs`, `fun_origin.rs`, `arith.rs`, `case.rs`, `pattern.rs`,
//! `binary.rs`, `bif.rs`, `bif_erlang.rs`, `bif_erlang_proc.rs`,
//! `bif_native.rs`, `maps.rs`, and `zip.rs`.
//!
//! # Process-context ABI
//!
//! Every compiled function takes `ctx: ptr` (the mana-rt `ProcCtx`) as its
//! first argument. Codegen touches ctx at words 0 and 1 (the nursery bump),
//! 2 (`roots_head`), 3 and 4 (the pending exception), 5 (reductions), and 6
//! (`argv_spill`). An allocation bumps the nursery pointer inline. If the
//! nursery is full, it calls `mana_rt_alloc_slow(ctx, n)`, which runs a moving
//! collection.
//!
//! # GC roots: effect analysis, frames, and spills
//!
//! A term held in an SSA register is invalid after any *GC point*. A GC
//! point is an allocation, a yield, or a call that can reach one of them.
//! Three layers keep this sound:
//!
//! 1. A whole-program **may-GC analysis** (a fixpoint over the call graph).
//!    Functions whose bodies cannot reach a GC point get **no frame and no
//!    spills**. A BIF counts as a GC point unless `bif_may_gc` or
//!    `erlang_never_gc` in `effects.rs` lists it as safe.
//! 2. Framed functions alloca a root frame `[prev, len, slots...]`. They
//!    link it into `ctx.roots_head` on entry. They unlink it before every
//!    return, also before tail calls. A zero slot is empty. All named
//!    variables live in slots. A read loads the slot. A bind stores to it.
//! 3. Codegen spills intermediates **structurally**. It roots a sibling
//!    value only if the evaluation of a later sibling contains a GC point.
//!    It always roots the children of an allocation (tuple/cons/closure),
//!    because the allocation itself is a GC point. Call arguments that a
//!    callee consumes need no root across that call. The callee roots its
//!    own params.
//!    TODO(liveness): per-variable liveness to shrink frames further.
//!
//! A program is one or more Core Erlang modules. Codegen compiles them to
//! one object file per module. Atoms in the source are `linkonce_odr`
//! globals. The linker deduplicates them. Closures are
//! lambda-lifted in closure-passing style. The lifted signature is
//! `(ctx, args..., closure)`.
//!
//! Tail calls are guaranteed: a uniform `tailcc` prototype plus `musttail`
//! (see NREG).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module as LlvmModule};
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine,
};
use inkwell::types::{BasicMetadataTypeEnum, FunctionType, IntType, PointerType};
use inkwell::values::LLVMTailCallKind;
use inkwell::values::{
    BasicMetadataValueEnum, BasicValue, CallSiteValue, FunctionValue, GlobalValue,
    InstructionOpcode, InstructionValue, IntValue, PointerValue, ValueKind,
};
use inkwell::AddressSpace;
use inkwell::AtomicOrdering;
use inkwell::GlobalVisibility;
use inkwell::IntPredicate;
use inkwell::OptimizationLevel;

use mana_syntax::{ApplyTarget, Clause, Expr, Fun, FunName, Literal, MapAssoc, Module, Pattern};

mod summary;
pub use summary::{summarize, ModuleSummary, SUMMARY_FORMAT};

mod cg;
mod driver;
mod effects;
mod natives;
mod reach;

pub use driver::{compile_program, discover_program, CompileStats, ObjCache};
pub use mana_abi::BIF_MODULES;
pub use reach::{set_native_manifest, NativeFn, NativeManifest};

pub(crate) use cg::*;
pub(crate) use effects::*;
pub(crate) use natives::*;
pub(crate) use reach::*;

/// One compilation input. The summary is always present (from the summary
/// cache or freshly computed). The AST is present only if this run parsed
/// the file. On an object-cache miss with `ast` None, codegen reads and
/// parses the file again. The re-read checks `source_hash`. A file that
/// changed during the compile is a hard error.
pub struct ModuleUnit {
    pub path: PathBuf,
    pub source_hash: [u8; 32],
    pub summary: ModuleSummary,
    pub ast: Option<Module>,
}

pub(crate) use mana_abi::*;

pub(crate) type CgResult<T> = Result<T, String>;

pub(crate) type GcSet = HashSet<(String, FunName)>;

#[derive(Clone, Copy)]
pub(crate) enum MemKind {
    Ctx,
    Frame,
    Heap,
}

#[derive(Clone, Copy)]
pub(crate) enum Binding<'ctx> {
    Slot(u64),
    Reg(IntValue<'ctx>),
}

#[derive(Clone, Default)]
pub(crate) struct Scope<'ctx> {
    pub(crate) vars: HashMap<String, Binding<'ctx>>,
    pub(crate) funs: HashMap<FunName, LetrecFun>,
}

/// A letrec function. Its body reads the free variables of the group from the
/// closure of the group.
#[derive(Clone)]
pub(crate) struct LetrecFun {
    /// Index into `Cg::lifted`.
    pub(crate) index: usize,
    /// The variable that holds the closure.
    pub(crate) closure: String,
}

pub(crate) struct Lift {
    pub(crate) f_index: usize,
    pub(crate) params: Vec<String>,
    pub(crate) captures: Vec<String>,
    /// The variable for the closure of the function itself.
    pub(crate) own_closure: Option<String>,
    /// The letrec functions that the body can call.
    pub(crate) funs: Vec<(FunName, LetrecFun)>,
    pub(crate) body: Expr,
}

pub(crate) struct Cg<'ctx, 'p> {
    pub(crate) ctx: &'ctx Context,
    pub(crate) module: LlvmModule<'ctx>,
    pub(crate) builder: Builder<'ctx>,
    pub(crate) i64t: IntType<'ctx>,
    pub(crate) ptrt: PointerType<'ctx>,
    pub(crate) fns: RefCell<HashMap<FunName, FunctionValue<'ctx>>>,
    pub(crate) atoms: RefCell<HashMap<String, GlobalValue<'ctx>>>,
    pub(crate) lifted: RefCell<Vec<FunctionValue<'ctx>>>,
    pub(crate) pending: RefCell<Vec<Lift>>,
    pub(crate) lift_counter: Cell<u32>,
    /// The letrec functions of the module. A call of one may collect.
    pub(crate) letrec_funs: RefCell<HashSet<FunName>>,
    pub(crate) module_name: String,
    /// `None` in a lifted function.
    pub(crate) cur_fun: RefCell<Option<FunName>>,
    pub(crate) gc_set: &'p GcSet,
    pub(crate) raise_set: &'p GcSet,
    pub(crate) tbaa_kind: u32,
    pub(crate) tbaa_ctx: inkwell::values::MetadataValue<'ctx>,
    pub(crate) tbaa_frame: inkwell::values::MetadataValue<'ctx>,
    pub(crate) tbaa_heap: inkwell::values::MetadataValue<'ctx>,
    pub(crate) cur_ctx: Cell<Option<PointerValue<'ctx>>>,
    pub(crate) cur_frame: Cell<Option<PointerValue<'ctx>>>,
    pub(crate) reason_alloc: Cell<bool>,
    pub(crate) static_bytes_count: Cell<usize>,
    pub(crate) exports: RefCell<Vec<(FunName, FunctionValue<'ctx>)>>,
    pub(crate) missing: RefCell<HashSet<String>>,
    pub(crate) warnings: RefCell<Vec<String>>,
    /// The export table entries of the native functions: the function, its C
    /// wrapper, and its fun code.
    pub(crate) native_exports:
        RefCell<Vec<(String, FunName, FunctionValue<'ctx>, FunctionValue<'ctx>)>>,
    pub(crate) fun_origins: RefCell<FunOrigins<'ctx>>,
    /// The list that `module_info(attributes)` returns for the module.
    pub(crate) attributes: Cell<Option<IntValue<'ctx>>>,
    pub(crate) is_entry_module: Cell<bool>,
    pub(crate) servers: RefCell<Vec<&'static Server>>,
    pub(crate) handlers: RefCell<Vec<BasicBlock<'ctx>>>,
    pub(crate) propagate_bb: Cell<Option<BasicBlock<'ctx>>>,
    pub(crate) var_slots: RefCell<HashMap<String, u64>>,
    pub(crate) next_slot: Cell<u64>,
    pub(crate) peak_slot: Cell<u64>,
    /// The end of the temporary slots that can hold a term. It can be too low
    /// after a branch, which only delays the release of a term.
    pub(crate) used_slot: Cell<u64>,
    /// The slots of variables that can hold a term here.
    pub(crate) filled_slots: RefCell<BTreeSet<u64>>,
    pub(crate) liveness: RefCell<Liveness>,
    /// The operands that `patch_frame` writes.
    pub(crate) frame_alloca: Cell<Option<InstructionValue<'ctx>>>,
    pub(crate) frame_memset: Cell<Option<InstructionValue<'ctx>>>,
    pub(crate) frame_len_store: Cell<Option<InstructionValue<'ctx>>>,
    pub(crate) frame_skip: Cell<u64>,
}

pub(crate) enum Rooted<'ctx> {
    Slot(u64),
    Val(IntValue<'ctx>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DiscKey {
    Word(u64),
    Byte0(u8),
}

pub(crate) enum CaseVals<'ctx> {
    Ssa(Vec<IntValue<'ctx>>),
    Slots(Vec<u64>),
}

pub(crate) struct SegSpec {
    pub(crate) little: bool,
    pub(crate) signed: bool,
    pub(crate) kind: SegKind,
}

pub(crate) enum SegKind {
    Int {
        size: SegSize,
    },
    Bin {
        size: SegSize,
    },
    /// `size` is 16, 32 or 64 bits, or `Dyn` for any other size.
    Float {
        size: SegSize,
    },
    Utf {
        width: UtfWidth,
    },
}

/// The bits of a code unit.
#[derive(Clone, Copy)]
pub(crate) enum UtfWidth {
    Utf8 = 8,
    Utf16 = 16,
    Utf32 = 32,
}

pub(crate) enum SegSize {
    Bits(u64),
    /// The rest of the binary, in units of so many bits.
    All {
        unit: u64,
    },
    Dyn {
        size: Expr,
        unit: u64,
    },
}

impl SegKind {
    pub(crate) fn allocates(&self) -> bool {
        matches!(self, SegKind::Bin { .. })
    }
    /// None for a size that only the run time knows.
    pub(crate) fn const_bits(&self) -> Option<u64> {
        match self.size()? {
            SegSize::Bits(bits) => Some(*bits),
            _ => None,
        }
    }
    pub(crate) fn size(&self) -> Option<&SegSize> {
        match self {
            SegKind::Int { size } | SegKind::Bin { size } | SegKind::Float { size } => Some(size),
            SegKind::Utf { .. } => None,
        }
    }
    /// The size and the unit of a segment whose size is an expression.
    pub(crate) fn dyn_size(&self) -> Option<(&Expr, u64)> {
        match self.size()? {
            SegSize::Dyn { size, unit } => Some((size, *unit)),
            _ => None,
        }
    }
    /// Whether the segment always has a whole number of bytes.
    fn is_whole(&self) -> bool {
        match (self, self.size()) {
            (_, Some(SegSize::Bits(bits))) => bits.is_multiple_of(8),
            (SegKind::Int { .. }, Some(SegSize::Dyn { unit, .. })) => unit.is_multiple_of(8),
            _ => true,
        }
    }
}

/// The offset of a segment in its byte, or None if only the run time knows it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct BitPhase(pub(crate) Option<u64>);

impl BitPhase {
    pub(crate) const START: BitPhase = BitPhase(Some(0));

    pub(crate) fn after(self, kind: &SegKind) -> BitPhase {
        BitPhase(match (self.0, kind.const_bits()) {
            (Some(phase), Some(bits)) => Some((phase + bits) % 8),
            (Some(phase), None) if kind.is_whole() => Some(phase),
            _ => None,
        })
    }
}

pub(crate) fn mangle(module: &str, f: &FunName) -> String {
    format!("mn_{}_{}_{}", sanitize(module), sanitize(&f.name), f.arity)
}

/// Distinct names have distinct results. The result never holds `_` or `.`,
/// which separate the parts of a symbol.
pub(crate) fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_string()
            } else {
                format!("${:x}$", c as u32)
            }
        })
        .collect()
}

pub(crate) fn be(e: inkwell::builder::BuilderError) -> String {
    format!("LLVM builder: {}", e)
}

pub(crate) fn call_result(
    call: CallSiteValue<'_>,
) -> CgResult<inkwell::values::BasicValueEnum<'_>> {
    match call.try_as_basic_value() {
        ValueKind::Basic(v) => Ok(v),
        ValueKind::Instruction(_) => Err("call to void function used as a value".into()),
    }
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn new(
        ctx: &'ctx Context,
        module_name: &str,
        gc_set: &'p GcSet,
        raise_set: &'p GcSet,
    ) -> Self {
        let module = ctx.create_module(module_name);
        let i64t = ctx.i64_type();
        let root = ctx.metadata_node(&[ctx.metadata_string("mana-tbaa").into()]);
        let mk_tag = |name: &str| {
            let ty = ctx.metadata_node(&[
                ctx.metadata_string(name).into(),
                root.into(),
                i64t.const_zero().into(),
            ]);
            ctx.metadata_node(&[ty.into(), ty.into(), i64t.const_zero().into()])
        };
        let tbaa_ctx = mk_tag("procctx");
        let tbaa_frame = mk_tag("gcframe");
        let tbaa_heap = mk_tag("heap");
        Cg {
            ctx,
            module,
            builder: ctx.create_builder(),
            i64t: ctx.i64_type(),
            ptrt: ctx.ptr_type(AddressSpace::default()),
            fns: Default::default(),
            atoms: Default::default(),
            lifted: Default::default(),
            pending: Default::default(),
            lift_counter: Cell::new(0),
            letrec_funs: RefCell::default(),
            module_name: module_name.to_string(),
            gc_set,
            raise_set,
            tbaa_kind: ctx.get_kind_id("tbaa"),
            tbaa_ctx,
            tbaa_frame,
            tbaa_heap,
            cur_ctx: Cell::new(None),
            cur_frame: Cell::new(None),
            reason_alloc: Cell::new(false),
            static_bytes_count: Cell::new(0),
            exports: RefCell::new(Vec::new()),
            missing: RefCell::new(HashSet::new()),
            warnings: RefCell::new(Vec::new()),
            native_exports: RefCell::new(Vec::new()),
            fun_origins: RefCell::default(),
            attributes: Cell::new(None),
            is_entry_module: Cell::new(false),
            servers: RefCell::new(Vec::new()),
            handlers: RefCell::new(Vec::new()),
            propagate_bb: Cell::new(None),
            cur_fun: Default::default(),
            var_slots: Default::default(),
            next_slot: Cell::new(0),
            peak_slot: Cell::new(0),
            used_slot: Cell::new(0),
            filled_slots: RefCell::default(),
            liveness: RefCell::default(),
            frame_alloca: Cell::new(None),
            frame_memset: Cell::new(None),
            frame_len_store: Cell::new(None),
            frame_skip: Cell::new(0),
        }
    }

    /// With the C convention, a callee that takes >6 integer args gets
    /// stack-passed arguments. LLVM does NOT honor a `tail` hint on such a
    /// call. The call stays a real call.
    pub(crate) const TAILCC: u32 = 18;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_functions_have_distinct_symbols() {
        let sym = |module: &str, name: &str| {
            mangle(
                module,
                &FunName {
                    name: name.into(),
                    arity: 0,
                },
            )
        };
        assert_ne!(sym("m", "é91"), sym("m", "\u{e991}"));
        assert_ne!(sym("a", "x5f_b"), sym("a_x5f", "b"));
        assert_ne!(sym("a_", "b"), sym("a", "_b"));
        assert_ne!(sym("m", "$e9$"), sym("m", "é"));
    }
}
