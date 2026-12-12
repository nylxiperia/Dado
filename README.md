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
  <strong>An Agent-first, canonical, Lego-modular programming language with hard capability isolation, 3-layer structured concurrency &amp; DST, colorless algebraic effects, lightweight parametric generics, controlled C99 &amp; JS/ESM FFI, and a Zero-Rust purely self-hosted native + JavaScript compiler.</strong>
</p>

**Dado** (`.dado`, CLI `dado`) is engineered for reliable AI-Agent and human-in-the-loop software construction: hard capability isolation (`cell` / `wire` / `cap`), a **Five-View Deterministic Agent-Compiler Protocol (`auto_import`, `dado explain`, `dado patch` semantic AST surgery, numbered `receipts`, bounded runtime `blame`, and the official `@mcp` stdio JSON-RPC 2.0 server package)**, **zero-keyword syntax ergonomics & control-flow optional narrowing (`+=`/`-=`/`*=`/`/=`, `for i in a..b`, `for i, x in xs`, `let { a, b: x }`, multi-pattern & guarded `match`, sound `T?` -> `T` narrowing)**, **comment-preserving formatter & `dado fix` autofix (`--dry-run`/`--diff`)**, **plug-and-play zero-dependency JavaScript / ES Module backend with runtime tree-shaking (`dado build --target js`, browser/Bun/Node/Deno dual ESM+CLI, `@dom` declarative UI &amp; SSR)**, **3-layer structured concurrency (Lean 4-style 1-bit biased RC `mark_shared` + TLS pools, `par_map` &amp; capability-aware `wire` auto-DAG parallelism, and `@async` algebraic-effect DST simulation)**, **colorless algebraic effects (`effect` / `fn ... with ...` / `handle { ... } with { ... }`) with one-shot delimited continuations**, **controlled host FFI (`@extern`) &amp; linear opaque resource handles (`handle<Tag>`)**, **lightweight parametric generics (`type` / `fn <T>`) with hybrid C99 codegen**, static type &amp; ADT exhaustiveness checking with machine-actionable `fix_hint`s, copy-on-write local mutability, **zero-copy `bytes` views with Perceus (`rc == 1`) in-place mutation**, **64-bit bitwise operators (`& | ^ << >> ~`) &amp; `0x`/`0b` literals**, **24 pure builtins** + an **8-pack / 64-op** minimal runtime, a built-in headless Agent IDE (`map` / `def --body` / `refs` / `inspect --body` / `explain` / `patch` / `trace` / `refactor rename|swap|unused|move` / batch `dado test`), standalone V2 AST bundling, and a **100% Zero-Rust purely self-hosted compiler, CEK interpreter, C99 AOT + JS/ESM backends, and 21-command CLI (`v0.21.0-turbo`)**.

See [SPEC.md](SPEC.md) for the complete canonical language manual, [LLMS.md](LLMS.md) for the single-page ultra-dense LLM/Agent cheat sheet, [tests/mod.dado](tests/mod.dado) for the pure-Dado official regression suite (13 suites / 73 tests), and the 7 official zero-core-bloat pure-Dado packages under `packages/`: [packages/mcp](packages/mcp/mod.dado) (`@mcp`), [packages/dom](packages/dom/mod.dado) (`@dom` + [examples/web_app](examples/web_app/main.dado)), [packages/fuzz](packages/fuzz/mod.dado) (`@fuzz`), [packages/gate](packages/gate/mod.dado) (`@gate`), [packages/lens](packages/lens/mod.dado) (`@lens`), [packages/bench](packages/bench/mod.dado) (`@bench`), and [packages/async](packages/async/mod.dado) (`@async`).

## Highlights (`v0.21.0-turbo` — Parallel native builds and runtime optimizations)

