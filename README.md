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
  <strong>An Agent-first, canonical, Lego-modular programming language with hard capability isolation, algebraic effects, lightweight parametric generics, and an embedded native C99 self-hosted compiler.</strong>
</p>

**Dado** (`.dado`, CLI `dado`) is designed for reliable AI-Agent and human-in-the-loop software construction: hard capability isolation (`cell` / `wire` / `cap`), **colorless algebraic effects (`effect` / `fn ... with ...` / `handle { ... } with { ... }`) with one-shot delimited continuations**, **controlled host FFI (`@extern`) & linear opaque resource handles (`handle<Tag>`)**, **lightweight parametric generics (`type / fn <T>`) with hybrid C99 codegen**, static type & ADT exhaustiveness checking, copy-on-write local mutability, **zero-copy `bytes` views with Perceus (`rc == 1`) in-place mutation**, **64-bit bitwise operators (`& | ^ << >> ~`) & `0x`/`0b` integer literals**, an **8-pack / 64-op** minimal runtime, a built-in headless Agent IDE (`map` / `def` / `refs` / `inspect` / `trace` / `refactor`), precompiled-AST single-file bundling, a self-hosted C99 AOT native compiler (`dado build --native`), and an embedded native C99 self-hosted frontend (`v0.14.0`).

See [SPEC.md](SPEC.md) for the complete canonical language manual, [LLMS.md](LLMS.md) for the single-page ultra-dense LLM/Agent cheat sheet, and the 5 official zero-core-bloat pure-Dado packages under `packages/`: [packages/http](packages/http/mod.dado) (`@http` + [examples/http_fetch](examples/http_fetch/main.dado)), [packages/fuzz](packages/fuzz/mod.dado) (`@fuzz`), [packages/gate](packages/gate/mod.dado) (`@gate`), [packages/lens](packages/lens/mod.dado) (`@lens`), and [packages/bench](packages/bench/mod.dado) (`@bench`).

## Highlights (`v0.15.0-perf-bench` — Native AOT Performance & Official `@bench` Suite)

- **Native C99 AOT & Runtime Performance (`2.62×` Geomean Speedup across 9 Workloads)**: Bounded Fiber pool for algebraic effects (`8.33×` on `effects_fiber`), monomorphic Record inline caches (`_ic` get/set/mut) + O(1) empty-target spread + zero-rehash clone + slab-pooled hash buckets (`2.22×` on `record_field`, `3.50×` on `list_map_cow`), independent scalar-slot SROA & local non-escaping `int64_t` register promotion (`22.67×` on `bytes_bitwise`), 256-byte stack-inline `DadoBuf` (`1.40×` on `string_scan`), and automatic Clang PCH (`-include-pch`) caching + on-demand `DADO_ENABLE_EXTERN` (`1.13×` on `macro_selfhost_build` with warm-PCH compile times ~550–850 ms).
- **Official Pure-Dado `@bench` Package (`packages/bench/mod.dado`)**: Self-contained 8-micro + 1-macro benchmark harness (`arith_fib`, `bytes_bitwise`, `generics_poly`, `record_field`, `list_map_cow`, `string_scan`, `extern_handle`, `effects_fiber`, `macro_selfhost_build`) with deterministic checksum validation, VM-vs-Native comparison, JSON baseline diffing, and log-space geometric mean speedup reporting.

