# Dado v2 次底层设计规范（Sub-Bottom-Layer Specification）

> **定位与继承关系**：本规范承接顶层宪法（`constitution.md`）、次顶层规范（`subtop-spec.md`）、中层规范（`middle-spec.md`）、次中层规范（`submiddle-spec.md`）与底层规范（`bottom-spec.md`），定义 **M14 → M17 次底层性能优化、可观测性、数据直通车与增量测试、作用域桥接拦截与供应链安全防火墙** 规范。落库目标路径为仓库 `docs/subbottom-spec.md`。
>
> **核心不变量**：继续保持 **27 个核心关键字冻结（0 新增关键字）**、**7 命令极简 CLI（0 新增子命令）**、**0 外部 Go 依赖（纯 Go 1.25 标准库）**、**核心运行时与原生代码生成 0 显式 Go `reflect` / 0 `unsafe`**、**解释器与原生二进制 100% 语义等价**。

---

## 1. M14a：`--perf` 性能热力图与拷贝抓包（零平时开销）

### 1.1 CLI 与环境变量契约（不新增子命令）
- 全局参数严格解析于子命令之前（绝不抢占 `dado run <app> ...` 的应用参数）：
  - `dado --perf run <app> [app_args...]`
  - `dado --perf test [filter] [--data|--json]`
  - `dado --perf build [-o <out>] [--data|--json]`
  - 支持格式指定：`--perf`（等价 `--perf=text`，输出紧凑文本热力表）、`--perf=data`（DDON 机器格式）、`--perf=json`（JSON 机器格式）。
- 独立原生二进制支持环境变量 `DADO_PERF=1|text|data|json`（仅当二进制由 `dado --perf build` 编译带探针时生效；普通 `dado build` 编出的二进制**不含任何探针代码，零开销**）。
- **缓存键隔离**：原生编译缓存键必须纳入 `perfEnabled bool`，确保普通缓存与 `--perf` 探针缓存互不污染。

### 1.2 统计维度与颗粒度（聚焦项目与依赖包）
- **颗粒度**：以规范 `UnitID`（`area.name` / `pkg::area.name`）为单位，天然对应 Dado 的 30–100 行单包文件。
- **默认聚焦项目包与外部依赖包**：
  - 不对内置标准库高频微包（如 `list.at`、`str.len_chars`、`int.to_str`）单独插计时器，其执行耗时自然归算进直接调用它的业务包**自身净耗时（self_ns）**，既防止基础小函数刷屏，又避免纳秒级调用反复掐表造成计时失真；
  - 由标准库触发的 **COW 拷贝**、**`bridge` 外部调用耗时**与 **`sync.Box` 抢锁等待耗时**，均精准记入当前所处最近一层业务包账下。
- **每个上榜单元统计 6 项核心指标**：
  1. `calls`（调用次数）
  2. `total_ns`（总耗时，含子包调用；多协程下按各协程实际消耗时间累加）
  3. `self_ns`（自身净耗时 = 本次进入总耗时减去直接调用的已计量子包耗时，含未计量的标准库基础操作）
  4. `cow_clones` / `cow_elems`（触发 `list`/`map` 写时拷贝的次数与累计拷贝元素数）
  5. `bridge_ns`（跨 `bridge` 宿主调用累计耗时）
  6. `box_wait_ns`（`sync.box_get` / `sync.box_update` 申请读写锁的累计等待耗时）

### 1.3 输出位置、排序与长驻服务停机吐表
- **永远输出到 `stderr`**，严禁污染程序自身的 `stdout`（包括 `dado test --data` / `--json` 的标准输出）。
- **排序与上限**：默认按 `self_ns` 降序排列，最多显示 **Top 20**（文本模式带 4 格直观热度条 `████`～`░░░░` 及总耗时汇总；机器格式 `--perf=data`/`--perf=json` 输出完整结构化字段）。
- **长驻服务无缝衔接两级优雅停机**：由 `dado --perf build` 或 `dado --perf run` 启动的长驻服务，在收到停机信号完成自然排空并正常退出前，自动向 `stderr` 吐出整场压测期间累积的完整热力图。
- **并发安全与零平时开销**：
  - 解释器侧：未开启 `--perf` 时单布尔快路径跳过全部计时与记账；
  - 原生侧：普通编译不生成任何探针代码；开启 `--perf` 编译时由转译器在业务包入口与 `dado_rt` 关键路径注入无全局大锁争用的分片/原子统计器，并通过 `go test -race` 验证高并发零竞态。