- **Incremental C99 builds**. Multi-module `--native` builds compile independent translation units in parallel. Use `--jobs 1` through `--jobs 16` to set concurrency, `--split` to force a single-module split, and `--emit-split <dir>` to inspect generated files. Build JSON reports object cache hits and misses. External C sources rebuild on every invocation so changes to included headers take effect.
- **Runtime and code generation**. Native code borrows eligible parameters. Single-byte ASCII strings reuse immutable storage, and lists known to contain only immediate values skip element-by-element reference counting.

- **Five-View Deterministic Agent-Compiler Protocol (0 LLM, 0 Hallucination, Millisecond-Scale)**:
  - **View 1 — Fuzzy Write-Dialect (`auto_import`)**: Lazy cross-project export scanner (UTF-8 BOM, multi-line string, and multi-line `@extern` safe; strictly bounded inside project root; skips `@pkg`; never creates import cycles `MOD001`). On a unique project export, `dado check` emits `fix_hint: add: use "<rel>" { <sym> }`; `dado fix` and `dado patch` auto-inject `use` and re-check cleanly (cycle rollback preserves all other valid fixes while dropping only the cyclic hint; multi-file ambiguity never guesses).
  - **View 2 — Canonical Storage &amp; Execution**: Authoritative `.dado` source and AST remain 100% strict (runtime and capability security semantics untouched), and `cell` stays a pure Lego interface (`///` summary + typed `in`/`out` + `cap`, with zero CLI or MCP code inside `cell`).
  - **View 3 — Explicit Wiring &amp; Official `@mcp` Adapter (`packages/mcp/`)**: `wire` stays explicit (no high-freedom blind auto-wiring). MCP stdio exposure lives outside the compiler core as the **7th official pure-Dado package `@mcp`** (`packages/mcp/mcp_stdio.c` recoverable line framing with `ferror`/NUL/`>16MB` soft-error resilience + `packages/mcp/mod.dado` strict JSON-RPC 2.0 router, per-module scoped `type_map`, uniform injection-proof `dado test --cell --in` dispatch for both `cell` and `wire`, `--cell <name>` / `--expose all|entry` / `--mock_cap`, compiled via `dado build packages/mcp/mod.dado --native -o target/mcp.exe`).
  - **View 4 — Mechanism Report (`dado explain`), Numbered Receipts &amp; Runtime `blame`**:
    - `dado explain <file.dado> [--cell <name|file:name>] [--format json|compact]` generates an ultra-low-token architecture sheet featuring `flow_line` (`[A || B]` Auto-DAG parallel batches aligned via `desugar_program` to C99 AOT), leading-comment cell summaries (no blank-line absorption, steps over `@extern`), risk-tiered `caps_by_tier`, focus mode (`--cell`, emitting `EXP002` ambiguity candidates on cross-module collisions), and numbered `receipts` (`#1..#N` with `reason`).
    - `dado check`, `dado fix`, `dado explain`, and `dado patch` emit transparent numbered `receipts` alongside backward-compatible `repairs`.
    - Runtime errors in `dado run`, `dado trace`, and `dado test` attach compact `blame: { unit_kind, unit, file, line, code, msg, hint?, input_preview? }` via bounded streaming `ival_to_preview_str` (`<=200` chars, `<bytes:N>`, `<handle:Tag>`, zero full-blob serialization).
  - **View 5 — Semantic Edit Engine (`dado patch`)**: `dado patch <file.dado> --ops <json|@path|@-> [--dry-run] [--diff] [--apply]` defaults to dry-run and writes atomically via `dcli_atomic_write` **only** when post-patch `check_program` passes with 0 diagnostics (rejects `@pkg`/external paths `MOD004`/`PAT004`). Supports 6 atomic AST surgery ops — `replace_unit` (with virtual line remapping preserving both host comments and new snippet comments), `add_unit`, `delete_unit` (blocks with `PAT003` + ref hits if referenced), `rewire_call` (body + input defaults), `update_caps` (explicit least-privilege cap edit; `CAP001` is never auto-added), and `reject_guess` — plus post-patch fuzzy washing, `semantic_diff` impact receipts (`caps_added`, `caps_removed`, `contracts_changed`, `units_added`, `units_removed`, `units_modified`, canonical-keyed transitive `affected_wires` across `wire -> cell -> fn`), and diagnostics `EXP002`, `PAT001..005`.
