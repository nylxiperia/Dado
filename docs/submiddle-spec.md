# Dado v2 次中层设计规范（生产编译、最小 IO 与大项目 AI 工具链）

> **文档定位**：本文档承接 [constitution.md](constitution.md)、[subtop-spec.md](subtop-spec.md) 与 [middle-spec.md](middle-spec.md)（M1–M7 已封板），基于独立对抗架构审计封堵的 10 项工程陷阱，定义 Dado v2 迈向**真实常驻服务、大工程与独立原生二进制交付**的次中层规范（里程碑 **M8 → M9 → M10**）。

---

## 1. 统一围栏回调防泄漏模型（0 新关键字，严守 27 关键字）

### 1.1 为什么不加 `defer`：三合一物理防泄漏对称
经对抗审计复盘，`defer` 既会与“严禁静默丢弃 `T!`”冲突、引入同块遮蔽/双崩溃/循环 IIFE 转译复杂度，又无法物理阻止 AI 忘记写 `defer`。因此 **Dado 核心坚决不新增 `defer`（永远保持 27 个核心关键字）**，全语言所有需要成对收尾的外部资源与并发边界**100% 统一为“围栏回调”模式**：

| 边界类型 | 唯一入口包 | 物理防泄漏保证 |
| --- | --- | --- |
| 并发任务组 | `task.scope[T](body: fn(task.Group) -> T!, ...)` | 无法凭空拿到 `task.Group`，离开回调必取消并等完所有子任务 |
| 共享状态锁 | `sync.box_update[T, R](box:, f: fn(mut val: T) -> R)` | 无法手动加锁忘解锁，遇硬中止自动解锁并回滚快照 |
| 文件 / 连接资源 | **`fs.with_open[T](path:, mode:, f: fn(fs.File) -> T!, sync: bool = false) -> T!`** | **不暴露裸 `fs.open`/`fs.close`**，只能通过围栏回调拿到 `fs.File`；无论正常结束、`?` 提前报错还是硬中止，底层宿主均保证立即关闭句柄 |

### 1.2 围栏回调收尾细则（内置 `fs.with_open` 及未来外部 `db.with_conn` 等通用约定）
1. **零嵌套 `T!`**：回调返回 `T!`，内部可直接顺滑使用 `fs.read(...)?` / `fs.write(...)?`，外层 `fs.with_open` 同样返回 `T!`；
2. **退出关闭、按需刷盘与错误不掩盖**：
   - 默认 `sync: bool = false`（与 Go/Rust/Python/C 一致，高速默认关闭时不自动 `fsync`；需要落盘保证时显式传 `sync: true` 或调 `fs.flush`，详情见 [bottom-spec.md](bottom-spec.md) §1.4）；
   - 若 `f` 正常返回 `ok(v)`，在关闭句柄前按 `sync` 与脏标记按需刷盘并检查上报刷盘/关闭错误（转为 `err(core.Fail)`）；
   - 若 `f` 返回 `err(e)` 或触发硬中止，底层仍无条件关闭句柄，同时**保留主错误/主硬中止**不被关闭错误覆盖；
   - 若句柄被非法存出闭包并在回调结束后再次操作，返回 `err(core.Fail { code: "FS_CLOSED", ... })`。

---

## 2. 官方最小 IO 底座（内置只留 `fs.*` + `sys.*`）

> **边界铁律**：内置仅保留支撑 CLI 工具、脚本与纯 Dado `dado build` 转译器的最小 IO 集合；HTTP 服务端/客户端、数据库（SQLite/Postgres）、加密、压缩、正则一律**不进内核**，作为外部依赖库通过 `deps` + `host/go/` 对接 Go 生态。

