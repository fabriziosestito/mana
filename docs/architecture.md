# Architecture

This document explains the design of manallvm and the reasons for it. `AGENTS.md` holds the contributor rules. The crate docs hold the module maps.

manallvm compiles Erlang and Elixir programs to native executables. `erlc` and `elixirc` lower the source to Core Erlang. `manac` compiles the Core Erlang to machine code with LLVM 22 and links it with `libmana_rt.a`, a runtime written in Rust. The executable contains no BEAM virtual machine. The supported platforms are Linux and macOS. The supported toolchain is OTP 28 with Elixir 1.20.

## Closed world

The compiler sees the whole program at compile time. There is no code loading and no code server, so `Code.eval_string` does not work. The closed world is what lets the compiler prune unreachable code and compute effects across modules.

A call into a module that is not compiled in raises `undef` at that call site, and the build succeeds. The runtime also prints a message, because the module can exist on BEAM. Library code often names optional modules that a program never calls, so a build error would reject working programs.

A function that contains a construct manac cannot compile gets the same treatment. manac prints a warning and replaces the function with a stub that prints a message and raises `{unsupported, Message}`. So one request that needs the function does not end a server. If the effect analysis has found that a function cannot raise, its callers do not check for an exception, and its stub ends the program.

## Pipeline

`mix mana.compile` runs these stages:

1. Mix compiles the project to `.beam` files.
2. The task reads the `debug_info` chunk of each beam file and prints Core Erlang in the grammar of `erlc +to_core`. It does not need the source, so hex dependencies work unchanged. For a protocol it reads the consolidated beam file, because only that one names the implementations. Every beam file must have `debug_info`.
3. `manac` parses each `.core` file, finds the functions that the entry point can reach, and compiles one object file per module.
4. `cc` links the objects with the runtime library.

The first run of manac sees only the modules of the project. manac writes the modules that it misses to the file given with `--missing-report`. The task pulls those modules together with everything their import tables name, and runs manac again. This loop ends when a run reports nothing that the task can find. A `called` module in the report is the target of a direct call. A `dynamic` module is named only by an atom, such as a protocol implementation or a child spec, which import tables do not show.

The task gives manac the names of the modules of the project and of its dependencies with `--project-module`. An atom that is one of them, or that starts with `Elixir.`, names a module. Another atom, such as `user` or `array`, can be the name of an OTP module by chance. The task pulls the OTP module only if the atom is in the reachable code of the project or of a dependency, and the module exports a function that a reachable call with an unknown module names. So `M = queue, M:new()` finds `queue`, and `apply(M, F, Args)` finds an OTP module only from a literal `{Module, Function, Args}`.

A manifest records the final module list, so the next build starts with all modules and runs manac once.

## Reachability

manac compiles only the functions that the entry point can reach. Calls through atoms are invisible to a plain call graph, so the analysis adds roots:

- When a reachable function calls a function whose name is a literal on a module known only at run time, every module that reachable code names keeps its export with that name and arity.
- When a reachable function calls a function whose name is also unknown, every module of Elixir, of the project, and of its dependencies that the calling module names keeps all its exports. If the caller belongs to the project or a dependency, so does every module of OTP that it names.
- When the module is a literal and only the name is unknown, that module keeps its exports with the arity of the call. A callback module that a call of `xmerl:export` names keeps all of them.
- A literal `{Module, Function, Args}` tuple keeps that function at every arity, because callers extend the argument list before they apply it. If only the module is unknown, every module that reachable code names keeps the function.
- A module given with `--seed-exports` keeps every export once reachable code touches it. The task passes the modules of the project and of its path dependencies, because configuration and templates call them through atoms.

## Frames

A function that can collect keeps its variables in a frame, and each slot of the frame is a root. Before a call that is not a tail call, codegen clears the slots that no later code reads (`cg/liveness.rs`). A call of a BIF that runs a fun, such as `erlang:apply/2`, does not clear them. Otherwise a recursion that builds a list would keep every intermediate term until it returns. A cleared variable also leaves the scope of codegen, so an error in the analysis is an error of the build.

