//! The ABI contract between the mana compiler and the mana runtime.
//!
//! Every constant that both sides must agree on lives here, once: term
//! tags, boxed-object kinds, the `ProcCtx` word offsets, the register count
//! of the uniform calling convention, the exception sentinel, the opcode
//! tables of the runtime entry points that take an operation code, and the
//! list of native modules.
//! `mana-rt`, `mana-codegen`, and `mana-native` re-export this crate.
//!
//! A change here changes the emitted code AND the runtime in one commit.
//! The object cache keys on the compiler binary, so a change invalidates
//! every cached object.
//!
//! This crate has no dependencies and no `std` use, so a native package can
//! depend on it without cost.

#![no_std]

pub const TAG_MASK: u64 = 0b111;
/// Boxed pointer. The header word holds the kind (low 8 bits) and the size.
pub const TAG_BOXED: u64 = 0b000;
/// Small integer. The value is `word >> 3`.
pub const TAG_SMALL: u64 = 0b001;
/// Atom: a pointer to a static `{ len: u64, bytes }`.
pub const TAG_ATOM: u64 = 0b010;
/// Nil. The whole word is 3.
pub const NIL: u64 = 0b011;
/// Cons cell: a pointer to `[head, tail]`.
pub const TAG_CONS: u64 = 0b100;
/// The exception sentinel. Never a valid term. A function that raises
/// returns this word after it stores the class and the reason in the ctx.
pub const EXC_SENTINEL: u64 = 0b101;
/// Identifier class. Bit 3 selects: pid `id<<4|0110`, ref `id<<4|1110`.
pub const TAG_PID: u64 = 0b110;
pub const PID_TAG4: u64 = 0b0110;
pub const REF_TAG4: u64 = 0b1110;
/// The GC forwarding marker. Never a valid heap header kind.
pub const TAG_FORWARD: u64 = 0b111;

pub const KIND_TUPLE: u64 = 0;
pub const KIND_FLOAT: u64 = 1;
/// `[header | code_ptr | captures...]`. Header bits 8-15 hold the arity,
/// bits 16 to 62 the capture count, bit 63 `FUN_EXTERNAL`.
pub const KIND_FUN: u64 = 2;
/// Marks `fun M:F/A`. Its two captures are the atoms M and F.
pub const FUN_EXTERNAL: u64 = 1 << 63;

pub const fn fun_captures(header: u64) -> usize {
    ((header & !FUN_EXTERNAL) >> 16) as usize
}
/// `[header(limbs<<9 | sign<<8 | 3) | limbs...]`, normalized.
pub const KIND_BIGNUM: u64 = 3;
/// Map of at most `MAP_FLAT_MAX` keys: `[header(n<<8 | 4) | k1..kn | v1..vn]`,
/// keys in term order.
pub const KIND_MAP: u64 = 4;
/// The most keys of a flat map, as on BEAM. A map with more is a tree.
pub const MAP_FLAT_MAX: usize = 32;
/// Root of a map with more than `MAP_FLAT_MAX` keys:
/// `[header | size (small) | keys | values | children]`. Header bits 8-23 mark
/// the slots that hold a pair, bits 24-39 the slots that hold a child.
pub const KIND_MAP_TREE: u64 = 12;
/// Node below the root: `[header | keys | values | children]`. Never a term of
/// the program.
pub const KIND_MAP_NODE: u64 = 6;
/// The only bit that differs between `KIND_MAP` and `KIND_MAP_TREE`, so
/// `(kind | MAP_TREE_BIT) == KIND_MAP_TREE` tests for both.
pub const MAP_TREE_BIT: u64 = 8;
/// Byte binary: `[header(bytes<<8 | 5) | data words]`.
pub const KIND_BIN: u64 = 5;
/// Sub-binary view: `[header(len<<8 | 13) | parent | offset]`.
/// Set in the header of a `KIND_BIN` that only sub-binaries point to. Its first
/// word is the number of bytes in use, and an append can write after them.
pub const BIN_BUFFER: u64 = 1 << 63;
pub const KIND_SUBBIN: u64 = 13;
/// The only bit that differs between `KIND_BIN` and `KIND_SUBBIN`, so
/// `(kind | SUBBIN_BIT) == KIND_SUBBIN` tests for both.
pub const SUBBIN_BIT: u64 = 8;

/// Nursery bump pointer.
pub const CTX_HEAP_TOP: u64 = 0;
pub const CTX_HEAP_END: u64 = 1;
/// Head of the root-frame chain.
pub const CTX_ROOTS: u64 = 2;
pub const CTX_EXC_CLASS: u64 = 3;
pub const CTX_EXC_REASON: u64 = 4;
pub const CTX_REDUCTIONS: u64 = 5;
/// Per-scheduler argument spill for calls with more than `NREG` arguments.
pub const CTX_ARGV_SPILL: u64 = 6;

/// Register arguments of the uniform `tailcc` prototype: `f(ctx, x0..x4)`.
/// With the ctx this fills the six x86-64 SysV integer registers. A compiled
/// function never has a stack parameter.
pub const NREG: usize = 5;
pub const ARGV_SPILL_WORDS: usize = 256;
/// The word after the argument spill where `mana_rt_apply3_code` and
/// `mana_rt_apply_fun_code` leave the register arguments of a tail call.
pub const ARGV_REGS: u64 = ARGV_SPILL_WORDS as u64;

/// The limit of BEAM. It fits the arity field in the header of a fun.
pub const MAX_ARITY: usize = 255;