### 2.1 纯度与句柄安全铁律
- **`isImpureStdlibBridge` 全量封口**：`analysis.go` 将所有 `fs.*` 与 `sys.*` `bridge` 无条件标为**不纯**（与 `task.*`、`sync.*` 同级），严防任何磁盘或子进程 IO 混入 `assert.is_pure` 与纯 Dado 质检包；纯路径字符串拼接 `fs.path_join` 实现为**纯 Dado `pack`**（统一以 `/` 规范化拼接，全平台 Go `os` 兼容）。
- **原子迁移**：同步移除 `examples/demo` 与 `examples/mini_lang` 中原有的局部 `fs.read_text` / `sys.clock_now` / `sys.print` 演示 `bridge`（避免触碰规矩 C / `[BRIDGE_STDLIB_FORBIDDEN]`），并将 `e2e_test.go` 中的自定义外部桥接测试改用非标准库前缀（如 `ext.*`）。
- **流式文件句柄 `fs.File`**：
  - `sealed type fs.File` 并登记进 `checker.go` 的 **`isHandle`** 名单（禁 `==`/`!=`、禁 `map` 键、禁 `Codec` 自动合成、`core.debug_str` 确定性输出 `<handle fs.File>`）；
  - 底层包裹带 `sync.Mutex` 的安全结构（并发跨任务传输 `-race` 安全）；
  - 打开模式使用强类型 `enum fs.OpenMode { Read, Write, Append, ReadWrite }`（零魔法字符串）；
  - **仅通过 `fs.with_open[T]` 获取**（不暴露易漏关的裸 `fs.open`/`fs.close`）；默认 `sync: bool = false`（仅可靠关闭，显式传 `sync: true` 且句柄有未刷写修改时在关闭前自动 `fsync`），返回 `err` 或硬中止时自动关闭且不覆盖主错误；提供 `fs.flush(file: fs.File) -> ()!` 供中途显式刷盘；句柄在回调外或关闭后再读写返回 `err(core.Fail { code: "FS_CLOSED", ... })`。

### 2.2 `fs.*` 与 `sys.*` 标准清单（严格遵守 M5 §1.1 命名铁律）
- **`fs.*`**：
  - 便捷一次性操作：`fs.read_text(path: str) -> str!`、`fs.write_text(path: str, text: str) -> ()!`、`fs.read_bytes(path: str) -> bytes.Bytes!`、`fs.write_bytes(path: str, raw: bytes.Bytes) -> ()!`；
  - 目录与元信息：`fs.exists(path: str) -> bool`、`fs.list_dir(path: str) -> list[str]!`（按字典序稳定返回）、`fs.mkdir_all(path: str) -> ()!`、`fs.remove(path: str) -> ()!`、`fs.path_join(items: list[str]) -> str`（纯 Dado `pack`）；
  - 围栏流式句柄：`fs.with_open[T](path: str, mode: fs.OpenMode, f: fn(fs.File) -> T!, sync: bool = false) -> T!`、`fs.read(file: fs.File, max_bytes: int) -> bytes.Bytes!`、`fs.write(file: fs.File, raw: bytes.Bytes) -> int!`、`fs.flush(file: fs.File) -> ()!`；
  - 相对路径统一相对 `rt.WorkDir` 解析（不再以 `os.Stat` 成功为前提）。
- **`sys.*`**：
  - 终端与环境：`sys.print(text: str) -> ()`、`sys.eprint(text: str) -> ()`、`sys.read_stdin() -> str!`、`sys.env(key: str) -> str?`、`sys.args() -> list[str]`、`sys.clock_now() -> int`（Unix 毫秒）；
  - 子进程执行：`type sys.ExecResult { exit_code: int, stdout: str, stderr: str }`，签名 `sys.exec(cmd: str, args: list[str] = list {}, timeout_ms: int = 0) -> sys.ExecResult!`（直接走 `exec.CommandContext`，禁止 shell 拼接防注入；继承 `rt.Ctx` 取消与 `WaitDelay = 200ms`；`stdout`/`stderr` 通过 `strings.ToValidUTF8(..., "\uFFFD")` 清理防 Windows GBK/二进制输出触发 `[BRIDGE_INVALID_UTF8]`）；
  - **不提供 `sys.exit`**（避免绕过 `fs.with_open`、`task.scope` 与 `sync.Box` 自动收尾）；`Runtime` 支持可注入 `Stdin`/`Stderr` 供确定性单测；
  - **`sys.args()` 与 `app` 具名参数协同规则**（`dado run` 与 `dado build` 编译后二进制完全一致）：
    1. 若 `app` 无形参（`in ()`），跳过具名 flag 解析，全部原始参数原样通过 `sys.args()` 传入；
    2. 若 `app` 有形参，按具名 `--param val` 解析至可选 `--` 分隔符为止，`--` 之后的原始参数（或全部原始参数）经 `sys.args()` 可见；`dado test` 中 `sys.args()` 恒返回 `list {}`。

---

## 3. `dado build` 生产编译（内存 Typed IR + 纯 Dado Go 转译器 + `dado_rt` + `host/go/`）