---

## 2. M14b：Go 底座运行时 3 项硬提速（零魔法数字、零语法改动）

### 2.1 非递归包自动免除“栈深度计数”
- **静态分析（`internal/irbuild`）**：构建全程序调用图（覆盖 `pack`/`app`/`test` 直接调用与闭包体），按强连通分量（SCC）识别递归环：
  - **可免检条件**：单元本身不处于任何递归环、不含任何通过动态 `fn` 变量发起的未知间接调用、且其可达无环子图的静态最大调用深度严格小于安全预算（如 `< 256`，远低于 `maxCallDepth = 2048`）；
  - 满足条件的普通业务包（通常占项目 90% 以上）**完全跳过生成 `EnterCall`/`LeaveCall`**；
  - 处于递归环内或含动态 `fn` 间接调用的入口保留精准深度计数，保证无线递归与深层递归依然 100% 稳定触发可捕获硬中止 `[STACK_OVERFLOW]`，与解释器完全等价。

### 2.2 `bytes.slice` 零魔法数字纯零拷贝 + `bytes.clone`
- **废除魔法阈值**：拒绝设置类似 `64KB` 或 `1/4` 的经验拷贝阈值，保持与 Go `[]byte` 切片及 Dado 自身 `str.slice_chars` 100% 一致的零魔法数字模型。
- **`bytes.slice` / `bytes.try_slice`**：利用 `bytes.Bytes` 不可变语义，双端直接共享底层不可变字节切片（`raw[start:end]`），实现 `O(1)` 零拷贝、零额外内存分配；越界/负下标/倒置语义保持不变。
- **新增显式独立副本包**：
  - `pack bytes.clone "拷贝独立字节副本以释放原大块底层内存" in (raw: bytes.Bytes) out bytes.Bytes`（`[纯计算]`）；
  - 当业务需要从超大原始缓冲中长期保留极小切片时，由调用方显式调用 `bytes.clone` 切断对原缓冲的引用。

### 2.3 非递归 `Opt[T]` / `Res[T, E]` 去指针内联
- **目标**：消除高频循环中构造 `some(x)`、`ok(x)`、`err(e)` 产生的堆指针分配与 GC 压力。
- **类型表示升级（`internal/dadort/rt` + `internal/compiler_go`）**：
  - `Opt[T]` 改为值内联布局：`struct { val T; some bool }`（`some(x)` 零堆分配）；
  - `Res[T, E]` 改为值内联布局：`struct { val T; err E; ok bool; trace *ErrTrace }`（`ok(x)` 路径 `trace == nil` 且零堆分配）；
  - **递归类型破环**：由 `internal/irbuild` 对用户 `type` / `enum` 进行类型依赖环检测；仅对**真正位于类型递归环上的结构体/枚举载荷字段**（例如 `Node { next: Node? }` 中的 `next`、`Expr.Add { l: Expr, r: Expr }` 中的 `l`/`r`）在生成的 Go 类型定义中自动使用指针间接层打破 Go 的无限大小结构体限制，所有读写、匹配、相等比较、哈希与 `Codec` 代码自动透明解引用，对 Dado 源码 **100% 无感知**。
  - 确保 `DadoEqual`、`DadoHash`、`DadoFreeze`、`DadoOptMarker`、`ErrTrace` 与自定义 `host/go/` 桥接生成代码全面兼容。

