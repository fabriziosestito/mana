# AGENTS.md

manallvm compiles Core Erlang (from `erlc` and `elixirc`) ahead of time to one native binary. LLVM generates the code. The runtime is Rust. There is no VM, no dynamic code loading, and no distribution.

`docs/architecture.md` explains the design. The crate docs in `mana-rt/src/lib.rs` and `mana-codegen/src/lib.rs` define the term layout, the ProcCtx ABI, the GC contract, and the module maps. Read them before you change codegen or the runtime.

## Layout

- `crates/mana-abi`: constants shared by the compiler and the runtime
- `crates/mana-syntax`: Core Erlang lexer, parser, AST
- `crates/mana-codegen`: reachability, effect analysis, object cache, LLVM codegen
- `crates/mana-rt`: runtime staticlib (scheduler, GC, BIFs, I/O)
- `crates/mana-native`: API for native hex packages
- `crates/manac`: compiler CLI
- `hex/mana`: `mix mana.compile`
- `hex/mana_json`: example native package
- `test/conformance`: programs whose output must match BEAM

## Verify

Requires stable Rust, LLVM 22, Erlang/OTP, Elixir, and `cc`.

```sh
make build
make test
make fmt
make test-conformance
make example-elixir    # prints 832040
make test-miri         # needs nightly with the component miri
```

- Codegen bugs only show when a compiled program runs. Run `make test-conformance` for every codegen or runtime change.
- Every language or runtime feature needs a `Conf.*` module with `go/0` in `test/conformance/lib/`.
- For scheduler, GC, or mailbox changes, run the suite with `MANA_NURSERY_WORDS=512` and `4096`, each with `MANA_SCHEDULERS=2` and `8`. Set `MANA_GC_VERIFY=1` on one run. Run `make test-miri` too.
- For effect analysis changes, run the suite with `MANA_CHECK_ANALYSIS=1`.

## Codegen rules

- Fail with a specific message on an unsupported construct. Never skip it or guess.
- Develop the parser against real `erlc +to_core` output, not the spec grammar.
- Use the names in `mana-abi`, never literal tags, kinds, offsets, or opcodes.
- A term in an SSA register is stale after a GC point. Evaluate siblings through `eval_siblings` or `eval_all_rooted`.
- Every input that affects emitted code must be in `action_key`. A missing input produces stale objects.
- Change the `expr_may_*` walkers and the `cond_*` condensers in `effects.rs` together.
- Compiled functions are `tailcc` and take no stack parameters. The runtime calls them through the C wrappers or `mana_call_fun`.
- Emit one object file per module. Atom symbol names must be deterministic.
- `~{}~` matches any map and only maps. In map updates, `=>` inserts or replaces, and `:=` requires the key.

## Runtime and GC rules

- A term in a Rust local is not a GC root. Root it before the next allocation. In code on the interface of `heap.rs`, the compiler checks this. Use it for new code, and do not go around it in the files that are converted.
- There is no remembered set. Call `promote_term` before you store a term into old space or another process.
- Never mutate a heap term after construction.
- The low 3 bits of a heap header are never `0b111`. That rules out kind 7.
- Never make a blocking syscall on a scheduler thread. File I/O and stdout are the current exceptions.
- Only the home scheduler touches a process's coroutine and saved state.
- Keep `unsafe` in `mana-rt`, `mana-native`, and the existing codegen GEP helpers.

## BIF rule

1. A function that is a BIF or NIF on BEAM can be native in `mana-rt`.
2. A function that is Erlang or Elixir code on BEAM stays compiled. If it is slow, fix the codegen, not the function.
3. The only exception is library code that manac cannot compile yet. Mark it with a `TODO(...)` and delete it when the gap closes.
4. Opt-in native library code ships as a hex package through `Mana.Native`.

## Conventions

- Errors are `Result<T, String>`. Parser errors include the line number.
- Mark debt with `TODO(topic):` and remove the comment when you fix it.
- A new crate must match BEAM in the conformance suite and be at least as fast as the code it replaces. Do not hand-write crypto, regex, or DEFLATE.
- Comments state constraints that the code cannot show.
- Apply `pstack:unslop` to docs, comments, and messages.
- Commits: Conventional Commits, one-line subject, no body, `git commit -s`, no AI attribution. One logical change per commit.
- PRs: same title format and no AI attribution. State what changed, why, and which tests ran.