### 3.1 接力棒架构与零 O(N²) 性能保障
1. **单一真相前端 + 内存直传 Typed IR**：
   - Go 前端跑完完整词法/语法/类型检查/泛型推导/`= auto` 解析/`UnitID` 消歧/`Codec` 配方生成/第 3 阶 `fn[T]` 实例化集合收集后，构造标准透明 Dado 类型 **`ir.Program`**，**直接在内存中作为 `runtime.Value` 递交给内嵌的纯 Dado Go 转译器包**（与 `dado.UnitInfo` 传给 `linter` 同构），彻底消除解释器内 JSON/DDON 解码数百 KB IR 的开销；
   - 提供 `dado build --emit-ir <file>` 供调试或未来第三方 Rust/C/JS 后端消费。
2. **纯 Dado 代码生成性能护栏**：
   - 将 `str.join(items:, sep:)` 升级为 10 行 Go `strings.Builder` 标准原语，保障纯 Dado 转译器通过 `list.push` + `str.join` 拼接数万行 Go 代码严格 **O(N)**；
   - 为解释器 `MapVal` 补充 `str`/`int` 键的内部哈希快路径索引，为 `str.slice_chars`/`str.code_at` 补充纯 ASCII 字节 O(1) 快路径。
3. **纯 Dado 转译器模块化**：
   - 转译器位于内嵌纯 Dado 包群（如 `internal/compiler_go/src/goemit/*.dado`），每个文件严守 30～100 行，分块负责类型声明、表达式、语句、`match`、Codec、bridge 跳板与 `main` 入口生成，并能通过 `dado check` 自检。

### 3.2 Go 代码生成与 100% 语义保真铁律
生成工程位于临时/缓存目录 `.dado/build/`，统一依赖极薄公共运行库 **`dado_rt`**，再调 `go build` 输出单个零依赖原生可执行文件：

| Dado 语义 | Go 目标代码表示（100% 保真且零 Go `reflect`） |
| --- | --- |
| 整数/浮点算术 | `dado_rt.AddInt`/`SubInt`/`MulInt`/`DivInt`/`ModInt`/`NegInt`（内联溢出硬中止）、`dado_rt.DivFloat`（除零硬中止 `[DIV_BY_ZERO]`） |
| `RecordType` 与匿名 `rec` | **Go 值 `struct`**（匿名 `rec` 按字段名字母序统一排列）；字段加 `F_` 前缀兼容中文/Unicode 导出与避开关键字；无指针间接、无记录级 `shared` 标记 |
| 递归打破点（`Opt`/`Res`/`Enum`/`List`/`Map`） | `dado_rt.Opt[T]`（`ptr *T`）、`dado_rt.Res[T, E]`、`Enum`（Go `interface` + 变体值/指针结构体）、`dado_rt.List[T]` / `dado_rt.Map[K, V]`（堆上数据块 + 单调 `shared atomic.Bool` COW） |
| `mut` 形参与嵌套路径 `mut r.a.b` | `mut x: T` 编为 `x *T`，`mut r.a.b` 直接编为 `&r.F_a.F_b`；值复制副本通过 `Freeze` 冻结底层 COW 容器，嵌套修改绝不串台 |
| 深度 `==` 与有序 `map[K, V]` | 每个生成类型实现 `DadoEqual(any) bool` 与 `DadoHash() uint64`（忽略 `shared atomic.Bool`）；`dado_rt.Map[K, V]` 用 `entries` 切片保插入序 + `map[uint64][]int` 哈希桶实现 O(1) 查找且零 Go `comparable` 限制 |
| `core.debug_str[T]` 与 `sealed` 脱敏 | 每个类型生成 `DadoDebugStr() string`（`sealed` 直接返回 `"auth.ApiToken (sealed)"` 格式，无尖括号，句柄返回 `"<handle TypeName>"`，函数返回 `"<fn>"`，零 `reflect`） |
| `core.Codec[T]` 自动编解码 | 从 Typed IR 的闭合 `Codec` 配方表生成静态强类型 `to_node`/`from_node` 函数（零 `reflect`） |
| 普通泛型 `[T]` vs 第 3 阶 `fn[T]` | 普通泛型直接生成 **Go 1.18+ 原生泛型**；第 3 阶多态 `fn[T]` 由前端收集闭世界具体实例化元组，生成多方法 Go `interface` + 零大小适配器结构体（支持入 `map`/`list` 与 `mut`） |
| `AdaptedFnVal` | 外层 IIFE 立即捕获已解析 `= auto` 转接头，内层闭包每次调用重新求值被省略的 `= default` 表达式 |
| 泛型 / 非泛型 `data` | 非泛型 `data` 编为 `sync.OnceValue`（零初始化顺序隐患）；泛型 `data` 编为泛型求值函数返回冻结值 |
| 同块变量遮蔽 | 每个 `let` 绑定分配唯一局部名（`v_x_1`, `v_x_2`），天然零 Go 重声明冲突 |
| `sync.Box` 回滚 | 拷贝值 `tmp := box.val`，调 `f(&tmp)`；若 `panic(dado_rt.Abort)` 直接丢弃 `tmp` 解锁即 O(1) 回滚；正常/`err` 时 `Freeze(&tmp)` 写回 |
| 跨库名映射（防碰撞） | 全链路单射转义（`_` → `_u`、`.` → `_d`、`:` → `_c`、`-` → `_h`），局部加 `v_`、字段加 `F_`、单元加 `U_` + `PackageID` 标识 |

