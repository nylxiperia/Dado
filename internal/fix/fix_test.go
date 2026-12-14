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