- **Zero-Keyword Syntax Ergonomics &amp; Control-Flow Narrowing (Unified `desugar.dado` Mid-End)**:
  - **Compound Assignments, Range/Indexed Loops &amp; Record Destructuring**: `+=`, `-=`, `*=`, `/=` on local `mut` vars, indexed elements, and nested mutable paths (dynamic index expressions evaluated strictly once via `desugar.dado`); half-open `for i in a..b` (`[a, b)`, `INT64_MAX`-safe, `continue`-safe, immutable `i: int`) and indexed `for i, x in xs` (`list`/`bytes`); lightweight `let { a, b: x } = expr` Record destructuring with `FLD002` field suggestions.
  - **Enhanced `match` &amp; Sound Optional Flow Narrowing**: Multi-patterns `p1 | p2 => ...` (identical binding sets), bare variable binding `n`, and strict-`bool` conditional guards `pat if cond => ...` (guarded arms excluded from `MAT002` exhaustiveness; leak-free C99 RC &amp; full effectful guard support across CEK/C99/JS). Control-flow optional narrowing automatically refines `T?` -> `T` across `x != none`, `x == none`, `!cond`, `&&`/`||` RHS, `while` conditions, and early-return blocks (`if x == none { ret ... }`), with full `let mut` reassignment invalidation soundness across sub-expressions and lambda/`handle` boundaries.
- **Comment-Preserving Formatter, 5-Family Autofix (`dado fix`) &amp; Upgraded Agent IDE**:
  - **Zero-Loss Comments &amp; Preview Diffs**: `lexer.dado` + `parser.dado` + `formatter.dado` preserve leading, inline, block-internal, and trailing EOF `//` comments (normalizing `#` -> `//`) with 0 comment loss and 100% idempotency. `dado fix <file> [--dry-run] [--diff]` previews edits &amp; unified diffs without touching disk across 5 expanded autofix families: (1) JS/Python reflexes (`===`/`!==`, `elseif`, `=>`/`->`); (2) 8-pack/cross-pack synonyms (`json.parse`, `str.split`, `bytes.decode`, `time.timestamp`, `env.getenv`, `file.read`, etc.) + built-in synonyms (`length`, `reduce`, `flatMap`, `filterMap`, `sortBy`, `groupBy`, `parMap`, `uniq`); (3) typed method-call reflexes (`s.trim()` -> `txt.trim(text: s)`, `xs.map(f)` -> `xs |> map(f)`, safe against chained user record closures); (4) `dado fix`-only `named_arg_fill` (while `dado check` stays strict on `ARG001`/`CAL001`); (5) `dado fix`-only same-frame local `add_mut` (never mutating params, crossing lambda/`handle`, or auto-adding `cap`).
  - **Headless IDE, Machine-Actionable Diagnostics &amp; Batch `dado test`**: `dado check` attaches `fix_hint` on `CAP001`, `MUT001`, `ARG001`, `NAM001`, `FLD002`, and `CAL001`; `dado def`/`inspect <file> <sym> --body` attach exact source slices (`body` + `end_line`); `dado inspect` covers all 24 pure built-ins via unified `std_registry.dado`; `dado refactor unused <file> [--apply]` cleans unused `use` imports preserving comments (skips `@pkg`); `dado refactor move <file> <symbol> --to <target> [--apply]` moves top-level declarations across modules with import rewriting, 3+ node cycle checks (`REF003`), comment preservation, and symlink-safe atomic writes (`MOD004`/`REF004`); `dado test <dir_or_file>` auto-discovers and runs all 0-param `test_*` fns and 0-required-input `test_*` cells in `*_test.dado` / `test_*.dado` files.