## Term representation

The `mana-abi` crate holds the tags, the object kinds, the `ProcCtx` word offsets, the register count of the calling convention, and the opcode tables of the runtime entry points. The compiler and the runtime both re-export it, so the two sides cannot disagree on a number.

A term is one 64-bit word. The low 3 bits are the tag:

| tag   | meaning |
|-------|---------|
| 0b000 | pointer to a boxed object |
| 0b001 | small integer, value = word >> 3 (61 bits) |
| 0b010 | pointer to an atom |
| 0b011 | nil (`[]`) |
| 0b100 | pointer to a cons cell |
| 0b101 | exception sentinel, never a term |
| 0b110 | pid or reference (immediate) |
| 0b111 | GC forwarding marker, never a term |

A boxed object starts with a header word. The low 8 bits of the header give the kind: tuple (0), float (1), fun (2), bignum (3), map (4), binary (5), node of a large map (6), root of a large map (12), sub-binary view (13). A header must never have 0b111 in its low 3 bits, because the collector overwrites the header of a moved object with a forwarding pointer that carries this tag. This rules out kind 7.

A map of at most 32 keys is a flat array of keys in term order followed by the values. An update copies it.

A map of more keys is a tree (`map_tree.rs`). Each node has 16 slots, and each 4 bits of the hash of a key select the slot one level further down. A slot is empty, holds a pair, or holds a child node for two keys or more. Two bitmaps in the header tell which. Keys with the same hash are in a flat map below the last level. An update copies only the nodes on the path to the key.

The keys alone decide the form of a map and the nodes of its tree. So a removal that leaves 32 keys makes the map flat again, and a removal that leaves one pair in a node moves the pair up. Equality compares the words of the nodes and skips the nodes that both maps share.

A small map literal with constant keys and values is a constant of the program. manac cannot hash a key, so the program builds the tree of a larger literal when it first needs it, and keeps it.

The hash is that of BEAM (`map_hash.rs`), because the order of the entries follows from it. Keys, values, `maps:to_list/1`, `inspect`, and `term_to_binary/1` show a large map from the last slot to the first, and an iterator from the first to the last.

An atom in the source is a static global, and the linker keeps one copy per name. The runtime adds atoms created at run time to a table that starts with the static ones. Two atoms are equal when their pointers are equal. Atoms are never freed.

## Integers

A small integer holds 61 bits. Arithmetic on two smalls runs inline on the tagged words and detects overflow with the LLVM overflow intrinsics. On overflow, a runtime call builds a bignum.

A bignum holds a sign and 64-bit limbs. It is always normalized, so a value that fits a small is never a bignum. Bignums are allocated in the old space, which never starts a collection. So `+`, `-`, and `*` are not GC points, and a function that only does arithmetic needs no root frame.

The limb arithmetic in `crates/mana-rt/src/bigint.rs` is hand-written because the conversion between terms and the types of `num-bigint` costs more than the arithmetic on values of one or two limbs. The ignored test `ab_kernel_vs_num_bigint` measures both.

## Binaries

A binary is a boxed object with its bytes inline. A view is an object that holds a parent binary, an offset, and a length. The parent is always a binary and never another view. A trailing `rest/binary` segment after segments of fixed size always binds a view, because parsers take one at every step. Any other slice is a view only if it is longer than 64 bytes. A shorter one is a copy, so it does not keep a large parent alive.

The parent is stored as a term, because it moves during collections. No code may keep the data pointer across an allocation. The runtime reads both kinds through `bin_parts`.

A segment can start at any bit, and an integer segment can have any number of bits. The offsets and the sizes of the segments are in bits, and codegen tracks which offsets are at the start of a byte. In construction, a run of short integers that fills whole bytes goes through a register and becomes one write. In matching, an integer of up to 57 bits at a constant offset is a few loads, unless it covers whole bytes. The runtime reads and writes the other segments.

