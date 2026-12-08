# Dado v0.12 Agent Manual (Canonical Reference)

Dado is an Agent-first, canonical, Lego-modular programming language. Every `cell` or `wire` automatically synthesizes CLI flags, input validation, `--schema`, `--max-chars`, and compact JSON output.

## 1. Core Syntax (15 Hard + 5 Contextual Keywords)
Hard Keywords (15): `use`, `type`, `fn`, `in`, `let`, `mut`, `if`, `else`, `match`, `for`, `while`, `break`, `continue`, `ret`, `err`  
Contextual Keywords (5): `cell`, `wire`, `out`, `cap`, `run` — recognized only in top-level/header positions (`cell Name`, `wire Name`, `out { ... }`, `cap ...`, `run { ... }`), and freely usable as identifiers everywhere else (variables like `let mut out = []`, fields, record shorthand `{ out:, cap:, run: }`, function/param names, match bindings).  
Literals: `true`, `false`, `none`, decimal / hex (`0x...`) / binary (`0b...`) `int` | Logic: `&&`, `||`, `!` | Bitwise (`int`): `&`, `|`, `^`, `<<`, `>>`, `~` | Comments: `// ...` | No semicolons.  
Strings: `"..."` (escapes `\n \r \t \b \f \\ \" \' \uXXXX`), `r"..."` (raw), `f"..."` (interpolated, `{{`/`}}` for literal braces).

### Structure & Isolation Rules
- **Level 0 (Single-file CLI)**: One `cell` -> immediately runnable (`dado run`) and buildable (`dado build`).
- **Level 1 (Multi-file & Hierarchical Lego)**:
  - Imports & Module Scope Isolation: `use "./rel.dado" { A, B }`, `use "@pkg" { A }`, `use "@pkg/sub.dado" { B }`. Each `.dado` module has its own lexical scope: only locally declared symbols and explicitly `use`-imported symbols are visible (unimported foreign symbols fail `NAM001`/`CAL001`/`TYP001`). Different modules may define private same-named `type`/`fn`/`cell`/`wire` helpers without conflict; duplicate declarations or import collisions within the same module fail `DUP001`.
  - Entrypoint: first `wire` in entry file, else first `cell`.
  - Pure helpers: `fn clamp(x: int, hi: int) -> int { if x > hi { hi } else { x } }`, plus lightweight generic functions `fn id<T>(x: T) -> T { x }` (`cell` and `wire` remain monomorphic with concrete CLI/JSON schemas).
  - **Hard Isolation**: `cell` cannot call `cell`/`wire` (`ISO001`); `wire` cannot call caps (`ISO002`) and forbids wire cycles (`WIR001`); pure `fn` & input defaults cannot call caps/cells/wires (`ISO003`); no closures across cell/wire boundaries (`ISO004`).
  - Final expression is returned (or early `ret expr`). Bare expression statements (`fs.write(...)?`) are valid. Execution implicitly returns `Out!`.

```text
type Item = { id: str, title: str, score: int }

cell ranker {
  in  { items: list<Item>, top: int(1..100) = 10 }
  out { picked: list<Item>, summary: str }
  run {
    let picked = items |> sort_by(by: x => x.score, desc: true) |> take(top)
    { picked:, summary: f"picked {picked.len}/{items.len}" }
  }
}
```

