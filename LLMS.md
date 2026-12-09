# Dado v0.18.0-js-backend — LLM & Agent Cheat Sheet

Agent-first, canonical, Lego-modular, **Zero-Rust purely self-hosted** language (`.dado`, CLI `dado`). Every `cell`/`wire` auto-synthesizes CLI flags (`--arg`, `@-` stdin, `@path`), validation, `--schema`, `--max-chars`, and compact JSON output. Full spec: [SPEC.md](SPEC.md).

## 1. Structure, Modules & Hard Isolation
- **5 Units**: `type` (alias/ADT, supports `<T, U>`), `effect` (named algebraic effect op interface), `fn` (pure by default, supports `<T, U>` & `with Eff1, Eff2`), `cell` (leaf capability/effect unit with `run`, monomorphic), `wire` (orchestrator calling cells/wires with `run`, monomorphic). Entry = first `wire`, else first `cell`.
- **Imports**: `use "./rel.dado" { A, B }`, `use "@pkg" { A }`, `use "@pkg/sub.dado" { B }` (`dado.toml` `[packages]`/`[capabilities]`/`[extern]`, upward discovery). Module-isolated lexical scope (`DUP001` on clash).
- **Isolation**: `cell` cannot call `cell`/`wire` (`ISO001`); `wire` cannot call caps/`@extern`/unhandled effects (`ISO002`, no cycles `WIR001`); pure `fn` & `in` defaults cannot call caps/`@extern`/cells/wires/undeclared effects (`ISO003`); no closures across cell/wire boundaries (`ISO004`); no opaque `handle<Tag>` across cell/wire boundaries or serialization (`ISO005`); one-shot effect continuations (`resume`) cannot escape exited `handle`, cross cell/wire/HOF boundaries, or be serialized (`EFF003`).
- **Algebraic Effects (`effect` / `with` / `handle`)**: Declare `effect Log { emit(msg: str) -> any }`; mark effectful fns `fn f(s: str) -> int with Log` (cells reuse `cap Log`); invoke via ordinary call/pipe syntax (`Log.emit("hi")`, `"hi" |> Log.emit()` — zero `async`/`await` coloring); intercept via `handle { ... } with { Log.emit(msg, resume) => { ...; resume(none) } }` (body captures outer vars read-only `MUT001`; clauses may mutate outer same-frame `let mut` and invoke one-shot `resume(v)` at most once `EFF002`, or abort early with deterministic RAII cleanup; `?` propagates out to enclosing `!?`/unit boundary). Hard faults: `EFF001` (unhandled/unknown op), `EFF002` (double resume), `EFF003` (expired/suspended-owner resume, HOF/cell/wire/JSON boundary).
- **Controlled Host Bridge (`@extern`)**: `@extern(abi: "c"|"js"|"wasm"|"jni", symbol: "...", cap: "...") fn name(p: T) -> R` (no body; mandatory `cap`; `EXT003` on bad attrs, reserved C symbols `dado_*`/`main`/C99 keywords, reserved JS/ESM strict-mode roots `implements`/`interface`/`package`/`private`/`protected`/`public`/`$_dado_*`/`__proto__`/`prototype`/`constructor`, or conflicting arity). Callable only inside a `cell` with matching `cap` (`CAP001`). Offline tests mock `"extern.<symbol>"` via `--mock-cap` (`EXT001` if unmocked); `--native` compiles/links `[extern]` `c_sources`/`include_dirs`/`link_libs` with `"dado_extern.h"`, `--target js` / `--js` embeds `[extern] js_sources` with `$dado` helpers (`BLD002` in bundle mode, `BLD003` on path escape, `BLD005` on ABI mismatch). Runtime return-type/i64-range/`handle<Tag>` violations fail hard `EXT004`.

```dado
use "@dom" { el, attr, text, render_html }
type Item = { id: str, score: int }
fn top_n(xs: list<Item>, n: int) -> list<Item> { xs |> sort_by(by: x => x.score, desc: true) |> take(n) }
cell rank {
  in  { items: list<Item>, n: int(1..100) = 10 }
  out { picked: list<Item>, html: str }
  run {
    let picked = top_n(xs: items, n:)
    { picked:, html: render_html(el("p", [attr("class", "ok")], [text(f"top {picked.len}")])) } // final expr or `ret expr`; implicitly `Out!`
  }
}
```