- **Colorless Algebraic Effects (`effect` / `with` / `handle`)**: Completes the 4-step general-purpose frontier (`bytes` + 64-bit bitwise -> lightweight generics -> `@extern`/`handle<Tag>` -> algebraic effects) with zero new hard keywords (`effect`, `handle`, `with` are contextual). Declare effects via `effect Log { emit(msg: str) -> any }`, annotate effectful functions with `fn f(...) -> R with Log`, invoke ops with ordinary call/pipe syntax (no `async`/`await` coloring), and intercept via `handle { ... } with { Log.emit(msg, resume) => ... }`. Supports full one-shot delimited continuations (tail, around, abort, nested multi-effect forwarding, and direct clause mutation of outer same-frame `let mut`), deterministic RAII cleanup on early abort (Win32 Fibers + POSIX `<ucontext.h>` in native C99 AOT; stack-slice capture/relocation in the Rust VM), strict `EFF001`/`EFF002`/`EFF003` hard-fault guards (no double resume, no expired/suspended-owner resume, no escaping `cell`/`wire`/HOF/JSON boundaries), and complete `dado fix` / `map` / `def` / `refs` / `inspect` / `refactor rename` IDE support.
- **Controlled Host Bridge (`@extern`) & Opaque Linear Resource Handles (`handle<Tag>`)**: Zero new hard keywords — bind native C99 host libraries via `@extern(abi: "c", symbol: "...", cap: "...") fn name(...) -> R` with `[extern]` (`c_sources`, `include_dirs`, `link_libs`) in `dado.toml` and the embedded `"dado_extern.h"` ABI. Enforces strict capability isolation (`CAP001`/`ISO002`/`ISO003`), reserved-symbol & arity validation (`EXT003`), runtime return-type & `handle<Tag>` contract verification (`EXT004`), deterministic Perceus RC destructors + idempotent close with use-after-close protection (`EXT002`), arbitrary-depth boundary/serialization confinement (`ISO005`, incl. closure captures & `err(...)` payloads), and zero-compile offline testing via `dado test --mock-cap`.
- **Lightweight Parametric Generics (`type` / `fn <T>`) & Hybrid C99 Codegen**: reusable generic types, recursive generic ADTs (`type Tree<T> = enum(Leaf(T) | Node(...))`), and pure generic functions (`fn id<T>(x: T) -> T`, `fn swap<A, B>(...)`) with bidirectional call-site inference, explicit `<T1, T2>(...)` calls, full `dado fix` / `map` / `def` / `refs` / `inspect` / `refactor rename` support, and `--schema` / `data.from_json<Tree<int>>` recursive validation. In C99 AOT (`--native`), heap-typed generics compile to **one shared 8-byte NaN-Boxed polymorphic body** (zero code bloat), while hot pure-numeric sites (`int` / `float` / `bool`) automatically specialize into unboxed `int64_t` / `double` / `bool` functions (`d_m<id>_fng_*`) with gradual-typing safe fallback.
- **Zero-Copy `bytes` & Perceus In-Place Mutation**: `bytes` is a first-class primitive backed by ref-counted sliceable views (`BytesView`). Slicing (`b[start..end]`, `slice(b, ...)`, `bytes.slice(...)`) is O(1) zero-copy; local mutations (`b[i] = v`, `b.push(v)`, `b.pop()`) and concatenation (`b + b2`) mutate in place when uniquely owned (`rc == 1`) and copy-on-write only the visible slice when shared. JSON/CLI serialization uses strict RFC 4648 Base64 (`contentEncoding: "base64"` in `--schema`, `IN003` on invalid input).
- **64-Bit Bitwise Operators & 8-Pack / 64-Op Runtime**: full 64-bit `int` bitwise operators (`~`, `&`, `|`, `^`, `<<`, `>>`) with hex/binary literals (`0x...`, `0b...`), pure `bytes` pack (`16` ops), and binary file I/O (`fs.read_bytes`, `fs.write_bytes`) across both Rust VM and C99 AOT native runtime with byte-exact parity.

## Architecture (`v0.14.0` — 2-Crate Microkernel + Embedded Native Self-Hosted Compiler)

- **Rust 2-crate microkernel (`crates/dado-lang`, `crates/dado-cli`)**:
  - `dado-lang`: frozen 8-module bytecode compiler & single-threaded `Rc` Perceus-lite COW VM with backward liveness move optimization, record shape cache, zero-copy `BytesView`, opaque `Value::Handle` + `Op::CallExtern`, one-shot delimited continuations (`Value::Cont`, `Op::EnterHandleBody`, `Op::Perform`, `EFF001..003`), and `VM004`/`VM005` safety guards. Zero Rust lexer, parser, checker, or IDE crate.
  - `dado-cli`: minimal **8-pack / 64-op** built-in runtime (`fs`, `txt`, `data`, `bytes`, `path`, `env`, `time`, `exec`) + trace hook, Sidecar JSON-RPC protocol, `@pkg` package manager, deterministic precompiled-AST bundler, native C99 AOT driver (`--native` / `--emit-c` / `--cc`) with zero-dependency `dado_rt.h` (amalgamated at build time from 8 modular parts under `crates/dado-cli/src/runtime_c/parts/00..07_*.h`, featuring the Win32 Fiber / POSIX `<ucontext.h>` effect runtime) & `"dado_extern.h"` (`[extern]` multi-TU C99 linking), and the **Plan A embedded native selfhost FFI bridge** (`native_selfhost.rs` + `build.rs`).