### Types & Constraints
- Primitives: `int`, `int(lo..hi)`, `float`, `bool`, `str`, `str(non_empty)`, `bytes`, `path`, `enum("a"|"b")`, `any`.
- **`bytes` (Zero-Copy Views & Perceus In-Place Mutation)**: `bytes` values are lightweight sliceable views (`BytesView`) over ref-counted byte buffers. Slicing (`b[start..end]`, `slice(b, ...)`, `bytes.slice(...)`) is O(1) zero-copy; local mutations (`b[i] = v`, `b.push(v)`, `b.pop()`) and concatenation (`b + b2`) update in place when uniquely owned (`rc == 1`) and copy-on-write only the visible slice when shared. Comparisons (`<`, `<=`, `>`, `>=`, `==`, `!=`) use unsigned bytewise lexicographical order (cross-type equality is `false`). JSON/CLI serializes and coerces `bytes` via strict RFC 4648 standard Base64 (invalid Base64 input fails `IN003`; JSON Schema `{"type":"string","contentEncoding":"base64"}`); `str(b)` and `f"{b}"` emit unquoted Base64.
- Tagged Enums (ADTs): `type Expr = enum(Int(int) | Add({ left: Expr, right: Expr }) | Empty)` (optional leading `|`; unit or single-payload variants; guarded recursion through `enum`/containers/records is allowed while unguarded direct alias cycles fail `TYP000`). Construct via `Expr.Int(42)` or `Expr.Empty`. Serializes identically to Rust `serde` externally-tagged enums (`{"Int":42}`, `"Empty"`).
- **Lightweight Parametric Generics (`type` / `fn <T>`)**:
  - Generic type declarations & applications: `type Box<T> = { value: T }`, `type Pair<A, B> = { first: A, second: B }`, recursive generic ADTs `type Tree<T> = enum(Leaf(T) | Node({ left: Tree<T>, right: Tree<T> }))`, applied as `Box<int>`, `Pair<str, bytes>`, `Tree<str>`. Instantiated generically by static checking, runtime validation/coercion (including `data.from_json<Box<int>>(...)` and `data.from_json<Tree<str>>(...)`, with expansion-depth guards against non-terminating aliases), CLI input parsing, and `--schema` (cyclic instantiations emit `$ref`).
  - Generic pure functions: `fn id<T>(x: T) -> T { x }`, `fn first<T>(xs: list<T>) -> T? { if xs.len > 0 { xs[0] } else { none } }`, `fn swap<A, B>(p: Pair<A, B>) -> Pair<B, A> { { first: p.second, second: p.first } }`. Type parameters are lexically scoped to the declaring `type`/`fn` (never shadowed/captured by module-level type names). `cell` and `wire` stay concrete without type parameters.
  - Parametric polymorphism static rules: an unconstrained type variable `T` supports only parametric value operations (passing, returning, storing in containers/records/ADTs, `==`, `!=`, `str(x)`); unconstrained arithmetic, bitwise ops, ordering, indexing, or field access on `T` fail statically with `TYP002`. Calls infer type arguments automatically from arguments and also accept optional explicit type arguments `f<int, str>(...)`. Generic ADT constructors (`Tree.Leaf(42)`, `Tree.Node({ left: Tree.Leaf(1), right: Tree.Leaf(2) })`) and `match` arms automatically instantiate payload bindings and enforce `MAT002` exhaustiveness.
- Containers: `list<T>`, `map<K,V>`, `{ k: T, ... }`, `T?` (optional), `T!` (fallible).
- `type` aliases and generic applications (e.g. `type Level = enum("INFO"|"WARN")`, `Box<int>`) are dereferenced/instantiated by static checking, runtime validation, CLI parsing, and `--schema`.
- **Static Body Verification (`dado check`)**: `fn`, `cell`, and `wire` bodies are statically checked by the unified self-hosted frontend for unknown types (`TYP001`), type/call/return mismatches (`TYP002`), unknown record fields (`FLD002`), undefined identifiers (`NAM001`), immutable/outer-closure mutation (`MUT001`), unknown callees (`CAL001`), and non-exhaustive ADT `match` (`MAT002`). Gradual `any` remains bidirectionally compatible.
- Reserved `in` field names: `help`, `schema`, `format`, `max_chars`, `write_fix`, `profile`, `frontend`.

