BIN := $(CURDIR)/target/debug/manac

.PHONY: build test test-miri test-conformance example-elixir bench bench-profile build-release fmt fmt-check

build:
	cargo build

test:
	cargo test

# The collector and the helpers for terms under Miri. The address of a root frame is an
# integer in the context, and only Tree Borrows finds a wrong access through it. Other
# tests use FFI or are slow.
MIRI_TESTS := heap:: gc:: blocks:: mailbox::
test-miri:
	MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-permissive-provenance -Zmiri-ignore-leaks -Zmiri-disable-isolation" \
	MANA_NURSERY_WORDS=512 cargo +nightly miri test -p mana-rt --lib -- $(MIRI_TESTS)

# rustfmt on every Rust crate: the workspace and the native hex crates
NATIVE_CRATES := hex/mana_json/native/mana_json
fmt:
	cargo fmt --all
	for c in $(NATIVE_CRATES); do (cd $$c && cargo fmt); done

fmt-check:
	cargo fmt --all --check
	for c in $(NATIVE_CRATES); do (cd $$c && cargo fmt --check); done

# BEAM-as-oracle conformance suite — the correctness gate.
test-conformance: build
	cd test/conformance && MANA_BIN=$(BIN) mix test $(TEST_ARGS)

# run every benchmark suite natively and on BEAM; SUITE=Classic|Str|Ecto
SUITE ?= Classic Str Ecto Io Http Phx Zlib Ws Json
bench: build-release
	@cd benchmarks && for s in $(SUITE); do \
	  echo "==== Bench.$$s (mana) ===="; \
	  MANA_BIN=$(RBIN) mix mana.compile --entry Bench.$$s.run/0 --out /tmp/mana_bench_$$s >/dev/null && /tmp/mana_bench_$$s/app; \
	  echo "==== Bench.$$s (BEAM) ===="; \
	  mix run --no-start -e "Bench.$$s.run()"; \
	done

# tight-loop changeset profile: wall time + callgrind attribution (release runtime)
bench-profile: build-release
	@cd benchmarks && \
	  MANA_BIN=$(RBIN) mix mana.compile --entry Bench.EctoLoop.run/0 --out /tmp/mana_ecto_loop >/dev/null && \
	  echo "==== wall (mana) ====" && /tmp/mana_ecto_loop/app && \
	  echo "==== wall (BEAM) ====" && mix run --no-start -e "Bench.EctoLoop.run()" && \
	  echo "==== callgrind ====" && \
	  valgrind --tool=callgrind --callgrind-out-file=/tmp/cg_ecto_loop.out /tmp/mana_ecto_loop/app >/dev/null && \
	  callgrind_annotate --threshold=80 /tmp/cg_ecto_loop.out | head -50

build-release:
	cargo build --release

RBIN := $(CURDIR)/target/release/manac

example-elixir: build
	cd examples/elixir/fib && MANA_BIN=$(BIN) mix mana.compile --entry Fib.main/0 && ./_mana/app