`erlc` splits a pattern after a variable that is also the size of a later segment, and the second part matches a rest that can end inside a byte. The parser joins the parts, so that no such rest exists. It cannot join them if two binaries are split and the first one has an alias (`TODO(bitstring)`). Between more than two parts, `erlc` puts a label that only goes on to another label. The parser removes it, because two parts can be joined only if they go on in the same way without a match.

There is no term for a bitstring, so a result, a rest, or a `binary` segment must be a whole number of bytes (`TODO(bitstring)`). This also holds for the rest between two steps of a binary generator. A function that breaks this rule with constant sizes is a stub. A size that breaks it at run time raises the same error as a stub. A `binary` rest that is not a whole number of bytes is no match, as on BEAM.

An append to a binary, `<<Bin/binary, ...>>`, whose result has 256 bytes or more goes into a buffer that is twice as large. The result is a view of the buffer. The next append writes after the used part and copies nothing, so a loop of appends is linear. Two terms can end at the same place in one buffer, also in two processes. The runtime reserves the space with a compare-and-swap on the number of used bytes, and the loser copies. This is the only write into an existing object, and no term covers the bytes that it writes.

## Processes and schedulers

A process is a stackful coroutine from the `corosensei` crate. Schedulers are OS threads. `MANA_SCHEDULERS=N` sets their number, and the default is 1. A process belongs to one home scheduler for its whole life, and schedulers do not steal work. Only the home thread touches the coroutine and the saved state. Another scheduler can push a message, change the run state, or wake the thread.

A process gets its stack when it first runs. A new mapping costs more than the rest of a spawn, so a scheduler keeps up to 256 stacks of dead processes for new ones. A free stack keeps the memory of its first 64 KB and gives the rest back to the system. A process that calls `erlang:hibernate/3` gives up its stack until a message arrives.

A function that may collect decrements a reduction counter on entry and yields when the counter runs out. A yield is a GC point. A loop of tail calls could run forever, so the analysis counts every function on such a cycle as one that may collect. If nothing else in it collects, the function needs no root frame and saves its arguments only when it yields. Recursion outside tail position does not yield if it allocates nothing (`TODO(preempt)`).

A mailbox has two parts. Senders push into a lock-free ingress queue. The receiver drains that queue into a private list that only the home thread reads. A send to a process on the same scheduler passes the pointer. A send to another scheduler first promotes the message to the old space, so no scheduler holds a pointer into the nursery of another one.

No message that is older than a reference can hold it. So a process that makes a reference with `make_ref/0`, a monitor, or an alias notes how many messages are in its private list. The parser puts `recv_start` before a `receive` in which every clause compares a part of the message with the same variable. If the variable holds such a reference, the receive starts behind the older messages. A process remembers its eight newest references. Without a note, a receive looks at every message.

BEAM keeps the order of the signals between two processes. An exit signal that ends its target sets `pending_kill`, and the home scheduler of the target ends the process at its next yield. Until then the sender must not see the target alive. So `is_process_alive` and `process_info` wait until such a target is out of the process table. A later link or monitor gets the reason `noproc` when the target ends. A wait cannot deadlock, because only the scheduler of the target ends it, and that never depends on another process. A process loses its name and its tables before its links, its monitors, and the waiting processes learn of the end.

A blocking system call must not run on a scheduler thread. A blocked scheduler cannot reach a safepoint, and a major collection waits until every scheduler has reached one.

## Calls

Every compiled function has the same `tailcc` prototype with the context and five register arguments. Further arguments go through a spill area in the context. No function takes a stack parameter, so every tail call can be a `musttail` call and a process loop runs in constant stack. A tail call of a function known only at run time takes the code from the export table or from the fun.

A function that raises stores the class and the reason in the context and returns the exception sentinel. The caller checks the result only if the callee may raise.

## Garbage collection

Each scheduler owns a nursery. All schedulers share one old space. A minor collection involves one scheduler and copies its live nursery objects into the old space. A major collection stops all schedulers and compacts the old space. Compiled functions keep live terms in root frames, linked arrays on the stack that the collector walks.