### 2.4 `dado build` 默认瘦身、一键交叉编译与多核 `task.par_map`
- **默认剥离 Go 外部调试符号（零冗余参数）**：
  - `dado build` 生成最终原生可执行文件时，默认附带 `-ldflags="-s -w"` 瘦身约 30%（11 MB → ~7.5 MB）；不新增 `--debug`/`--strip` 等多余开关。
  - Go 运行时 `.gopclntab` 完整保留，任何 `host/go/` 崩溃堆栈仍保留精确 Go 文件名与行号，Dado 自身的 `?` 错误链路与 `--perf` 热力图零影响。
- **一键跨平台交叉编译**：
  - `dado build` 新增可选参数 `--os <linux|windows|darwin>` 与 `--arch <amd64|arm64>`（不传则默认当前本机平台），自动向底层 `go build` 注入对应 `GOOS`/`GOARCH`（纯 Dado 与纯 Go 桥接自动适配；若目标工程引入依赖本地 C 工具链的 `cgo` 外部库导致跨平台失败，原样清晰透传底层报错）。
- **多核保序批处理 `task.par_map`**：
  - 新增纯 Dado 标准库包：`pack task.par_map[T, U] "按原顺序并发映射列表元素（支持纯计算与 I/O，workers=0 自动按 CPU 核数）" in (items: list[T], f: fn(T) -> U, workers: int = 0) out list[U]`（辅以只读底层原语 `sys.cpu_count() -> int` 获取可用逻辑核数，恒 ≥ 1）；
  - 基于现有 `task.scope` + `sync.Chan` 固定工作池实现（0 新增内核并发原语）；严格保证返回列表与输入 `items` 下标 100% 一一对应；`workers < 0` 触发确定性硬中止；任意任务硬中止或外层取消时遵循 `task.scope` 自动收尾、零孤儿任务。
- **并发同键合并防雪崩 `sync.Flight`（纯 Dado 标准库）**：
  - 0 行改动 Go 运行时，基于现有 `sync.Box` + `sync.Chan` + `core.with_cleanup` 实现纯 Dado 标准库并发合并组件：`sealed type sync.Flight[K, V]`、`sync.flight_new[K, V]() -> sync.Flight[K, V]`、`sync.flight_do[K, V](flight: sync.Flight[K, V], key: K, work: fn() -> V!) -> V!`；
  - 同一时刻抵达的相同 `key` 并发请求仅由首位领跑者执行 1 次 `work()`，其余等待者排队共享同一份结果（值语义自动隔离）；若领跑者返回业务 `err` 或触发硬中止，`core.with_cleanup` 保证清理在途槽位并唤醒全部等待者（绝不死等），且等待者自身所属 `task.scope` 取消时可独立退出等待。

---

## 3. M15：数据进出直通车与按依赖图精准测试缓存

### 3.1 原生 JSON 零中间树直通编解码（DDON 保持通用 `core.Node`）
- **目标**：消灭高频 `json.encode` / `json.decode[T]` 在原生后端中构造并丢弃整棵 `core.Node` 中间树的开销（真实服务端预期 5×～15× 提速），语言语法与标准库调用方式 **0 改动**。
- **双轨透明加速协议**：
  - 解释器继续使用纯 Dado `json.*` + `core.Node` 作为权威语义基准；
  - 原生 Go 后端针对所有**未覆盖手写自定义 `core.Codec`** 的透明 `type`、`enum`、匿名 `rec`、`list`、`map`、`T?` 与基本类型，直接生成“**JSON 字节流 ↔ 目标 Go 结构体**”直通读写代码：
    - 编码直接写入单一 `strings.Builder`（零中间 `Node` 树、零临时 `Map`）；
    - 解码使用极轻流式 JSON 扫描器直接填充目标结构体字段（自动跳过未知多余键、`T?` 字段缺键自动填 `none`、必填字段缺键返回与解释器完全一致的 `CODEC_MISSING_FIELD`）；
  - 若结构体中某个嵌套字段（或显式传入参数）使用了用户手写自定义 `core.Codec`，仅对该局部字段无缝回退走 `core.Node` 编解码（并保留自定义 `from_node` 内的 `?` 错误传播链与硬中止透传语义）；
  - 双端 JSON 编码输出格式、解码结果与错误码必须 100% 语义等价。

