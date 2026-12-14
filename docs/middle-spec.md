# Dado v2 中层设计规范

> **文档定位**：本文档承接 [constitution.md](constitution.md) 与 [subtop-spec.md](subtop-spec.md)，基于纯 Dado 1,309 行实战压测（`examples/mini_lang`）暴露出的第一手工程痛点与独立对抗审计的 15 项漏洞封堵，定义 Dado v2 的**标准库公约、工具链提效、中层语法手感、多项目依赖管理、第 2 层可插拔质检包协议与性能演进路线**。

---

## 1. 标准库参数公约、越界语义与纯 Dado 扩充（桶 A）

### 1.1 全标准库参数命名铁律（零混用）
所有内置及官方标准包必须严格遵守统一形参名，且保持“2 参及以上强制命名零例外”与“绝对一包一文件”：

| 语义角色 | 唯一形参名 | 规范示例 |
| --- | --- | --- |
| 列表 / 字典容器本体 | **`items`** | `list.at(items:, at:)`、`map.get(items:, key:)` |
| 字符串本体 | **`text`** | `str.trim(text)`、`str.char_at(text:, at:)`、`str.contains(text:, sub:)` |
| 二进制本体 | **`raw`** | `bytes.len(raw)`、`bytes.at(raw:, at:)` |
| 元素 / 载荷值 | **`val`** | `list.push(mut items:, val:)`、`map.set(mut items:, key:, val:)`、`json.encode(val:)` |
| 字典键 | **`key`** | `map.get(items:, key:)`、`map.del(mut items:, key:)` |
| 单个下标位置 | **`at`** | `list.at(items:, at:)`、`list.set(mut items:, at:, val:)`、`str.char_at(text:, at:)` |
| 区间起止位置 | **`start`** / **`end`** | `str.slice_chars(text:, start:, end:)` |
| 回调函数 | **`f`**（映射）/ **`pred`**（筛选） | `list.map(items:, f:)`、`list.filter(items:, pred:)` |
| 断言对比 | **`actual`** / **`expect`** / **`unexpected`** | `assert.eq(actual:, expect:)`、`assert.ne(actual:, unexpected:)` |

> **原子迁移要求**：改名（`value` → `val`/`text`，`index` → `at`）与 `list.set` 返回类型变更须在同一里程碑内同步更新运行时、`internal/stdlib/src/**`、`examples/demo/**`、`examples/mini_lang/**` 及 `e2e_test.go`。

### 1.2 容器与字符串越界行为彻底统一
- **默认直接版（越界 / 负下标 / `start > end` 一律精准硬中止当前任务，绝不掩盖 Bug）**：
  - `list.at(items:, at:) -> T`
  - `list.set(mut items:, at:, val:) -> ()`（取消原先迫使调用方空 `match` 吃掉的 `()!`）
  - `str.slice_chars(text:, start:, end:) -> str`（取消静默截断）
- **对称显式安全版（外部输入等“越界属正常业务”场景主动调用，纯 Dado 实现）**：
  - `map.get(items:, key:) -> V?`（查字典无键为常态）
  - `list.get(items:, at:) -> T?`
  - `list.try_set(mut items:, at:, val:) -> ()!`
  - `str.char_at(text:, at:) -> str?`
  - `str.try_slice_chars(text:, start:, end:) -> str?`

### 1.3 纯 Dado 标准库刚需补齐（0 行 Go 业务逻辑）
全部以 5～30 行纯 `.dado` 文件加入内置标准库并进入 `dado find`：
1. **错误快捷构造**：`core.fail(code: str, msg: str) -> core.Fail`、`core.fail_wrap(code: str, msg: str, cause: core.Fail) -> core.Fail`。
2. **字符与字符串工具**（所有 `str.is_*` 对空串 `""` 返回 `false`，且按严格 ASCII 定义避免 Unicode 数字与 `str.to_int` 脱节）：
   - `str.is_digit`（`0-9`）、`str.is_alpha`（`A-Za-z`）、`str.is_alnum`、`str.is_ws`（空格/`\t`/`\n`/`\r`）；
   - `str.starts_with(text:, prefix:)`、`str.ends_with(text:, suffix:)`；
   - `str.split(text:, sep:)`（`sep == ""` 时按字符拆，空串返 `list {}`）；
   - `str.replace(text:, old:, new:)`（`old == ""` 时原样返回 `text`，防死循环）。