- There is no remembered set. An old object must never point at a young object, so the runtime promotes a term before it stores it into the old space or into another process. Terms are immutable, so no other store can create such a pointer.
- A minor collection scans a parked process only if it ran or received a message since the last one.
- A minor collection marks the root frames that it visits. If it finds a mark, the frames behind it have waited for a call since then and cannot have changed, so it stops there. The cost of deep recursion that allocates stays linear.
- An exception reason is allocated in the old space. The next minor collection reads its fields once, because nothing writes to it after construction. A major collection frees it like any other term there.
- A row of ETS, a persistent term, a value in the environment of an application, and the message of a timer each live in a block of their own. A block holds a complete copy of the term and never moves. A collection does not trace the blocks that belong to a table, so a large table does not make a pause longer.
- When a table drops a block, a process can still hold a pointer into it, so the runtime retires the block and does not free it. A major collection sorts the retired blocks by address before it stops the schedulers. For each live pointer that leads out of the old space, it looks for the retired block around the address. After the trace it frees the blocks that it did not find. The size of the retired blocks counts toward the limit that starts a major collection.

### Heap limits

No part of the old space belongs to one process, so the runtime has no size for the heap of a process. For a process with `max_heap_size`, it traces the live words from the roots of the process: its stack frames, its dictionary, and its mailbox unless `message_queue_data` is `off_heap`. Shared terms count once. A binary of more than 64 bytes counts as a reference unless `include_shared_binaries` is set. The trace moves nothing and needs no pause.

The runtime lowers the end of the nursery for such a process, so the process enters the slow path of the allocator after it has allocated the words that it may still grow, and at least a quarter of the limit. Then the trace runs. So the limit does not depend on the size of the nursery, a process without a limit pays nothing per allocation, and the cost of the traces stays proportional to what the process allocates.

### Effect analysis

A whole-program analysis decides which functions may collect and which may raise. A function that cannot collect gets no root frame. A call that cannot raise gets no exception check.

A BIF may collect unless `bif_may_gc` or `erlang_never_gc` in `crates/mana-codegen/src/effects.rs` names it as safe. A missing entry then costs a root frame. With the opposite default, a missing entry would leave a stale pointer in a register. A BIF belongs on the list only if its runtime code never allocates in the nursery and never yields.

The analysis runs on the per-function summaries. `MANA_CHECK_ANALYSIS=1` compares its result with a direct walk over the AST.

### Heap checks

Compiled code tests the kind and the bounds before each indexed access. The interface in `crates/mana-rt/src/heap.rs` lets the Rust compiler check that a term is rooted. A raw term borrows the heap, and an operation that can collect needs the heap mutably. So a raw term that is held across an allocation does not compile. `ets.rs`, `match_spec.rs`, `etf.rs`, and `decode_packet.rs` have no other access to terms, and a unit test checks their source for other ways. The other files of the runtime still handle raw words, which the compiler cannot check (`TODO(rooted-type)`). Three checks cover this gap:

- The collector always checks the objects that it copies. The kind must be valid, the object must end inside its space, and the tag must be a term tag. On failure the process prints the phase, the address, and the word, and exits with code 70.
- `MANA_GC_POISON=1` fills evacuated memory and freed blocks with an invalid word after each collection. A stale pointer then reads the poison, and the next collection that reaches it aborts. Debug builds of the runtime always do this.
- `MANA_GC_VERIFY=1` walks the reachable heap after each collection and aborts if a root reaches an evacuated nursery or a freed block. It finds a missed root at the collection that missed it. The cost grows with the live heap, so it is off by default.

`MANA_NURSERY_WORDS=512` pins a small nursery, which makes collections frequent enough for these checks to find a bug.

## Native modules

The runtime implements some OTP modules in Rust, and manac never compiles them from beam files. `BIF_MODULES` in `crates/mana-abi/src/lib.rs` is the only list. `manac --print-bif-modules` prints it for the mix task. A module is on the list for one of these reasons:

