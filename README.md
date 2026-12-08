<p align="center">
  <img src="assets/icons/dado.svg" alt="Dado Joinery Icon" width="112" height="112">
</p>

<h1 align="center">Dado</h1>

<p align="center">
  <strong>An Agent-first, canonical, Lego-modular programming language with hard capability isolation and an embedded native C99 self-hosted compiler.</strong>
</p>

**Dado** (`.dado`, CLI `dado`) is designed for reliable AI-Agent and human-in-the-loop software construction: hard capability isolation (`cell` / `wire` / `cap`), static type & ADT exhaustiveness checking, copy-on-write local mutability, **zero-copy `bytes` views with Perceus (`rc == 1`) in-place mutation**, **64-bit bitwise operators (`& | ^ << >> ~`) & `0x`/`0b` integer literals**, an **8-pack / 64-op** minimal runtime, a built-in headless Agent IDE (`map` / `def` / `refs` / `inspect` / `trace` / `refactor`), precompiled-AST single-file bundling, a self-hosted C99 AOT native compiler (`dado build --native`), and an embedded native C99 self-hosted frontend (`v0.11.0`).

See [SPEC.md](SPEC.md) for the complete canonical language manual, [LLMS.md](LLMS.md) for the single-page ultra-dense LLM/Agent cheat sheet, and [packages/http](packages/http/mod.dado) (`@http`) + [examples/http_fetch](examples/http_fetch/main.dado) for the first official zero-core-bloat pure-Dado package.

## Highlights (`v0.11.0`)

- **Zero-Copy `bytes` & Perceus In-Place Mutation**: `bytes` is a first-class primitive backed by ref-counted sliceable views (`BytesView`). Slicing (`b[start..end]`, `slice(b, ...)`, `bytes.slice(...)`) is O(1) zero-copy; local mutations (`b[i] = v`, `b.push(v)`, `b.pop()`) and concatenation (`b + b2`) mutate in place when uniquely owned (`rc == 1`) and copy-on-write only the visible slice when shared. JSON/CLI serialization uses strict RFC 4648 Base64 (`contentEncoding: "base64"` in `--schema`, `IN003` on invalid input).
- **64-Bit Bitwise Operators & Radix Literals**: full 64-bit `int` bitwise operators (`~`, `&`, `|`, `^`, `<<` logical left shift, `>>` arithmetic sign-extending right shift) plus hexadecimal (`0x...`) and binary (`0b...`) integer literals, with hard runtime guards (`VM002` on non-`int`, `OVF001` on shift counts outside `0..63`).
- **8 Packs / 64 Built-in Runtime Primitives**: pure `bytes` pack (`16` ops: `empty`, `alloc`, `from_str`/`to_str`, `from_list`/`to_list`, `from_hex`/`to_hex`, `from_base64`/`to_base64`, `slice`, `concat`, `index_of`, `hash`, `read_int`, `from_int`) plus binary file I/O (`fs.read_bytes`, `fs.write_bytes`) across both Rust VM and C99 AOT native runtime with byte-exact parity.

## Architecture (`v0.11.0` — 2-Crate Microkernel + Embedded Native Self-Hosted Compiler)

- **Rust 2-crate microkernel (`crates/dado-lang`, `crates/dado-cli`)**:
  - `dado-lang`: frozen 8-module bytecode compiler & single-threaded `Rc` Perceus-lite COW VM with backward liveness move optimization, record shape cache, zero-copy `BytesView`, and `VM004`/`VM005` safety guards. Zero Rust lexer, parser, checker, or IDE crate.
  - `dado-cli`: minimal **8-pack / 64-op** built-in runtime (`fs`, `txt`, `data`, `bytes`, `path`, `env`, `time`, `exec`) + trace hook, Sidecar JSON-RPC protocol, `@pkg` package manager, deterministic precompiled-AST bundler, native C99 AOT driver (`--native` / `--emit-c` / `--cc`) with embedded zero-dependency `dado_rt.h`, and the **Plan A embedded native selfhost FFI bridge** (`native_selfhost.rs` + `build.rs`).
- **Embedded Native Self-Hosted Frontend (Plan A)**:
  - At `cargo build` time, `build.rs` compiles `dado_rt.h` + `selfhost/bootstrap.c.gz` with `-DDADO_EMBED_SELFHOST=1` into a statically linked C99 library (`libdado_selfhost`), eliminating Rust VM overhead across all CLI commands (`check`, `run`, `ast`, `build`, `fix`, `map`, `def`, `refs`, `inspect`, `refactor`, `test`, `bootstrap`).
  - **Compile-Time Physical Air-Gapped Sandbox**: under `DADO_EMBED_SELFHOST`, direct OS capabilities (`fs.append`/`mkdir`/`move`/`del`/`find`/`read_bytes`/`write_bytes`, `env.*`, `time.*`, `exec.*`, and `getenv` step/depth overrides) are physically stripped at compile time. All allowed read-only FS calls (`fs.read`/`exists`/`stat`, enforcing `@pkg` symlink containment `SELFHOST_MOD004`) and the single virtual in-memory AST `fs.write` route strictly through Rust `SelfhostSandboxHost` FFI callbacks (zero host disk writes).
  - **Frontend Engine Switches**:
    - Default: `selfhost_engine: "native"` (embedded `libdado_selfhost`).
    - Runtime VM switch: set `DADO_FRONTEND=vm` to execute the frozen Rust VM (`selfhost/bootstrap.ast.json.gz` LEB128 binary cache) for differential verification. `DADO_BOOTSTRAP_AST=<path>` and `DADO_PROFILE_FRONTEND=1` also fall back automatically to the VM.
    - Build-time opt-out: set `DADO_DISABLE_NATIVE_SELFHOST=1` (or build without a compatible host C99 compiler) to build cleanly with the Rust VM only.
