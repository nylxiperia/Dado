# Dado v2 底层设计规范（Bottom-Layer Specification）

> **定位与继承关系**：本规范承接顶层宪法（`constitution.md`）、次顶层规范（`subtop-spec.md`）、中层规范（`middle-spec.md`）与次中层规范（`submiddle-spec.md`），基于双项目真实长驻 HTTP 服务实战（`dado_http` + `dado_notes`）暴露的真实痛点，锁定 **M11 → M13 底层运行时、外部库桥接体系与排错工具链** 的完整工程规范。落库目标路径为仓库 `docs/bottom-spec.md`。
>
> **核心不变量**：继续保持 **27 个核心关键字冻结（0 新增关键字）**、**0 外部 Go 依赖（纯 Go 1.25 标准库）**、**核心运行时与原生代码生成 0 显式 Go `reflect` / 0 `unsafe`**、**解释器与原生二进制 100% 语义等价**。

---

## 1. 桶 A：底层运行时、并发与 I/O（长驻 7×24 服务底盘）

### 1.1 长驻 `task.scope` 零内存泄漏（根治 `TaskGroup.jobs` 累积）
- **根因**：`TaskGroup` 原实现将每次 `task.spawn` 产生的 `*TaskJob[T]` 永久追加进 `group.jobs` 切片直至整个 `task.scope` 退出，导致长驻服务每请求派生子任务时内存随总请求数线性增长直至 OOM。
- **契约重构（解释器 `internal/runtime` 与原生 `internal/dadort/rt` 同步落实）**：
  1. 彻底移除全量 `jobs` 切片；活跃子任务计数继续由 `wg sync.WaitGroup` 负责。
  2. 新增受 `group.mu` 保护的有界未观测异常登记结构：
     - `unobserved map[uint64]unobservedFail`（仅存储 `CoreFail`、`aborted bool` 与可选 `trace *ErrTrace`，**绝不持有 `TaskJob[T]` 对象及其成功值 `T`**）；
     - 常数上限 `maxUnobserved = 256` 及 2 个 O(1) 固定溢出槽位 `stickyAbort *unobservedFail`（配 `stickyAbortJobID`、`stickyAbortObserved` 与活跃溢出计数 `overflowAbortCount`）、`stickyFailFast *unobservedFail`（配 `stickyFailFastJobID`、`stickyFailFastObserved` 与活跃溢出计数 `overflowFailFastCount`），同时在每个 `TaskJob` 上记录进入溢出区的标记 `overflowKind`（`0`=未溢出、`1`=abort 溢出、`2`=failFast 溢出）。
  3. **无竞态 happens-before 协议**（严禁在 `<-job.done` 之前抢先置 `observed = true`）：
     - 每个子任务分配全局/组内单调递增 `jobID uint64`；
     - 子任务正常返回 `ok(...)`，或 `fail_fast: false` 返回普通 `err(...)`（非硬中止）：**不登记，0 字节滞留**；
     - 子任务触发硬中止（`aborted`），或 `fail_fast: true` 且返回非退出期取消的 `err(...)`：在 **`close(job.done)` 之前**持 `group.mu` 锁登记并写回 `job.overflowKind`——若 `len(unobserved) < maxUnobserved` 则写入 `unobserved[jobID]`；否则不再向 map 增键，递增对应 `overflow*Count` 并仅在对应 `stickyAbort` / `stickyFailFast` 为空时钉住首条溢出异常及对应 `sticky*JobID`；
     - `task.await(job)` **仅在 `<-job.done` 成功返回后**（外层 `ctx.Done()` 提前返回绝不修改观测状态），若 `job.observed.CompareAndSwap(false, true)` 为真，持 `group.mu` 执行 `delete(group.unobserved, job.id)`；若 `job.overflowKind != 0` 且命中 `sticky*JobID` 则标记对应 `sticky*Observed = true`，同时扣减对应 `overflow*Count`，计数归 0 时立即清空对应 `sticky* = nil`（保证 `task.settle` 等批量全部观测 257+ 个异常任务时绝不误报未观测错）。
  4. `task.scope` 退出 `wg.Wait()` 后扫描 `unobserved` / `overflowAbortCount` / `overflowFailFastCount`：优先返回未观测硬中止，其次返回未观测 `fail_fast` 错误（并保留其 `trace`）；若退出时溢出计数仍 `> 0` 且代表槽位对应的 `sticky*JobID` 已被 `await` 观测，则返回明确的溢出汇总错误（如 `TASK_ABORTED` + `"存在 N 个未观测溢出硬中止子任务"`，`trace = nil`），绝不错误归责于已被观测的旧任务；正常流量与百万次未观测硬中止下内存均严格 **O(1)** 且绝不吞错。

