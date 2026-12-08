<p align="center">
  <img src="assets/icons/dado.svg" alt="Dado Joinery Icon" width="112" height="112">
</p>

<h1 align="center">Dado</h1>

<p align="center">
  <strong>An Agent-first, canonical, Lego-modular programming language with hard capability isolation and an embedded native C99 self-hosted compiler.</strong>
</p>

**Dado** (`.dado`, CLI `dado`) is designed for reliable AI-Agent and human-in-the-loop software construction: hard capability isolation (`cell` / `wire` / `cap`), static type & ADT exhaustiveness checking, copy-on-write local mutability, a built-in headless Agent IDE (`map` / `def` / `refs` / `inspect` / `trace` / `refactor`), precompiled-AST single-file bundling, a self-hosted C99 AOT native compiler (`dado build --native`), and an embedded native C99 self-hosted frontend (`v0.10.0-native-frontend`).

See [SPEC.md](SPEC.md) for the complete canonical language manual, [LLMS.md](LLMS.md) for the single-page ultra-dense LLM/Agent cheat sheet, and [packages/http](packages/http/mod.dado) (`@http`) + [examples/http_fetch](examples/http_fetch/main.dado) for the first official zero-core-bloat pure-Dado package.

## Architecture (`v0.10.0-native-frontend` — 2-Crate Microkernel + Embedded Native Self-Hosted Compiler)

- **Rust 2-crate microkernel (`crates/dado-lang`, `crates/dado-cli`)**:
  - `dado-lang`: frozen 8-module bytecode compiler & single-threaded `Rc` Perceus-lite COW VM with backward liveness move optimization, record shape cache, and `VM004`/`VM005` safety guards. Zero Rust lexer, parser, checker, or IDE crate.
  - `dado-cli`: minimal 7-pack built-in runtime (`fs`, `txt`, `data`, `path`, `env`, `time`, `exec`) + trace hook, Sidecar JSON-RPC protocol, `@pkg` package manager, deterministic precompiled-AST bundler, native C99 AOT driver (`--native` / `--emit-c` / `--cc`) with embedded zero-dependency `dado_rt.h`, and the **Plan A embedded native selfhost FFI bridge** (`native_selfhost.rs` + `build.rs`).
- **Embedded Native Self-Hosted Frontend (Plan A)**:
  - At `cargo build` time, `build.rs` compiles `dado_rt.h` + `selfhost/bootstrap.c.gz` with `-DDADO_EMBED_SELFHOST=1` into a statically linked C99 library (`libdado_selfhost`), eliminating Rust VM overhead across all CLI commands (`check`, `run`, `ast`, `build`, `fix`, `map`, `def`, `refs`, `inspect`, `refactor`, `test`, `bootstrap`).
  - **Compile-Time Physical Air-Gapped Sandbox**: under `DADO_EMBED_SELFHOST`, direct OS capabilities (`fs.append`/`mkdir`/`move`/`del`/`find`, `env.*`, `time.*`, `exec.*`, and `getenv` step/depth overrides) are physically stripped at compile time. All allowed read-only FS calls (`fs.read`/`exists`/`stat`, enforcing `@pkg` symlink containment `SELFHOST_MOD004`) and the single virtual in-memory AST `fs.write` route strictly through Rust `SelfhostSandboxHost` FFI callbacks (zero host disk writes).
  - **Frontend Engine Switches**:
    - Default: `selfhost_engine: "native"` (embedded `libdado_selfhost`).
    - Runtime VM switch: set `DADO_FRONTEND=vm` to execute the frozen Rust VM (`selfhost/bootstrap.ast.json.gz` LEB128 binary cache) for differential verification. `DADO_BOOTSTRAP_AST=<path>` and `DADO_PROFILE_FRONTEND=1` also fall back automatically to the VM.
    - Build-time opt-out: set `DADO_DISABLE_NATIVE_SELFHOST=1` (or build without a compatible host C99 compiler) to build cleanly with the Rust VM only.
- **10-module pure-Dado self-hosted compiler, C99 AOT backend & headless IDE (`selfhost/`, 13,020 lines)**:
  Bootstrapped into dual deterministic, host-path-free snapshots: `selfhost/bootstrap.ast.json.gz` (VM fallback) and `selfhost/bootstrap.c.gz` (embedded native C99 engine).