## 2. Keywords, Literals & Types
- **15 Hard**: `use`, `type`, `fn`, `in`, `let`, `mut`, `if`, `else`, `match`, `for`, `while`, `break`, `continue`, `ret`, `err`.
- **8 Contextual** (header/clause-only; valid as vars/fields/params/shorthand elsewhere): `cell`, `wire`, `out`, `cap`, `run`, `effect`, `handle`, `with`.
- Literals: `true`, `false`, `none`, decimal / hex (`0x...`) / binary (`0b...`) `int` | Strict `bool` (`if`/`while`/`&&`/`||`) | `//` comments | No semicolons | Strings: `"..."`, `r"..."`, `f"..."` (`{{`/`}}`).
- Primitives: `int`, `int(lo..hi)`, `float`, `bool`, `str`, `str(non_empty)`, `bytes`, `path`, `enum("a"|"b")`, `handle<Tag>`, `any`.
- **`handle<Tag>` (Opaque Linear Resource Handle)**: nominal host resource handle (passing, containers/ADTs, `==`/`!=` by tag+id, `str(h)` -> `<handle:Tag#id[:closed]>`; no ops/fields/indexing). Forbidden in `cell`/`wire` `in`/`out`, error payloads across boundaries, and serialization (`ISO005`). Deterministic Perceus RC destructor on last drop; explicit close rejects use-after-close with hard `EXT002`.
- **`bytes`**: O(1) zero-copy sliceable views over ref-counted buffers with Perceus (`rc == 1`) in-place mutation (`b[i] = v`, `b.push(v)`, `b.pop()`, `b + b2`); unsigned bytewise comparisons; strict RFC 4648 Base64 on JSON/CLI (`IN003` on invalid input; JSON Schema `contentEncoding: "base64"`), `str(b)` / `f"{b}"` emit unquoted Base64.
- Containers: `list<T>`, `map<K,V>`, `{ k: T }`, `T?`, `T!`. Reserved `in` fields: `help`, `schema`, `format`, `max_chars`, `write_fix`, `profile`, `frontend`.
- **Tagged Enum ADTs**: `type E = enum(| Int(int) | Add({ l: E, r: E }) | Nil)` -> `E.Int(1)` / `E.Nil` (externally-tagged JSON). Guarded recursion ok; alias & identity-forwarding cycles `TYP000`; exhaustive `match` `MAT002`.
- **Lightweight Parametric Generics (`type` / `fn` only)**: `type Box<T> = { value: T }`, `type Tree<T> = enum(Leaf(T) | Node({ l: Tree<T>, r: Tree<T> }))`, `fn id<T>(x: T) -> T { x }`, `fn swap<A, B>(p: Pair<A, B>) -> Pair<B, A>`. Call-site inference (`id(42)`, `Tree.Leaf(1)`) or explicit `swap<int, str>(p)`. Rules: parametric polymorphism only (type params are opaque in `fn` bodies; no operator/field access on `T`); no generic `cell`/`wire` (`SYN005`); no empty `<>` or built-in type names as type params (`SYN005`); `data.from_json<T>` requires a concrete type (no `TypeVar`, `TYP002`); `match` on generic ADTs & generic ADT aliases (`type Opt<T> = Maybe<T>`) preserves inferred payload types (`MAT002` exhaustiveness). Native C99 compiles 1 shared 8B NaN-Boxed polymorphic `fn` + automatic unboxed specializations for hot `int`/`float`/`bool` sites.

## 3. Expressions, Pipe, Bitwise, Local COW Mutability & Errors
- **Args**: >1 required arg MUST be named (`from:"a", to:"b"`); 1 required arg may be positional even with optional named args. Shorthand `k:` = `k: k`. Spread `{ ...base, k: v }`; string keys `{ "X-Key": "v" }`.
- **Bitwise (`int` 64-bit only, non-`int` -> hard `VM002`)**: unary `~`, binary `&`, `|`, `^`, `<<` (logical), `>>` (arithmetic sign-extending); shift outside `0..63` -> hard `OVF001`.
- **Precedence**: `unary (-, !, ~)` > `|>` > `* / %` > `+ -` > `<< >>` > `&` > `^` > `|` > `< <= > >=` > `== !=` > `&&` > `||` > `?? !?`. Postfix `(`/`[`/`<T>(` must stay on same line.
- **Index/Slice**: `.len`; `xs[i]`, `s[i]` (Unicode char), `b[i]` (`int` `0..=255`, OOB -> `VM003`), `rec["k"]` (`none` if absent); `xs[a..b]`/`[a..]`/`[..b]`/`[..]` (O(1) zero-copy for `bytes`).
- **Local Mutability (COW)**: `let mut` enables `x = v`, `p.a.b = v`, `p.xs[i].k = v`, `m[k1][k2] = v`, `b[i] = v`, `b.push(v)`, `b.pop()`, `.push(v)`, `.pop()`, `.remove(k)` (`bytes` element outside `0..=255` -> `VM002`). Mutating immutable/outer-captured vars -> `MUT001`. Loops: `for` (`list` or `bytes`)/`while`/`break`/`continue` (`CTL001`); guards: 20M steps (`VM005`), 100 depth (`VM004`).
- **Errors**: `x ?? def`; `x?` (auto-lifted in HOFs); `x !? fb` (soft errors only); `err("CODE", detail?)`; `match r { ok(v) => .., err(e) => .. }` (`e.code`/`e.detail`, patterns `ok`/`err`/`some`/`none`/lits/`Enum.Var(x)`/`_`).

