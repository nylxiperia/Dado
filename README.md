<p align="center">
  <img src="assets/icons/dado.svg" alt="Dado Joinery Icon" width="96" height="96">
  &nbsp;&nbsp;&nbsp;
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/wordmark/dado-wordmark-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/wordmark/dado-wordmark.svg">
    <img src="assets/wordmark/dado-wordmark.svg" alt="Dado Wordmark" width="96" height="96">
  </picture>
</p>

<h1 align="center">Dado</h1>

<p align="center">
  <strong>An Agent-first, canonical, Lego-modular programming language with hard capability isolation, 3-layer structured concurrency &amp; DST, colorless algebraic effects, lightweight parametric generics, controlled C99 FFI, and a Zero-Rust purely self-hosted native compiler.</strong>
</p>

**Dado** (`.dado`, CLI `dado`) is engineered for reliable AI-Agent and human-in-the-loop software construction: hard capability isolation (`cell` / `wire` / `cap`), **3-layer structured concurrency (Lean 4-style 1-bit biased RC `mark_shared` + TLS pools, `par_map` &amp; capability-aware `wire` auto-DAG parallelism, and `@async` algebraic-effect DST simulation)**, **colorless algebraic effects (`effect` / `fn ... with ...` / `handle { ... } with { ... }`) with one-shot delimited continuations**, **controlled host FFI (`@extern`) & linear opaque resource handles (`handle<Tag>`)**, **lightweight parametric generics (`type` / `fn <T>`) with hybrid C99 codegen**, static type & ADT exhaustiveness checking, copy-on-write local mutability, **zero-copy `bytes` views with Perceus (`rc == 1`) in-place mutation**, **64-bit bitwise operators (`& | ^ << >> ~`) & `0x`/`0b` literals**, **24 pure builtins** + an **8-pack / 64-op** minimal runtime, a built-in headless Agent IDE (`map` / `def` / `refs` / `inspect` / `trace` / `refactor`), standalone V2 AST bundling, and a **100% Zero-Rust purely self-hosted compiler, CEK interpreter, C99 AOT backend, and CLI (`v0.17.0-concurrency`)**.

See [SPEC.md](SPEC.md) for the complete canonical language manual, [LLMS.md](LLMS.md) for the single-page ultra-dense LLM/Agent cheat sheet, [tests/mod.dado](tests/mod.dado) for the pure-Dado official regression suite (9 suites / 40 tests), and the 6 official zero-core-bloat pure-Dado packages under `packages/`: [packages/http](packages/http/mod.dado) (`@http` + [examples/http_fetch](examples/http_fetch/main.dado)), [packages/fuzz](packages/fuzz/mod.dado) (`@fuzz`), [packages/gate](packages/gate/mod.dado) (`@gate`), [packages/lens](packages/lens/mod.dado) (`@lens`), [packages/bench](packages/bench/mod.dado) (`@bench`), and [packages/async](packages/async/mod.dado) (`@async`).

## Highlights (`v0.17.0-concurrency` — 3-Layer Structured Concurrency & Zero-Rust Self-Hosting)

- **3-Layer Structured Concurrency (`par_map` + `wire` Auto-DAG + `@async` DST)**:
  - **Runtime Foundation (`runtime_c/parts/00..08_*.h`)**: Full `DADO_TLS` thread-local runtime state & inline caches, Lean 4-style 1-bit biased RC (`DADO_RC_SHARED_BIT` + iterative transactional `dado_mark_shared` enforcing `ISO004`/`ISO005`/`EFF003`), and a zero-dependency Win32/POSIX fork-join thread pool controlled by `DADO_THREADS` (spawning zero OS threads when unused or `DADO_THREADS=1`).
  - **Data & Pipeline Parallelism**: First-class pure builtin `par_map` (deterministic output & minimum-index `?` error propagation, static `EFF001` guard) and capability-aware `wire` auto-DAG parallelism (`dado inspect` reports `auto_par_batches`, with strict write barriers keeping `fs.write`/`fs.del`/`exec`/`@extern`/sidecar cells serial). Measured **5.01×** real multi-core wall-clock speedup on `@bench` `par_multi_core` (`421.00 ms` at `DADO_THREADS=1` -> `84.00 ms` multi-core, 100% checksum parity).
  - **Pluggable Colorless `@async` & DST (`packages/async/mod.dado`)**: Pure-Dado algebraic-effect scheduler (`effect Async`) with cooperative & Deterministic Simulation Testing (DST) engines, 60-second virtual clock fast-forwarding in milliseconds, deadlock detection, and byte-exact deterministic race replay across CEK interpreter and native C99 AOT.