| Module | Role | Caps | Lines |
| --- | --- | --- | ---: |
| `selfhost/main.dado` | Top-level `selfhost_compile` wire, DFS loader & IDE/AOT router | — (wire) | 587 |
| `selfhost/cells/io.dado` | File read / exists / AST write cells | `fs.read`, `fs.write` | 32 |
| `selfhost/cells/lexer.dado` | Unicode tokenizer & Tier-1 lexical repair | pure | 665 |
| `selfhost/cells/parser.dado` | Pratt/recursive-descent parser & span tracking | pure | 1,784 |
| `selfhost/cells/checker.dado` | Static type, cap, isolation & ADT exhaustiveness checker | pure | 3,217 |
| `selfhost/cells/formatter.dado` | Canonical AST formatter (`dado fix` & refactor output) | pure | 525 |
| `selfhost/cells/index.dado` | Shared cross-module symbol, scope & type index | pure | 320 |
| `selfhost/cells/query.dado` | Read-only headless IDE cell (`map` / `def` / `refs` / `inspect`) | pure | 1,057 |
| `selfhost/cells/refactor.dado` | Semantic AST rewrite cell (`refactor rename` / `refactor swap`) | pure | 1,129 |
| `selfhost/cells/codegen_c.dado` | Self-hosted C99 AOT Turbo backend + embedded FFI entrypoint | pure | 3,704 |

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

## Verified Benchmarks (`v0.10.0-native-frontend`, Windows x64, `clang -O2`)

### End-to-End CLI Speedup (Embedded Native Selfhost vs `DADO_FRONTEND=vm`)

| CLI Command | Embedded Native (Plan A) | Rust VM (`DADO_FRONTEND=vm`) | Speedup |
| --- | ---: | ---: | ---: |
| `dado check examples/digest/main.dado` | **12.7 ms** | 46.6 ms | **3.67×** |
| `dado check selfhost/main.dado` (10 modules, 13,020 lines) | **219 ms** | 742 ms | **3.39×** |
| `dado map examples/digest/main.dado` | **13.9 ms** | 43.6 ms | **3.14×** |
| `dado map selfhost/main.dado` | **218 ms** | 757 ms | **3.47×** |
| `dado build selfhost/main.dado --emit-c` | **396 ms** | 1,180 ms | **2.98×** |

### Bootstrap Fixed Point, Memory Safety & Test Suite

- **Stage 2 Dual-Snapshot Bootstrap Fixed Point (`dado bootstrap`)**: `10 modules`, `109,382 tokens`, `6,058,913 B` canonical AST (`610,859 B` `bootstrap.ast.json.gz`, SHA-256 `0bbb3403...9e5dbf2e`) + `379,272 B` `bootstrap.c.gz` (SHA-256 `bf09fe10...98972cd2`), `stages: 2`, `fixed_point: true`, zero drift across Stage 2 rebuild.
- **Native Engine Stress & Leak Verification**: 20× consecutive in-process invocations + hard-fault/null-pointer/empty-file/malformed-JSON boundary tests compiled under `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC` -> **0 warnings, 0 leaks, 0 double-frees**.
- **Test Suite**: **`61/61` passing** (`3` unit + `58` integration tests, `0` compiler warnings under `RUSTFLAGS="-D warnings"`).

## Brand & Joinery Icons (`assets/icons/`)

<p align="center">
  <img src="assets/icons/dado-joinery-3.svg" alt="Dado 3-Block Joinery" height="64">
</p>

The Dado emblem depicts a pixel-crisp woodworking **dado joinery** block representing composable Lego cells locked cleanly by typed wires. Full assets live under [`assets/icons/`](assets/icons/):

- Primary emblem & favicons: `dado.svg`, `dado-{32,128,512}.png`, `favicon.ico`, and multi-block banners (`dado-joinery.svg`, `dado-joinery-3.svg`).
- 12 real-world timber palettes (`assets/icons/woods/dado-*.svg`) & 8 expressions (`assets/icons/expressions/dado-*.svg`).
- Zero-dependency generator: `python assets/icons/render.py --list` (configured via `assets/icons/palettes.json`).