### 3.2 `f"..."` 插值与连续字符串 `+` 缓冲折叠
- 原生 Go 后端对所有 `f"..."` 模板插值以及 3 段及以上连续字符串 `+` 表达式，自动翻译为单一 `strings.Builder` 顺序写入（仅分配 1 次最终字符串）；
- **求值顺序保真**：严格先按源码从左到右求值各子表达式（保留任何硬中止触发顺序），再依次写入缓冲区，与解释器 100% 等价。

### 3.3 `dado test` 按依赖图精准缓存与 `--no-cache`
- **颗粒度与指纹**：在 `dado test` 加载完静态调用图后，为每个 `test` 单元独立计算精确依赖指纹，覆盖：
  - 该 `test` 静态可达的全部 `.dado` 源码文件（含主项目与外部依赖）、所属包 `dado.dado`、`dado.lock.dado`；
  - 可达 `bridge` 对应的全部 `host/go/` 源码与 `go.mod`/`go.sum`；
  - 目标运行模式（解释器 / 原生）与编译器/运行库版本指纹。
- **缓存命中规则**：
  - 仅缓存上次结果为 **`PASS`** 的测试（失败测试永不缓存，下次必重跑）；
  - 当某 `test` 的可达依赖指纹未变化且缓存记录为 `PASS` 时，直接跳过执行并输出 `PASS <unit> (cached)`（`--data`/`--json` 保持原有字段兼容或附带 `cached: true` 标记）；
  - 缓存数据落盘于 `.dado/test_cache/`（项目局部目录，绝不污染源码目录）。
- **绕过缓存开关**：
  - `dado test --no-cache` 强制全量重跑所有匹配测试并刷新缓存（供 CI 或外部环境变化时使用）；
  - 开启 `dado --perf test` 时**自动绕过测试缓存**，确保实测采集完整热力数据。

---

## 4. M16：`bridge` 作用域拦截三件套（零新关键字、零业务侵入）

> **架构基础**：Dado 所有外部副作用物理收口于 `bridge` 唯一跳板，且 `ctx context.Context` 贯穿全部同步与 `task.scope` 并发调用链。将轻量不可变拦截器链挂载于 `ctx` 上，未挂载时仅需一次 `nil` 指针判定（`< 1 ns`），零新关键字、零 `effect` 传染标注。

### 4.1 作用域替身拦截（Mock / `--dry-run` / 外部库套壳）
- **统一平铺卡片 API（零新语法、零俄罗斯套娃，与 `sync.select` 同家族手感）**：
  - `sealed type core.BridgeMock`（不透明单条替身规则卡片）；
  - `core.mock[F](target: F, handler: F) -> core.BridgeMock`：编译期校验 `target` 必须是具体 `bridge` 符号引用，且 `target` 与 `handler` 共用泛型 `F`，静态锁死签名（含参数名、错误类型与泛型实参）100% 一致；
  - `core.with_bridges[R](mocks: list[core.BridgeMock], work: fn() -> R) -> R`：在 `work` 及其内部 `task.scope` 派生子协程范围内生效；退出作用域自动恢复，绝不污染外层或并行运行的其他任务组/测试；支持把 `list[core.BridgeMock]` 存成变量跨测试复用。
- **洋葱自动退层（天然支持套壳转发、零死循环、零额外 `next` 参数）**：
  - 执行某个 `handler` 本体期间，当前 `ctx` **自动暂时剥离当前这层替身、退回外一层作用域**（无外层则直通真实 `bridge`）；
  - 因此在 `handler` 内部直接调用原 `bridge`（例如打印审计日志后再调 `fs.read_text(path)`）天然走外层真实现，绝不发生无限自递归，且 `handler` 签名与原 `bridge` 100% 一致。