### 1.2 零超时两级自然排空优雅停机
- **设计原则**：拒绝在应用代码中拍脑袋硬编码“善后超时秒数”；把“**礼貌打烊（停接新客、水渠自然流干）**”与“**紧急清场（强制取消卡死任务）**”拆为两级信号，且让不关心停机的普通脚本零额外代码开箱即用。
- **标准库原语（1 个极简不纯桥接）**：
  - `bridge sys.stop_chan "订阅进程级礼貌打烊通知（返回只读停机通道，第 1 次停机信号时关闭）" in () out sync.Chan[()]`
  - 纳入 `isImpureStdlibBridge`（禁止在纯函数与 `linters` 中调用）。
  - **只读订阅通道精确契约**：
    - 每次调用 `sys.stop_chan()` 返回一个独立的新订阅通道实例（若调用时进程已进入打烊阶段，直接返回已关闭的通道）；
    - **禁止写入（三者统一契约）**：对只读停机通道调用 `sync.chan_send`、`sync.chan_try_send` 或 `sync.on_send` 均属于确定性编程错误，**一律立即触发硬中止 `[CHAN_READONLY]`**（可被 `task.scope` 捕获为 `TASK_ABORTED`，绝不返回误导性的 `Closed`，`on_send` 在构造期即拦截）；
    - **退订语义唯一化**：对只读停机通道调用 `sync.chan_close(stop)` **仅关闭该订阅者自身的通道并从全局订阅表摘除释放内存**（防止动态短任务订阅泄漏），绝不影响全局停机状态及其他订阅者。
- **进程入口信号状态机（`dado run` 解释器、`dado run` 原生缓存子进程与 `dado build` 生成的 `main()` 统一实现；`dado test` 不接管以避免干扰测试控制流）**：
  - 监听跨平台停机信号：`os.Interrupt`（Ctrl-C）与 `syscall.SIGTERM`（注：Windows 操作系统不原生投递 POSIX `SIGTERM`，控制台 `os.Interrupt` / `CTRL_C_EVENT` 完整支持多级停机）。
  - **路径 1：进程从未调用 `sys.stop_chan()`，或所有订阅者均已提前 `chan_close` 退订（`!draining && len(subs) == 0`，普通 CLI / 批处理脚本或无活跃订阅者）**
    - 第 1 次信号 → 不进入“唤醒 0 个协程”的空打烊，直接取消根 `ctx`（唤醒所有阻塞中的 `task.await` / `sync.chan_*` / `host/go/` 调用，有序清理退出）；
    - 第 2 次信号 → 立即解除信号拦截并强制退出（退出码 `130`）。
  - **路径 2：收到第 1 次信号时存在活跃的 `sys.stop_chan()` 订阅者（长驻服务主动接管礼貌打烊）**
    - 第 1 次信号 → **不取消根 `ctx`**，按全局通道 ID 去重升序加锁后**一次性原子批量关闭**当前所有活跃的 `sys.stop_chan()` 订阅通道（消除多订阅者部分已关观察窗口；入口大门醒来停接新客、取消大门局部子 `task.scope` 并关闭工作通道 → 在途工作池与日志后厨自然排干退出，零超时数字）；
    - 第 2 次信号 → 升级为取消根 `ctx`（踢醒死锁或外部网络黑洞中的所有阻塞点）；
    - 第 3 次信号 → 立即解除信号拦截并强制退出（退出码 `130`）。
  - **`dado run` 托管原生子进程信号契约**：
    - `runNativeApp` 执行缓存原生二进制子进程期间，父进程安装局部可清理的 `signal.Notify(sigCh, os.Interrupt, syscall.SIGTERM)`（`defer signal.Stop(sigCh)` 防污染 Go 单测）；Unix 下将子进程放入独立进程组（`Setpgid: true`）并由父进程 1:1 转发 `SIGINT`/`SIGTERM`（杜绝进程组群发信号双次投递跳过第 1 级打烊）；Windows 下不原生投递 POSIX `SIGTERM`，由系统控制台自动向进程组广播 `CTRL_C_EVENT` / `os.Interrupt` 生效，父进程收到 `os.Interrupt` 时不自杀，持续等待子进程完成两级停机退出并透传其退出码（避免父进程提前死亡导致子进程成为孤儿）。
    - 解释器模式 `cmdRun` 同样使用局部 `signal.Notify` + `defer signal.Stop` 清理，严禁污染进程全局信号处理器。

### 1.3 并发补齐：`sync.Box` 读写锁 + `sync.Chan` 防反压与零关键字 `sync.select`
1. **`sync.Box` 升级读写共享锁（零 API 破坏）**：
   - `dado_rt.SyncBox[T]`（及解释器 `BoxVal`）底层由 `sync.Mutex` 升级为 `sync.RWMutex`。
   - `sync.box_get` 从纯 Dado `pack` 升级为内置 `bridge` 快路径（同步登记至 `irbuild/mangle.go` 与 `runtime/concurrency.go`）：获取 `RLock()` → 返回已冻结值 → `RUnlock()`，高并发读完全不互相阻塞；`sync.box_update` 维持 `Lock()` 与 O(1) 硬中止回滚契约。