3. **列表高频工具**：`list.last`、`list.concat`、`list.fold`、`list.enumerate`、`list.zip`、`list.reverse`。
4. **测试断言补齐**：`assert.false`、`assert.is_some`、`assert.is_none`、`assert.contains`（`is_some`/`is_none` 适用于任意 `T`，包括函数与句柄）。

---

## 2. 工具链精准提效与实测 Bug 修复（桶 B）

1. **`dado test` 精准诊断与过滤单跑**：
   - **失败行号定位**：运行时在每个 goroutine 的 `Runtime` 实例上维护独立 `frames []callFrame`（`withCtx` 拷贝一份，保证并发安全）；触发 `assert.fail` 时向上回溯至**最深的非 `stdlib` 调用帧**，精准报告用户测试文件与行号（而非 `stdlib/src/assert/eq.dado:6`）。
   - **打印真实值（防 `sealed` 泄密且确定性）**：新增纯计算内置原语 `core.debug_str[T](val: T) -> str`（无 `EqParams` 约束，复用 `sanitizeValue` 将任意深度 `sealed type` 脱敏为 `"auth.ApiToken (sealed)"` 格式，无尖括号，句柄与函数确定性输出 `<handle TypeName>` / `<fn>`，绝不泄露递增编号或地址），让纯 Dado 的 `assert.eq` / `assert.ne` / `assert.is_err_eq` 失败时清晰打印 `actual` 与 `expect`。
   - **按名/前缀单跑**：支持 `dado test <name_or_prefix>`（如 `dado test mini.eval_test` 或 `dado test mini.`）。
2. **`dado find` 与编译报错提效**：
   - **热度排纯**：默认 `dado find` 隐藏 `test` 包且 `[被调 N 次]` **只统计正式业务单元（`pack`/`app`/`data`/`type`）的调用**，彻底排除 `test` 与 `assert.is_pure` 污染；显式 `--kind test` 时只搜 `test` 包（`dado callers` 仍照常列出 `test` 以免改封面漏改测试）。
   - **签名空白归一化**：`--in` / `--out` 匹配时自动归一化 `!`、`,`、`[`、`]` 周边空白。
   - **具名错误精准提示**：`[NAMED_ARG_REQUIRED]` 直接打印目标包真实形参名（如 `期望形参名: text, at`）。
   - **错误计数统一**：对齐 `dado check` 与 `dado find` 降级提示的错误总数口径。
3. **2 个实测 Bug 修复**：
   - 在**语法解析器**（而非词法器，避免破坏 `a-1`）折叠一元 `-` 紧跟 `9223372036854775808` 为合法 `math.MinInt64`（同时保留运行时 `-min_i` 溢出拦截）；
   - `str.slice_chars` 取消静默截断，对齐 §1.2。

---

## 3. 中层语法手感（克制增补，严守“一件事唯一写法”）

### 3.1 插值字符串 `f"..."` 与 `core.Display[T]` 转接头
- 新增标准契约 `type core.Display[T] "将值转为人类可读展示文本" { to_str: fn(T) -> str }`，内置纯默认转接头覆盖 `int`、`float`、`bool`、`str`（`str` 原样返回不加引号；不对普通记录/枚举自动合成，避免意外暴露内部字段）。
- **语法与边界**：
  ```text
  f"第 {tok.line} 行第 {tok.col} 列期望 {label}"
  ```
  1. 仅支持**单行**（禁止裸换行与 `//` 注释），词法器维护花括号栈以正确处理嵌套 `rec { ... }`、嵌套 `"..."` / `f"..."`；
  2. 字面大括号严格用 `{{` / `}}` 转义，孤立 `}` 或空 `{}` 报 `[INVALID_FSTRING]`；**明确禁止** `:spec` 格式说明符（避免与具名参数 `a: 1` 冲突）；
  3. 仅在 `f"..."` 内对 `{expr}` 自动通过 `= auto` 查找 `core.Display[T]`（并记录至 `AutoArgs`/`UnitAutoRefs` 以同步传播纯度与 `dado callers`）；普通 `+` 依然严格禁止 `"a" + 1`；
  4. **禁止在 `data` 顶层静态表达式中使用 `f"..."`**（因其会调用 `core.Display` 逻辑；允许在 `data` 内延后校验的纯 `fn(...) { ... }` 体内使用）。