- **Plug-and-Play Pure-Dado JavaScript / ES Module Backend (`dado build --target js` / `--js`) with Runtime Tree-Shaking**:
  - **Tree-Shaken Zero-Dependency `.mjs` Output (`codegen_js.dado`, `codegen_js_rt.dado`)**: `scan_js_features` + `js_runtime_prelude_for` shrinks minimal `.mjs` bundles by ~62.5% (`104 KB -> 39 KB`), trims `examples/web_app` by ~48.7 KB, and emits 0-generator synchronous fast-path code whenever a program uses no algebraic effects. Still exports `{ run, schema, toolMeta, $dado }` for direct browser/Bun/Node/Deno `import` while retaining full Dado CLI flags (`--schema`, `--max-chars`, `--arg`).
  - **Full Three-Engine Semantic Parity & Hardened Security**: Exact 64-bit `BigInt` checked arithmetic (`OVF001`/`DIV001`), pure-JS BLAKE3, deep COW `$share` isolation across `ok`/`err`/ADT/containers, generator-based algebraic effects with scope-chain/suspended-owner & `cell`/`wire` isolation guards (`EFF001..003`), suspended call-depth accounting (`VM004`), prototype-pollution-free `$dadoToJs` & `JSON.parse` schema, safe nested ESM `run(rawInputs)` import, browser `CAP001` hard faults on `fs.*`/`exec.run`, and hardened `@extern(abi: "js")` validation (`EXT001..004`, `[extern] js_sources` path containment `BLD003`, `BLD005`).
  - **Official `@dom` Package & Interactive Web App (`packages/dom/mod.dado`, `examples/web_app/`)**: Pure Elm/MVU `VNode` AST and XSS/URL-safe zero-cap SSR (`render_html`) plus controlled `@extern(abi: "js", cap: "dom")` DOM patching verified end-to-end in Bun (`examples/web_app/main.dado --mode demo`).

- **3-Layer Structured Concurrency (`par_map` + `wire` Auto-DAG + `@async` DST)**:
  - **Runtime Foundation (`runtime_c/parts/00..08_*.h`)**: Full `DADO_TLS` thread-local runtime state & inline caches, Lean 4-style 1-bit biased RC (`DADO_RC_SHARED_BIT` + iterative transactional `dado_mark_shared` enforcing `ISO004`/`ISO005`/`EFF003`), and a zero-dependency Win32/POSIX fork-join thread pool controlled by `DADO_THREADS` (spawning zero OS threads when unused or `DADO_THREADS=1`).
  - **Data & Pipeline Parallelism**: First-class pure builtin `par_map` (deterministic output & minimum-index `?` error propagation, static `EFF001` guard) and capability-aware `wire` auto-DAG parallelism (`dado inspect` reports `auto_par_batches`, with strict write barriers keeping `fs.write`/`fs.del`/`exec`/`@extern`/sidecar cells serial). Measured **5.01×** real multi-core wall-clock speedup on `@bench` `par_multi_core` (`421.00 ms` at `DADO_THREADS=1` -> `84.00 ms` multi-core, 100% checksum parity).
  - **Pluggable Colorless `@async` & DST (`packages/async/mod.dado`)**: Pure-Dado algebraic-effect scheduler (`effect Async`) with cooperative & Deterministic Simulation Testing (DST) engines, 60-second virtual clock fast-forwarding in milliseconds, deadlock detection, and byte-exact deterministic race replay across CEK interpreter and native C99 AOT.
