package fix

import (
	"dado/internal/checker"
	"dado/internal/loader"
	"dado/internal/parser"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestLayer1DialectRulesAndSafety(t *testing.T) {
	t.Run("全量第1层方言清洗与字符串注释隔离", func(t *testing.T) {
		src := `# 顶部井号注释
import "str"
import (
  "fmt"
)
use std::collections::HashMap; // 导入行尾注释

pack demo.calc "演示方言清洗"
  in (x: int, flag: bool = True, opt: int? = None)
  out int
{
  # 局部变量与复合赋值
  const s = "=== !== return # None True False null nil"
  const f = f"文本 === return # None，插值 {x === 1} 和 {opt === None}"
  var acc = 0 # 初始值
  acc += 1
  acc *= x + 1
  acc -= x - 1
  acc /= 2

  if flag === True {
    return acc
  } elif x !== 0 {
    return acc + 1
  } elseif opt === nil {
    return 0
  } else {
    let m = match opt {
      None -> fn(v: int) -> int { v + 1 }(0),
      some(let v) if v > 0 -> fn(a: int) -> int { a * 2 }(v),
      _ -> 0,
    }
    return m
  }
}
`
		cleaned, changed := CleanLayer1(src)
		if !changed {
			t.Fatalf("期望触发第 1 层清洗")
		}
		// 验证能 0 报错解析
		unit, errs := parser.ParseFile("src/demo/calc.dado", cleaned)
		if len(errs) > 0 || unit == nil {
			t.Fatalf("第 1 层清洗后应能 0 报错解析，实际错误:\n%s\n清洗结果:\n%s", strings.Join(errs, "\n"), cleaned)
		}
		// 字符串与 f"..." 文本段绝不被污染
		if !strings.Contains(cleaned, `"=== !== return # None True False null nil"`) {
			t.Fatalf("普通字符串字面量被误改:\n%s", cleaned)
		}
		if !strings.Contains(cleaned, `f"文本 === return # None，插值 {x == 1} 和 {opt == none}"`) {
			t.Fatalf("f\"...\" 文本段或插值表达式处理错误:\n%s", cleaned)
		}
		// 井号注释与导入行尾注释保留
		if !strings.Contains(cleaned, "// 顶部井号注释") ||
			!strings.Contains(cleaned, "// 导入行尾注释") ||
			!strings.Contains(cleaned, "// 局部变量与复合赋值") ||
			!strings.Contains(cleaned, "// 初始值") {
			t.Fatalf("注释未完整保留:\n%s", cleaned)
		}
		// 顶部 import / use 被删除
		if strings.Contains(cleaned, `import "str"`) || strings.Contains(cleaned, `use std::`) {
			t.Fatalf("顶部 import/use 未删除:\n%s", cleaned)
		}
		// 复合赋值保持运算优先级
		if !strings.Contains(cleaned, "acc = acc * ( x + 1)") && !strings.Contains(cleaned, "acc = acc * (x + 1)") {
			t.Fatalf("复合赋值未加括号保护优先级:\n%s", cleaned)
		}
		// fn(...) -> int 未被误改为 =>
		if !strings.Contains(cleaned, "fn(v: int) -> int") || !strings.Contains(cleaned, "fn(a: int) -> int") {
			t.Fatalf("match 内 fn(...) -> int 箭头被误伤:\n%s", cleaned)
		}
	})

	t.Run("绝不误伤字段访问_命名参数_枚举变体_同名局部变量_非纯标识符复合赋值", func(t *testing.T) {
		src := `pack demo.safe "安全边界"
  in (return: int, None: int, null: int, obj: rec { return: int, None: int, var: int })
  out int
{
  let True = 10
  let False = 20
  let r = rec { return: 1, None: 2, True: 3, var: 4 }
  let a = obj.return + obj.None + obj.var + return + None + null + True + False + r.return
  let _ = f"literal # not comment and {{None}} and \"True\""
  a
}
`
		cleaned, changed := CleanLayer1(src)
		if changed {
			t.Fatalf("合法 Dado 代码含同名变量/字段不应被第 1 层误改，实际 diff:\n%s", cleaned)
		}
	})

	t.Run("match内枚举.None与fn守卫绝不误伤", func(t *testing.T) {
		src := `pack demo.m "match保护"
  in (x: demo.Opt)
  out int
{
  match x {
    .None -> 0,
    .Some(let v) if (fn(a: int) -> bool { a > 0 })(v) -> v,
    _ -> 1,
  }
}
`
		cleaned, changed := CleanLayer1(src)
		if !changed {
			t.Fatalf("期望清洗 -> 为 =>")
		}
		if !strings.Contains(cleaned, ".None => 0") {
			t.Fatalf(".None 枚举变体不应被改成 .none:\n%s", cleaned)
		}
		if !strings.Contains(cleaned, "fn(a: int) -> bool") {
			t.Fatalf("守卫中的 fn(...) -> bool 不应被误改:\n%s", cleaned)
		}
		if !strings.Contains(cleaned, ")(v) => v") {
			t.Fatalf("守卫后的分支 -> 应改为 =>:\n%s", cleaned)
		}
	})

	t.Run("字段链和函数调用的复合赋值绝不展开", func(t *testing.T) {
		src := `pack demo.no_compound "禁止展开非局部复合赋值"
  in (x: int)
  out int
{
  obj.x += 1
  f() += 1
  xs[0] += 1
  x
}
`
		cleaned, changed := CleanLayer1(src)
		if changed || cleaned != src {
			t.Fatalf("非纯局部标识符复合赋值绝不应展开:\n%s", cleaned)
		}
	})

	t.Run("嵌套回调形参作用域精确隔离绝不泄漏", func(t *testing.T) {
		src := `pack demo.cb_scope "回调形参隔离"
  in (xs: list[int])
  out int?
{
  let _ = list.fold(items: xs, init: 0, f: fn(acc: int, None: int) -> int { acc + None })
  None
}
`
		cleaned, changed := CleanLayer1(src)
		if !changed {
			t.Fatalf("外层 None 应被清洗为 none")
		}
		if !strings.Contains(cleaned, "{ acc + None }") {
			t.Fatalf("回调内绑定形参 None 不应被误改:\n%s", cleaned)
		}
		if !strings.HasSuffix(strings.TrimSpace(cleaned), "none\n}") {
			t.Fatalf("回调外的独立 None 应被清洗为 none:\n%s", cleaned)
		}
	})
}

func makeFixTempProject(t *testing.T, files map[string]string) string {
	t.Helper()
	dir := t.TempDir()
	for rel, content := range files {
		full := filepath.Join(dir, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(full), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte(content), 0644); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

func TestLayer2SemanticRulesAndRedlines(t *testing.T) {
	t.Run("同义词_方法调用_链式方法_命名参数_局部变量mut联动收敛", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/work.dado": `pack demo.work "综合纠偏"
  in (raw: str)
  out rec { n: int, joined: str, ok_v: int, mlen: int, blen: int, istr: str }!
{
  let s = raw.trim().to_lower()
  let n = str.length(s)
  let sub = str.slice_chars(s, 0, 2)
  let has_a = s.contains("a")
  let sw = s.startsWith("a")
  let ew = s.endsWith("b")
  let parts = s.split(",")
  let rep = s.replace("a", "z")
  let joined = parts.join("-")

  let xs = list[int] {}
  xs.push(1)
  list.append(xs, 2)
  let _ = xs.pop()
  let _ = xs.first()
  let _ = xs.last()
  let _ = xs.reverse()
  let _ = xs.isEmpty()
  let _ = xs.get(0)
  let _ = xs.at(0)
  let _ = xs.map(fn(v: int) -> int { v + 1 })
  let _ = xs.filter(fn(v: int) -> bool { v > 0 })

  let m = map[str, int] {}
  m.set("k", 10)
  let _ = m.has("k")
  let _ = m.contains("k")
  let _ = m.contains_key("k")
  let _ = m.get("k")
  let _ = m.keys()
  let _ = map.size(m)
  m.remove("k")
  let mlen = m.len()

  let bs = bytes.encode(sub)
  let blen = bs.length()
  let _ = bs.at(0)
  let _ = bs.slice(0, 1)
  let _ = bs.to_str()?

  let o: int? = some(5)
  let ok_v = o.map(fn(v: int) -> int { v * 2 }).unwrapOr(0)
  let r: int! = int.parse("42")
  let _ = r.isOk()
  let _ = r.isErr()
  let _ = r.map(fn(v: int) -> int { v + 1 })?
  let _ = float.parse("1.5")?
  let _ = raw.chars()
  let _ = raw.toUpperCase()
  let _ = str.upper(raw)
  let _ = str.toUpperCase(raw)
  let _ = str.lower(raw)
  let _ = str.toLowerCase(raw)
  let _ = str.startsWith(raw, "a")
  let _ = str.endsWith(raw, "b")
  let _ = "12".to_int()?
  let _ = "1.5".to_float()?
  let _ = int.from_str("7")?
  let _ = float.from_str("2.5")?
  let _ = bytes.length(bs)
  let _ = bytes.decode(bs)?
  let _ = fs.join(list { "a", "b" })
  let _ = sys.now()
  let _ = sys.getenv("PATH")
  sys.println("hi")
  sys.eprintln("err")

  let j = json.stringify(ok_v)
  let _ = json.parse[int](j)?
  let d = ddon.stringify(ok_v)
  let _ = ddon.parse[int](d)?

  let istr = ok_v.toString() + (1.5).to_str() + has_a.to_str() + int.to_str(ok_v.to_float().to_int())
  let _ = sw && ew && (str.len(rep) >= 0)
  ok(rec { n:, joined:, ok_v:, mlen:, blen:, istr: })
}
`,
		})

		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 1 || fixed[0] != "src/demo/work.dado" {
			t.Fatalf("期望改写 src/demo/work.dado，实际: %v", fixed)
		}
		prog, loadErrs := loader.LoadProject(dir)
		if len(loadErrs) > 0 {
			t.Fatalf("加载失败: %v", loadErrs)
		}
		res := checker.CheckWithTarget(prog, "go")
		if len(res.Diagnostics) > 0 {
			src, _ := os.ReadFile(filepath.Join(dir, "src/demo/work.dado"))
			t.Fatalf("清洗后仍存在校验报错:\n%v\n最新代码:\n%s", res.Diagnostics, string(src))
		}
	})

	t.Run("安全红线_结构体真实字段与用户自定义同名包绝不误改", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/Box.dado": `type demo.Box "带闭包字段的记录" {
  len: fn() -> int,
  trim: fn() -> str,
}
`,
			"src/map/size.dado": `pack map.size "用户自定义的 map.size 包"
  in (x: int)
  out int
{
  x + 100
}
`,
			"src/demo/use.dado": `pack demo.use "验证绝不劫持真实字段和自定义包"
  in (b: demo.Box)
  out int
{
  let _ = b.trim()
  b.len() + map.size(1)
}
`,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 0 {
			t.Fatalf("不应修改任何合法文件，实际修改: %v", fixed)
		}
	})

	t.Run("安全红线_绝不给函数形参或跨闭包外层变量加mut", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/param_mut.dado": `pack demo.param_mut "函数形参不可自动加mut"
  in (x: int)
  out int
{
  x = 2
  x
}
`,
			"src/demo/closure_mut.dado": `pack demo.closure_mut "跨闭包外层变量不可自动加mut"
  in ()
  out int
{
  let x = 1
  let f = fn() -> () {
    x = 2
  }
  f()
  x
}
`,
			"src/demo/temp_push.dado": `pack demo.temp_push "临时表达式不可改写变异方法"
  in ()
  out ()
{
  (list[int] { 1 }).push(2)
}
`,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 0 {
			t.Fatalf("违反红线的用例绝不应被改写，实际修改: %v", fixed)
		}
	})

	t.Run("安全红线_无法解析的损坏文件绝不写回半成品", func(t *testing.T) {
		orig := `import "str"
pack demo.broken "坏语法"
  in (x: int)
  out int
{
  let y = ===
  x
}
`
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/broken.dado": orig,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 0 {
			t.Fatalf("不可解析的损坏文件绝不应写盘，实际修改: %v", fixed)
		}
		got, _ := os.ReadFile(filepath.Join(dir, "src/demo/broken.dado"))
		if string(got) != orig {
			t.Fatalf("磁盘内容被意外改写:\n%s", string(got))
		}
	})

	t.Run("安全红线_参数个数不匹配或混用命名位置绝不瞎猜", func(t *testing.T) {
		orig1 := `pack demo.mismatch "参数个数不匹配"
  in (s: str)
  out str
{
  str.slice_chars(s, 0)
}
`
		orig2 := `pack demo.mixed "混用位置与命名"
  in (s: str)
  out str
{
  str.slice_chars(s, start: 0, end: 1)
}
`
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/mismatch.dado": orig1,
			"src/demo/mixed.dado":    orig2,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 0 {
			t.Fatalf("参数歧义绝不应瞎猜改写，实际修改: %v", fixed)
		}
	})
}

func TestAuditRegressionAllFixLayerFindings(t *testing.T) {
	t.Run("P0_1_含语法错误加第2层可修调用的损坏文件绝不写回残缺错误恢复AST", func(t *testing.T) {
		brokenOrig := `pack demo.broken "含语法错误的半成品文件"
  in (s: str, xs: list[int])
  out int
{
  let first = xs[0]
  let let = 123
  let bad = [10, 20, 30]
  s.len()
}
`
		siblingDirty := `pack demo.ok_sib "同项目合法待清洗文件"
  in (s: str)
  out int
{
  const n = s.len()
  return n
}
`
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/broken.dado": brokenOrig,
			"src/demo/ok_sib.dado": siblingDirty,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 1 || fixed[0] != "src/demo/ok_sib.dado" {
			t.Fatalf("仅应修复无语法错误的兄弟文件 ok_sib.dado，实际修改: %v", fixed)
		}
		gotBroken, err := os.ReadFile(filepath.Join(dir, "src/demo/broken.dado"))
		if err != nil {
			t.Fatal(err)
		}
		if string(gotBroken) != brokenOrig {
			t.Fatalf("含语法错误的损坏文件被第 2 层意外篡改!\n期望:\n%s\n实际:\n%s", brokenOrig, string(gotBroken))
		}
	})

	t.Run("P0_2_三类合法fn闭包形参作用域零丢失绝不静默篡改None_True_return", func(t *testing.T) {
		dataFnOrig := `data demo.data_fn "顶层纯函数静数据"
fn(None: int?) -> int? {
  None
}
`
		recRetOrig := `pack demo.rec_ret "返回匿名记录类型的闭包"
  in ()
  out int?
{
  let f = fn(None: int?, True: bool) -> rec { v: int?, flag: bool } {
    rec { v: None, flag: True }
  }
  f(None: some(42), True: false).v
}
`
		higherFnOrig := `pack demo.higher_fn "返回函数类型的高阶闭包"
  in ()
  out int?
{
  let f = fn(None: int?, return: int) -> fn(y: int) -> int? {
    fn(y: int) -> int? {
      if y > return {
        None
      } else {
        none
      }
    }
  }
  f(None: some(99), return: 0)(1)
}
`
		for name, src := range map[string]string{
			"data_fn":   dataFnOrig,
			"rec_ret":   recRetOrig,
			"higher_fn": higherFnOrig,
		} {
			if cleaned, changed := CleanLayer1(src); changed {
				t.Fatalf("%s 为 100%% 合法 Dado 代码，CleanLayer1 绝不应误改:\n%s", name, cleaned)
			}
		}

		dir := makeFixTempProject(t, map[string]string{
			"src/demo/data_fn.dado":   dataFnOrig,
			"src/demo/rec_ret.dado":   recRetOrig,
			"src/demo/higher_fn.dado": higherFnOrig,
			"src/demo/trigger.dado": `pack demo.trigger "触发全局清洗"
  in (x: int)
  out bool
{
  x === 1
}
`,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 1 || fixed[0] != "src/demo/trigger.dado" {
			t.Fatalf("仅应修改 trigger.dado，实际修改: %v", fixed)
		}
		prog, loadErrs := loader.LoadProject(dir)
		if len(loadErrs) > 0 {
			t.Fatalf("加载失败: %v", loadErrs)
		}
		res := checker.CheckWithTarget(prog, "go")
		if len(res.Diagnostics) > 0 {
			t.Fatalf("期望 0 校验错误，实际: %v", res.Diagnostics)
		}
	})

	t.Run("P0_3_非mut形参_for循环变量_match绑定_跨闭包变量绝不误改变异方法或补mut", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/non_mut_param.dado": `pack demo.non_mut_param "非mut形参调用push"
  in (xs: list[int])
  out ()
{
  xs.push(1)
}
`,
			"src/demo/non_mut_pos.dado": `pack demo.non_mut_pos "非mut形参位置调用list.push"
  in (xs: list[int])
  out ()
{
  list.push(xs, 1)
}
`,
			"src/demo/for_var_push.dado": `pack demo.for_var_push "for循环变量调用push"
  in (mat: list[list[int]])
  out ()
{
  for row in mat {
    row.push(1)
  }
}
`,
			"src/demo/match_bind_push.dado": `pack demo.match_bind_push "match绑定变量调用push"
  in (opt: list[int]?)
  out ()
{
  match opt {
    some(let xs) => xs.push(1),
    none => (),
  }
}
`,
			"src/demo/closure_cap_push.dado": `pack demo.closure_cap_push "跨闭包外层变量调用push"
  in ()
  out ()
{
  let xs = list[int] {}
  let f = fn() -> () {
    xs.push(1)
  }
  f()
}
`,
		})
		fixed := AutoFixProject(dir, "go")
		// non_mut_pos 允许仅补命名参数 items:/val:（绝不可补 mut 前缀）；其余 4 个变异方法调用绝不可改写
		for _, fn := range fixed {
			if fn != "src/demo/non_mut_pos.dado" {
				t.Fatalf("不可写左值的变异方法绝不应被改写，实际修改: %v", fixed)
			}
		}
		posBytes, _ := os.ReadFile(filepath.Join(dir, "src/demo/non_mut_pos.dado"))
		if strings.Contains(string(posBytes), "mut items:") {
			t.Fatalf("非 mut 形参绝不应被自动补 mut 实参标记:\n%s", string(posBytes))
		}

		// 正向对照：显式 mut 形参字段链与内层遮蔽 let 变量必须正常改写并 0 报错通过
		okDir := makeFixTempProject(t, map[string]string{
			"src/demo/Holder.dado": `type demo.Holder "可变容器" {
  items: list[int],
}
`,
			"src/demo/valid_mut.dado": `pack demo.valid_mut "显式mut形参与内层遮蔽变量"
  in (mut h: demo.Holder, xs: list[int])
  out int
{
  h.items.push(1)
  if true {
    let xs = list[int] {}
    xs.push(2)
  }
  list.len(xs)
}
`,
		})
		okFixed := AutoFixProject(okDir, "go")
		if len(okFixed) != 1 || okFixed[0] != "src/demo/valid_mut.dado" {
			t.Fatalf("显式 mut 形参及内层遮蔽 let 应正常自动改写，实际: %v", okFixed)
		}
		prog, loadErrs := loader.LoadProject(okDir)
		if len(loadErrs) > 0 {
			t.Fatalf("加载失败: %v", loadErrs)
		}
		if res := checker.CheckWithTarget(prog, "go"); len(res.Diagnostics) > 0 {
			t.Fatalf("改写后应 0 报错通过，实际: %v", res.Diagnostics)
		}
	})

	t.Run("P1_1_控制流条件末尾紧邻花括号的True_False_None_null_nil完整清洗并通过类型检查", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/cond.dado": `pack demo.cond "控制流末尾字面量清洗"
  in (flag: bool, opt: int?)
  out int
{
  var c = 0
  while flag === False {
    c += 1
    break
  }
  let m = match None {
    some(let v) -> v,
    none -> 0,
  }
  let b = True
  (c + m)
  if flag === True && b {
    return 1
  } elif opt === None {
    return 2
  } elseif opt !== null {
    return 3
  } elif opt === nil {
    return 4
  } else {
    return c + m
  }
}
`,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 1 {
			t.Fatalf("期望自动清洗 src/demo/cond.dado，实际: %v", fixed)
		}
		prog, loadErrs := loader.LoadProject(dir)
		if len(loadErrs) > 0 {
			t.Fatalf("加载失败: %v", loadErrs)
		}
		res := checker.CheckWithTarget(prog, "go")
		if len(res.Diagnostics) > 0 {
			raw, _ := os.ReadFile(filepath.Join(dir, "src/demo/cond.dado"))
			t.Fatalf("清洗后应 0 校验错误，实际诊断: %v\n代码:\n%s", res.Diagnostics, string(raw))
		}
	})

	t.Run("P1_2_形参含rec类型与elif合法领域调用绝不阻断第1层清洗", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/elif/helper.dado": `pack elif.helper "名为elif的合法领域"
  in ()
  out int
{
  42
}
`,
			"src/demo/rec_and_elif.dado": `pack demo.rec_and_elif "形参含rec且调用elif.helper"
  in (r: rec { a: int }, flag: bool)
  out list[int]!
{
  const mk = fn(x: int) -> rec { v: int }! {
    const inner = x + 1
    return ok(rec { v: inner })
  }
  if flag {
    return ok(list { r.a })
  }
  const base = elif.helper()
  var total = base
  total += mk(r.a)?.v
  return ok(list { total })
}
`,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 1 || fixed[0] != "src/demo/rec_and_elif.dado" {
			t.Fatalf("期望清洗 src/demo/rec_and_elif.dado，实际: %v", fixed)
		}
		prog, loadErrs := loader.LoadProject(dir)
		if len(loadErrs) > 0 {
			t.Fatalf("加载失败: %v", loadErrs)
		}
		res := checker.CheckWithTarget(prog, "go")
		if len(res.Diagnostics) > 0 {
			raw, _ := os.ReadFile(filepath.Join(dir, "src/demo/rec_and_elif.dado"))
			t.Fatalf("期望 0 校验错误，实际: %v\n代码:\n%s", res.Diagnostics, string(raw))
		}
	})

	t.Run("P1_3_for循环变量_match有无逗号分支作用域隔离_Rank3_fn泛型类型参数保护", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/Poly.dado": `type demo.Poly "Rank-3多态函数记录" {
  id: fn[None](x: None) -> None,
}
`,
			"src/demo/scopes.dado": `pack demo.scopes "作用域隔离与Rank-3保护"
  in (xs: list[int], opt: bool?)
  out int?
{
  let fns = list[fn[None](x: None) -> None] {}
  let _ = fns.len()
  var sum = 0
  for None in xs {
    sum += None
  }
  let m1 = match opt {
    some(let True) => if True { 10 } else { 0 },
    _ => if True { 1 } else { 0 },
  }
  let m2 = match opt {
    some(let False) => if False { 10 } else { 0 }
    _ => if False { 1 } else { 2 }
  }
  if sum > 100 {
    return some(sum + m1 + m2)
  }
  None
}
`,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 1 || fixed[0] != "src/demo/scopes.dado" {
			t.Fatalf("期望仅清洗 src/demo/scopes.dado，实际: %v", fixed)
		}
		prog, loadErrs := loader.LoadProject(dir)
		if len(loadErrs) > 0 {
			t.Fatalf("加载失败: %v", loadErrs)
		}
		res := checker.CheckWithTarget(prog, "go")
		if len(res.Diagnostics) > 0 {
			raw, _ := os.ReadFile(filepath.Join(dir, "src/demo/scopes.dado"))
			t.Fatalf("期望 0 校验错误，实际: %v\n代码:\n%s", res.Diagnostics, string(raw))
		}
	})

	t.Run("P1_4_非尾部默认参数位置调用防错位与歧义拒猜", func(t *testing.T) {
		wrongSlotOrig := `pack demo.wrong_slot "跳过中间默认参数导致类型不匹配"
  in ()
  out sys.ExecResult!
{
  sys.exec("echo", 5000)
}
`
		ambigOrig := `pack demo.ambig "首尾同类型默认参数存在歧义"
  in ()
  out str
{
  demo.wrap("hello", "]")
}
`
		wrapDef := `pack demo.wrap "首尾可选"
  in (prefix: str = "[", text: str, suffix: str = "]")
  out str
{
  prefix + text + suffix
}
`
		validPrefixOrig := `pack demo.valid_exec "前缀类型唯一匹配"
  in ()
  out sys.ExecResult!
{
  sys.exec("echo", list { "hi" })
}
`
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/wrap.dado":       wrapDef,
			"src/demo/wrong_slot.dado": wrongSlotOrig,
			"src/demo/ambig.dado":      ambigOrig,
			"src/demo/valid_exec.dado": validPrefixOrig,
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 1 || fixed[0] != "src/demo/valid_exec.dado" {
			t.Fatalf("仅唯一前缀类型兼容的 valid_exec.dado 应补名，歧义/错位用例绝不应瞎猜，实际修改: %v", fixed)
		}
		gotWrong, _ := os.ReadFile(filepath.Join(dir, "src/demo/wrong_slot.dado"))
		if string(gotWrong) != wrongSlotOrig {
			t.Fatalf("wrong_slot.dado 被错位改写:\n%s", string(gotWrong))
		}
		gotAmbig, _ := os.ReadFile(filepath.Join(dir, "src/demo/ambig.dado"))
		if string(gotAmbig) != ambigOrig {
			t.Fatalf("ambig.dado 被盲猜改写:\n%s", string(gotAmbig))
		}
	})

	t.Run("P1_5_多级深层链式方法调用单次收敛且严格幂等", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/chain6.dado": `pack demo.chain6 "6级链式方法调用"
  in (raw: str)
  out str
{
  raw.trim().to_lower().replace(",", ";").split(";").reverse().len().to_str()
}
`,
		})
		fixed1 := AutoFixProject(dir, "go")
		if len(fixed1) != 1 || fixed1[0] != "src/demo/chain6.dado" {
			t.Fatalf("第 1 遍应改写 chain6.dado，实际: %v", fixed1)
		}
		prog, loadErrs := loader.LoadProject(dir)
		if len(loadErrs) > 0 {
			t.Fatalf("加载失败: %v", loadErrs)
		}
		if res := checker.CheckWithTarget(prog, "go"); len(res.Diagnostics) > 0 {
			raw, _ := os.ReadFile(filepath.Join(dir, "src/demo/chain6.dado"))
			t.Fatalf("第 1 遍清洗后即应 100%% 收敛 0 报错，实际诊断: %v\n代码:\n%s", res.Diagnostics, string(raw))
		}
		afterFirst, _ := os.ReadFile(filepath.Join(dir, "src/demo/chain6.dado"))
		fixed2 := AutoFixProject(dir, "go")
		if len(fixed2) != 0 {
			t.Fatalf("第 2 遍运行应严格幂等零写盘，实际修改: %v", fixed2)
		}
		afterSecond, _ := os.ReadFile(filepath.Join(dir, "src/demo/chain6.dado"))
		if string(afterSecond) != string(afterFirst) {
			t.Fatalf("连续运行两遍内容不一致!")
		}
	})

	t.Run("P2_1_以f结尾标识符紧贴文档字符串不误判为f插值串", func(t *testing.T) {
		dir := makeFixTempProject(t, map[string]string{
			"src/demo/t_f.dado": "test demo.t_f\"doc { \\\"\" { let x = 1 # 同行井号注释\n  assert.eq(x, 1)\n}\n",
		})
		fixed := AutoFixProject(dir, "go")
		if len(fixed) != 1 || fixed[0] != "src/demo/t_f.dado" {
			t.Fatalf("期望成功清洗 t_f.dado，实际: %v", fixed)
		}
		prog, loadErrs := loader.LoadProject(dir)
		if len(loadErrs) > 0 {
			t.Fatalf("加载失败: %v", loadErrs)
		}
		if res := checker.CheckWithTarget(prog, "go"); len(res.Diagnostics) > 0 {
			raw, _ := os.ReadFile(filepath.Join(dir, "src/demo/t_f.dado"))
			t.Fatalf("期望 0 诊断，实际: %v\n代码:\n%s", res.Diagnostics, string(raw))
		}
	})

	t.Run("P2_2_显式声明aliases时同义词规则绝不劫持", func(t *testing.T) {
		depDir := makeFixTempProject(t, map[string]string{
			"src/ext/ok.dado": `pack ext.ok "dep" in () out int { 1 }`,
		})
		useOrig := `pack demo.use_alias "调用显式声明的别名"
  in (x: int)
  out int
{
  map.size(x)
}
`
		mainDir := makeFixTempProject(t, map[string]string{
			"dado.dado": `data dado.manifest "主项目"
dado.Manifest {
  name: "app",
  version: "0.1.0",
  deps: map[str, str] { "extlib": "path:` + filepath.ToSlash(depDir) + `" },
  aliases: map[str, str] { "map.size": "extlib::ext.missing_fn" },
  bridges: map[str, map[str, str]] {},
  linters: list[str] {},
  linter_config: map[str, map[str, str]] {},
}
`,
			"src/demo/use_alias.dado": useOrig,
		})
		fixed := AutoFixProject(mainDir, "go")
		if len(fixed) != 0 {
			t.Fatalf("显式配置了 aliases 的符号绝不应被同义词规则劫持，实际修改: %v", fixed)
		}
		got, _ := os.ReadFile(filepath.Join(mainDir, "src/demo/use_alias.dado"))
		if string(got) != useOrig {
			t.Fatalf("use_alias.dado 被意外改写:\n%s", string(got))
		}
	})
}