### 3.2 坚持唯一 `match`（不加 `if let`）
- 保持全语言只有 `match` 一种拆包写法；多值联合匹配直接使用已有圆括号写法 `match (rec { op:, l:, r: }) { ... }` 即可。

### 3.3 带默认参数的 `pack`/`bridge` 自动适配少参 `fn` 名片
- **适用范围（严格单向适配，不污染 `TypesEqual`）**：
  - 当具有预期 `FnType` 的位置直接接收某个 `pack`/`bridge` 引用，且省略的是该目标**末尾一段连续且均带 `HasDefault` 或 `IsAuto` 的形参**时，允许自动适配为少参 `fn` 名片；
  - 保留的前 `k` 个形参须严格匹配 `Mut` 与类型（`k == 1` 忽略形参名，`k >= 2` 须形参名完全一致）；
  - 预期类型为**具体类型**时（如 `list.sort[int]` → `fn(list[int]) -> list[int]`），在适配点解析尾部 `= auto` 转接头；**第 3 阶多态 `fn[T]` 仍严禁省略 `= auto` 参数**（维持次顶层规范 §3.2 健全性）；
  - 运行时生成显式 `AdaptedFnVal` 包装器：重映射 1 参别名、捕获已解析的 `= auto` 转接头，并**在每次调用时重新求值被省略的默认表达式**（避免冻结 `sys.clock_now()` 等副作用）；纯度与 `callers` 同步计入被省略默认表达式与 `= auto` 的依赖。

---

## 4. 多项目依赖管理、规范类型身份与 `dado.lock.dado`

### 4.1 底层基石：全链路升级为规范 `UnitID = (PackageID, FullName)`
- 编译器与运行时中，所有单元、`RecordType`、`EnumType`、`RecordVal`、`EnumVal`、`HandleVal`、`TypeDefaults`、`Purity`、`Callers`、`dataCache` 与 `bridges` 均改以 **`(PackageID, FullName)`** 为唯一主键，彻底杜绝两个不同外部依赖均定义 `util.Id` 时发生类型混淆或误判 `TypesEqual`。

### 4.2 依赖声明、按需冲突与 `dado.lock.dado` 自动映射锁
- **依赖来源（`dado.dado` 的 `deps`）**：支持 `"md": "path:../dado-md"` 与 `"http": "git:https://.../@v0.2.0"`；菱形依赖合并为同一 `PackageID`（版本不一致报 `[DEP_VERSION_CONFLICT]`），禁止包级循环依赖（`[DEP_CYCLE]`）。
- **包内作用域解析顺序（按需冲突，绝不卡开工）**：
  在任意包 `P` 内部解析 `area.name` 时严格按序查找：
  1. `P` 自身定义的单元（含 `stdlib` 撞名保护：覆盖 `stdlib` 仍立刻报规矩 C 错）；
  2. `P` 的 `dado.dado` 中显式声明的 **`aliases`**（如 `"eth.pad": "lib_b::util.pad"`）；
  3. `P` 直接声明的 `deps` 与 `stdlib`（外部库绝不可见 `main` 或它未声明的兄弟依赖，各库内部同名包互不打架）。
  - 仅当 `P` **实际引用**某外部名且在直接依赖中存在 ≥ 2 个候选（且未在 `aliases` 或 `dado.lock.dado` 中定死）时，编译器精准报错并提示候选库名。
