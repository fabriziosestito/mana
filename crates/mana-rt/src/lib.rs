//! The mana runtime. It is an SMP scheduler with one nursery per scheduler
//! and one shared old generation.
//!
//! # Term representation (contract with mana-codegen)
//!
//! The `mana-abi` crate defines these numbers. This crate and the compiler
//! both re-export it.
//!
//! A term is one 64-bit word. The low 3 bits are the primary tag:
//!
//! | tag   | meaning                                                        |
//! |-------|----------------------------------------------------------------|
//! | 0b000 | boxed pointer (8-aligned). First word is a header (see below)  |
//! | 0b001 | small integer, value = word >> 3 (arithmetic)                  |
//! | 0b010 | atom: pointer to `{ len: u64, bytes: [u8; len] }`, never freed |
//! | 0b011 | nil `[]` (the whole word is 3)                                 |
//! | 0b100 | cons cell: pointer to `[head, tail]`                           |
//! | 0b101 | exception sentinel (never a term; see codegen)                 |
//! | 0b110 | pid `id << 4 \| 0b0110`, or reference `id << 4 \| 0b1110`       |
//! | 0b111 | GC forwarding marker (never visible to compiled code)          |
//!
//! The boxed header word holds the kind in its low 8 bits (0 tuple, 1 float,
//! 2 fun). A tuple keeps its arity in bits 8 and up. A fun keeps its arity
//! in bits 8-15 and its capture count in bits 16 and up. The fun payload is
//! the code pointer, then the captures. The `KIND_*` constants in `mana-abi`
//! document the other kinds and their layouts.
//!
//! # Process context (ABI contract with mana-codegen)
//!
//! Each scheduler thread owns one ProcCtx. Compiled code reads and writes
//! these fixed word offsets:
//!
//! | word | field        | meaning                                                  |
//! |------|--------------|----------------------------------------------------------|
//! | 0    | `heap_top`   | nursery bump pointer (inline allocation fast path)       |
//! | 1    | `heap_end`   | nursery end                                              |
//! | 2    | `roots_head` | root frame chain `[prev, len, slots...]`, zero = empty slot |
//! | 3    | `exc_class`  | class of the pending exception                           |
//! | 4    | `exc_reason` | reason of the pending exception                          |
//! | 5    | `reductions` | reduction counter                                        |
//! | 6    | `argv_spill` | argument spill for calls of arity > `NREG`, valid across one call edge only |
//!
//! # Heap organization (SMP)
//!
//! Each scheduler owns a private nursery. The old generation is shared and
//! chunked. It does not move between major collections. These invariants
//! make this work with no write barriers and no locks on the hot path:
//!
//! * Terms are immutable and reference only older terms. There are no
//!   old-to-young pointers. As a result, **a minor collection is local to
//!   one scheduler**.
//! * The sender **promotes a message to the shared old space if the receiver
//!   lives on another scheduler**. A spawn always promotes the closure or the
//!   arguments. A promotion copies only the young parts. A message to a
//!   process on the same scheduler passes by pointer. As a result, no
//!   scheduler holds a reference into the nursery of another scheduler.
//! * A major collection (old space over its limit) stops the world. The
//!   schedulers park at safepoints (the scheduler loop, the allocation slow
//!   path). The requester evacuates all nurseries, then compacts the old
//!   space.
//! * The rows of ets, the persistent terms and the other terms in runtime tables
//!   are **blocks** outside both spaces (`blocks.rs`). They do not move, and a
//!   lookup returns a pointer into one. When a block leaves its table, it is
//!   retired, and a major collection frees it if no root reaches it. A pointer
//!   into a block must be a root like any other term.
//!
//! A process is a corosensei coroutine **pinned to its home scheduler**.
//! Only the home thread touches the coroutine, the cursor, and the saved
//! state of a process. Only mailbox pushes, state flips, and condvar wakes
//! cross threads.
//!
//! # Modules
//!
//! * `term.rs` holds tags, kinds, atoms, allocation primitives, and error
//!   helpers. `heap.rs` holds the interface that makes a term without a root a
//!   compile error. New code uses it.
//! * `sched.rs` holds `ProcCtx`, processes, and schedulers. `gc.rs` holds
//!   minor and major collection and the always-on heap checks.
//!   `heap_limit.rs` holds the flag `max_heap_size`. `stacks.rs` keeps the
//!   stacks of dead processes for new ones, and `overflow.rs` reports the
//!   overflow of a stack.
//!   `gc_verify.rs` holds the `MANA_GC_VERIFY` heap walk. `promoted.rs`
//!   holds promotion and the types of the terms that can leave a scheduler.
//!   `blocks.rs` holds the terms that belong to a table and not to a process.
//! * `signals.rs` holds links, monitors, and exit signals. `proc.rs` holds
//!   the spawn, send, and receive primops and the name registry.
//!   `dictionary.rs` holds the process dictionary, and `mailbox.rs` the
//!   messages of a process. `process_info.rs` holds what a program can ask
//!   about a process, and `group_leader.rs` the I/O server of the runtime.
//! * `arith.rs` holds numbers, and `bigint.rs` holds the limb math.
//!   `compare.rs` holds term order, equality, and the list and tuple BIFs.
//!   `segment.rs` holds the float and utf segments of a binary.
//!   `maps.rs` holds the map BIFs, `map_tree.rs` the form of a map with more
//!   than 32 keys, and `map_hash.rs` the hash of its keys.
//!   `binary.rs`, `convert.rs`, `io.rs`, `etf.rs`, `re.rs`,
//!   `crypto.rs`, and `codec.rs` (zlib) hold the other data BIFs.
//! * `reactor.rs` holds the mio thread. `tcp.rs`, `inet_opts.rs`, and
//!   `sockaddr.rs` hold sockets, their options, and their addresses. `file.rs`, `prim_file.rs`, and
//!   `decode_packet.rs` hold files and packet decoding.
//! * `port.rs` holds the ports, which run external programs, and
//!   `ram_file.rs` the driver of the files in memory.
//! * `fun_info.rs` holds the origin of a fun.
//!   `system.rs` holds time and timers. `phash2.rs` holds the portable hash.
//!   `stats.rs` holds `statistics/1` and `system_info/1`. `ets.rs` holds ets and persistent_term,
//!   `rows.rs` the rows of a table, and `match_spec.rs` the match specs of ets. `app.rs` holds the data of
//!   the applications. `atomics.rs` holds atomics and counters. `apply.rs`
//!   holds the export table, apply, and the code BIFs. `entry.rs` holds the start and the end of the program.
//!   `os_signal.rs` holds the signals of the operating system.
//!   `stacktrace.rs` holds the function that raised an error. `native.rs` holds
//!   the ABI for
//!   `Mana.Native` packages.
//!
//! TODO(stacks): process stacks are fixed (`ROOT_STACK_BYTES`, `STACK_BYTES`).