2. **`sync.Chan` 非阻塞试探与可选超时（0 新关键字）**：
   - 新增两个内置运行时镜像枚举（与 `fs.OpenMode` 对称，完整支持 `dado_rt` 叶子包、`ir.TypeRef`、构造、模式匹配与 `emit_codec_builtins.dado`）：
     - `type sync.SendStatus { enum { Sent, Full, Closed } }` → `dado_rt.SendStatus`
     - `type sync.RecvStatus[T] { enum { Val(T), Empty, Closed } }` → `dado_rt.RecvStatus[T]`（首个泛型内置运行时枚举）
   - 新增两个非阻塞桥接：
     - `bridge sync.chan_try_send[T] in (ch: sync.Chan[T], val: T) out sync.SendStatus`
     - `bridge sync.chan_try_recv[T] in (ch: sync.Chan[T]) out sync.RecvStatus[T]`
   - 为既有阻塞接口追加向后兼容默认参数 `timeout_ms: int? = none`：
     - `bridge sync.chan_send[T] in (ch: sync.Chan[T], val: T, timeout_ms: int? = none) out ()!`
     - `bridge sync.chan_recv[T] in (ch: sync.Chan[T], timeout_ms: int? = none) out T?!`
   - **统一优先级与超时语义铁律**（适用于 `chan_send` / `chan_recv` / `select`）：
     1. 若 `timeout_ms` 为 `some(ms)` 且 `ms < 0`：立即返回 `err(core.Fail{ code: "CHAN_INVALID_TIMEOUT", ... })`；
     2. 判定优先级锁定为：**已就绪（含已关闭） > 外层 `ctx` 已取消（`TASK_CANCELLED`/`TASK_TIMEOUT`） > `timeout_ms == some(0)` 立即超时（`chan_send`/`chan_recv` 返回 `err(CHAN_TIMEOUT)`，`select` 返回 `ok(none)`） > 挂起等待**；
     3. 挂起等待时若 `ctx.Done()` 与 `timer.C` 同时就绪，再次优先检查 `ctx.Err()`。
3. **零关键字多路等待 `sync.select`（支持任意不同类型与动态数量通道，0 `reflect`、0 `unsafe`）**：
   - 新增 1 个泛型不透明句柄 + 3 个标准库桥接（参数回调名统一为 `f:`，严守 `middle-spec.md` §1.1 全库铁律）：
     - `sealed type sync.Case[R] "sync.select 的单个待命收发分支" {}`（登记进全链路全部 5 处句柄名单：`checker`、`irbuild/types.go`、`irbuild/bridge.go`，禁 `Codec` 与跨自定义桥接）
     - `bridge sync.on_recv[T, R] in (ch: sync.Chan[T], f: fn(T?) -> R) out sync.Case[R]`（收到值传 `some(v)`，通道关闭且排空传 `none`）
     - `bridge sync.on_send[T, R] in (ch: sync.Chan[T], val: T, f: fn(bool) -> R) out sync.Case[R]`（发送成功传 `true`，通道已关闭传 `false`；只读通道立即硬中止 `[CHAN_READONLY]`；构造时立即冻结 `val`）
     - `bridge sync.select[R] in (cases: list[sync.Case[R]], timeout_ms: int? = none) out R?!`
   - **5 条零死锁并发协议铁律（解释器与 `dado_rt` 严格共用同一协议）**：
     1. **无 `unsafe` 去重升序加锁**：每个 `SyncChan` 分配全局单调递增 `id uint64`；`select` 对涉及的全部通道按 `id` **去重并升序排列**后再加锁，彻底消灭同通道多次出现在 `cases` 中的自锁死锁与跨协程 AB-BA 死锁；
     2. **全链路统一 `waiter` + 循环 CAS 跳僵尸**：`chan_send`、`chan_recv`、`chan_close` 与 `select` 共用同一套等待者节点（共享 `selectWaiter { ready chan struct{}; claimed atomic.Bool }`）；无论 `cap == 0` 直接握手、`cap > 0` 出队补位还是 `chan_close` 广播唤醒，**一律循环执行 `w.claimed.CompareAndSwap(false, true)` 跳过已被其他分支抢走的僵尸节点**，绝不丢消息、绝不重复关闭 `ready`；
     3. **COW 零竞态**：`sync.on_send` 构造 `Case` 时立即 `FreezeVal(val)`，防止后续 `mut` 修改引发跨协程数据竞争；
     4. **`Case` 不可变可循环复用**：`sync.Case[R]` 为纯只读描述值，可安全在循环外构造并多次传入 `sync.select`；每次 `sync.select` 调用均现场分配独立临时 `selectWaiter`；
     5. **退出必清理 + 锁外执行回调**：`select` 无论命中、超时还是取消退出，均按去重升序 `id` 重新加锁摘除所有未命中分支队列中残留的等待节点（防长驻循环内存泄漏）；被选中分支的 `f` 回调**严格在释放全部通道锁之后执行**（防回调重入死锁），`f` 内部硬中止原样冒泡；多分支同时就绪时用随机起始偏移公平轮询防饥饿；`cases` 为空且 `timeout_ms: none` 返回 `err(CHAN_SELECT_EMPTY)`，`cases` 为空且 `timeout_ms: some(ms)`（`ms >= 0`）等价于可取消等待 `ms` 毫秒后返回 `ok(none)`。