- It is a set of BIFs or NIFs on BEAM, like `erlang` and `crypto`.
- It must follow the scheduler rules, like `gen_tcp`.
- It manages something that the closed world does not have, like `code`, `net_kernel`, and `dist_ac`.
- The runtime does what it does at the boot of BEAM, like `init` and `kernel`.

Some functions of compiled modules are native too, such as `binary:split`, `os:getenv`, and the NIFs of `prim_file`. `emit_native_override` lists them. `replacement` lists the functions whose compiled body cannot work in a closed world. Reachability and the effect analysis ignore that body. The task reads `prim_file` and `prim_buffer` from the beam files of ERTS, because BEAM preloads both.

Library code that is Erlang or Elixir on BEAM is compiled from its beam file. `io_lib` is an example. Codegen lowers `io:format(Format, Args)` to `io:put_chars(io_lib:format(Format, Args))`, and the formatting itself is the code of OTP.

A hex package can ship native functions through `Mana.Native` and the `mana-native` crate. The generated native manifest treats each of them as a function that may collect and may raise.

`maps`, `io`, `erts_internal`, `file`, `ets`, and `timer` are native only in part. `natives.rs` lists their native functions, and the others are compiled. The functions that take a device, such as `io:put_chars/2` and `file:write/2`, are both: the native one writes to standard output and standard error, and calls the compiled one, which speaks the I/O protocol, for any other device.

A native function has no compiled body to put into the export table, so a
dynamic call (`apply(io, format, Args)`, `M:keys(Map)`) needs a wrapper.
Reachability collects the native functions that a dynamic call can name, and
the object of the entry module holds their wrappers.

## Servers and the end of a program

Some library code needs a server that the boot of BEAM starts, such as `file_server_2` and `timer_server`. `SERVERS` in `natives.rs` lists them. When a function that calls the server is reachable, the main process starts the server before the entry function.

`kernel_safe_sup` is one of them. The servers of `dets` and `disk_log` start under it at the first use, and the end of the program through `init:stop` closes their files. The files are those of BEAM, in both directions. `dets` places a row with `erlang:phash2/1`, so that function gives the values of BEAM.

`erl_signal_server` is another server on the list. The handler of a signal writes the number of the signal to a pipe, a thread reads the pipe, and the runtime sends `{notify, Signal}` to the server. The handlers of the server are compiled code, such as `erl_signal_handler` and `System.SignalHandler`. In a program without the server, the runtime does what `erl_signal_handler` would do: SIGTERM calls `init:stop/0`, SIGQUIT ends the program with status 0, and SIGUSR1 ends it with status 1.

`application_controller` is also on the list. `Mana.Init` starts it, because `init` of BEAM is a part of the code loader. `Mana.Init` is a process with the name `init`, and it is the parent of the controller. `init:stop` sends it a message and returns, as on BEAM. The process then tells the controller to shut down, waits for its end, and ends the program with the status of the first `init:stop`. The controller stops the applications in the reverse order of their start. If the controller ends for another reason, such as the end of a permanent application, the process prints the reason and ends the program with status 1. A program without a controller has no applications to stop, so there `init:stop` ends the program when a process next yields.

`erlang:halt` ends the program at once and does not stop the applications. Both flush stdout. A program without a controller, or one that ends with `erlang:halt`, does not close its `dets` tables. The next open repairs them. The program ends with the exit status that `elixir -e` gives, after the hooks of `System.at_exit/1`.

### Logger

`logger`, its handlers, and `Logger` of Elixir are compiled from their beam files. So the levels, the metadata, the filters, the formatter, and the reports of `gen_server`, supervisors, and tasks are those of BEAM. The default handler writes to standard output. A process that ends with an error sends the message of the emulator to the logger.

All of OTP calls `logger`, and it needs a supervisor and four processes. So a program contains it only in these cases:

- A reachable function of the project or of a dependency names `Logger`, `logger`, or `error_logger`. The default `handle_info/2` of `use GenServer` does not count.
- It is an `--app` build without `--no-logger`, or an `--entry` build with `--logger`.