### 3.3 自定义 `host/go/` 外部 `bridge` 协议与编译运行无缝切换
1. **目录与清单约定**：任何项目或外部依赖库可将配套 Go 桥接源码放在自身根目录的 **`host/go/`**（可选自带 `host/go/go.mod` 引入 Go 第三方包），并在自身 `dado.dado` 的 `bridges` 中显式声明映射（如 `"http.listen": map { "host": "go", "func": "Listen" }`，绝不自动扫描猜函数）。
2. **公开稳定的 `dado_rt` 桥接 ABI 与构建期自动注入强类型结构体（零循环依赖）**：
   - `dado_rt` 为独立叶子包，生成代码与各 `host/go/` 共同导入它；
   - 宿主 Go 函数首参固定为 `ctx context.Context`；基础类型（`int64`/`float64`/`bool`/`string`/`[]byte`）、`Opt`/`Res`/`List`/`Map` 与 `*dado_rt.Handle` 原生直传；用户自定义 `type`（含带句柄记录、泛型记录与枚举）在构建期自动注入强类型导出 Go 结构体/接口至 `.dado/build/bridges/<pkgSlug>/dado_bridge_gen.go`（显式声明 `core.Node` 时仍走 `dado_rt.Node`；详情见 [bottom-spec.md](bottom-spec.md) §2.1）；
   - 每个 `bridge` 调用由生成代码包裹**自动安全跳板**：输入求值与转换位于 `recover()` 之外，`defer recover()` 捕获宿主崩溃转为 `[BRIDGE_PANIC]` / `[BRIDGE_CONTRACT_VIOLATION]`，输出方向递归校验所有嵌套字符串合法 UTF-8、句柄 `ID + PackageID + TypeName` 标签、值类型枚举变体及 512 层深度上限。
3. **多依赖 `host/go/go.mod` 合并**：
   - 将每个含 `host/go/` 的包隔离复制到 `.dado/build/bridges/<pkgSlug>/` 独立子包；
   - 按 Go MVS 规则合并各依赖 `require`（同一模块取最高 semver；**拒绝所有非主项目依赖中的 `replace` 指令**（无论本地路径或远程模块）并报错提示，仅允许主项目 `host/go/go.mod` 显式接管 `replace`）。
4. **`dado run` / `dado test` 无缝切换**：
   - 仅使用内置标准库时继续走解释器毫秒级秒跑；
   - 检测到项目或依赖包含自定义 `host/go/` 桥接时，`dado run` 与 `dado test` 自动经由缓存的 `dado build` 编译并执行原生二进制（原生测试引导程序完整兼容 `<prefix>` 过滤、`--data`/`--json` 输出与用户侧 `file:line` 报错定位）。

---

## 4. 大项目 AI 工具链（`dado fmt`、`dado init`、升级 `dado callers`）

### 4.1 零配置唯一格式化工具 `dado fmt`
- **命令形态**：`dado fmt [path...]`（原地格式化）与 `dado fmt --check [path...]`（不写盘，有格式差异则返回非 0 退出码，供 CI 使用）；默认扫描当前项目 `dado.dado` 与 `src/**/*.dado`（不碰 `deps` 与 `dado.lock.dado`）。
- **绝不吃注释与字面量保真（架构硬锁）**：
  1. 词法器增加按需开关 `CollectComments bool`，记录所有 `//` 注释及其行列与字节偏移（常规 `check`/`run` 零开销）；
  2. AST 保留 `FloatLit.Raw`（保证 `1.0` 绝不被打印成整数 `1`）、多行结构的 `EndSpan`，以及具名实参/记录字段的 `Shorthand bool`（保真 `amount:` 简写）；
  3. 采用 `gofmt` 式行/偏移 `CommentMap` 精确附着行前注释、行尾注释（如 `Pending, // 等待`）与块尾悬挂注释，连续空行最多压缩为 1 行；
  4. 专用 `escapeFStrText` 正确还原 `f"..."` 文本段中的 `{{` / `}}` 与转义符；
  5. 强制验收不变量：**幂等性 `fmt(fmt(src)) == fmt(src)`**、**100% 注释零丢失**、**格式化后 `dado check` 全绿**。