### 1.4 字节流与文件 I/O 补齐
1. **`bytes.*` 补齐（严守《中层规范》§1.1 `raw:` / `items:` 命名铁律）**：
   - `bridge bytes.concat in (items: list[bytes.Bytes]) out bytes.Bytes`（预扫总长一次分配 `make([]byte, total)`，严格 O(N)）
   - `bridge bytes.slice in (raw: bytes.Bytes, start: int, end: int) out bytes.Bytes`（`0 <= start <= end <= len`，越界硬中止；原生实现**必须独立拷贝 `make([]byte, end-start)`**，防止小切片永久钉死大缓冲数组）
   - `pack bytes.try_slice in (raw: bytes.Bytes, start: int, end: int) out bytes.Bytes?`（越界返回 `none`）
2. **`fs.rename`（错误码对齐既有 `FS_*` 规范）**：
   - `bridge fs.rename in (from: str, to: str) out ()!`（纳入 `isImpureStdlibBridge`；解释器对 `from`/`to` 均经 `rt.resolveFSPath`）。
   - 直接调用 Go 标准库 `os.Rename`（在 Linux/macOS 与 Windows Go 1.25 `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` 下，目标为未占用的已存在普通文件时均原子覆盖；**严禁**做先 `os.Remove(to)` 再 `os.Rename` 的非原子回退）；当目标被占用、跨卷或为目录等系统错误发生时，统一返回 `err(core.Fail{ code: "FS_RENAME", ... })`。
3. **`fs.with_open` 改为高速默认 `sync: bool = false`（与 Go/Rust/Python/C 对齐）**：
   - 签名：`bridge fs.with_open[T] in (path: str, mode: fs.OpenMode, f: fn(fs.File) -> T!, sync: bool = false) out T!`（向后兼容已有 3 参调用；M11 同步修订 `docs/submiddle-spec.md` §1.2/§2.1 与 `with_open.dado` 注释）。
   - 默认 `sync: false`（关文件时不自动 `os.File.Sync()`）；写防断电账本/WAL 时显式传 `sync: true` 或在关键点调 `fs.flush(file)`。
   - 句柄内部维护 `dirty bool` 标记：**`mode == fs.OpenMode.Write`（发生新建或截断）时初值为 `true`，其余模式初值为 `false`**；`fs.write` 置 `true`，`fs.flush` 成功后置 `false`。当 `sync: true` 退出围栏且 `dirty == false` 时自动跳过重复 `fsync`；回调硬中止时仍可靠关闭句柄并原样重抛硬中止。

---

## 2. 桶 B：外部库生态与强类型 `host/go/` 桥接底层

### 2.1 构建时自动注入强类型 Go 结构体（M10b → M12 刻意 ABI 升级）
> **版本演进说明**：本节将自定义 `type` 跨 `host/go/` 边界的 ABI 从 M10b 的通用树 `dado_rt.Node` 正式升级为**构建时自动注入强类型 Go 结构体**（显式声明 `core.Node` 时仍映射 `dado_rt.Node`）。M12 同步更新 `docs/submiddle-spec.md` §3.3 并原子迁移既有 `m10b_e2e_test.go` / `m10b_audit_test.go`。

- **注入位置与全包非 DCE 生成铁律（防 `undefined` 编译失败）**：
  - 沿用 `dado_pkg_gen.go` 注入模式，编译器在构建临时目录 `<genDir>/bridges/<slug>/` 自动生成 **`dado_bridge_gen.go`**，使用与该包 `host/go/` 非 `_test.go` 源码完全一致的 `package <name>`（检查该目录下全部非 `_test.go` 文件须属同一非 `main` 包名，否则报错）。
  - **源码目录零污染**：用户的 `host/go/` 目录不落地任何自动生成文件；同时禁止用户手写保留名 `dado_pkg_gen.go` 与 `dado_bridge_gen.go`。
  - **全包全量生成铁律**：只要包 `P` 进入 `BridgeImports`（被当前构建导入了 `host/go/`），其 `dado_bridge_gen.go` **必须基于包 `P` 在 `dado.dado` 中绑定的全部 Go `bridge`** 生成全量结构体定义与编译期函数签名断言，**绝不受目标 `app` 侧 DCE 裁剪影响**（`main/bridges.go` 的跳板函数仍可按可达集裁剪）。
- **跨边界类型映射表与安全边界**：

