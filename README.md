# Dado

**Dado** (`.dado`, CLI `dado`) is an Agent-first, canonical, Lego-modular programming language with hard capability isolation (`cell` / `wire` / `cap`), static type & ADT exhaustiveness checking, copy-on-write local mutability, a built-in headless Agent IDE (`map` / `def` / `refs` / `inspect` / `trace` / `refactor`), and millisecond single-file executable bundling.

See [SPEC.md](SPEC.md) for the complete canonical language manual.

## Architecture
- **Rust microkernel (`crates/`)**: Bytecode compiler & VM, minimal 7-pack runtime (`fs`, `txt`, `data`, `path`, `env`, `time`, `exec`), Sidecar JSON-RPC protocol, `@pkg` package manager, and single-file bundler.
- **Self-hosted frontend & headless IDE (`selfhost/`)**: 7-module pure-Dado lexer, parser, static type/exhaustiveness checker, Tier-1 in-memory auto-repair, canonical formatter, and headless IDE (`map` / `def` / `refs` / `inspect` / `refactor rename|swap`).

## Quick Start
```bash
cargo build --release
./target/release/dado check examples/digest/main.dado
./target/release/dado run examples/digest/main.dado --schema
./target/release/dado build examples/digest/main.dado -o digest.exe
```