- **Embedded Native Self-Hosted Frontend (Plan A)**:
  - At `cargo build` time, `build.rs` amalgamates `crates/dado-cli/src/runtime_c/parts/00..07_*.h` into single-header `dado_rt.h` and compiles it with `selfhost/bootstrap.c.gz` under `-DDADO_EMBED_SELFHOST=1` into a statically linked C99 library (`libdado_selfhost`), eliminating Rust VM overhead across all CLI commands (`check`, `run`, `ast`, `build`, `fix`, `map`, `def`, `refs`, `inspect`, `refactor`, `test`, `bootstrap`).
  - **Compile-Time Physical Air-Gapped Sandbox**: under `DADO_EMBED_SELFHOST`, direct OS capabilities (`fs.append`/`mkdir`/`move`/`del`/`find`/`read_bytes`/`write_bytes`, `env.*`, `time.*`, `exec.*`, and `getenv` step/depth overrides) are physically stripped at compile time. All allowed read-only FS calls (`fs.read`/`exists`/`stat`, enforcing `@pkg` symlink containment `SELFHOST_MOD004`) and the single virtual in-memory AST `fs.write` route strictly through Rust `SelfhostSandboxHost` FFI callbacks (zero host disk writes).
  - **Frontend Engine Switches**:
    - Default: `selfhost_engine: "native"` (embedded `libdado_selfhost`).
    - Runtime VM switch: set `DADO_FRONTEND=vm` to execute the frozen Rust VM (`selfhost/bootstrap.ast.json.gz` LEB128 binary cache) for differential verification. `DADO_BOOTSTRAP_AST=<path>` and `DADO_PROFILE_FRONTEND=1` also fall back automatically to the VM.
    - Build-time opt-out: set `DADO_DISABLE_NATIVE_SELFHOST=1` (or build without a compatible host C99 compiler) to build cleanly with the Rust VM only.
- **14-module pure-Dado self-hosted compiler, C99 AOT backend & headless IDE (`selfhost/`, 19,827 lines)**:
  Bootstrapped into dual deterministic, host-path-free snapshots: `selfhost/bootstrap.ast.json.gz` (VM fallback) and `selfhost/bootstrap.c.gz` (embedded native C99 engine).

| Module | Role | Caps | Lines |
| --- | --- | --- | ---: |
| `selfhost/main.dado` | Top-level `selfhost_compile` wire, DFS loader & IDE/AOT router | — (wire) | 590 |
| `selfhost/cells/io.dado` | File read / exists / AST write cells | `fs.read`, `fs.write` | 32 |
| `selfhost/cells/lexer.dado` | Unicode tokenizer (`0x`/`0b`, bitwise ops, `@`) & Tier-1 lexical repair | pure | 715 |
| `selfhost/cells/parser.dado` | Pratt/recursive-descent parser (`type`/`fn <T>`, `@extern`, `effect`/`with`/`handle`) & span tracking | pure | 2,556 |
| `selfhost/cells/checker_types.dado` | Type parsing, parametric generic substitution, subtype & exhaustiveness rules | pure | 2,101 |
| `selfhost/cells/checker_expr.dado` | Expression/statement type inference, algebraic effect (`EFF001..003`) & mutability checking | pure | 3,119 |
| `selfhost/cells/checker.dado` | Top-level `check_program` orchestrator, `@extern`/`handle<Tag>`, cap & isolation verification | pure | 618 |
| `selfhost/cells/formatter.dado` | Canonical AST formatter (`dado fix` & refactor output) | pure | 590 |
| `selfhost/cells/index.dado` | Shared cross-module symbol, effect, scope & generic type index | pure | 387 |
| `selfhost/cells/query.dado` | Read-only headless IDE cell (`map` / `def` / `refs` / `inspect`) | pure | 1,251 |
| `selfhost/cells/refactor.dado` | Semantic AST rewrite cell (`refactor rename` / `refactor swap`) | pure | 1,320 |
| `selfhost/cells/codegen_types.dado` | C99 AOT type layout, generic monomorphization/unboxed scalar specialization & ADT codecs | pure | 2,919 |
| `selfhost/cells/codegen_expr.dado` | C99 AOT expression/statement lowering, Perceus RC fast paths & Fiber effect codegen | pure | 2,844 |
| `selfhost/cells/codegen_c.dado` | Top-level C99 AOT Turbo emitter (`@extern` multi-TU bridge, CLI driver & embedded FFI entry) | pure | 785 |