## 4. Built-in Pure Functions (24 ops, zero `cap`)
- **Collections** (pipe or `items:`): `map(fn:)`, `par_map(fn:)` (data-parallel multi-core map, pure callback `EFF001`, deterministic min-index `?`, `mark_shared` RO sharing), `flat_map(fn:)`, `filter_map(fn:)`, `filter(fn:)`, `fold(init:,fn:)`, `any(fn:)`, `all(fn:)`, `find(fn:)`, `group_by(by:)`, `take(n:)`, `skip(n:)`, `slice(start:,end?:)`, `sort_by(by:,desc?:)`, `sum(by?:)`, `unique()`, `reverse()`.
- **Records** (pipe or `rec:`): `keys()`, `values()`, `entries() -> list<{key,value}>`.
- **Conversions**: `str(x)`, `int(x) -> int!`, `float(x) -> float!`, `ok(v)`.
- **Structured Concurrency (`v0.17.0-concurrency`)**: 1-bit biased RC (`DADO_RC_SHARED_BIT` + transactional `mark_shared` enforcing `ISO004`/`ISO005`/`EFF003`) + `DADO_TLS` runtime + Win32/POSIX fork-join pool (`DADO_THREADS=1` forces serial parity, default auto cores <=16, hard cap 64); `wire` auto-DAG batches data-independent pure/read-only (`fs.read`/`env.read`/`time`) calls via `dado_par_run` (`dado inspect` `auto_par_batches`), while `fs.write`/`fs.del`/`exec`/`@extern`/sidecars act as strict write barriers; `@async` (`packages/async/mod.dado`) provides colorless algebraic-effect cooperative & DST simulation scheduling.

## 5. 8-Pack Runtime Primitives (64 ops)
Declare caps in `cell` via `cap fs.read, fs.write, exec` (or broad `cap fs`, `cap exec`, `cap env`, `cap time`).
- **`fs` (11)**: `fs.read` -> `find(dir:,glob:,exclude_dirs?:)!`, `read(path:)!`, `read_bytes(path:) -> bytes!`, `exists(path:)`, `stat(path:)!`; `fs.write` -> `write(path:,text:)!`, `write_bytes(path:,data:)!`, `append(path:,text:)!`, `mkdir(path:)!`, `move(from:,to:)!`; `fs.del` -> `del(path:)!`.
- **`txt` (19, pure)**: `contains(text:,sub:)`, `count(text:,sub:)`, `replace(text:,from:,to:)`, `split(text:,sep:)`, `join(items:,sep:)`, `trim(text:)`, `lower(text:)`, `upper(text:)`, `lines(text:)`, `words(text:)`, `starts_with(text:,prefix:)`, `ends_with(text:,suffix:)`, `regex_find(text:,pattern:)!`, `regex_replace(text:,pattern:,to:)!`, `chars(text:)`, `slice(text:,start:,end?:)`, `index_of(text:,sub:)`, `char_code(ch:)`, `from_char_code(code:)!`.
- **`data` (7, pure)**: `from_json<T>(text:)!`, `to_json(value:,pretty?:)!`, `from_toml(text:)!`, `to_toml(value:)!`, `from_csv(text:)!`, `to_csv(rows:)!`, `hash(text:)` (BLAKE3).
- **`bytes` (16, pure)**: `empty()`, `alloc(len:)!`, `from_str(text:)`, `to_str(data:)!` (`BYTES002`), `from_list(items:)!` (`BYTES001`), `to_list(data:)`, `from_hex(text:)!` (`BYTES003`), `to_hex(data:)`, `from_base64(text:)!` (`BYTES004`), `to_base64(data:)`, `slice(data:,start:,end?:)`, `concat(items:)`, `index_of(data:,sub:)`, `hash(data:)` (BLAKE3), `read_int(data:,offset:,width:,signed?:,endian?:)!` (`BYTES005`), `from_int(value:,width:,endian?:)!` (`BYTES005`).
- **`path` (5, pure, `/`)**: `join(base:,child:)`, `dir(path:)`, `name(path:)`, `stem(path:)`, `ext(path:)`.
- **`env` (3, `env.read`)**: `get(name:) -> str?`, `cwd() -> path`, `os() -> str`.
- **`time` (2, `time`)**: `now() -> str` (RFC3339), `unix_ms() -> int`.
- **`exec` (1, `exec`)**: `run(bin:,args:,cwd?:,timeout_ms?:,env?:) -> {code,stdout,stderr}!`.
- **Official Pure-Dado Suite & 6 Packages**: `tests/mod.dado` (10-suite / 49-test Zero-Rust regression harness incl. `concurrency` & `js_backend`), `@dom` (Elm/MVU `VNode` + XSS-safe SSR + JS DOM bridge + `examples/web_app/`), `@fuzz` (3-oracle interp-vs-native/fix/mutation fuzzer), `@gate` (Zero-Rust 6-step release gate, 10 strict targets), `@lens` (multi-language symbol outline/slice/refs/replace), `@bench` (10-workload native/interp benchmark suite incl. `par_multi_core`), `@async` (colorless algebraic-effect pluggable scheduler & DST, parity-verified on CEK/C99/JS).