- **10-module pure-Dado self-hosted compiler, C99 AOT backend & headless IDE (`selfhost/`, 13,267 lines)**:
  Bootstrapped into dual deterministic, host-path-free snapshots: `selfhost/bootstrap.ast.json.gz` (VM fallback) and `selfhost/bootstrap.c.gz` (embedded native C99 engine).

| Module | Role | Caps | Lines |
| --- | --- | --- | ---: |
| `selfhost/main.dado` | Top-level `selfhost_compile` wire, DFS loader & IDE/AOT router | — (wire) | 587 |
| `selfhost/cells/io.dado` | File read / exists / AST write cells | `fs.read`, `fs.write` | 32 |
| `selfhost/cells/lexer.dado` | Unicode tokenizer (`0x`/`0b`, bitwise ops) & Tier-1 lexical repair | pure | 714 |
| `selfhost/cells/parser.dado` | Pratt/recursive-descent parser & span tracking | pure | 1,806 |
| `selfhost/cells/checker.dado` | Static type (`bytes`), cap, isolation & ADT exhaustiveness checker | pure | 3,313 |
| `selfhost/cells/formatter.dado` | Canonical AST formatter (`dado fix` & refactor output) | pure | 531 |
| `selfhost/cells/index.dado` | Shared cross-module symbol, scope & type index | pure | 321 |
| `selfhost/cells/query.dado` | Read-only headless IDE cell (`map` / `def` / `refs` / `inspect`) | pure | 1,077 |
| `selfhost/cells/refactor.dado` | Semantic AST rewrite cell (`refactor rename` / `refactor swap`) | pure | 1,129 |
| `selfhost/cells/codegen_c.dado` | Self-hosted C99 AOT Turbo backend + embedded FFI entrypoint | pure | 3,757 |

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

## Verified Benchmarks & Quality Gates (`v0.11.0`, Windows x64, `clang -O2`)

### End-to-End CLI Speedup (Embedded Native Selfhost vs `DADO_FRONTEND=vm`)

| CLI Command | Embedded Native (Plan A) | Rust VM (`DADO_FRONTEND=vm`) | Speedup |
| --- | ---: | ---: | ---: |
| `dado check examples/digest/main.dado` | **12.7 ms** | 46.6 ms | **3.67×** |
| `dado check selfhost/main.dado` (10 modules) | **219 ms** | 742 ms | **3.39×** |
| `dado map examples/digest/main.dado` | **13.9 ms** | 43.6 ms | **3.14×** |
| `dado map selfhost/main.dado` | **218 ms** | 757 ms | **3.47×** |
| `dado build selfhost/main.dado --emit-c` | **396 ms** | 1,180 ms | **2.98×** |

### Bootstrap Fixed Point, Memory Safety & Test Suite

- **Stage 2 Dual-Snapshot Bootstrap Fixed Point (`dado bootstrap`)**: `10 modules`, `112,793 tokens`, `6,247,980 B` canonical AST (`628,854 B` `bootstrap.ast.json.gz`, `ast_sha256` `a3e824e8...2bbe127658`) + `388,378 B` `bootstrap.c.gz` (`c_sha256` `0f3aa390...6692e830d7e`), `stages: 2`, `fixed_point: true`, zero drift across two consecutive full release rebuild + bootstrap rounds.
- **Native Engine Stress & Leak Verification**: 20× consecutive in-process invocations + `bytes`/bitwise stress & edge-case regressions compiled under `-std=c99 -O2 -Wall -Wextra -Werror -Wno-unused-function -DDADO_RT_DEBUG_ALLOC` -> **0 warnings, 0 leaks, 0 double-frees**.
- **Test Suite**: **`75/75` passing** (`13` unit + `62` integration tests, `0` compiler warnings under `RUSTFLAGS="-D warnings"`).

## Brand & Joinery Icons (`assets/icons/`)

<p align="center">
  <img src="assets/icons/dado-joinery-3.svg" alt="Dado 3-Block Joinery" height="64">
</p>

The Dado emblem depicts a pixel-crisp woodworking **dado joinery** block representing composable Lego cells locked cleanly by typed wires. Full assets live under [`assets/icons/`](assets/icons/):

- Primary emblem & favicons: `dado.svg`, `dado-{32,128,512}.png`, `favicon.ico`, and multi-block banners (`dado-joinery.svg`, `dado-joinery-3.svg`).
- 12 real-world timber palettes (`assets/icons/woods/dado-*.svg`) & 8 expressions (`assets/icons/expressions/dado-*.svg`).
- Zero-dependency generator: `python assets/icons/render.py --list` (configured via `assets/icons/palettes.json`).
