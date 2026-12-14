# Dado `host/go/` 外部桥接开发指南

本指南面向在 Dado 项目或外部复用库中编写 Go 宿主桥接（`bridge`）的开发者与 Agent，覆盖清单声明、目录约束、强类型自动注入结构体、句柄与围栏安全模式及工具链排错。

---

## 1. 目录结构与保留文件名

带 Go 外部桥接的包（主项目或外部依赖库均可）目录约定如下：

```text
my_http/
├── dado.dado              # 显式声明 bridges 映射
├── src/
│   ├── http/              # 公开 API（type / pack / bridge）
│   └── internal/          # 仅本包内部可见的底层原语（对外部调用方彻底隐身）
└── host/
    └── go/                # Go 宿主源码（零编译器生成文件污染）
        ├── server.go      # 非 main 包名（如 package httphost）
        └── go.mod         # 可选：若需要第三方 Go 依赖，构建期自动 MVS 合并
```

**硬约束（均在 `dado check` 阶段即刻校验）**：
- `host/go/` 顶层必须至少包含 1 个非 `_test.go` 的 `.go` 源文件，且全部非 `_test.go` 文件属于**同一个非 `main` Go 包名**。
- 严禁手写保留文件名 **`dado_pkg_gen.go`** 与 **`dado_bridge_gen.go`**（二者仅在构建目录 `<genDir>/bridges/<slug>/` 自动注入，绝不污染 `host/go/` 源码目录）。

---

## 2. `dado.dado` 清单显式接线

`dado.dado` 的 `bridges` 支持两种等价的显式映射格式：
1. **按宿主目标分表（推荐）**：`"go": map { "http.reply": "Reply" }`
2. **按桥接名逐条声明**：`"http.reply": map { "host": "go", "func": "Reply" }`

```dado
data dado.manifest "HTTP 外部桥接库"
dado.Manifest {
  name: "dado_http",
  version: "0.1.0",
  deps: map[str, str] {},
  aliases: map[str, str] {},
  bridges: map {
    "go": map {
      "internal.listen": "Listen",
      "internal.close": "Close",
      "internal.next_req": "NextReq",
      "http.reply": "Reply",
    },
  },
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
```

> 宿主函数名必须是导出的 Go 标识符（首字母大写，仅含字母/数字/下划线），且禁止绑定保留符号 `DadoPackageID`。

---

## 3. 构建期自动注入的强类型 Go ABI

执行 `dado build`（或含 `host/go/` 的 `dado run` / `dado test`）时，编译器会自动向该包的构建目录注入：
1. **`dado_pkg_gen.go`**：声明 `const DadoPackageID = "..."`，供宿主构造自定义句柄时直接引用，无需硬编码包 ID。
2. **`dado_bridge_gen.go`**：基于本包 `dado.dado` 绑定的**全部** Go `bridge`（全包非 DCE 裁剪）自动生成强类型 Go 结构体、枚举接口及**编译期函数签名断言** `var _ func(context.Context, ...) ... = Func`。

### 3.1 跨边界类型映射表

| Dado 类型 | Go 宿主侧类型（`dado_bridge_gen.go`） |
| --- | --- |
| `int` / `float` / `bool` / `str` / `()` | `int64` / `float64` / `bool` / `string` / `dado_rt.Unit` |
| `bytes.Bytes` | `[]byte`（双向防御性拷贝） |
| `core.Fail` / `core.Node` / `sys.ExecResult` | `dado_rt.CoreFail` / `dado_rt.Node` / `dado_rt.ExecResult` |
| `fs.OpenMode` / `sync.SendStatus` / `sync.RecvStatus[T]` | `dado_rt.OpenMode` / `dado_rt.SendStatus` / `dado_rt.RecvStatus[G]` |
| `T?` / `T!E` / `list[T]` / `map[K, V]` | `dado_rt.Opt[G]` / `dado_rt.Res[G, GE]` / `dado_rt.List[G]` / `dado_rt.Map[GK, GV]` |
| 自定义空句柄 `sealed type`（如 `sealed type http.Server {}`） | `*dado_rt.Handle`（可自由嵌套在 Record / Enum / List / Map / Opt / Res 中） |
| 具名 `Record` / 泛型 `Page[T]` / 匿名 `rec { ... }` | 同包自动注入的导出 Go `struct`（泛型直接映射为 Go 泛型 `type Page[T any] struct`；处于值内联结构体递归环上的字段自动映射为 `*` 指针，如 `*dado_rt.Opt[Node]`，可经 `dado find --host go` 实时查看） |
| 具名 `Enum`（含无载荷 / 单载荷 / 记录载荷 / 递归 / 泛型） | Go `interface` + **值接收者**变体 `struct`（**单载荷变体唯一字段名为 `Value`**） |