| Dado 桥接参数/返回类型 | 注入到 `host/go/` 包内的 Go 类型 | 契约与安全校验 |
| --- | --- | --- |
| `int` / `float` / `bool` / `str` / `bytes.Bytes` / `()` | `int64` / `float64` / `bool` / `string` / `[]byte` / `dado_rt.Unit` | 返回 `string` 强制合法 UTF-8 校验 |
| `core.Fail` / `core.Node` / `sys.ExecResult` / `fs.OpenMode` | `dado_rt.CoreFail` / `dado_rt.Node` / `dado_rt.ExecResult` / `dado_rt.OpenMode` | 显式声明 `core.Node` 时仍走通用树与完整环/深度校验 |
| 自定义空句柄 `sealed type`（`IsHandle == true`） | `*dado_rt.Handle` | **允许自由嵌套在 Record/Enum/List/Map/Opt/Res 中**；输出方向强制校验非空 `ID + PackageID + TypeName` |
| 非句柄 `sealed type`（`Sealed && !IsHandle`，如 `auth.ApiToken`） | **仅允许同包且同领域过桥**（映射为导出 Go `struct`） | **跨包或跨领域一律编译期拒绝 `[BRIDGE_SEALED_FORBIDDEN]`**，杜绝外部 `host/go/` 绕过 `sealed` 窃取私有字段 |
| `T?` / `T!E` / `list[T]` / `map[K,V]` | `dado_rt.Opt[G]` / `dado_rt.Res[G, GE]` / `dado_rt.List[G]` / `dado_rt.Map[GK, GV]` | 递归映射；输入前递归分离 COW 存储，输出后递归重建并冻结 |
| 具名 `Record`（含带句柄的 Record，如 `http.Incoming`） | 导出 Go `struct` | 脱离 `core.Codec`（不再报 `[CODEC_FORBIDDEN_HANDLE]`）；泛型具名 `Record`（如 `Page[T]`）生成 Go 原生泛型 `type Page[T any] struct`；类型别名 `type demo.MaybeInt "说明" int?` 透明展开至底层类型 |
| 匿名 `rec { ... }` | 自动生成规范命名的导出 Go `struct`（字段按字母序稳定排列） | 推荐外部库优先使用具名 `type` |
| 具名 `Enum`（无载荷 / 单载荷 / 记录载荷 / 递归 / 泛型） | 导出 Go `interface` + 值接收者变体 `struct` | 泛型具名 `Enum` 生成 Go 原生泛型接口与变体；**单载荷（tuple）变体唯一导出字段名锁定为 `Value`**（如 `type ErrNotFound struct { Value string }`） |

- **机械确定性导出命名规则（零未导出编译错误）**：
  1. **类型名消歧**：包内唯一短名直接使用 PascalCase（如 `http.Request` → `Request`）；若同一 `dado_bridge_gen.go` 内跨领域或跨依赖出现同名短类型，自动附带领域/依赖前缀（如 `HttpItem` / `StoreItem`）确保 100% 无冲突；
  2. **字段名导出**：按 `_` 分段首字母大写（如 `req_id` → `ReqId`，不做缩写词特例）；若结果首字符不满足 `unicode.IsUpper`（中文、前导 `_` 等），统一加 `F_` 前缀确保导出；若与 `DadoEqual`/`DadoHash`/`DadoDebugStr`/`DadoString`/`DadoFreeze` 同名则追加 `_` 后缀；
  3. **Map 键支持**：为所有**不含句柄**的生成 `Record`、`AnonRec`、`Enum` 统一生成 `DadoEqual` + `DadoHash`（使得 `map[http.RouteKey, int]` 与 `map[http.Role, int]` 跨桥接后查找完全一致）。
- **递归安全转换与编译期函数签名核对**：
  - 所有具名/递归 Record 与 Enum 的 Dado ↔ Go 双向转换均生成**命名转换辅助函数**（禁止内联展开防编译爆栈）；
  - 输出方向转换函数自带 `depth` 上限（512，对齐 `maxNodeDepth`），且枚举 `switch` **仅接受值类型变体**（指针变体或 `nil` 接口一律落入 `default` 触发 `[BRIDGE_CONTRACT_VIOLATION]`），彻底阻断 Go 宿主构造指针环引发不可恢复栈溢出；
  - 输入转换与实参求值全部留在 `recover()` 之外；输出递归校验嵌套 UTF-8 与句柄身份；
  - `dado_bridge_gen.go` 为该包全部绑定 Go 函数生成编译期签名断言：
    ```go
    var _ func(context.Context, *dado_rt.Handle, int64) dado_rt.Res[dado_rt.Opt[Incoming], dado_rt.CoreFail] = NextReq
    ```
- **按需查看签名（默认 0 噪声）**：
  - 默认 `dado find` **绝不输出任何 Go 信息**；
  - 新增按需开关 **`dado find --host go [query]`**：仅在显式携带时，为命中的自定义 `bridge` 额外输出其绑定的 Go 函数名、期望函数签名及涉及的自动注入 Go 结构体定义。

### 2.2 外部库通用防泄漏围栏原语 `core.with_cleanup`
- **签名**：
  ```dado
  bridge core.with_cleanup[T] "执行 work 并在退出时无条件执行 cleanup（正常、报错与硬中止均生效且保留原硬中止）"
    in  (work: fn() -> T, cleanup: fn() -> ())
    out T
  ```