## Official Pure-Dado Packages (`packages/`)

Zero-core-bloat packages built purely in Dado (directly runnable or compilable to native binaries via `dado build --native`):

| Package | Entry | Role |
| --- | --- | --- |
| `@http` | [packages/http/mod.dado](packages/http/mod.dado) | Safe HTTP client (`http_get` / `http_post`) with URL & header validation over `exec` |
| `@fuzz` | [packages/fuzz/mod.dado](packages/fuzz/mod.dado) | Automated 3-oracle compiler fuzzer (VM-vs-Native + `-DDADO_RT_DEBUG_ALLOC` diff, `dado fix` idempotency roundtrip, malformed-input `check`/`map` no-hang mutation) + reusable `xorshift64` / `Gen<T>` property generator ([rng.dado](packages/fuzz/rng.dado)) |
| `@gate` | [packages/gate/mod.dado](packages/gate/mod.dado) | One-click 6-step release verification pipeline (`cargo_deps_clean`, `cargo_check_strict`, 2-round `bootstrap_zero_drift`, `cargo_test_workspace`, `spec_mirror_sync`, and `privacy_scan` incl. decompressed `.gz` snapshots) |
| `@lens` | [packages/lens/mod.dado](packages/lens/mod.dado) | Agent-first multi-language (`.dado`/`.rs`/`.c`/`.h`) symbol outline, exact symbol slice, word-boundary `refs`, and brace-balanced atomic `replace` (dry-run by default) + reusable zero-cap scanner ([scanner.dado](packages/lens/scanner.dado)) |
| `@bench` | [packages/bench/mod.dado](packages/bench/mod.dado) | 9-workload native/VM benchmark suite (`8` micro + `1` selfhost macro build) with deterministic checksum checks, baseline comparison, and log-space geometric mean speedup |

## Quick Start

```bash
cargo build --release

# Typecheck & run (uses embedded native selfhost engine by default)
./target/release/dado check examples/digest/main.dado
./target/release/dado run examples/digest/main.dado --schema

# Optional: force frozen Rust VM frontend for differential verification
DADO_FRONTEND=vm ./target/release/dado check examples/digest/main.dado

# Standalone AST-bundled executable
./target/release/dado build examples/digest/main.dado -o digest.exe

# Native C99 AOT compilation (requires clang / gcc / cc)
./target/release/dado build examples/digest/main.dado --native -o digest_native.exe
./target/release/dado build examples/digest/main.dado --emit-c digest.c
./target/release/dado build examples/digest/main.dado --native --cc clang -o digest_native.exe

# Self-hosted Stage 2 fixed-point bootstrap (emits bootstrap.ast.json.gz + bootstrap.c.gz)
./target/release/dado bootstrap
```

## Verified Benchmarks & Quality Gates (`v0.15.0-perf-bench`, Windows x64, `clang -O2`)

### Native AOT Performance (`@bench` vs `v0.14.2` Baseline, `warmup=1`, `runs=5`)

| Benchmark | `v0.14.2` Med | `v0.15.0` Med | Speedup | Delta | Key Optimization |
| --- | ---: | ---: | ---: | ---: | --- |
| `bytes_bitwise` | 136.00 ms | **6.00 ms** | **22.67×** | -95.59% | Local non-escaping `int64_t` reg promotion & scalar-slot SROA |
| `effects_fiber` | 100.00 ms | **12.00 ms** | **8.33×** | -88.00% | Bounded Fiber pool for algebraic effects |
| `list_map_cow` | 91.00 ms | **26.00 ms** | **3.50×** | -71.43% | Slab hash buckets, zero-rehash clone & Perceus fast paths |
| `record_field` | 109.00 ms | **49.00 ms** | **2.22×** | -55.05% | Monomorphic Record `_ic` & O(1) empty-target spread |
| `generics_poly` | 111.00 ms | **64.00 ms** | **1.73×** | -42.34% | Scalar-slot SROA & hybrid unboxed numeric specialization |
| `extern_handle` | 99.00 ms | **70.00 ms** | **1.41×** | -29.29% | On-demand `DADO_ENABLE_EXTERN` & runtime fast paths |
| `string_scan` | 109.00 ms | **78.00 ms** | **1.40×** | -28.44% | 256B stack-inline `DadoBuf` |
| `macro_selfhost_build` | 2,797.00 ms | **2,485.00 ms** | **1.13×** | -11.15% | Clang PCH (`-include-pch`) cache & embedded selfhost speedups |
| `arith_fib` | 55.00 ms | **54.00 ms** | **1.02×** | -1.82% | Unboxed scalar baseline preserved |
| **Summary (9/9 OK)** | **3,607.00 ms** | **2,844.00 ms** | **2.62× geomean** (`1.27×` total) | — | 100% checksum parity across all workloads |