- **Zero-Rust Pure Self-Hosting (`0` Lines of Rust)**: `Cargo.toml`, `Cargo.lock`, and `crates/` are completely retired. The entire compiler frontend, C99 AOT backend, JS/ESM backend, CEK reference interpreter (`selfhost/cells/interp_*`), Five-View protocol engines (`explain.dado`, `patch.dado`), 21-command CLI (`selfhost/cli/`), official regression test suite (`tests/`), and 7 official packages (`packages/`) are written purely in Dado and compiled natively with only a host ISO C99 compiler (`clang`, `gcc`, or `cc`).
- **One-Line Zero-Dependency Cold Bootstrap (`selfhost/bootstrap.c.gz`)**: Build a native `target/dado` / `target/dado.exe` from scratch in seconds with zero Rust/Cargo and zero pre-existing `dado` binary via `scripts/bootstrap.ps1` or `scripts/bootstrap.sh`, then evolve directly from `.dado` source and refresh the canonical seed via `dado bootstrap`.
- **Native C99 AOT & Runtime Performance (`2.62×` Geomean Speedup across 9 Workloads)**: Bounded Fiber pool for algebraic effects (`8.33×` on `effects_fiber`), monomorphic Record inline caches (`_ic` get/set/mut) + O(1) empty-target spread + zero-rehash clone + slab-pooled hash buckets (`2.22×` on `record_field`, `3.50×` on `list_map_cow`), independent scalar-slot SROA & local non-escaping `int64_t` register promotion (`22.67×` on `bytes_bitwise`), 256-byte stack-inline `DadoBuf` (`1.40×` on `string_scan`), and automatic Clang PCH (`-include-pch`) caching with corrupt-PCH self-healing + on-demand `DADO_ENABLE_EXTERN`.
- **Colorless Algebraic Effects (`effect` / `with` / `handle`)**: Zero new hard keywords — declare `effect Log { emit(msg: str) -> any }`, annotate `fn f(...) -> R with Log`, call with ordinary syntax/pipes, and handle via deep one-shot continuations (`handle { ... } with { Log.emit(msg, resume) => ... }`) with deterministic RAII cleanup on early abort (Win32 Fibers / POSIX `<ucontext.h>` in native C99 AOT; CEK continuation capture in the pure-Dado interpreter) and strict `EFF001`/`EFF002`/`EFF003` hard-fault guards.
- **Controlled Host Bridge (`@extern`) & Opaque Linear Resource Handles (`handle<Tag>`)**: Bind native C99 host libraries via `@extern(abi: "c", symbol: "...", cap: "...") fn name(...) -> R` with `[extern]` (`c_sources`, `include_dirs`, `link_libs`) in `dado.toml` and `"dado_extern.h"`. Enforces `CAP001`/`ISO002`/`ISO003`/`EXT003`, runtime contract verification (`EXT004`), deterministic Perceus RC destructors + idempotent close (`EXT002`), deep boundary confinement (`ISO005`), and zero-compile offline testing via `dado test --mock-cap`.
- **Lightweight Parametric Generics (`type` / `fn <T>`) & Zero-Copy `bytes` / 64-Bit Bitwise**: Generic types, recursive generic ADTs (`Tree<T>`), `data.from_json<Tree<int>>`, hybrid C99 codegen (one shared 8B NaN-Boxed polymorphic body + automatic unboxed numeric specialization), zero-copy sliceable `bytes` with Perceus (`rc == 1`) in-place mutation, strict RFC 4648 Base64, 64-bit bitwise operators (`~ & | ^ << >>`), and 16 pure `bytes.*` ops.

## Architecture (`v0.21.0-turbo` — Pure Dado + Zero-Dependency C99 & JS/ESM Runtimes)

- **Zero-Dependency C99 Runtime (`runtime_c/`)**:
  - `runtime_c/parts/00..08_*.h`: modular ISO C99 runtime amalgamated into single-header `dado_rt.h` (8B NaN-Boxed `DadoVal`, 1-bit biased Perceus RC + TLS slab freelist pools, Inline8 `DadoRec` + TLS `_ic`, zero-copy `BytesView`, TLS bounded Fiber effect runtime, zero-dependency fork-join thread pool + `dado_mark_shared` + `dado_par_run` + `par_map`, and 8-pack / 64-op stdlib).
  - `runtime_c/dado_extern.h`: stable multi-TU C99 FFI header for `@extern(abi: "c")` and `handle<Tag>`.
  - `runtime_c/cli_host.c`: minimal host OS bridge for the pure-Dado CLI (`dcli_*`: stdio, realpath, temp/PCH cache dir, atomic write/hard-link, embedded runtime headers, Sidecar JSON-RPC, pure-C gzip inflate/deflate).