- **精确语义（解释器与原生 `dado_rt.WithCleanup` 100% 一致）**：
  1. 执行 `work()`；无论正常返回、返回 `err(...)` 还是触发硬中止（`Abort`），退出前均**严格执行一次 `cleanup()`**；
  2. `work()` 正常返回且 `cleanup()` 正常返回 → 原样返回 `work()` 的结果；
  3. `work()` 触发硬中止且 `cleanup()` 正常返回 → 清理完毕后**原样继续抛出 `work()` 的硬中止**；
  4. `work()` 正常返回但 `cleanup()` 触发硬中止 → 抛出 `cleanup()` 的硬中止；
  5. `work()` 与 `cleanup()` **双重硬中止** → 保留 `work()` 原始硬中止信息并按统一格式追加 `cleanup` 失败摘要（绝不掩盖主事故）；
  6. **解释器防误吞铁律**：`primCoreWithCleanup` 内部必须用 `recover()` 将 `work`/`cleanup` 的任何硬中止转换为标准 Go `error` 返回，**严禁让 `panic` 漏入 `callBridge` 的 `defer recover()`**（防止 `T` 为 `CoreFail` 结果时被误吞为 `BRIDGE_PANIC`）；
  7. **纯度规则**：不在 `isImpureStdlibBridge` 中，纯度由 `work` 与 `cleanup` 闭包组合自动穿透决定。

### 2.3 单一 `src/internal/` 领域跨库可见性隔离（0 新关键字）
- **唯一规则**：领域名精确等于 **`internal`**（源码目录 `src/internal/`，**不支持 `internal_*` 前缀**，避免误伤 `internal_audit` 等业务领域）的单元仅对其所属包（同一 `PackageID`）内部可见。
- **静态校验、加载器与工具链全链路闭环**：
  1. **加载器过滤**：`loader.ResolveInPkg` 与 `loader.MainDepConflicts` 在跨包解析与冲突收集时跳过外部依赖的 `u.Area == "internal"`（多个依赖各自拥有 `src/internal/` 互不冲突、绝不误报 `[冲突]` 或 `ResolveAmbiguous`）；
  2. **跨包访问拦截**：外部包任何引用依赖库 `internal.*`（直接调用、类型引用、构造、匹配、`<dep>::internal.*`、`aliases` 映射）均报 **`[INTERNAL_UNIT_FORBIDDEN]`**；
  3. **公开签名防泄漏（含类型别名与 `defaults`）**：公开单元（`u.Area != "internal"`）的外部签名——包括 `pack`/`bridge`/`app` 形参与返回类型、公开 `type` 字段/变体载荷、**公开类型别名 `type pub.Alias "说明" internal.Secret`**、`data` 声明类型、以及公开 `type` 的 `defaults` **契约类型及其 `= auto` 子依赖**——若直接或递归引用本包 `internal.*` 类型，均报 **`[INTERNAL_TYPE_LEAK]`**；
     - 允许公开 `type` 的 `defaults` 将**公开契约的实现单元**放在本包 `internal.*`（如 `defaults { core.Display: internal.req_disp }`，前提是契约本身及 `= auto` 子依赖均不含 `internal` 类型），并允许公开 `pack` 的形参默认值表达式引用本包 `internal.*`（求值在被调包上下文完成且不泄漏类型）；
  4. **工具链彻底隐藏**：`dado find` 对外部依赖隐藏 `internal.*`；`dado callers` 显式拒绝查询外部依赖的 `<dep>::internal.*` 目标（本包内可正常查本包 `internal.*`）。

### 2.4 跨 `host/go/` 回调边界固化
- 继续明确**禁止 `fn(...) -> ...` 回调、泛型 `bridge[T]`、`mut` 参数及内置并发/IO 句柄（`task.Group`/`task.Job`/`sync.Box`/`sync.Chan`/`sync.Case`/`fs.File`）跨自定义 `host/go/` 边界**，保障 `task.scope` 并发隔离与内存值语义安全。

---

## 3. 桶 C：排错定位、编解码与工具链精修

### 3.1 `Res` 隐藏夹层让 `?` 天生自带全类型跨协程错误传递链
- **底层数据结构（解释器 `ResVal` 与原生 `dado_rt.Res[T, E]` 对称）**：
  - 在 `Res` 值上新增隐藏不可变指针字段 `trace *ErrTrace`：
    ```go
    type ErrFrame struct {
        File     string // 相对源路径，如 "src/api/handle_get.dado"
        Line     int    // 1-based 行号
        Unit     string // 所在单元全名，如 "api.handle_get"
        PkgLabel string // 主项目为空，外部依赖为依赖名（如 "dado_http"）
        Call     string // 由共享 ast.TryCallLabel(e.X) 生成的静态短标签（不含运行时变量值）
    }
    type ErrTrace struct {
        Frames  []ErrFrame // 按“源头 → 外层”顺序记录，上限 64 帧
        Dropped int        // 超出上限时省略的中间帧数
    }
    ```
  - **双端 100% 等价细节**：
    - `ok(v)` 路径下 `trace == nil`（零分配、零开销）；
    - `==`、`DadoHash`、`core.Codec`（JSON/DDON）与 `match err(e)` 全部忽略 `trace`；
    - 不可变追加：每次 `?` 命中 `err` 时生成带新帧的新 `ErrTrace`；帧数超过 64 时**锁定截断规则为保留前 32 帧（源头侧）+ 后 32 帧（外层侧）并累加 `Dropped`**；
    - `Call` 字段由解释器与 `irbuild` 共享的单一辅助函数 `ast.TryCallLabel(expr)` 生成，保证双端文本一字不差；
    - 跨协程透传：`task.await`、`sync.Chan` 与 `TaskGroup` 的 `firstErr`/`unobserved` 均完整保留 `*ErrTrace`；用户手动 `match r { err(e) => err(wrap(e)) }` 构造的新 `Res` 开启新 `trace`（因果链由 `core.Fail.cause` 承载）。
  - **输出流严格分流（零破坏既有 CLI 与机器 schema）**：
    - **`app` 顶层返回 `err(...)`**：`stdout` 保持原有 `val.String()` / `FormatVal(v)` **零变更**；仅当 `trace != nil && len(trace.Frames) > 0` 时，将格式化 `?` 传递链路输出至 **`stderr`**；
    - **`dado test` 顶层 `?` 失败**：将 `?` 传递链路附着在单测的 `Error` 诊断文本内（文本模式输出至 `stderr`；`--data`/`--json` 保持既有 4 字段 `testItem { name, doc, passed, error }` 结构不变）。