### 3.2 机械确定性导出命名规则
- **类型名**：同包无冲突时使用短 PascalCase（如 `http.Request` → `Request`）；跨领域或跨依赖撞名时按领域/依赖前缀消歧；若与本包绑定的宿主函数名撞名则追加 `_2` / `_3`。
- **字段名**：按 `_` 分段首字母大写（不做 `ID`/`URL` 缩写特例，如 `tx_id` → `TxId`）；首字符非大写字母（如中文或前导 `_`）统一加 `F_` 前缀；与 `DadoEqual`/`DadoHash`/`DadoDebugStr`/`DadoString`/`DadoFreeze` 冲突追加 `_` 后缀。
- **实时查签名**：无需手推类型名，随时运行 **`dado find --host go <bridge_name>`** 即可直接复制精确的 Go 函数签名与自动注入结构体定义（默认 `dado find` 不输出 Go 噪声）。

### 3.3 宿主函数编写示例

```go
package httphost

import (
	"context"
	"dado_gen/dado_rt"
)

func Listen(ctx context.Context, addr string) dado_rt.Res[*dado_rt.Handle, dado_rt.CoreFail] {
	ln, err := startServer(addr)
	if err != nil {
		return dado_rt.Err[*dado_rt.Handle, dado_rt.CoreFail](
			dado_rt.MakeFail("HTTP_LISTEN", err.Error(), dado_rt.None[dado_rt.CoreFail]()),
		)
	}
	return dado_rt.Ok[*dado_rt.Handle, dado_rt.CoreFail](
		dado_rt.NewHandle(DadoPackageID, "http.Server", ln),
	)
}

func Reply(ctx context.Context, handle *dado_rt.Handle, resp Response) dado_rt.Res[dado_rt.Unit, dado_rt.CoreFail] {
	// 直接读写强类型 resp.Status / resp.Headers / resp.Body，零 dado_rt.Node 拆装！
	return writeResponse(handle.Data, resp)
}
```

---

## 4. 围栏模式与 `src/internal/` 隐身

推荐把裸资源创建/销毁 `bridge` 放进 **`src/internal/`**（仅本包可见，外部项目任何直接调用或类型泄漏均被 `dado check` 拦截），对外只暴露基于 **`core.with_cleanup`** 的围栏 `pack`：

```dado
pack http.with_server[T] "启动 HTTP 服务并在退出或硬中止时自动关闭监听端口"
  in (addr: str, body: fn(http.Server) -> T!)
  out T!
{
  let srv = internal.listen(addr)?
  core.with_cleanup(
    work: fn() -> T! { body(srv) },
    cleanup: fn() -> () {
      match internal.close(srv) {
        ok(_) => (),
        err(_) => (),
      }
    },
  )
}
```

---

## 5. 跨 FFI 安全边界与跳板保障

- **编译期禁止跨 `host/go/` 边界**：泛型 `bridge[T]`、`mut` 形参、`fn(...)` 回调、内置并发/IO 句柄（`task.Group`/`task.Job`/`sync.Box`/`sync.Chan`/`sync.Case`/`fs.File`）、以及跨包或跨领域的非句柄 `sealed type`（`[BRIDGE_SEALED_FORBIDDEN]`）。
- **运行时安全跳板**：
  - 宿主函数内的 `panic` 不会炸崩主程序：若返回 `T!`（错误类型为 `core.Fail`），自动捕获转为 `err(core.Fail { code: "BRIDGE_PANIC", ... })`；否则转为可被 `task.scope` 隔离的硬中止。
  - 返回值自动经过门口安检：UTF-8 合法性校验、自定义句柄 `ID + PackageID + TypeName` 校验、枚举必须为非空值类型变体（拒绝 `nil` 或指针变体）、递归嵌套与 `core.Fail.cause` 链 512 深度上限保护（违规一律报 `[BRIDGE_CONTRACT_VIOLATION]`）。
  - `list`/`map`/`bytes.Bytes` 进出边界自动防御性克隆与冻结，确保宿主绝不破坏 Dado 的值语义与 COW / `sync.Box` 事务回滚。