use std::cell::UnsafeCell;
use std::collections::{BTreeSet, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_queue::SegQueue;
use parking_lot::{Condvar, Mutex, RwLock};

use corosensei::stack::DefaultStack;
use corosensei::{Coroutine, CoroutineResult, Yielder};

mod bigint;

mod app;
mod apply;
mod arith;
mod atomics;
mod binary;
mod blocks;
mod codec;
mod compare;
mod convert;
mod crypto;
mod decode_packet;
mod dictionary;
mod entry;
mod etf;
mod ets;
mod file;
mod fun_info;
mod gc;
mod gc_verify;
mod group_leader;
mod handles;
#[doc(hidden)] // Public for the tests in its documentation.
pub mod heap;
mod heap_limit;
mod inet_opts;
mod io;
mod mailbox;
mod map_hash;
mod map_tree;
mod maps;
mod match_spec;
mod native;
mod os_signal;
mod overflow;
mod phash2;
mod port;
mod prim_file;
mod proc;
mod process_info;
mod promoted;
mod ram_file;
mod re;
mod reactor;
mod rows;
mod sched;
mod segment;
mod signals;
mod sockaddr;
mod stacks;
mod stacktrace;
mod stats;
mod system;
mod tcp;
mod term;
mod unicode;

pub(crate) use app::*;
pub(crate) use apply::*;
pub(crate) use arith::*;
pub(crate) use atomics::info_map;
pub(crate) use binary::*;
pub(crate) use blocks::*;
pub(crate) use compare::*;
pub(crate) use convert::*;
pub(crate) use dictionary::*;
pub(crate) use entry::*;
pub(crate) use ets::*;
pub(crate) use file::*;
pub(crate) use fun_info::*;
pub(crate) use gc::*;
pub(crate) use gc_verify::*;
pub(crate) use group_leader::*;
pub(crate) use handles::*;
pub(crate) use heap::*;
pub(crate) use heap_limit::*;
pub(crate) use inet_opts::*;
pub(crate) use io::*;
pub(crate) use mailbox::*;
pub(crate) use map_hash::*;
pub(crate) use map_tree::*;
pub(crate) use maps::*;
pub(crate) use os_signal::*;
pub(crate) use overflow::*;
pub(crate) use phash2::*;
pub(crate) use port::*;
pub(crate) use prim_file::*;
pub(crate) use proc::*;
pub(crate) use process_info::*;
pub(crate) use promoted::*;
pub(crate) use ram_file::*;
pub(crate) use reactor::*;
pub(crate) use rows::*;
pub(crate) use sched::*;
pub(crate) use signals::*;
pub(crate) use sockaddr::*;
pub(crate) use stacks::*;
pub(crate) use stacktrace::*;
pub(crate) use stats::*;
pub(crate) use system::*;
pub(crate) use tcp::*;
pub(crate) use term::*;