- **`dado.lock.dado` 自动锁定映射（防未来加库破坏老代码，零源码复制）**：
  - 项目无外部 `deps` 时**绝不生成** `dado.lock.dado`；
  - 有外部 `deps` 时，自动记录精确 Git commit SHA 与按字母排序的符号绑定表（如 `"util.pad": "lib_a::util.pad"`），确保未来新增带同名包的依赖绝不破坏既有代码；提供 `dado check --frozen` 供 CI 禁止改写锁文件；
  - `aliases` 绝不改变 `sealed type` 的归属 `(PackageID, Area)`；`defaults` 在类型定义所在的 `PackageID` 中解析；外部依赖领域错误经 `?` 装入 `core.Fail` 时带 `<dep>::` 前缀防跨库撞码；`dado find` 对外部/别名/冲突包清晰标注 `[dep:<name>]` / `[alias: ...]` / `[冲突]` 并隐藏依赖内部 `test`。

---

## 5. 第 2 层可插拔纯 Dado 质检包协议（`linters`）

兑现宪法 §6.2，**0 新增关键字**，所有软约束均以纯 Dado 小包运行：
- **`dado.Manifest` 统一扩展字段**：
  - `aliases: map[str, str]`（外部包本地别名映射）
  - `linters: list[str]`（启用的质检包名列表）
  - `linter_config: map[str, map[str, str]]`（按质检包名传递纯字符串配置，如 `"lint.max_lines": map { "warn": "100", "error": "150" }`）
- **统一质检包契约**：
  - 标准内置透明类型：`dado.UnitInfo`（`name`, `kind`, `file`, `doc`, `lines`, `params`, `is_pure`, `source`）、`enum dado.LintSeverity { Warn, Error }`、`dado.LintIssue`（`severity`, `code`, `file`, `line`, `msg`）；
  - 质检包签名统一为：`in (unit: dado.UnitInfo, cfg: map[str, str]) out list[dado.LintIssue]`；
- **安全与执行边界**：
  1. **强制纯计算**：凡登记在 `linters` 中的包必须通过 `Purity.IsPure() == true` 校验（否则报 `[LINTER_IMPURE]`），确保 `dado check` 绝不产生外部副作用；
  2. **隔离防崩溃**：仅在第 1 层静态校验通过后执行，且只扫描主项目 `PkgMain` 单元（不扫 `stdlib`/`deps`），在独立硬中止与超时保护边界内运行（崩溃报 `[LINTER_CRASH]`）；`Warn` 不影响退出码 0，`Error` 使 `dado check` 返回非 0；
  3. **官方示例纯 Dado 质检包**：内置/提供 `lint.max_lines`（默认 100 行 `Warn`、150 行 `Error`，可通过 `linter_config` 自定义，且内部默认跳过 `kind == "test"` 或由配置控制）。

---

## 6. 性能与生产编译两步路线（不改顶层语义）

1. **近期（第 1 步，解释器提速 5～20 倍）—— 线程安全单调写时拷贝（COW）**：
   - 为 `ListVal` / `MapVal` / `RecordVal` 引入**单调原子标记 `shared atomic.Bool`**（`false → true` 单向，绝不回退，彻底杜绝并发竞态）：
     - 新建容器默认 `shared = false`；
     - 在一切产生别名或跨界发布前（`let` 拷贝、非 `mut` 传参、装入容器、`for` 遍历入口、`match` 目标、`Env.Snapshot`、`dataCache` 写入、`sync.Box` 快照/提交、`sync.Chan` 发送、`task.spawn` 闭包捕获）调用 `freeze(v)`（遇已 `true` 节点即止，避免重复递归）；
     - 执行原地修改（`list.push`/`pop`/`set`、`map.set`/`del`、`setRecordFieldPath`）时，仅当 `!shared` 才原地写（保障循环 `list.push` 均摊 O(1)），若 `shared == true` 则分配全新独立底层 slice/map（`shared = false`）并写回；
     - `sync.Box` 遇硬中止回滚（恢复冻结的进入前快照）降为 O(1) 且 100% 通过 `go test -race`。
2. **中远期（第 2 步，生产级性能与自举）—— 纯 Dado 编写 `dado build` 转译后端**：
   - 待 Go 微内核稳定与中层生态成熟后，直接用纯 Dado 30～100 行小包编写 **`dado build` 转译器**（首站转译为 **Go**，天然复用 Go 原生协程与现有 Go `bridge` 生态，未来可并行扩展 Rust / C / JS 后端），彻底摆脱解释器开销。