- **Zero-Rust Pure Self-Hosting (`0` Lines of Rust)**: `Cargo.toml`, `Cargo.lock`, and `crates/` are completely retired. The entire compiler frontend, C99 AOT backend, CEK reference interpreter (`selfhost/cells/interp_*`), 19-command CLI (`selfhost/cli/`), official regression test suite (`tests/`), and 6 official packages (`packages/`) are written purely in Dado and compiled natively with only a host ISO C99 compiler (`clang`, `gcc`, or `cc`).
- **One-Line Zero-Dependency Cold Bootstrap (`selfhost/bootstrap.c.gz`)**: Build a native `target/dado` / `target/dado.exe` from scratch in seconds with zero Rust/Cargo and zero pre-existing `dado` binary via `scripts/bootstrap.ps1` or `scripts/bootstrap.sh`, then evolve directly from `.dado` source and refresh the canonical seed via `dado bootstrap`.
- **Native C99 AOT & Runtime Performance (`2.62×` Geomean Speedup across 9 Workloads)**: Bounded Fiber pool for algebraic effects (`8.33×` on `effects_fiber`), monomorphic Record inline caches (`_ic` get/set/mut) + O(1) empty-target spread + zero-rehash clone + slab-pooled hash buckets (`2.22×` on `record_field`, `3.50×` on `list_map_cow`), independent scalar-slot SROA & local non-escaping `int64_t` register promotion (`22.67×` on `bytes_bitwise`), 256-byte stack-inline `DadoBuf` (`1.40×` on `string_scan`), and automatic Clang PCH (`-include-pch`) caching with corrupt-PCH self-healing + on-demand `DADO_ENABLE_EXTERN`.
- **Colorless Algebraic Effects (`effect` / `with` / `handle`)**: Zero new hard keywords — declare `effect Log { emit(msg: str) -> any }`, annotate `fn f(...) -> R with Log`, call with ordinary syntax/pipes, and handle via deep one-shot continuations (`handle { ... } with { Log.emit(msg, resume) => ... }`) with deterministic RAII cleanup on early abort (Win32 Fibers / POSIX `<ucontext.h>` in native C99 AOT; CEK continuation capture in the pure-Dado interpreter) and strict `EFF001`/`EFF002`/`EFF003` hard-fault guards.
- **Controlled Host Bridge (`@extern`) & Opaque Linear Resource Handles (`handle<Tag>`)**: Bind native C99 host libraries via `@extern(abi: "c", symbol: "...", cap: "...") fn name(...) -> R` with `[extern]` (`c_sources`, `include_dirs`, `link_libs`) in `dado.toml` and `"dado_extern.h"`. Enforces `CAP001`/`ISO002`/`ISO003`/`EXT003`, runtime contract verification (`EXT004`), deterministic Perceus RC destructors + idempotent close (`EXT002`), deep boundary confinement (`ISO005`), and zero-compile offline testing via `dado test --mock-cap`.
- **Lightweight Parametric Generics (`type` / `fn <T>`) & Zero-Copy `bytes` / 64-Bit Bitwise**: Generic types, recursive generic ADTs (`Tree<T>`), `data.from_json<Tree<int>>`, hybrid C99 codegen (one shared 8B NaN-Boxed polymorphic body + automatic unboxed numeric specialization), zero-copy sliceable `bytes` with Perceus (`rc == 1`) in-place mutation, strict RFC 4648 Base64, 64-bit bitwise operators (`~ & | ^ << >>`), and 16 pure `bytes.*` ops.

## Architecture (`v0.17.0-concurrency` — Pure Dado + Zero-Dependency C99 Runtime)

- **Zero-Dependency C99 Runtime (`runtime_c/`)**:
  - `runtime_c/parts/00..08_*.h`: modular ISO C99 runtime amalgamated into single-header `dado_rt.h` (8B NaN-Boxed `DadoVal`, 1-bit biased Perceus RC + TLS slab freelist pools, Inline8 `DadoRec` + TLS `_ic`, zero-copy `BytesView`, TLS bounded Fiber effect runtime, zero-dependency fork-join thread pool + `dado_mark_shared` + `dado_par_run` + `par_map`, and 8-pack / 64-op stdlib).
  - `runtime_c/dado_extern.h`: stable multi-TU C99 FFI header for `@extern(abi: "c")` and `handle<Tag>`.
  - `runtime_c/cli_host.c`: minimal host OS bridge for the pure-Dado CLI (`dcli_*`: stdio, realpath, temp/PCH cache dir, atomic write/hard-link, embedded runtime headers, Sidecar JSON-RPC, pure-C gzip inflate/deflate).