- **覆盖范围与可插拔质检守卫**：
  - 编译器内核放开给 `test`、`app` 及 `pack` 使用（允许 `test` 单测、允许 `app` 做 `--dry-run`/回测、允许中间层 `pack` 精准只给某单个外部库套壳）；
  - 配套提供标准可插拔质检包 **`lint.bridge_override`**（默认开启：`test` 与 `app` 放行 0 警告；普通 `pack` 中使用时发出 `Warn` 提醒）；
  - `lint.bridge_override` 支持在 `dado.dado` 中配置按精确单元名点名放行的白名单：
    ```dado
    "lint.bridge_override": rec {
      allow: list { "zip.load" },
    }
    ```
    确保不需要拔掉整个质检包即可消除合法特例的警告，同时在 `dado.dado` 中保留全项目唯一可审计清单。
- **嵌套与纯度**：支持多层作用域嵌套（内层优先覆盖外层；同一 `mocks` 列表中若对同一 `bridge` 重复登记，后者优先覆盖前者）；静态纯度分析保持保守并集，不向 `dado find` 添加额外噪音标签。

### 4.2 纯数据 `bridge` 黑匣子录制、离线回放与断点续跑
- **适用边界（编译期或入口校验）**：
  - 仅支持**入参与返回值均可经 `core.Codec` 序列化（无活句柄、无 `fn`）的纯数据 `bridge`**（如 `sys.clock_now`、`sys.env`、`fs.read_text`、`http.client_send`、外部 API 桥接等）；
  - 若作用域内尝试对含操作系统句柄的 `bridge`（如 `fs.with_open` 内部文件句柄、`http.listen` 服务端句柄）执行持久化录播，确定性返回明确错误码（`BRIDGE_REPLAY_UNSUPPORTED_HANDLE`），绝不静默丢数据。
- **三种运行模式（共用同一套可读 DDON 账本格式）**：
  1. **录制模式（Record）**：正常执行真实 `bridge`，将每次调用的规范 `UnitID`、入参 `core.Node`、结果（正常值或业务 `err`）顺序追加写入账本（写盘采用原子持久化防半写损坏）；
  2. **离线回放模式（Replay）**：完全不触发真实外部 `bridge`，严格按账本返回历史结果；一旦出现账本缺失或入参不匹配，立即返回精准诊断错误（`BRIDGE_REPLAY_MISMATCH`），绝不降级偷调真实外部接口；
  3. **断点续跑模式（Resume / Durable）**：启动时加载既有账本；已记录的调用直接命中账本瞬时返回（校验签名与入参一致，若代码改动导致历史入参分叉立即报 `BRIDGE_RESUME_DIVERGED` 防静默跑歪）；账本读尽后**无缝切换为真实执行并实时追加记录后续调用**，供长链路任务断电/失败后精准续跑。
- **多协程并发确定性匹配规则**：
  - 账本索引按 `(bridge UnitID, canonical_args_hash)` 分桶维护 FIFO 队列，并受拦截器独立互斥锁保护；即使 `task.scope` 内多个并发协程在不同运行轮次中交错抵达同一个 `bridge`，只要入参不同或各自有序，均可稳定精确匹配而不因调度抖动串台。

---

## 5. M17：零标注编译期供应链防火墙

### 5.1 `dado.dado` 依赖声明扩展（100% 向后兼容）
- 现有简写 `"dado_http": "path:../dado_http"` 保持完全兼容：**未声明 `allow` 字段时默认放行**，不破坏任何既有工程。
- 需要限制第三方依赖权限时，采用结构化依赖条目显式声明 `allow` 白名单：
  ```dado
  deps: map {
    "md_parser": rec {
      source: "git:https://example.com/md_parser.git@v1.0.0",
      allow: list {},                          // 绝对纯计算：禁止任何 bridge
    },
    "audit_log": rec {
      source: "path:../audit_log",
      allow: list { "sys.clock_now", "fs.*" }, // 仅允许时钟 + fs 领域，严禁 sys.exec 与网络
    },
  }
  ```

