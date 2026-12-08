# Dado

**Dado** (`.dado`, CLI `dado`) is an Agent-first, canonical, Lego-modular programming language with hard capability isolation (`cell` / `wire` / `cap`), static type & ADT exhaustiveness checking, copy-on-write local mutability, a built-in headless Agent IDE (`map` / `def` / `refs` / `inspect` / `trace` / `refactor`), precompiled-AST single-file bundling, and a self-hosted C99 AOT native compiler (`dado build --native`).

See [SPEC.md](SPEC.md) for the complete canonical language manual, [LLMS.md](LLMS.md) for the single-page ultra-dense LLM/Agent cheat sheet, and [packages/http](packages/http/mod.dado) (`@http`) + [examples/http_fetch](examples/http_fetch/main.dado) for the first official zero-core-bloat pure-Dado package.

## Architecture (`v0.9.0-aot-turbo` — 2-Crate Microkernel + 10-Module Pure Self-Hosted Compiler)

- **Rust 2-crate microkernel (`crates/dado-lang`, `crates/dado-cli`)**:
  - `dado-lang`: 8-module bytecode compiler & single-threaded `Rc` Perceus-lite COW VM with backward liveness move optimization, record shape cache, and `VM004`/`VM005` safety guards. Zero Rust lexer, parser, checker, or IDE crate.
  - `dado-cli`: minimal 7-pack built-in runtime (`fs`, `txt`, `data`, `path`, `env`, `time`, `exec`) + trace hook, Sidecar JSON-RPC protocol, `@pkg` package manager, deterministic precompiled-AST bundler, native C99 AOT driver (`--native` / `--emit-c` / `--cc`) with embedded zero-dependency `dado_rt.h` (8-byte IEEE-754 NaN-Boxed `DadoVal`, slab-backed freelist pools, Inline8 `DadoRec`, UTF-8 cursor cache, borrowed/in-place RC fast paths), and build-time LEB128 bootstrap cache.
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
| `selfhost/cells/codegen_c.dado` | Self-hosted C99 AOT Turbo backend (NaN-Boxed RC, borrow & unboxed fast paths) | pure | 3,687 |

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

## Verified Benchmarks (`v0.9.0-aot-turbo`, Windows x64, `clang -O2`)

- **Stage 2 Bootstrap Fixed Point (`dado bootstrap`)**: `10 modules`, `109,288 tokens`, `6,054,499 B` canonical AST (`610,253 B` gzip), `stages: 2`, `fixed_point: true`.
- **Full 10-Module Native Self-Host Compilation (`dado build selfhost/main.dado --native`)**:
  - Codegen (`codegen_c.dado`): `1.14 s` | C99 compile (`clang -O2`): `19.15 s` | Total: `20.35 s`
  - Standalone native self-host compiler binary: `2.66 MB` (`2,789,376 B`, zero external runtime DLLs)
  - Self-compiling all 10 `selfhost/` modules (`13,003` lines -> `6,054,499 B` AST, 5-run hot median): **`243.4 ms` (`0.243 s`) native** vs **`1,655.7 ms` (`1.656 s`) Rust VM** (**6.80× faster than Rust VM**, **7.15× faster than v0.8.0**), **100% byte-for-byte identical AST SHA-256** (`8407123e...504b04bdc`), **0 warnings & 0 leaks** under `-Wall -Wextra -Werror -DDADO_RT_DEBUG_ALLOC`.
- **Test Suite**: `57/57` passing (`3` unit + `54` integration tests, `0` compiler warnings).