- **Pure-Dado Compiler, CEK Interpreter & 19-Command CLI (`selfhost/`)**:
  - `selfhost/cli/` (`main.dado`, `manifest.dado`, `builder.dado`, `host_extern.dado`): top-level `wire dado_cli` driving all 19 subcommands (`check`, `fix`, `run`, `ast`, `run-ast`, `build`, `bootstrap`, `test`, `init`, `add`, `remove`, `list`, `map`, `def`, `refs`, `inspect`, `trace`, `refactor`, `doc`) and V2 standalone AST bundles.
  - `selfhost/cells/`: pure-Dado frontend (`lexer`, `parser`, `checker_types`, `checker_expr`, `checker`, `formatter`, `index`, `query`, `refactor`), C99 AOT backend (`codegen_types`, `codegen_expr`, `codegen_c`), and pure-Dado CEK reference interpreter (`interp_val`, `interp_ops`, `interp_step`).
  - `selfhost/bootstrap.c.gz`: deterministic, host-path-free C99 cold-start bootstrap snapshot verified by Stage 2 fixed-point convergence.

## Official Pure-Dado Packages (`packages/`) & Regression Suite (`tests/`)

| Component | Entry | Role |
| --- | --- | --- |
| `tests` | [tests/mod.dado](tests/mod.dado) | Official Zero-Rust comprehensive regression suite across 9 thematic suites (`core_lang`, `ide_and_pkg`, `bytes_bitwise`, `generics`, `extern_handle`, `effects`, `native_aot`, `manifest_and_cli_units`, `concurrency` — 40 tests) with dual-engine `interp` vs `--native` parity, `DADO_THREADS=1` determinism, and `-Werror -DDADO_RT_DEBUG_ALLOC` 0-leak checks |
| `@http` | [packages/http/mod.dado](packages/http/mod.dado) | Safe HTTP client (`http_request` / `http_get` / `http_post_json`) with URL & header validation over `cap exec` |
| `@fuzz` | [packages/fuzz/mod.dado](packages/fuzz/mod.dado) | Automated 3-oracle compiler fuzzer (Interp-vs-Native + `-DDADO_RT_DEBUG_ALLOC` diff, `dado fix` idempotency roundtrip, malformed-input `check`/`map` no-hang mutation) + reusable `xorshift64` / `Gen<T>` generator ([rng.dado](packages/fuzz/rng.dado)) |
| `@gate` | [packages/gate/mod.dado](packages/gate/mod.dado) | One-click Zero-Rust 6-step release gate (`zero_rust_clean`, 9-entrypoint `selfhost_check_strict`, 2-round `bootstrap_zero_drift` + seed sync, `dado_test_suite`, `spec_mirror_sync`, and `privacy_scan` incl. decompressed `selfhost/bootstrap.c.gz`) |
| `@lens` | [packages/lens/mod.dado](packages/lens/mod.dado) | Agent-first multi-language (`.dado`/`.c`/`.h`) symbol outline, exact symbol slice, word-boundary `refs`, and brace-balanced atomic `replace` (dry-run by default) |
| `@bench` | [packages/bench/mod.dado](packages/bench/mod.dado) | 10-workload native/interp benchmark suite (`9` micro incl. `par_multi_core` + `1` selfhost macro build) with deterministic checksum checks, baseline comparison, and log-space geometric mean speedup |
| `@async` | [packages/async/mod.dado](packages/async/mod.dado) | Colorless algebraic-effect pluggable scheduler (`effect Async`) + Deterministic Simulation Testing (DST) with virtual clock fast-forward, channel deadlock detection, and byte-exact race replay |

## Quick Start (Zero-Dependency Cold Bootstrap)

Requires only a host ISO C99 compiler (`clang`, `gcc`, or `cc`). No Rust or Cargo needed.

```powershell
# Windows (PowerShell): cold-start build target/dado.exe from selfhost/bootstrap.c.gz
powershell -ExecutionPolicy Bypass -File scripts/bootstrap.ps1

# Rebuild target/dado.exe directly from selfhost/cli/main.dado source
powershell -ExecutionPolicy Bypass -File scripts/bootstrap.ps1 -FromSource
```

```bash
# Linux / macOS: cold-start build target/dado from selfhost/bootstrap.c.gz
./scripts/bootstrap.sh

# Rebuild target/dado directly from selfhost/cli/main.dado source
./scripts/bootstrap.sh --from-source
```