- **Pure-Dado Compiler, C99/JS Backends, CEK Interpreter & 21-Command CLI (`selfhost/`)**:
  - `selfhost/cli/`: modularized into 12 cohesive acyclic modules (`main`, `cli_common`, `cli_io`, `cli_loader`, `cli_interp`, `cli_exec`, `cli_fiveview`, `cli_build`, `cli_build_host`, `builder`, `manifest`, `host_extern`) driving all 21 subcommands (`check`, `fix`, `run`, `ast`, `run-ast`, `build`, `bootstrap`, `test`, `init`, `add`, `remove`, `list`, `map`, `def`, `refs`, `inspect`, `explain`, `patch`, `trace`, `refactor`, `doc`) and V2 standalone AST bundles, with one-command rebuild via `scripts/dev-rebuild.ps1`.
  - `selfhost/cells/`: 22 pure-Dado modules — unified stdlib registry (`std_registry.dado`), comment-preserving frontend (`lexer`, `parser`, `formatter`; `checker_types`, `checker_expr`, `checker`, `index`, `query`, `refactor`), Five-View deterministic protocol engines (`explain.dado`, `patch.dado`), shared immutable mid-end AST lowering pass (`desugar.dado`), C99 AOT backend (`codegen_types`, `codegen_expr`, `codegen_c`), tree-shaking JS/ESM backend (`codegen_js`, `codegen_js_rt`), and pure-Dado CEK reference interpreter (`interp_val`, `interp_ops`, `interp_step`) with bounded runtime `blame`.
  - `selfhost/bootstrap.c.gz`: deterministic, host-path-free C99 cold-start bootstrap snapshot verified by Stage 2 fixed-point convergence.

## Official Pure-Dado Packages (`packages/`) & Regression Suite (`tests/`)

| Component | Entry | Role |
| --- | --- | --- |
| `tests` | [tests/mod.dado](tests/mod.dado) | Official Zero-Rust comprehensive regression suite across 13 thematic suites (`core_lang`, `ide_and_pkg`, `bytes_bitwise`, `generics`, `extern_handle`, `effects`, `native_aot`, `manifest_and_cli_units`, `concurrency`, `js_backend`, `ergonomics_v019`, `five_view_v020`, `turbo_build_rt_v021` — 73 tests) with three-engine `interp` vs `--native` vs `--target js` (Bun) parity, `DADO_THREADS=1` determinism, Five-View &amp; `@mcp` end-to-end checks, and `-Werror -DDADO_RT_DEBUG_ALLOC` 0-leak checks |
| `@mcp` | [packages/mcp/mod.dado](packages/mcp/mod.dado) | Zero-core-bloat MCP stdio JSON-RPC 2.0 server wrapping any Dado `cell`/`wire` (`mcp_stdio.c` recoverable line framing with `ferror`/NUL/`>16MB` soft-error resilience, per-module scoped `type_map`, uniform injection-proof `dado test --cell --in` dispatch, `--cell`/`--expose all|entry`/`--mock_cap`) |
| `@dom` | [packages/dom/mod.dado](packages/dom/mod.dado) | Declarative Elm/MVU `VNode` AST, XSS/URL-safe zero-cap SSR (`render_html`), and controlled `@extern(abi: "js", cap: "dom")` DOM host bridge (+ [examples/web_app](examples/web_app/main.dado) interactive Task Board) |
| `@fuzz` | [packages/fuzz/mod.dado](packages/fuzz/mod.dado) | Automated 3-oracle compiler fuzzer (Interp-vs-Native + `-DDADO_RT_DEBUG_ALLOC` diff, `dado fix` idempotency roundtrip, malformed-input `check`/`map` no-hang mutation) + reusable `xorshift64` / `Gen<T>` generator ([rng.dado](packages/fuzz/rng.dado)) |
| `@gate` | [packages/gate/mod.dado](packages/gate/mod.dado) | One-click Zero-Rust 6-step release gate (`zero_rust_clean`, 11-entrypoint `selfhost_check_strict` incl. `packages/mcp/mod.dado`, 2-round `bootstrap_zero_drift` + seed sync, `dado_test_suite`, `spec_mirror_sync`, and `privacy_scan` incl. decompressed `selfhost/bootstrap.c.gz`) |
| `@lens` | [packages/lens/mod.dado](packages/lens/mod.dado) | Agent-first multi-language (`.dado`/`.c`/`.h`) symbol outline, exact symbol slice, word-boundary `refs`, and brace-balanced atomic `replace` (dry-run by default) |
| `@bench` | [packages/bench/mod.dado](packages/bench/mod.dado) | 10-workload native/interp benchmark suite (`9` micro incl. `par_multi_core` + `1` selfhost macro build) with deterministic checksum checks, baseline comparison, and log-space geometric mean speedup |
| `@async` | [packages/async/mod.dado](packages/async/mod.dado) | Colorless algebraic-effect pluggable scheduler (`effect Async`) + Deterministic Simulation Testing (DST) with virtual clock fast-forward, channel deadlock detection, and byte-exact race replay (CEK, C99 Native & JS/Bun) |