/// `mana_rt_arith(ctx, op, a, b)`.
pub const AR_ADD: u64 = 0;
pub const AR_SUB: u64 = 1;
pub const AR_MUL: u64 = 2;
pub const AR_FDIV: u64 = 3;
pub const AR_IDIV: u64 = 4;
pub const AR_REM: u64 = 5;
pub const AR_NEG: u64 = 6;
pub const AR_ABS: u64 = 7;
pub const AR_BAND: u64 = 8;
pub const AR_BOR: u64 = 9;
pub const AR_BXOR: u64 = 10;
pub const AR_BSL: u64 = 11;
pub const AR_BSR: u64 = 12;
pub const AR_BNOT: u64 = 13;

/// `mana_rt_f2i(ctx, mode, x)`.
pub const F2I_TRUNC: u64 = 0;
pub const F2I_ROUND: u64 = 1;
pub const F2I_FLOOR: u64 = 2;
pub const F2I_CEIL: u64 = 3;

/// `mana_rt_math(ctx, op, a, b)`.
pub const M_SQRT: u64 = 0;
pub const M_POW: u64 = 1;
pub const M_LOG: u64 = 2;
pub const M_LOG2: u64 = 3;
pub const M_LOG10: u64 = 4;
pub const M_EXP: u64 = 5;
pub const M_SIN: u64 = 6;
pub const M_COS: u64 = 7;
pub const M_TAN: u64 = 8;
pub const M_ASIN: u64 = 9;
pub const M_ACOS: u64 = 10;
pub const M_ATAN: u64 = 11;
pub const M_ATAN2: u64 = 12;
pub const M_FMOD: u64 = 13;
pub const M_PI: u64 = 14;
pub const M_FLOOR: u64 = 15;
pub const M_CEIL: u64 = 16;
pub const M_SINH: u64 = 17;
pub const M_COSH: u64 = 18;
pub const M_TANH: u64 = 19;
pub const M_ASINH: u64 = 20;
pub const M_ACOSH: u64 = 21;
pub const M_ATANH: u64 = 22;
pub const M_ERF: u64 = 23;
pub const M_ERFC: u64 = 24;
pub const M_TAU: u64 = 25;

/// `mana_rt_lists_keyfind(ctx, key, n, list, mode)`. The mode selects the
/// result for a hit: the tuple, `true`, or `{value, Tuple}`.
pub const KEYFIND_TUPLE: u64 = 0;
pub const KEYFIND_MEMBER: u64 = 1;
pub const KEYFIND_SEARCH: u64 = 2;

/// `mana_rt_binary_match(ctx, bin, pattern, options, mode)`.
pub const BIN_MATCH_FIRST: u64 = 0;
pub const BIN_MATCH_ALL: u64 = 1;

/// The longest `receive ... after` in milliseconds.
pub const MAX_TIMEOUT_MS: u64 = 0xffff_ffff;

/// `mana_rt_tcp(ctx, op, ...)`.
pub const T_CONNECT: u64 = 0;
pub const T_LISTEN: u64 = 1;
pub const T_ACCEPT: u64 = 2;
pub const T_RECV: u64 = 3;
pub const T_SEND: u64 = 4;
pub const T_CLOSE: u64 = 5;
pub const T_SHUTDOWN: u64 = 6;
pub const T_SETOPTS: u64 = 7;
pub const T_PEERNAME: u64 = 8;
pub const T_SOCKNAME: u64 = 9;
pub const T_PORT: u64 = 10;
pub const T_CONTROLLING: u64 = 11;
pub const T_GETSTAT: u64 = 12;
pub const T_GETOPTS: u64 = 13;

/// Modules that the runtime implements natively. The compiler never
/// compiles them from beams and never follows them as dependencies. The
/// runtime reports them as loaded although the export table has no entry for
/// them. The mix driver reads this list with `manac --print-bif-modules`.
pub const BIF_MODULES: &[&str] = &[
    "erlang",
    "maps",
    "io",
    "unicode",
    "persistent_term",
    "code",
    "ets",
    "file",
    "math",
    "re",
    "timer",
    "gen_tcp",
    "inet",
    "crypto",
    "erts_internal",
    "zlib",
    "elixir_erl",
    "erl_eval",
    "beam_lib",
    "global",
    "global_group",
    "net_kernel",
    "dist_ac",
    "kernel",
    "init",
];

/// The length argument of a binary slice that takes the rest of the binary.
pub const WHOLE_BINARY: u64 = u64::MAX;

/// Words in one export-table entry: `{module, function, arity, c_code,
/// fun_code}`.
pub const EXPORT_WORDS: usize = 5;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_tag_is_not_a_kind_and_sentinel_is_not_a_term_tag() {
        for k in [
            KIND_TUPLE,
            KIND_FLOAT,
            KIND_FUN,
            KIND_BIGNUM,
            KIND_MAP,
            KIND_MAP_TREE,
            KIND_MAP_NODE,
            KIND_BIN,
            KIND_SUBBIN,
        ] {
            assert_ne!(k & TAG_MASK, TAG_FORWARD);
        }
        assert_ne!(EXC_SENTINEL, TAG_BOXED);
        assert_eq!(KIND_BIN ^ KIND_SUBBIN, SUBBIN_BIT);
        assert_eq!(KIND_BIN | SUBBIN_BIT, KIND_SUBBIN);
        assert_eq!(KIND_MAP ^ KIND_MAP_TREE, MAP_TREE_BIT);
        assert_eq!(KIND_MAP | MAP_TREE_BIT, KIND_MAP_TREE);
    }
}