```bash
# Typecheck & run via the pure-Dado CEK reference interpreter
./target/dado check examples/digest/main.dado
./target/dado run examples/digest/main.dado --schema

# Standalone V2 AST-bundled executable
./target/dado build examples/digest/main.dado -o digest

# Native C99 AOT compilation (requires clang / gcc / cc)
./target/dado build examples/digest/main.dado --native -o digest_native
./target/dado build examples/digest/main.dado --emit-c digest.c

# Run the official pure-Dado comprehensive regression suite
./target/dado build tests/mod.dado --native -o target/dado_tests
./target/dado_tests

# Run the Zero-Rust 6-step release gate (@gate)
./target/dado build packages/gate/mod.dado --native -o target/gate
./target/gate --run_bootstrap true --run_tests true --run_privacy true

# Self-hosted Stage 2 fixed-point bootstrap (refreshes selfhost/bootstrap.c.gz)
./target/dado bootstrap selfhost/cli/main.dado -o selfhost/bootstrap.c.gz
```

## Native AOT Performance (`@bench`, Windows x64, `clang -O2`, `warmup=1`, `runs=5`)

| Benchmark | `v0.14.2` Med | Current Med | Speedup | Delta | Key Optimization |
| --- | ---: | ---: | ---: | ---: | --- |
| `bytes_bitwise` | 136.00 ms | **6.00 ms** | **22.67×** | -95.59% | Local non-escaping `int64_t` reg promotion & scalar-slot SROA |
| `effects_fiber` | 100.00 ms | **12.00 ms** | **8.33×** | -88.00% | Bounded Fiber pool for algebraic effects |
| `list_map_cow` | 91.00 ms | **26.00 ms** | **3.50×** | -71.43% | Slab hash buckets, zero-rehash clone & Perceus fast paths |
| `record_field` | 109.00 ms | **49.00 ms** | **2.22×** | -55.05% | Monomorphic Record `_ic` & O(1) empty-target spread |
| `generics_poly` | 111.00 ms | **64.00 ms** | **1.73×** | -42.34% | Scalar-slot SROA & hybrid unboxed numeric specialization |
| `extern_handle` | 99.00 ms | **70.00 ms** | **1.41×** | -29.29% | On-demand `DADO_ENABLE_EXTERN` & runtime fast paths |
| `string_scan` | 109.00 ms | **78.00 ms** | **1.40×** | -28.44% | 256B stack-inline `DadoBuf` |
| `macro_selfhost_build` | 2,797.00 ms | **2,485.00 ms** | **1.13×** | -11.15% | Clang PCH (`-include-pch`) cache & selfhost speedups |
| `arith_fib` | 55.00 ms | **54.00 ms** | **1.02×** | -1.82% | Unboxed scalar baseline preserved |
| **Summary (9/9 OK)** | **3,607.00 ms** | **2,844.00 ms** | **2.62× geomean** (`1.27×` total) | — | 100% checksum parity across all workloads |
| `par_multi_core` (`v0.17` scaling) | `421.00 ms` (`DADO_THREADS=1`) | **84.00 ms** (multi-core) | **5.01×** | -80.05% | `par_map` + `mark_shared` RO table + 4-way `wire` auto-DAG parallel (100% checksum parity) |

## Brand, Wordmark & Joinery Icons (`assets/wordmark/`, `assets/icons/`)

<p align="center">
  <img src="assets/icons/dado-joinery-3.svg" alt="Dado 3-Block Joinery" height="64">
</p>

The Dado emblem depicts a pixel-crisp woodworking **dado joinery** block representing composable Lego cells locked cleanly by typed wires, paired with the modular geometric wordmark:

- Wordmark (`assets/wordmark/`): light/dark/auto SVGs (`dado-wordmark.svg`, `dado-wordmark-dark.svg`, `dado-wordmark-auto.svg`) and raster PNGs (`dado-wordmark-{32,128,512}.png`, `dado-wordmark-dark-{128,512}.png`).
- Primary emblem & favicons (`assets/icons/`): `dado.svg`, `dado-{32,128,512}.png`, `favicon.ico`, and multi-block banners (`dado-joinery.svg`, `dado-joinery-3.svg`).
- 12 real-world timber palettes (`assets/icons/woods/dado-*.svg`) & 8 expressions (`assets/icons/expressions/dado-*.svg`).
- Zero-dependency icon generator: `python assets/icons/render.py --list` (configured via `assets/icons/palettes.json`).
