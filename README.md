# Dado

**Dado** (`.dado`, CLI `dado`) is an Agent-first, canonical, Lego-modular programming language with hard capability isolation (`cell` / `wire` / `cap`), static type & ADT exhaustiveness checking, copy-on-write local mutability, a built-in headless Agent IDE (`map` / `def` / `refs` / `inspect` / `trace` / `refactor`), precompiled-AST single-file bundling, and a self-hosted C99 AOT native compiler (`dado build --native`).

See [SPEC.md](SPEC.md) for the complete canonical language manual, [LLMS.md](LLMS.md) for the single-page ultra-dense LLM/Agent cheat sheet, and [packages/http](packages/http/mod.dado) (`@http`) + [examples/http_fetch](examples/http_fetch/main.dado) for the first official zero-core-bloat pure-Dado package.

## Architecture (`v0.8.0-native-aot` — 2-Crate Microkernel + 10-Module Pure Self-Hosted Compiler)

- **Rust 2-crate microkernel (`crates/dado-lang`, `crates/dado-cli`)**:
  - `dado-lang`: 8-module bytecode compiler & single-threaded `Rc` Perceus-lite COW VM with backward liveness move optimization, record shape cache, and `VM004`/`VM005` safety guards. Zero Rust lexer, parser, checker, or IDE crate.
  - `dado-cli`: minimal 7-pack built-in runtime (`fs`, `txt`, `data`, `path`, `env`, `time`, `exec`) + trace hook, Sidecar JSON-RPC protocol, `@pkg` package manager, deterministic precompiled-AST bundler, native C99 AOT driver (`--native` / `--emit-c` / `--cc`) with embedded zero-dependency `dado_rt.h`, and build-time LEB128 bootstrap cache.
- **10-module pure-Dado self-hosted compiler, C99 AOT backend & headless IDE (`selfhost/`)**:
  Embedded in `dado` as a precompiled, host-path-free gzip AST snapshot (`selfhost/bootstrap.ast.json.gz`) and executed in-process inside `SelfhostSandboxHost`.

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
| `selfhost/cells/codegen_c.dado` | Self-hosted C99 AOT backend & unboxed scalar fast paths | pure | 3,229 |

## Quick Start

```bash
cargo build --release

# Typecheck & run
./target/release/dado check examples/digest/main.dado
./target/release/dado run examples/digest/main.dado --schema

# Standalone AST-bundled executable
./target/release/dado build examples/digest/main.dado -o digest.exe

# Native C99 AOT compilation (requires clang / gcc / cc)
./target/release/dado build examples/digest/main.dado --native -o digest_native.exe
./target/release/dado build examples/digest/main.dado --emit-c digest.c
./target/release/dado build examples/digest/main.dado --native --cc clang -o digest_native.exe

# Self-hosted Stage 2 fixed-point bootstrap
./target/release/dado bootstrap
```

## Verified Benchmarks (`v0.8.0-native-aot`, Windows x64, `clang -O2`)

- **Stage 2 Bootstrap Fixed Point (`dado bootstrap`)**: `10 modules`, `105,648 tokens`, `5,811,468 B` canonical AST (`587,178 B` gzip), `stages: 2`, `fixed_point: true`.
- **Full 10-Module Native Self-Host Compilation (`dado build selfhost/main.dado --native`)**:
  - Codegen (`codegen_c.dado`): `1.11 s` | C99 compile (`clang -O2`): `37.09 s` | Total: `38.27 s`
  - Standalone native self-host compiler binary: `5.06 MB` (`5,300,736 B`, zero external runtime DLLs)
  - Self-compiling all 10 `selfhost/` modules (`12,545` lines -> `5,811,468 B` AST): `1.74 s` native vs `1.58 s` Rust VM, **100% byte-for-byte identical AST SHA-256** (`91dd6716...f100d554`).
- **Test Suite**: `52/52` passing (`3` unit + `49` integration tests, `0` compiler warnings).