### 4.2 升级 `dado callers` 支持精准 `Type.field` 与 `Enum.Variant`
- **0 新增命令名**，直接扩展 `dado callers <target> [--data|--json]`：
  - 2 段式 `<area.name>`（或 `<dep>::<area.name>`）：查单元调用方（原有能力）；
  - 3 段式 **`<area.Type.field>`** 或 **`<area.Enum.Variant>`**（同样支持 `<dep>::` 前缀与本地 `aliases`）：基于规范 `UnitID` 精准定位全项目读写该类型字段或构造/匹配该枚举分支的所有文件与行号，绝不混入其他类型的同名字段！
- **编译器实现锚点**：
  - 升级 `loader.ParseDepSymbol` 支持 3 段式目标解析（4 段及以上给出清晰提示）；
  - 在 `Checker` 结果中新增单一侧表 `MemberRefs map[MemberKey][]MemberRef`，其中 `MemberKey = { TypeID: ast.UnitID, Member: string }`（泛型实例化自动剥离类型实参，使 `shop.Box[int].val` 归入 `shop.Box.val`），精确记录 4 种角色：
    - `读取`（`checkFieldExpr`，排除赋值/借改目标叶子节点）；
    - `修改`（`AssignStmt` 与 `mut` 实参叶子节点）；
    - `构造`（`RecordLit`、`VariantRecordLit` 与枚举变体引用）；
    - `匹配`（`EnumPat` 含 `.Variant` 点简写、`RecordPat` 含对具名类型做 `rec { let x }` 拆包）；
  - 按 `fromID:line:role` 去重（使 `o.amount = o.amount + 1` 同时报出 `修改` 与 `读取`），并天然兼容降级查询模式。

### 4.3 一键建项目脚手架 `dado init <name>`
- 生成合法完整的 M7 7 字段 `dado.dado`（`name` 原样保存字符串，空容器显式标明类型）+ 安全非关键字领域骨架 `src/main/cli.dado`（`app main.cli`，绝不拿 `app`/`pack`/`defer` 等关键字当领域名）+ `src/main/cli_test.dado`；
- 若目标目录已存在 `dado.dado` 或 `src/` 则拒绝覆盖防误删（允许已有 `.git/`、`README.md`、`.gitignore`）；
- 生成后开箱即过 `dado check`、`dado test`、`dado run main.cli` 与 `dado fmt --check`。

---

## 5. 分阶段实施路线图（M8 → M9 → M10）

| 里程碑 | 核心交付范围 | 关键验收门槛 |
| --- | --- | --- |
| **M8** | 统一围栏防泄漏 `fs.with_open[T]`（0 新关键字）+ 官方内置最小 `fs.*`/`sys.*` IO + `examples`/`e2e_test` 原子迁移 + 解释器性能铺路（`str.join` 原语、`MapVal` 哈希索引、`str` ASCII 快路径） | `fs.with_open` 正常/报错/硬中止均自动关句柄且句柄逃逸报 `FS_CLOSED`；`fs.File` 并发 `-race` + `isHandle` 隔离；`isImpureStdlibBridge` 100% 拦截 `fs.*`/`sys.*` 进 `linters`；`sys.args()` 透传与 `sys.exec` 无注入；`examples/demo` & `mini_lang` 全绿 |
| **M9** | `dado fmt`（+ `--check`）+ `dado init` + 升级 `dado callers Type.field / Enum.Variant` | `fmt(fmt(src)) == fmt(src)`、100% 保注释/`1.0`/`f"{{...}}"`；`callers` 精准区分同名字段与 `.Variant` 4 角色；`dado init` 开箱四连绿 |
| **M10** | `dado build` 全链路（Go 前端内存 Typed IR 导出 + 内嵌纯 Dado 30～100 行小包 Go 转译器 + `dado_rt` + `host/go/` 自定义桥接与 `go.mod` MVS 合并 + `dado run`/`test` 自动切原生编译） | 解释器 vs 原生二进制行为 100% 一致（溢出/COW/`sync.Box` 回滚/`fs.with_open`/Rank-3 `fn[T]`/JSON&DDON/`sealed` 脱敏）；原生编译 `examples/mini_lang` 实测微秒/毫秒级提速；真实自定义 `host/go/` 桥接外部库编出单文件原生二进制并跑通 `go test -race` |