### 3.2 `core.Codec` 可选字段 `T?` 缺键自动解为 `none`（含 `C__core_fail` 与泛型双端等价）
- 统一修改解释器（`internal/runtime/codec.go`）与原生代码生成（`emit_codec_rec.dado`、`emit_codec_enum_dec.dado` 及 **`emit_codec_builtins.dado` 中的 `C__core_fail`**），同时覆盖 JSON 与 DDON（`data`）：
  1. **必填字段**（非 `OptType`）：输入对象缺少该键 → 照旧严格报 `CODEC_MISSING_FIELD`；
  2. **可选字段**（`T?`，含 `core.Fail.cause`）：输入对象中该键为 `Null` **或省略该键** → 统一解为 `none`（`T??` 缺键与 `Null` 均解为外层 `none`）；
  3. **泛型 `pack` 内 `T = int?` 双端等价（0 `reflect`）**：为 `dado_rt.Opt[T]` 增加 1 行标记方法 `func (Opt[T]) DadoIsOpt() {}`（接口 `DadoOptMarker`）。在泛型记录/变体解码代码中，对 `.TypeParam` 字段缺键时执行 `var _z TP_T; if _, isOpt := any(_z).(dado_rt.DadoOptMarker); !isOpt { return CODEC_MISSING_FIELD }`，保证 `Opt` 零值自然为 `none`，解释器与原生 100% 一致。

### 3.3 明确 Bug 修复与工具链精修清单（6 项）
1. **`dado check` 分层前移校验 `bridge`**：
   - **第一层（目标无关 FFI 契约，始终在 `dado check` 强制执行）**：禁泛型 `bridge[T]`、禁 `mut` 参数、禁 `fn` 回调、禁内置并发/IO 句柄（`task.*`/`sync.*`/`fs.File`）、禁跨包/跨领域非句柄 `sealed type`（`[BRIDGE_SEALED_FORBIDDEN]`）、禁 `dado.dado` 漏声明映射；
   - **第二层（Go 宿主目录与符号校验，仅 `target == "go"` 且非解释器内置模拟测试注册表 `go.test.*`/`go.io.*`/`go.time.*`/`go.fs.*`/`go.os.*` 时强制执行）**：合法 Go 导出标识符、`host/go/` 至少含 1 个非 `_test.go` 的 `.go` 文件、同目录包名唯一且非 `main`、禁手写保留名 `dado_pkg_gen.go`/`dado_bridge_gen.go`（若包目录存在 `host/go/` 则对全部映射均按真实 Go 桥接严格校验）。
2. **跨文档格式与语义同步**：
   - 统一 `sealed type` 脱敏格式为无尖括号 `"auth.ApiToken (sealed)"`，同步修正 `docs/middle-spec.md` 与 `docs/submiddle-spec.md`；
   - 同步更新 `docs/submiddle-spec.md` §1.2/§2.1（`fs.with_open` 默认 `sync: false`）与 §3.3（强类型 `host/go/` ABI）。
3. **关键字误作标识符防解析雪崩**：
   - 在 `internal/parser` 抽象统一辅助函数 `expectIdentNoKeyword`，覆盖 `let [mut] <KW>`、`for <KW> in`、单元形参、匿名 `fn(<KW>: ...)` 形参、`match` 模式绑定 `let <KW>` 及 `type` 字段名：命中 27 关键字时仅报 1 条清晰中文错（如 `关键字 "out" 不能用作变量名`）并消费该 token 返回占位符继续解析，消灭 35+ 条级联误报。
4. **`dado find` 紧凑展示 `defaults` + `--host go` 按需开关**：
   - 查 `type` 时若存在 `defaults { ... }`，在封面卡紧凑附带 `[defaults: core.Display, core.Ord]`（无登记不输出）；
   - 新增按需开关 `dado find --host go [query]`，仅显式携带时为命中 `bridge` 打印 Go 侧映射函数、期望签名与自动注入结构体（默认 0 Go 噪声）。