## 6. Zero-Rust Bootstrap, CLI, IDE & Diagnostic Codes
- **Cold Bootstrap (0 Rust, C99 compiler only)**: `scripts/bootstrap.ps1` (Windows) or `./scripts/bootstrap.sh` (POSIX) compiles `runtime_c/` + `selfhost/bootstrap.c.gz` -> `target/dado(.exe)`. Use `-FromSource` / `--from-source` to rebuild from `selfhost/cli/main.dado`.
- `dado check|fix|run|test|build|ast|run-ast|bootstrap|doc` (`build --native [--emit-c f.c] [--cc cc]` with automatic Clang PCH cache + corrupt-PCH self-heal, on-demand `DADO_ENABLE_EXTERN`, bounded Fiber pool, Record `_ic`/O(1) spread/zero-rehash clone/slab buckets, scalar-slot SROA, local `int64_t` reg promotion & 256B stack-inline `DadoBuf`; `build --target js|--js -o app.mjs` zero-dependency ES Module `{ run, schema, toolMeta, $dado }` + CLI dual entrypoint with `BigInt` i64, BLAKE3, COW, generator effects, browser `CAP001` hard faults & `[extern] js_sources`; `test --fn f --args/--in/--expect/--cases` | `--cell c --in --mock-cap`).
- `dado map|def|refs|inspect|trace`, `dado refactor rename|swap [--apply]`, `dado init|add|remove|list`.
- Codes: `SYN005` `NAM001` `DUP001` `TYP000/001/002/005` `FLD002` `CAL001` `MUT001` `CTL001` `MAT002` `CAP001` `ISO001..005` `EXT001..004` `EFF001..003` `WIR001` `MOD004` `REF001..004` `IN003` `OUT001` `DIV001` `OVF001` `BYTES001..005` `VM002..005` `BLD001..005` `BUNDLE_CORRUPT`.

## 7. Top 5 Agent Pitfalls
1. **`fn` forbids default params & undeclared effects/caps**: defaults belong only in `cell`/`wire` `in { ... }`; effectful fns must declare `with Eff1, Eff2` (`ISO003` on caps/`@extern`/cells/wires/undeclared effects).
2. **`cell`/`wire` must declare `out { ... }` & `run { ... }`**: `cell` calls caps/`@extern` only (`ISO001`); `wire` orchestrates cells/wires only (`ISO002`).
3. **No closures, `handle<Tag>`, or effect continuations across `cell`/`wire` boundaries (`ISO004`/`ISO005`/`EFF003`)**: pass plain data/records/lists/ADTs only; use `for`/`while` loops (not HOF callbacks) when performing outer effects.
4. **Strict JSON protocol**: never print debug text — use `dado trace`, `dado test --fn`, and `--mock-cap`.
5. **Hard faults cannot be swallowed by `!?`**: `DIV*`, `OVF*`, `VM*`, `TYP005`, `ISO*`, `CAP*`, `EXT*`, `EFF*`, `SELFHOST_*` always abort; only soft `err(...)`/`T!` fall back.
