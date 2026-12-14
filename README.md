# Dado

面向 AI Agent 编写、检索与维护的极简强类型编程语言。

## 核心设计

- **一包一文件与两级命名**：每个源码单元固定落在 `src/<domain>/<name>.dado`，以 `<domain>.<name>` 全局唯一定位，无 `import` 列表与隐式遮蔽。
- **6 类文件家族与 27 关键字**：源码严格分为 `pack`、`type`、`data`、`bridge`、`app`、`test` 六类文件家族，语法边界紧凑无二义。
- **值语义 COW 与零隐式陷阱**：值语义配合写时复制（Copy-on-Write）防止别名串台，无隐式空值与隐式类型转换，可空与错误统一由 `T?` / `T!` 显式承载。
- **纯 Dado 质检包与转译器**：支持纯 Dado 编写的第 2 层静态质检规则与转译扩展，CLI 原生支持 `--data` / `--json` 结构化输出。
- **无感方言与笔误规范化**：`dado check` / `test` / `run` / `build` 遇到常见外语方言、方法调用或缺失命名参数时自动就地规范化并重检（零开销快路径；传入 `--no-fix` 或 `check --frozen` 可保持严格只读）。
- **零依赖原生二进制交付与性能热力图**：通过 `dado build` 默认剥离符号瘦身并支持 `--os`/`--arch` 一键交叉编译产出独立原生可执行文件；内置 `--perf` 双端零平时开销性能热力图（定位热点包、COW 拷贝、`bridge` 与锁等待）。

## 代码示例

```dado
pack billing.calc_discount "按会员等级与是否周末计算订单折后价"
  in (amount: int, level: shop.Level, clock: sys.Clock = sys.real_clock)
  out int!
{
  if amount < 0 {
    ret err(core.Fail { code: "NEG_AMOUNT", msg: "金额不能为负", cause: none })
  }
  let base = map.get(items: billing.rates, key: level) ?? 100
  let rate = if level == shop.Level.Vip && clock.is_weekend() { 80 } else { base }
  ok(amount * rate / 100)
}
```

## 快速开始

需要 Go 1.25+，在仓库根目录构建工具链：

```bash
go build ./cmd/dado
./dado --dir examples/demo check
./dado --dir examples/demo test
./dado --dir examples/demo run shop.cli --amount 200 --level Vip
```

常用 CLI 子命令：

| 命令 | 说明 |
| --- | --- |
| `dado init [--lib] <name>` | 在 `--dir` 原地初始化应用或复用库骨架与 `dado.dado` 清单 |
| `dado check` | 运行类型、借用、语义与质检包检查 |
| `dado [--perf[=fmt]] test [prefix]` | 执行全部或按前缀过滤的 `test` 单元（可选向 `stderr` 输出性能热力图） |
| `dado [--perf[=fmt]] run <domain.app>` | 运行 `app` 入口并透传后续全部应用参数（可选采样性能热力图） |
| `dado [--perf] build [<domain.app>]` | 编译零依赖瘦身原生二进制（支持 `--os` / `--arch` 交叉编译与可选 `DADO_PERF` 探针） |
| `dado find [query]` | 按关键词、类别或输入输出签名检索单元 |
| `dado callers <symbol>` | 查询全项目对目标符号的所有调用方 |
| `dado fmt [--check]` | 按唯一规范格式排版或校验源码 |

## 设计文档

- [顶层设计宪法](docs/constitution.md)：顶层语义契约、结构约束与防崩溃底线
- [次顶层设计规范](docs/subtop-spec.md)：类型系统、模式匹配、独享可变借用与语法细则
- [中层设计规范](docs/middle-spec.md)：标准库公约、多项目依赖与第 2 层质检包协议
- [次中层设计规范](docs/submiddle-spec.md)：原生编译流水线、最小 IO 与大项目检索工具链
- [底层设计规范](docs/bottom-spec.md)：长驻并发底盘、强类型 `host/go/` 桥接与排错工具链
- [次底层设计规范](docs/subbottom-spec.md)：`--perf` 双端性能热力图、底座运行时硬提速、交叉编译、`task.par_map` 与 `sync.Flight`
- [`host/go/` 外部桥接开发指南](docs/host-go-guide.md)：Go 外部桥接清单接线、自动注入强类型结构体、句柄围栏与安全边界

## 示例项目

- [`examples/demo`](examples/demo)：涵盖计费折扣、模式匹配、路由分发、依赖注入与负例测试的综合项目
- [`examples/mini_lang`](examples/mini_lang)：使用纯 Dado 实现的脚本语言词法器、语法解析器、求值器与批处理入口