5. **`dado init` 清晰化与 `--lib` 模板**：
   - 支持 `dado init <name> --lib` 与 `dado init --lib <name>` 两种参数顺序；
   - `--lib` 由 `<name>` 自动归一化推导安全领域名（小写 snake_case、避开 27 关键字、全部 stdlib 领域名及 `internal`，无效回退 `pkg`），生成 `src/<area>/hello.dado` + `src/<area>/hello_test.dado`（无 `app` 入口），开箱即过 `check`/`test`/`fmt --check` 且避免多库撞名 `lib.*`；
   - 在 `dado --help` 与 `dado init --help` 中明文注明「在 `--dir`（默认当前目录）原地初始化，不自动创建 `<name>/` 子目录」。
6. **标准库 2 项补丁与《`host/go/` 桥接开发指南》**：
   - 补齐 `str.to_lower(text: str) -> str` 与 `str.to_upper(text: str) -> str`（Unicode 语义，双端一致）；
   - 将 `internal/stdlib/src/json/escape_str.dado` 循环 `+` 拼接改为 `list.push + str.join` 消灭 O(N²) 退化；
   - 在主仓库 `docs/host-go-guide.md` 补齐简明《`host/go/` 外部桥接开发指南》，统一 `bridges` 嵌套写法（主推 `"go": map { "http.listen": "Listen" }` 并注明兼容写法），清晰列出 `DadoPackageID`、`dado_gen/dado_rt`、强类型自动注入结构体与安全边界。

---

## 4. 分阶段实施路线图（M11 → M12 → M13）

| 里程碑 | 核心交付范围 | 关键验收门槛 |
| --- | --- | --- |
| **M11** | **桶 A 全量**：有界零泄漏 `TaskGroup` + 零超时两级自然排空（`sys.stop_chan()` + 进程信号状态机 + `dado run` 子进程信号托管）+ `sync.Box` 读写锁 + `sync.Chan`（`SendStatus`/`RecvStatus[T]`/`try_send`/`try_recv`/`timeout_ms`/0 `reflect` 0 `unsafe` 多路 `sync.select`）+ `bytes.concat`/`slice`/`try_slice` + `fs.rename` + `fs.with_open` 高速默认 `sync: false` & `dirty` 去重 | 循环 10,000 次 `task.spawn` 结束前 `unobserved` 为 0、百万次未观测硬中止内存 O(1)；两级信号含 `dado run` 子进程实测通过；`sync.select` 含同通道重复、无缓冲 `cap==0` 竞态、`Case` 复用、`val` 冻结全部通过 `go test -race` 且 0 `reflect` 0 `unsafe`；`fs.with_open` 默认不 `fsync`、`Write`+`sync: true` 与 `dirty` 去重验证通过；双端 100% 等价 |
| **M12** | **桶 B 全量 + C3-1**：构建时全包自动注入强类型 `dado_bridge_gen.go`（句柄与数据混装、递归命名辅助+512 深度保护、跨区非句柄 `sealed` 拦截、中文/下划线 `F_` 导出、单载荷 `Value`、泛型结构体与 Map 键、编译期函数签名断言、`dado find --host go`、原子迁移 M10b 测试）+ `core.with_cleanup`（含解释器防误吞）+ 单一 `src/internal/` 全链路闭环 + `dado check` 分层前移校验 | 外部库零 `Node` 拆箱即可传输 `Incoming{Req, Handle}` 且不受 DCE 缺结构体；Dado 改字段名 Go 编译即报错；跨区 `sealed` 被 `[BRIDGE_SEALED_FORBIDDEN]` 拦截；`core.with_cleanup` 正常/`err`/硬中止/双重硬中止双端 100% 一致；跨库访问 `internal.*` 与类型别名/`defaults` 泄漏均被精准拦截；非法 `bridge` 在 `dado check` 阶段即拦住 |
| **M13** | **桶 C 其余项 + 实战复测**：`Res` 隐藏夹层 `?` 全类型跨协程传递链（`app` 错值 `stdout`/trace `stderr` 分流、`test` 保留 4 字段 schema、前 32+后 32 截断）+ `core.Codec` 可选字段 `T?` 缺键解为 `none`（含 `C__core_fail` 与泛型 `DadoOptMarker`）+ 解析器 `expectIdentNoKeyword` 恢复 + `dado find` 紧凑 `defaults` + `dado init --lib` 安全推导领域名 + `str.to_lower`/`to_upper` + `json/escape_str` O(N) + 文档同步与 `docs/host-go-guide.md` | 解释器与原生均打印一字不差的跨协程 `?` 传递链且不破坏既有 `stdout`/JSON/`==`；JSON/DDON 对 `T?`/`core.Fail.cause`/泛型 `Wrap[int?]` 缺键全解为 `none`；`let mut out = ...` 仅报 1 条错；用 M11–M13 重构复测 `dado_http` + `dado_notes`，验证 180 行 Go 拆箱样板归零、`raw_*` 迁入 `src/internal/` 彻底隐身、压测与长驻零泄漏全绿 |