## Quick Start (Zero-Dependency Cold Bootstrap)

Requires only a host ISO C99 compiler (`clang`, `gcc`, or `cc`). No Rust or Cargo needed.

```powershell
# Windows (PowerShell): cold-start build target/dado.exe from selfhost/bootstrap.c.gz
powershell -ExecutionPolicy Bypass -File scripts/bootstrap.ps1

# Rebuild target/dado.exe directly from selfhost/cli/main.dado source (or one-command dev rebuild)
powershell -ExecutionPolicy Bypass -File scripts/bootstrap.ps1 -FromSource
powershell -ExecutionPolicy Bypass -File scripts/dev-rebuild.ps1
```

```bash
# Linux / macOS: cold-start build target/dado from selfhost/bootstrap.c.gz
./scripts/bootstrap.sh

# Rebuild target/dado directly from selfhost/cli/main.dado source
./scripts/bootstrap.sh --from-source
```

```bash
# Typecheck, preview comment-preserving autofix diffs, explain architecture, & run via the pure-Dado CEK reference interpreter
./target/dado check examples/web_app/main.dado
./target/dado fix examples/web_app/main.dado --diff
./target/dado explain examples/web_app/main.dado --format compact
./target/dado run examples/web_app/main.dado --schema
./target/dado test tests/

# Build & expose any Dado cell/wire over MCP stdio JSON-RPC 2.0 (@mcp)
./target/dado build packages/mcp/mod.dado --native -o target/mcp
./target/mcp --file examples/web_app/main.dado --expose entry

# Standalone V2 AST-bundled executable
./target/dado build examples/web_app/main.dado -o web_app

# Native C99 AOT compilation (requires clang / gcc / cc)
./target/dado build examples/web_app/main.dado --native -o web_app_native
./target/dado build examples/web_app/main.dado --emit-c web_app.c
./target/dado build tests/mod.dado --native --jobs 4 --emit-split target/units -o target/dado_tests

# Zero-dependency JavaScript / ES Module compilation (runs in browsers, Bun, Node, Deno)
./target/dado build examples/web_app/main.dado --target js -o examples/web_app/app.mjs
bun examples/web_app/app.mjs --mode demo

# Run the official pure-Dado comprehensive regression suite
./target/dado build tests/mod.dado --native -o target/dado_tests
./target/dado_tests

# Run the Zero-Rust 6-step release gate (@gate)
./target/dado build packages/gate/mod.dado --native -o target/gate
./target/gate --run_bootstrap true --run_tests true --run_privacy true --spec_mirror ../SPEC.md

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
