# Dado

**Dado** (`.dado`, CLI `dado`) is an Agent-first, canonical, Lego-modular programming language with hard capability isolation (`cell` / `wire` / `cap`), static type & ADT exhaustiveness checking, copy-on-write local mutability, a built-in headless Agent IDE (`map` / `def` / `refs` / `inspect` / `trace` / `refactor`), and precompiled AST single-file executable bundling.

See [SPEC.md](SPEC.md) for the complete canonical language manual.

## Architecture (v0.6.0 — 2-Crate Microkernel + Pure Self-Hosted Frontend)
- **Rust 2-crate microkernel (`crates/dado-lang`, `crates/dado-cli`)**: Pure 8-module bytecode compiler & Arc COW VM (`dado-lang`), minimal 7-pack built-in runtime + trace hook (`fs`, `txt`, `data`, `path`, `env`, `time`, `exec`), Sidecar JSON-RPC protocol, `@pkg` package manager, and precompiled-AST single-file bundler (`dado-cli`). Zero Rust lexer, parser, checker, or IDE crate.
- **Self-hosted frontend & headless IDE (`selfhost/`)**: 7-module pure-Dado lexer, parser, static type/exhaustiveness checker, Tier-1 in-memory auto-repair, canonical formatter, and headless IDE (`map` / `def` / `refs` / `inspect` / `refactor rename|swap`), embedded in `dado` as a precompiled, host-path-free gzip AST snapshot (`selfhost/bootstrap.ast.json.gz`) and executed in-process inside `SelfhostSandboxHost`.

## Quick Start
```bash
cargo build --release
./target/release/dado check examples/digest/main.dado
./target/release/dado run examples/digest/main.dado --schema
./target/release/dado build examples/digest/main.dado -o digest.exe
./target/release/dado bootstrap
```