### End-to-End CLI Speedup (Embedded Native Selfhost vs `DADO_FRONTEND=vm`)

| CLI Command | Embedded Native (Plan A) | Rust VM (`DADO_FRONTEND=vm`) | Speedup |
| --- | ---: | ---: | ---: |
| `dado check examples/digest/main.dado` | **12.7 ms** | 46.6 ms | **3.67×** |
| `dado check selfhost/main.dado` (10 modules) | **219 ms** | 742 ms | **3.39×** |
| `dado map examples/digest/main.dado` | **13.9 ms** | 43.6 ms | **3.14×** |
| `dado map selfhost/main.dado` | **218 ms** | 757 ms | **3.47×** |
| `dado build selfhost/main.dado --emit-c` | **396 ms** | 1,180 ms | **2.98×** |

### Bootstrap Fixed Point, Memory Safety & Test Suite

- **Stage 2 Dual-Snapshot Bootstrap Fixed Point (`dado bootstrap`)**: `14 modules`, `151,070 tokens`, `8,356,647 B` canonical AST (`840,464 B` `bootstrap.ast.json.gz`, `ast_sha256` `28ec0148...62173b`) + `522,927 B` `bootstrap.c.gz` (`c_sha256` `b97169a5...72684f`), `stages: 2`, `fixed_point: true`, zero drift across two consecutive full release rebuild + bootstrap rounds.
- **Native Engine Stress, Leak & Differential Fuzz Verification**: Algebraic effects (nested Fiber forwarding, RAII early-abort dtors, `EFF001..003`, `?` propagation, frame relocation) + multi-TU `@extern` + `handle<Tag>` + hybrid generics / `bytes` / bitwise regressions compiled under `-std=c99 -O2 -Wall -Wextra -Werror -Wno-unused-function -DDADO_RT_DEBUG_ALLOC` -> **0 warnings, 0 leaks, 0 double-frees**; native `@fuzz` (`--cases 20 --mode all --seed 20261208`) -> **`60/60` passing** (`20/20` VM-vs-Native + leak diff, `20/20` `dado fix` roundtrip, `20/20` malformed-input `check`/`map` mutation).
- **Test Suite & Release Gate (`@gate`)**: **`106/106` passing** (`30` unit + `76` integration tests across 7 parallel test suites under `crates/dado-cli/tests/`, `0` compiler warnings under `RUSTFLAGS="-D warnings"`), verified end-to-end by native `@gate` 6/6 steps passing (`ok: true`).

## Brand, Wordmark & Joinery Icons (`assets/wordmark/`, `assets/icons/`)

<p align="center">
  <img src="assets/icons/dado-joinery-3.svg" alt="Dado 3-Block Joinery" height="64">
</p>

The Dado emblem depicts a pixel-crisp woodworking **dado joinery** block representing composable Lego cells locked cleanly by typed wires, paired with the modular geometric wordmark:

- Wordmark (`assets/wordmark/`): light/dark/auto SVGs (`dado-wordmark.svg`, `dado-wordmark-dark.svg`, `dado-wordmark-auto.svg`) and raster PNGs (`dado-wordmark-{32,128,512}.png`, `dado-wordmark-dark-{128,512}.png`).
- Primary emblem & favicons (`assets/icons/`): `dado.svg`, `dado-{32,128,512}.png`, `favicon.ico`, and multi-block banners (`dado-joinery.svg`, `dado-joinery-3.svg`).
- 12 real-world timber palettes (`assets/icons/woods/dado-*.svg`) & 8 expressions (`assets/icons/expressions/dado-*.svg`).
- Zero-dependency icon generator: `python assets/icons/render.py --list` (configured via `assets/icons/palettes.json`).