### Expressions, Mutability, Loops & Errors
- **Named Args**: >1 required arg MUST be named (`from: "a", to: "b"`). Single required arg may be positional even alongside optional named args (`data.to_json(val, pretty: true)?`). Shorthand `k:` means `k: k` in calls and records.
- **Record Spread**: `{ ...base, k: v }` creates an immutable extended record (left-to-right override). String keys allowed (`{ "X-Key": "v" }`).
- **Pipe `|>`**: Feeds left value into primary param of right call. Binds tighter than math, bitwise ops, comparisons, `??`, `!?`.
- **Local-Only Mutability & Loops**:
  - `let mut x = ...` allows local `x = v`, `xs.push(v)`, `xs.pop()` (returns popped item or `none`), `m[k] = v`, `m.remove(k)` (returns removed value or `none`), `xs[i] = v`, `b[i] = v`, `b.push(v)`, `b.pop()` (returns `int` `0..=255` or `none`), and nested mutable paths rooted at a local `let mut` variable (`p.x = v`, `p.a.b = v`, `p.xs[i].name = v`, `m[k1][k2] = v`, `p.xs.push(v)`, `p.xs.pop()`, `p.buf[i] = v`, `p.buf.push(v)`, `p.buf.pop()`, `p.m.remove(k)`); immutable vars and outer `let mut` inside closures fail `MUT001`. For `bytes`, `b[i] = v` and `b.push(v)` require `int` in `0..=255` (`VM002`), and negative or out-of-bounds indices fail `VM003`. Closures and snapshots use copy-on-write (zero shared mutable state across boundaries).
  - `for item in list_or_bytes { ... }` (iterating `bytes` yields `int` `0..=255`) and `while cond { ... }` support `break` / `continue` (`CTL001` outside loops/in lambdas). Guards: 20M steps (`VM005`), 100 call depth (`VM004`).