### 5.2 白名单规则与传递防绕过铁律
- **支持粒度**：
  - `allow: list {}`：绝对纯计算（禁止触碰任何内置或自定义 `bridge`）；
  - 精确桥接名：如 `"sys.clock_now"`、`"fs.read_text"`、`"http.client_send"`（跨库外部桥接支持 `"dep::area.name"` 或局部唯一 `"area.name"` 解析并标准化为规范 `UnitID`）；
  - 领域简写：如 `"fs.*"`、`"sys.*"`、`"http.*"`，匹配该领域下全部 `bridge`；
  - **严禁全局通配 `"*"`**：若配置出现 `"*"` 直接报错拒绝（`[MANIFEST_WILDCARD_FORBIDDEN]`），不限制权限请直接省略 `allow` 字段，杜绝偷懒把防火墙变成摆设。
- **传递性防绕过（编译期强制，0 运行时开销）**：
  - 复用 `checker` 现有的全项目传递纯度分析：检查目标外部依赖中**所有被主项目可达的单元**（以及该依赖**自己间接拉入的二级/多级传递子依赖**）所触及的全部 `bridge` 集合；
  - 只要发现任何一条调用链触碰了超出 `allow` 白名单的 `bridge`，编译期直接报红（`[DEP_BRIDGE_FORBIDDEN]`），并打印精确的最小违规调用链（例如 `md_parser::md.parse -> helper_dep::util.probe -> sys.exec`）；
  - 同时校验：若被限制为纯计算（`allow: list {}`）的依赖试图在 `dado.dado` 中注册或触发 `host/go/` 桥接，同样直接拦截。
- **零标注体验**：依赖库作者和主项目业务代码均**无需手写任何函数级效应标注**，由编译器自动穿透验证。

---

## 6. 推荐落地里程碑划分（M14 → M17）

| 里程碑 | 范围 | 独立验收门槛 |
| --- | --- | --- |
| **M14** | `--perf` 双端性能热力图 + Go 底座 3 项硬提速 + `dado build` 默认 `-s -w` 瘦身与 `--os`/`--arch` 交叉编译 + `task.par_map` + `sync.Flight` | 双端 `go test -race` 全绿；实测热力图准确定位热点包/COW 拷贝/`bridge`/锁等待且不污染 `stdout`；普通编译 0 探针代码；验证 `bytes.slice` 与高频 `Opt/Res` 分配显著下降，递归类型与 `[STACK_OVERFLOW]` 双端等价；验证 `--os linux --arch amd64` 跨平台产物、`task.par_map` 多核保序与 `sync.Flight` 100 并发合并防击穿及领跑者崩溃唤醒 |
| **M15** | 原生 JSON 零中间树直通编解码 + `f"..."`/连续 `+` 缓冲折叠 + `dado test` 按依赖图精准缓存与 `--no-cache` | 双端 `go test -race` 全绿；JSON 直通覆盖透明记录/枚举/列表/字典/`T?` 缺键/嵌套自定义 `Codec` 回退，双端错误码与结果 100% 等价且基准分配/耗时大幅下降；验证 `f"..."` 严格从左到右求值；验证改单个业务包仅重跑受波及测试、`--no-cache` 与 `--perf` 强制绕过缓存 |
| **M16** | `bridge` 作用域拦截三件套（`core.mock`/`core.with_bridges` 洋葱退层 + `lint.bridge_override` 白名单 + 纯数据录制/离线回放/断点续跑） | 双端 `go test -race` 全绿；验证并行 `task.scope` 替身严格隔离不串台与洋葱退层转发零死循环；验证离线回放 0 真实外部调用复现结果；验证断点续跑中断后无缝续接且入参分叉精准报错；验证活句柄拒绝录播；验证 `lint.bridge_override` 默认对 `pack` 告警且单包 `allow` 精准生效 |
| **M17** | 零标注编译期供应链防火墙（`dado.dado` `deps` `allow` 权限白名单与传递拦截） | 双端 `go test -race` 全绿；验证 `allow: list {}` 拦截深层嵌套与二级传递依赖的 `fs`/`sys`/`host/go` 调用并打印调用链；验证 `"fs.*"` 领域简写精确放行与拦截越界；验证 `"*"` 被拒；验证无 `allow` 简写 100% 向后兼容 |