To find out, manac walks the reachable functions without the module `logger`, and starts again with it at the first function that needs it. In a program without the logger, codegen gives the calls of OTP a constant answer: `logger:allow/2` is `false` and a log call is `ok`. `silent_log` in `natives.rs` lists them. The runtime then prints one line to standard error for a process that ends with an error.

`Mana.Logger` starts the logger in two steps, as the boot of BEAM does. The server `logger` starts before the code of `runtime.exs` runs, which can call it. The handlers and the application `logger` start after it, with the merged configuration. At the end of the program the runtime flushes the handlers.

## ETS

A table is an ordered map from a key to its rows. A row never moves, so a lookup returns a pointer to it without a copy. A row that a program replaces or deletes stays valid for the processes that hold it (see [Garbage collection](#garbage-collection)). The key in the map points into the first row of the key. A match spec can allocate, and a thread must not collect while it holds the lock of a table. So a scan first takes the rows that match the pattern, releases the lock, and then runs the guards and the bodies. During the scan a pin keeps the rows alive, so that the scan needs no root for each row. `select_delete` and `select_replace` then change a row only if no other process replaced it. `update_counter` and `update_element` compute the new row outside the lock and try again if the row changed. The new row is a complete copy, so an update of one counter in a wide row costs as much as an insert of the row.

## Input and output

Sockets are nonblocking. One reactor thread runs `mio`, which uses epoll on Linux and kqueue on macOS. When a socket is not ready, the process parks. The reactor puts a wake-up on a queue, and the schedulers drain that queue between processes. The reactor never touches the state of a process. `getaddrinfo` blocks, so each lookup of a host name has its own thread, and the process parks.

`file:open/2` starts a `file_io_server` process, as on BEAM. The functions of `file` that read or write a whole file are native, because a message to the file server would copy the data.

A port runs an external program. One thread reads its output and waits for its exit, and another thread writes its input. They queue events, and the schedulers turn the events into messages. `System.cmd`, `System.shell`, and `os:cmd` are compiled and use ports.

`open_port` with `{spawn, Name}` also names a driver that is linked into BEAM. `ram_file_drv` is native in `ram_file.rs`. The compiled module `ram_file` uses it for `file:open/2` with the mode `ram` and for `erl_tar` with a binary. The drivers of the sockets, such as `tcp_inet`, raise an error that names the driver.

File operations and stdout break the rule against blocking calls (`TODO(io-pool)`).

`zlib` runs on the `miniz_oxide` crate. A stream is a `{mana_zlib, N}` handle, a socket is a `{mana_socket, N}` handle, and a port is a `{mana_port, N}` handle. So `is_tuple/1` returns true for each of them.

## Application boot

`application`, `application_controller`, and `application_master` are compiled from the beam files of OTP. So the masters, the group leaders, the start phases, the restart types, and the stop order are those of BEAM. The task generates the module `Mana.Applications` with the data that the controller reads from files on BEAM:

- `rows/0` holds the rows of the table `ac_tab` for the applications that a plain `elixir -e` runs, and for the values of `config/config.exs`. The runtime creates the table before the entry function.
- `state/0` holds the state of the controller with these applications. They have no master.
- `files/0` holds the data of the `.app` files. The runtime decodes it at the first use, and `application_controller:prim_consult/1` reads it.
- `'start App'/0` calls the callback module of one application and the `'start App'/0` of the applications that it needs. The program never runs it. It exists for the analysis of reachable functions, because only the data names the callback modules.
- `'env App'/0` holds the environment of one application. It also exists only for the analysis, because the environment can name modules. A call of `Application.get_env` with a literal name keeps the function of that application, and a call with another argument keeps all of them.

`rows/0` and `files/0` return binaries in the external term format. The names of the modules would otherwise keep every module of each application in the program.

A call of `Application.ensure_all_started`, `Application.start`, or their Erlang versions with a literal name keeps the `'start App'/0` of that application. A call with another argument keeps those of all applications that the project depends on. A program without such a call contains none of them.

### Configuration

Every build contains the whole configuration of the project, also for a name that is no application, as the `sys.config` of a release does. The table and the controller have the values of `config/config.exs` from the start. So they cost no code, and the start of an application does not replace them.

The task takes `runtime.exs` from the directory of `:config_path`, as Mix does. If the file exists, the task generates the module `Mana.Config` with its code. The main process runs it after the start of the controller and before anything else. The code calls the functions of `Config`, and the result merges into the values of `config.exs` as in `Config.Provider`. If the code raises, the program ends with status 1. `import_config` raises, as in a release.

An `--app` build follows `:runtime_config_path` and `:config_providers` of the release. The provider `Config.Reader` is an error at build time, because it evaluates a file. The task ignores the other options of a release, such as `:applications`.

A value that only exists in the VM of the build, such as a local fun or a pid, is an error at build time that names the application and the key.

An `--entry` build has the configuration of `mix run --no-start`, but the project and its dependencies are not loaded, so the defaults of their `.app` files are not visible before `Application.load/1`.

`mix mana.compile --app` generates a `Mana.AppBoot` module that replaces the boot script of a release. It starts the applications in dependency order with `application:start(App, permanent)`. If one of them ends or cannot start, the program ends with status 1.

The task removes the code reloader, live reload, and watchers from the configuration, because a native binary has no build tools. Plugs initialize at compile time.

The binary does not contain the `priv` directories (`TODO(embed-priv)`). It reads them from the path that they had at build time.

## Build cache

- The object cache stores one object per module and key. The key hashes the compiler binary, the target, the `.core` text, the entry function, the set of functions to compile, the effects of every remote callee, and the called modules that are missing. An input that changes the emitted code but not the key produces a stale object.
- The summary cache stores the facts that the reachability and effect analyses need per function. manac parses a source only if it has no summary or no cached object.

`MANA_CACHE_DIR` sets the directory of both caches.

The code runs on every CPU of the architecture. `MANA_NATIVE_CPU=1` compiles for the CPU of the build machine, and the program can then crash on another one.

## Correctness

BEAM defines the correct behavior. The conformance suite runs each program once on BEAM and once as a native binary and compares the two outputs, ignoring trailing whitespace. It holds no expected output, so a test cannot encode a wrong answer. Collector and scheduler bugs depend on timing and on nursery size, so changes there also need the runs with a pinned nursery and several schedulers that `AGENTS.md` lists.

## Dependencies

The runtime prefers the Rust standard library. Crypto, regular expressions, and DEFLATE come from established crates. A new crate must match BEAM in the conformance suite and be at least as fast as the code that it replaces.

## Known divergences from BEAM

- The keys of a map with at most 32 keys are in term order. BEAM orders atom keys by their place in the atom table.
- In a map of more than 32 keys, keys that are or contain an atom, a pid, a reference, a fun, or a map come in another order than on BEAM, which hashes an address or an index.
- If several keys of a `:=` update are missing, `{badkey, K}` names the first one in the source. The key that BEAM names depends on its atom table.
- `module_info(attributes)` has no `vsn`, unless the source gives one, and lacks an attribute with a large integer, or with a map that has more than 32 keys or a key other than an atom, a small integer, or `[]`. `module_info(md5)` raises `badarg`.
- A function of OTP or Elixir is missing if no rule of [Reachability](#reachability) finds it, for example when both its module and its name come from input. The call raises `undef`.
- The message of an `ArgumentError` from a BIF is only `argument error`. BEAM adds which argument is wrong.
- `MANA_SCHEDULERS` is 1 by default, so `System.schedulers_online/0` is 1 and `Task.async_stream` runs one task at a time unless the program sets `max_concurrency`.
- The function of `-on_load` never runs. manac prints a warning for a module of the project or a dependency.
- `mnesia` and the default reporter of `eunit` do not start: only code of OTP names some of their modules, and no rule of [Reachability](#reachability) covers that.
- `mix mana.compile` runs in one application of an umbrella project, not in its root.
- `is_port/1` returns false for a socket handle.
- `open_port/2` does not support `{fd, In, Out}`, `{packet, N}`, and `nouse_stdio`. It raises an error that names the option.
- `file:open/2` does not support the mode `compressed`, which `erl_tar` needs for a `.tar.gz` file, and `zlib:inflateInit/2` does not support gzip data.
- Standard input cannot be read.
- `init:get_argument/1` knows `home`, `progname`, and `root`. `progname` is the name of the binary, and `root` is `/mana`, a directory that does not exist.
- `inet` supports addresses and `gethostname/0`, but no lookup of a host. There is no `gen_udp`.
- A bitstring that is not a whole number of bytes is not supported, also not as the rest of a pattern or as an intermediate result (see [Binaries](#binaries)). HTTP/2 needs them for its headers, so a server such as Bandit serves HTTP/1.1 only.
- `crypto` supports hashes, HMAC, and PBKDF2. Another algorithm raises an error that names it.
- The memory of `atomics`, `counters`, and compiled regular expressions is never freed (`TODO(resources)`). A program compiles each different pattern once.
- The hooks of `System.at_exit/1` do not run if a signal kills the main process.
- Regular expressions run on PCRE2 10.46, and OTP 28 has 10.47. The position in some `re:compile` errors is one lower.
- A regex match does not yield. The match limit is that of BEAM and ends most runaway matches.
- Compressed bytes differ, and deflate always uses a 32K window.
- Bit operations abort if one operand is a bignum and either is negative (`TODO(bignum-bitops)`).
- After `Application.stop(:logger)`, the handler of `Logger` stays in place, and it logs the stop.
- `gen_tcp` supports the packet modes `raw` and `0` (`TODO(packet)`). The rare options of a socket, such as `bind_to_device` and `tclass`, raise an error that names the option. A send waits until the kernel has all of the data, so `delay_send` and the watermarks are stored but have no effect.
- A stacktrace has at most one frame (`TODO(stacktraces)`): the function that raised, with its arguments, or the first call of the process. Elixir reads the map of a `KeyError` from it. The option `error_info` of `erlang:error/3` is in the frame, but the file and the line are not. A `function_clause` error, an error of a BIF, and some `undef` errors have no frame. So the reports of the logger have the message of the error, but not where it happened.
- The logger reports a process that hibernates and then calls a function that does not exist. BEAM does not.
- `select_delete` and `select_replace` of ETS are atomic for each row, not for the table. `ets:info/2` does not support `stats`.
- `process_info` gives `undefined` for the current function. The `current_stacktrace` of a process is its initial call. It does not support `backtrace` and `garbage_collection_info`. It raises an error that names the item, and so do `statistics` and `system_info` for the items that have no meaning here. `system_info(cpu_topology)` is always `undefined`.
- `term_to_binary` does not support a local fun and raises an error that names it. `binary_to_term` accepts a reference of another program. Like an atom, such a reference is never freed.
- An `--entry` build knows the applications of `elixir -e`, the project with its dependencies, and the common ones of OTP. The callback module of an application of OTP or Elixir never runs, and `Application.spec(App, :mod)` is `[]` for those that `elixir -e` does not start.
- Process stacks have a fixed size (`TODO(stacks)`). An overflow ends the program with a message and exit code 70. A process that waits costs about 33 KB on macOS, and 2.5 KB on BEAM: one page of 16 KB for its stack, one for the page table of the stack, and 1 KB for the rest. A process that hibernates with `erlang:hibernate/3` costs 1 KB.
- `max_heap_size` limits the live words of a process (see [Heap limits](#heap-limits)). BEAM also counts the garbage and the stack, so a process can grow further here before it ends. The report of `error_logger` goes to standard error.
- `fun_info` cannot tell the name of a named fun of Erlang, such as `fun F() -> F() end`. It gives `undefined` for the name and the index and an empty environment, and the text of such a fun is `#Fun<mana>`.
- `list_to_pid/1` raises `badarg` for a pid with a serial, because no pid has one here.
- `code:which/1` and `code:is_loaded/1` give `"native"` as the file of a module.
- There is no distribution. The functions of `global`, `global_group`, and `net_kernel` raise an error that names them.