- **Strict Bool, Arithmetic & Bitwise Operators**: `if`/`while`/`&&`/`||` require `bool`. `+` works on numbers, strings, lists, and `bytes`. Bitwise operators act on 64-bit `int` only (non-`int` fails hard `VM002`): unary `~` (two's-complement NOT), binary `&`, `|`, `^`, `<<` (logical left shift), `>>` (arithmetic sign-extending right shift). Shift counts outside `0..63` (`b < 0 || b >= 64`) fail hard `OVF001`. Operator precedence (tightest to loosest): unary (`-`, `!`, `~`) > `|>` > `* / %` > `+ -` > `<< >>` > `&` > `^` > `|` > `< <= > >=` > `== !=` > `&&` > `||` > `?? !?`. Multi-statement lambdas use blocks: `x => { let y = x + 1\n y * 2 }`.
- **Length, Indexing & Slicing**: `xs.len`, `s.len`, `b.len`, `rec.len`; `xs[0]`, `s[0]` (Unicode char), `b[0]` (`int` `0..=255`, negative/out-of-bounds fails `VM003`), `rec["k"]` (`none` if absent); `xs[start..end]`, `xs[start..]`, `xs[..end]`, `xs[..]` (lists, Unicode strings, and O(1) zero-copy `bytes` views, bounds-clamped). Postfix `(`/`[`/`<T>(` must start on the same line as the preceding expression.
- **Optionals (`T?`) & Match**: `expr ?? default`; `match` supports `ok(v)`, `err(e)`, `some(v)`, `none`, `"str"`, `42`, `-1`, `true`, `false`, `Enum.Variant(x)` / `Enum.Variant(_)` / `Enum.Unit`, `_`. Matching a statically known tagged enum without `_` statically enforces exhaustiveness (`MAT002` on missing variants).
- **Fallible (`T!`)**: `expr?` (auto-lifted inside HOFs), `expr !? fallback` (never swallows hard faults `DIV*`/`OVF*`/`VM*`/`ISO*`/`CAP*`/`SELFHOST_*`), `match expr { ok(v) => ..., err(e) => ... }` (`err(e)` exposes `e.code`, `e.detail` and passes through to `T!`), `err("code", detail?)`.

### Builtin Pure Operations (23 ops, no `cap`)
- **Collections** (piped or `items:`): `map(fn:)`, `flat_map(fn:)`, `filter_map(fn:)`, `filter(fn:)`, `fold(init:, fn: (acc, x) => ...)`, `any(fn:)`, `all(fn:)`, `find(fn:)`, `group_by(by:)`, `take(n:)`, `skip(n:)`, `slice(start:, end?:)` (lists, strings, and O(1) zero-copy `bytes`), `sort_by(by:, desc?:)`, `sum(by?:)`, `unique()`, `reverse()`.
- **Records** (piped or `rec:`): `keys()`, `values()`, `entries() -> list<{key,value}>`.
- **Conversions**: `str(x)`, `int(x) -> int!`, `float(x) -> float!`, `ok(v)`.

## 2. Minimal Built-in Runtime Primitives (8 Packs / 64 Ops)
Declare side-effecting packs in `cell` via `cap fs.read, fs.write, env.read, time` (or broad `cap fs`, `cap exec`, `cap env`). Pure packs (`txt`, `data`, `bytes`, `path`) need no `cap`.

- **`fs`** (`cap fs.read`/`fs.write`/`fs.del`/`fs`): `find(dir:, glob:, exclude_dirs?:)`, `read(path:)`, `exists(path:)`, `stat(path:)`, `write(path:, text:) -> {path,bytes}!`, `append(path:, text:) -> {path,bytes}!`, `mkdir(path:)`, `move(from:, to:)`, `del(path:)`, `read_bytes(path:) -> bytes!`, `write_bytes(path:, data:) -> {path,bytes}!`.
- **`txt`** (pure): `contains(text:, sub:)`, `count(text:, sub:)`, `replace(text:, from:, to:)`, `split(text:, sep:)`, `join(items:, sep:)`, `trim(text:)`, `lower(text:)`, `upper(text:)`, `lines(text:)`, `words(text:)`, `starts_with(text:, prefix:)`, `ends_with(text:, suffix:)`, `regex_find(text:, pattern:)`, `regex_replace(text:, pattern:, to:)`, `chars(text:)`, `slice(text:, start:, end?:)`, `index_of(text:, sub:)`, `char_code(ch:)`, `from_char_code(code:)`.
- **`data`** (pure): `from_json<T>(text:)`, `to_json(value:, pretty?:)`, `from_toml(text:)`, `to_toml(value:)`, `from_csv(text:)`, `to_csv(rows:)`, `hash(text:)` (blake3 hex).
- **`bytes`** (pure): `empty() -> bytes`, `alloc(len:) -> bytes!` (`0..=268435456`, `BYTES001`), `from_str(text:) -> bytes`, `to_str(data:) -> str!` (strict UTF-8, `BYTES002`), `from_list(items:) -> bytes!` (`0..=255`, `BYTES001`), `to_list(data:) -> list<int>`, `from_hex(text:) -> bytes!` (`BYTES003`), `to_hex(data:) -> str` (lowercase), `from_base64(text:) -> bytes!` (strict RFC 4648, `BYTES004`), `to_base64(data:) -> str`, `slice(data:, start:, end?:) -> bytes` (O(1) zero-copy), `concat(items:) -> bytes` (`VM002` on non-bytes), `index_of(data:, sub:) -> int`, `hash(data:) -> str` (blake3 hex), `read_int(data:, offset:, width:, signed?:, endian?:) -> int!` (`width` ∈ `{1,2,4,8}`, `signed=false`, `endian="le"|"be"`, `BYTES005`), `from_int(value:, width:, endian?:) -> bytes!` (`BYTES005`).
- **`path`** (pure, `/` normalized): `join(base:, child:)`, `dir(path:)`, `name(path:)`, `stem(path:)`, `ext(path:)`.
- **`env`** (`cap env.read`/`env`): `get(name:) -> str?`, `cwd() -> path`, `os() -> str`.
- **`time`** (`cap time`): `now() -> str` (UTC RFC3339), `unix_ms() -> int`.
- **`exec`** (`cap exec`): `run(bin:, args:, cwd?:, timeout_ms?:, env?:) -> {code,stdout,stderr}!`.

## 3. Packages & Sidecar Extension Protocol (`dado.toml`)
Auto-discovered upward from entry `.dado` (optional for Level 0):
```toml
[project]
name = "my-tool"
entry = "main.dado"

[packages]
utils = { path = "./vendor/utils" }

[capabilities]
ext = { sidecar = "./path/to/plugin", args = [], timeout_ms = 30000 }
```
- **`@pkg` packages**: `dado add <dir|file> [--name <alias>] [--entry <file>]`; path-contained (`MOD004`), untouched by `dado fix`, auto-bundled by `dado build`.
- **Sidecar protocol**: `dado add <bin> --sidecar [--name <alias>] [--timeout-ms <ms>] [--arg <v>...]`. Handshake `<bin> --dado-manifest` returns `{pack, ops}` (validated against builtin shadowing, foreign/invalid `cap`, and `timeout_ms` bounds `1000..=600000`); runtime stdio JSON-lines `{id, method:"invoke", op, args}` -> `{id, ok, value|code,detail}`. `dado test --mock-cap` mocks offline; `dado build` rejects unbundled sidecars (`BLD002`).

## 4. CLI & Headless IDE Commands (`dado`, all JSON output)
- **Unified Self-Hosted Compiler & C99 AOT Backend (`selfhost/`)**: All compiler, runner, bundler, native AOT codegen, formatter, tester, and headless IDE commands run the 10-module pure-Dado self-hosted compiler (`main.dado` + `cells/{io,lexer,parser,checker,formatter,index,query,refactor,codegen_c}.dado`) in-process inside `SelfhostSandboxHost`:
  - **Embedded Native Selfhost Engine (Plan A, default)**: At build time (`build.rs`), `dado_rt.h` + `selfhost/bootstrap.c.gz` are compiled with `-DDADO_EMBED_SELFHOST=1` into a statically linked C99 library (`libdado_selfhost`). Under `DADO_EMBED_SELFHOST`, physical compile-time air-gapped sandboxing strips all direct OS I/O (`fs.append`/`mkdir`/`move`/`del`/`find`, `env.*`, `time.*`, `exec.*`, and `getenv` step/depth overrides) and routes read-only `fs.read`/`fs.exists`/`fs.stat` (with `@pkg` symlink containment `SELFHOST_MOD004`) plus single virtual in-memory AST `fs.write` exclusively through Rust `SelfhostSandboxHost` FFI callbacks.
  - **Rust VM Fallback & Switches**: Set `DADO_FRONTEND=vm` to switch to the frozen Rust VM (`selfhost/bootstrap.ast.json.gz` compiled to a string-interned LEB128 binary cache) at runtime; `DADO_BOOTSTRAP_AST=<path>` and `DADO_PROFILE_FRONTEND=1` automatically fall back to the VM; set `DADO_DISABLE_NATIVE_SELFHOST=1` at build time (or build on a host without a compatible C99 toolchain) to omit `libdado_selfhost` and use the Rust VM cleanly. A standalone `dado` binary works anywhere without the source tree and never loads from `cwd`. Strict `CAP001` is always enforced; `--frontend` and `dado run --write-fix` are removed (use `dado fix` for explicit disk formatting).
- `dado run <file> [--schema] [--profile] [--max-chars=N] [--arg val...]` (non-`path` args support `@-` stdin and `@path` files; performs in-memory Tier-1 auto-repair with compact `repairs` receipts without modifying disk; enforces strict `CAP001`; `--profile` attaches VM hotspot stats to JSON output, or set `DADO_PROFILE=1` to emit `{"profile":...}` to `stderr`).
- `dado ast <file> [--entry-only]` / `dado run-ast <ast.json> [--schema] [--profile] [--max-chars=N] [--arg val...]` — JSON AST bridge (`run-ast` statically verifies ASTs via the embedded self-hosted `check_program` cell with strict `CAP001`).
- `dado build <file> [-o <out.exe>] [--native] [--emit-c <out.c>] [--cc <compiler>]`:
  - Default mode: standalone single-file executable embedding a gzip-compressed precompiled AST (`[gz_ast][blake3_32][len_u64][MAGIC_16]`, zero lex/parse overhead on startup).
  - `--native`: compiles through the self-hosted C99 AOT backend (`codegen_c.dado` + embedded zero-dependency `dado_rt.h` runtime featuring 8-byte IEEE-754 NaN-Boxed `DadoVal`, slab-backed freelist pools, Inline8 `DadoRec`, UTF-8 cursor caching, borrowed/in-place RC fast paths, and hybrid generic compilation: single shared 8-byte NaN-Boxed machine code for polymorphic `fn<T>` plus automatic unboxed scalar specialization for hot pure numeric `fn`s) and invokes a host C99 compiler (`clang`, `gcc`, or `cc`, overridable via `--cc <compiler>`) with `-std=c99 -O2` to emit a standalone native executable with full CLI/JSON/ADT/closure/8-pack parity.
  - `--emit-c <out.c>`: writes the self-contained C99 translation unit (`dado_rt.h` + emitted program) to `<out.c>` (may be used alone or combined with `--native`).
  - Build diagnostics: `BLD001` (frontend check failure), `BLD002` (unbundled external sidecar packs or missing entry unit), `BLD003` (missing C99 compiler / codegen or invocation error), `BLD004` (C99 compiler returned non-zero status).
- `dado bootstrap [entry_file] [-o <out.ast.json.gz>]` — self-hosted bootstrap compiler refresh (defaults to `selfhost/main.dado` -> `selfhost/bootstrap.ast.json.gz` + sibling `selfhost/bootstrap.c.gz`): runs Stage 1 -> Stage 2 (and Stage 3 on evolution) in-process, verifies byte-for-byte fixed-point equality across all 10 modules, normalizes all paths to workspace-relative paths (zero host absolute paths), and writes deterministic gzip AST (`bootstrap.ast.json.gz`) and pure C99 (`bootstrap.c.gz`) snapshots with `ast_sha256` / `c_sha256` receipts.
- `dado check <file>` / `dado fix <file>` — strict verify / format project-local sources via self-hosted `format_module` with strict `CAP001` (never touches `@pkg` directories).
- `dado init [name]` / `dado add <path> [...]` / `dado remove <alias>` / `dado list [dir]`.
- `dado test <file> <cell>|--cell <cell> --in '<json>|@-|@file.json' [--mock-cap <file.json>]` / `dado test <file> --fn <fn> [--args|--in '<json>'] [--expect '<json>'] [--cases <file.json>]` — isolated cell/wire testing and direct pure `fn` unit & batch testing (JSON object by param name or JSON array by position; returns compact `{ok, passed, failed, total, cases}` report and exit code 0/1).
- `dado map|def|refs|inspect|refactor|trace` / `dado doc` — headless Agent IDE powered by three zero-cap pure-Dado modules (`index.dado` shared cross-module symbol/scope/type index, `query.dado` read-only `map`/`def`/`refs`/`inspect`, `refactor.dado` AST-rewriting `refactor rename`/`refactor swap`) with zero host write capability in `SelfhostSandboxHost`; `dado map` enforces strict `CAP001` while `def`/`refs`/`inspect`/`refactor` stay lenient on non-`DUP001` semantic errors; module-scoped `refs`, `refactor rename`, and `refactor swap`, with Rust CLI enforcing `!is_package_module` before any disk write.
