package cli

import (
	"dado/internal/irbuild"
	"dado/internal/loader"
	"fmt"
	"go/parser"
	"go/token"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
)

type goModRequire struct {
	Module   string
	Version  string
	Indirect bool
}

type goModReplace struct {
	OldPath string
	OldVer  string
	NewPath string
	NewVer  string
}

type parsedGoMod struct {
	GoVersion string
	Requires  []goModRequire
	Replaces  []goModReplace
}

// stageHostGoBridges 将各包 host/go/ 隔离复制到 <genDir>/bridges/<alias>/，
// 注入 DadoPackageID 常量，并按 Go MVS 规则合并所有 host/go/go.mod（含主项目自身）与 go.sum。
func stageHostGoBridges(genDir, mainRootDir string, imports []irbuild.BridgeImport) (string, string, error) {
	if len(imports) == 0 {
		return "module dado_gen\n\ngo 1.22\n", "", nil
	}

	var sources []GoModSource
	sumLines := make(map[string]bool)
	mainIncluded := false

	appendGoModAndSum := func(pkgID, hostGoDir string) error {
		goModPath := filepath.Join(hostGoDir, "go.mod")
		rawMod, err := os.ReadFile(goModPath)
		if err != nil {
			if !os.IsNotExist(err) {
				return fmt.Errorf("读取 %s 失败: %w", filepath.ToSlash(goModPath), err)
			}
		} else {
			pm, pErr := parseGoModText(string(rawMod))
			if pErr != nil {
				return fmt.Errorf("解析 %s 失败: %w", filepath.ToSlash(goModPath), pErr)
			}
			sources = append(sources, GoModSource{pkgID: pkgID, hostGoDir: hostGoDir, parsed: pm})
		}

		goSumPath := filepath.Join(hostGoDir, "go.sum")
		rawSum, err := os.ReadFile(goSumPath)
		if err != nil {
			if !os.IsNotExist(err) {
				return fmt.Errorf("读取 %s 失败: %w", filepath.ToSlash(goSumPath), err)
			}
		} else {
			for _, ln := range strings.Split(string(rawSum), "\n") {
				t := strings.TrimSpace(ln)
				if t != "" {
					sumLines[t] = true
				}
			}
		}
		return nil
	}

	for _, bi := range imports {
		if bi.PkgID == loader.PkgMain {
			mainIncluded = true
		}
		dstDir := filepath.Join(genDir, "bridges", bi.Alias)
		pkgName, err := copyHostGoDir(bi.HostGoDir, dstDir)
		if err != nil {
			return "", "", fmt.Errorf("拷贝包 %s 的 host/go/ 失败: %w", bi.PkgID, err)
		}
		if pkgName == "" {
			return "", "", fmt.Errorf("包 %s 的 host/go/ 目录 (%s) 中未找到合法 Go 包声明", bi.PkgID, filepath.ToSlash(bi.HostGoDir))
		}
		// 注入规范 PackageID 常量，供可复用外部依赖构造带规范标签的 dado_rt.Handle
		genPkgFile := fmt.Sprintf("package %s\n\nconst DadoPackageID = %q\n", pkgName, bi.PkgID)
		if err := os.WriteFile(filepath.Join(dstDir, "dado_pkg_gen.go"), []byte(genPkgFile), 0644); err != nil {
			return "", "", fmt.Errorf("写入 %s/dado_pkg_gen.go 失败: %w", dstDir, err)
		}
		// 注入构建期全包自动生成的强类型桥接结构体、枚举与编译期签名断言（底层规范 2.1）
		if bi.BridgeGenGo != "" {
			if err := os.WriteFile(filepath.Join(dstDir, "dado_bridge_gen.go"), []byte(bi.BridgeGenGo), 0644); err != nil {
				return "", "", fmt.Errorf("写入 %s/dado_bridge_gen.go 失败: %w", dstDir, err)
			}
		}
		if err := appendGoModAndSum(bi.PkgID, bi.HostGoDir); err != nil {
			return "", "", err
		}
	}

	// 即使主项目自身无可达自定义 bridge，只要消费了外部依赖桥接，也必须加载 main/host/go/go.mod 与 go.sum
	if !mainIncluded && mainRootDir != "" {
		mainHostGo := filepath.Join(mainRootDir, "host", "go")
		if err := appendGoModAndSum(loader.PkgMain, mainHostGo); err != nil {
			return "", "", err
		}
	}

	mergedMod, err := mergeGoModSources(sources)
	if err != nil {
		return "", "", err
	}

	var sortedSums []string
	for ln := range sumLines {
		sortedSums = append(sortedSums, ln)
	}
	sort.Strings(sortedSums)
	mergedSum := ""
	if len(sortedSums) > 0 {
		mergedSum = strings.Join(sortedSums, "\n") + "\n"
	}
	return mergedMod, mergedSum, nil
}

type GoModSource struct {
	pkgID     string
	hostGoDir string
	parsed    parsedGoMod
}

func mergeGoModSources(sources []GoModSource) (string, error) {
	maxGo := "1.22"
	reqMap := make(map[string]goModRequire)
	var replaces []goModReplace
	repTargetByKey := make(map[string]string)

	for _, src := range sources {
		if src.parsed.GoVersion != "" && compareGoVersion(src.parsed.GoVersion, maxGo) > 0 {
			maxGo = src.parsed.GoVersion
		}
		for _, r := range src.parsed.Requires {
			if r.Module == "dado_gen" {
				continue
			}
			cur, exists := reqMap[r.Module]
			if !exists {
				reqMap[r.Module] = r
				continue
			}
			if compareSemver(r.Version, cur.Version) > 0 {
				cur.Version = r.Version
			}
			if !r.Indirect {
				cur.Indirect = false
			}
			reqMap[r.Module] = cur
		}
		for _, rep := range src.parsed.Replaces {
			// 在任何过滤之前严格拒绝非 PkgMain 依赖中的全部 replace（含本地路径与远程模块替换）
			if src.pkgID != loader.PkgMain {
				return "", fmt.Errorf("[DEP_LOCAL_REPLACE_FORBIDDEN] 外部依赖 %s 的 host/go/go.mod 包含禁止的 replace 指令 (%s => %s)；传递依赖不允许使用 replace 指令，请由主项目 host/go/go.mod 显式接管",
					src.pkgID, rep.OldPath, rep.NewPath)
			}
			if rep.OldPath == "dado_gen" {
				continue
			}
			isLocal := isLocalReplaceTarget(rep.NewPath, rep.NewVer)
			if isLocal && !filepath.IsAbs(rep.NewPath) && src.hostGoDir != "" {
				if abs, err := filepath.Abs(filepath.Join(src.hostGoDir, rep.NewPath)); err == nil {
					rep.NewPath = filepath.ToSlash(abs)
				}
			}
			lhsKey := rep.OldPath + "@" + rep.OldVer
			rhsVal := rep.NewPath + "@" + rep.NewVer
			if prev, exists := repTargetByKey[lhsKey]; exists {
				if prev != rhsVal {
					return "", fmt.Errorf("[GOMOD_REPLACE_CONFLICT] 主项目 host/go/go.mod 存在冲突的 replace 指令: %s 分别指向 %s 与 %s",
						lhsKey, prev, rhsVal)
				}
				continue
			}
			repTargetByKey[lhsKey] = rhsVal
			replaces = append(replaces, rep)
		}
	}

	var b strings.Builder
	fmt.Fprintf(&b, "module dado_gen\n\ngo %s\n", maxGo)

	if len(reqMap) > 0 {
		mods := make([]string, 0, len(reqMap))
		for m := range reqMap {
			mods = append(mods, m)
		}
		sort.Strings(mods)
		b.WriteString("\nrequire (\n")
		for _, m := range mods {
			r := reqMap[m]
			if r.Indirect {
				fmt.Fprintf(&b, "\t%s %s // indirect\n", formatGoModToken(r.Module), formatGoModToken(r.Version))
			} else {
				fmt.Fprintf(&b, "\t%s %s\n", formatGoModToken(r.Module), formatGoModToken(r.Version))
			}
		}
		b.WriteString(")\n")
	}

	if len(replaces) > 0 {
		b.WriteString("\nreplace (\n")
		for _, rep := range replaces {
			lhs := formatGoModToken(rep.OldPath)
			if rep.OldVer != "" {
				lhs += " " + formatGoModToken(rep.OldVer)
			}
			rhs := formatGoModToken(rep.NewPath)
			if rep.NewVer != "" {
				rhs += " " + formatGoModToken(rep.NewVer)
			}
			fmt.Fprintf(&b, "\t%s => %s\n", lhs, rhs)
		}
		b.WriteString(")\n")
	}

	return b.String(), nil
}

func formatGoModToken(s string) string {
	if s == "" || strings.Contains(s, "//") {
		return strconv.Quote(s)
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if c <= ' ' || c >= 0x7f || strings.IndexByte(`"`+"`"+`(),;#!`, c) >= 0 {
			return strconv.Quote(s)
		}
	}
	return s
}

func isLocalReplaceTarget(newPath, newVer string) bool {
	if newVer != "" || newPath == "" {
		return false
	}
	return true // 无版本号的 replace 右侧在 Go 中均为本地文件系统路径
}

// ---------- 纯 Go 标准库词法化 go.mod 解析器 ----------

type gmTokKind int

const (
	gmWord gmTokKind = iota
	gmLParen
	gmRParen
	gmArrow
	gmNewline
)

type gmToken struct {
	kind    gmTokKind
	val     string
	comment string
	line    int
}

func tokenizeGoMod(src string) ([]gmToken, error) {
	var toks []gmToken
	line := 1
	i := 0
	n := len(src)
	for i < n {
		c := src[i]
		if c == ' ' || c == '\t' || c == '\r' {
			i++
			continue
		}
		if c == '\n' {
			toks = append(toks, gmToken{kind: gmNewline, line: line})
			line++
			i++
			continue
		}
		if c == '/' && i+1 < n && src[i+1] == '/' {
			start := i + 2
			i += 2
			for i < n && src[i] != '\n' {
				i++
			}
			comment := strings.TrimSpace(src[start:i])
			toks = append(toks, gmToken{kind: gmNewline, comment: comment, line: line})
			if i < n && src[i] == '\n' {
				line++
				i++
			}
			continue
		}
		if c == '(' {
			toks = append(toks, gmToken{kind: gmLParen, val: "(", line: line})
			i++
			continue
		}
		if c == ')' {
			toks = append(toks, gmToken{kind: gmRParen, val: ")", line: line})
			i++
			continue
		}
		if c == '=' && i+1 < n && src[i+1] == '>' {
			toks = append(toks, gmToken{kind: gmArrow, val: "=>", line: line})
			i += 2
			continue
		}
		if c == '"' {
			start := i
			i++
			closed := false
			for i < n {
				if src[i] == '\\' && i+1 < n {
					i += 2
					continue
				}
				if src[i] == '\n' {
					return nil, fmt.Errorf("go.mod 第 %d 行存在未闭合双引号字符串", line)
				}
				if src[i] == '"' {
					i++
					closed = true
					break
				}
				i++
			}
			if !closed {
				return nil, fmt.Errorf("go.mod 第 %d 行存在未闭合双引号字符串", line)
			}
			unq, err := strconv.Unquote(src[start:i])
			if err != nil {
				return nil, fmt.Errorf("go.mod 第 %d 行非法双引号字符串: %w", line, err)
			}
			toks = append(toks, gmToken{kind: gmWord, val: unq, line: line})
			continue
		}
		if c == '`' {
			startLine := line
			i++
			start := i
			closed := false
			for i < n {
				if src[i] == '\n' {
					line++
				}
				if src[i] == '`' {
					val := src[start:i]
					i++
					closed = true
					toks = append(toks, gmToken{kind: gmWord, val: val, line: startLine})
					break
				}
				i++
			}
			if !closed {
				return nil, fmt.Errorf("go.mod 第 %d 行存在未闭合原始字符串", startLine)
			}
			continue
		}
		start := i
		for i < n {
			ch := src[i]
			if ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n' || ch == '(' || ch == ')' || ch == '"' || ch == '`' {
				break
			}
			if ch == '/' && i+1 < n && src[i+1] == '/' {
				break
			}
			if ch == '=' && i+1 < n && src[i+1] == '>' {
				break
			}
			i++
		}
		toks = append(toks, gmToken{kind: gmWord, val: src[start:i], line: line})
	}
	toks = append(toks, gmToken{kind: gmNewline, line: line})
	return toks, nil
}

func parseGoModText(src string) (parsedGoMod, error) {
	var out parsedGoMod
	toks, err := tokenizeGoMod(src)
	if err != nil {
		return out, err
	}

	i := 0
	n := len(toks)
	for i < n {
		if toks[i].kind == gmNewline {
			i++
			continue
		}
		if toks[i].kind == gmRParen {
			return out, fmt.Errorf("go.mod 第 %d 行存在多余的 ')'", toks[i].line)
		}
		if toks[i].kind != gmWord {
			return out, fmt.Errorf("go.mod 第 %d 行期望指令关键字，实际得到 %q", toks[i].line, toks[i].val)
		}
		dir := toks[i].val
		dirLine := toks[i].line
		i++

		// 括号块形式：dir ( ... )（支持紧贴 require(、Tab 分隔、单行括号块 require ( a v1.0.0 )）
		if i < n && toks[i].kind == gmLParen {
			i++
			closed := false
			for i < n {
				if toks[i].kind == gmNewline {
					i++
					continue
				}
				if toks[i].kind == gmRParen {
					i++
					closed = true
					break
				}
				var entry []gmToken
				entryLine := toks[i].line
				comment := ""
				for i < n && toks[i].kind != gmNewline && toks[i].kind != gmRParen {
					if toks[i].kind == gmLParen {
						return out, fmt.Errorf("go.mod 第 %d 行括号块内不允许嵌套 '('", toks[i].line)
					}
					entry = append(entry, toks[i])
					i++
				}
				if i < n && toks[i].kind == gmNewline {
					comment = toks[i].comment
					i++
				} else if i < n && toks[i].kind == gmRParen {
					// 单行括号块：检查 ')' 后面同行注释
					if i+1 < n && toks[i+1].kind == gmNewline {
						comment = toks[i+1].comment
					}
				}
				if err := applyGoModDirective(&out, dir, entry, comment, entryLine); err != nil {
					return out, err
				}
			}
			if !closed {
				return out, fmt.Errorf("go.mod 第 %d 行 %s 块缺少闭合 ')'", dirLine, dir)
			}
			continue
		}

		// 单行形式
		var entry []gmToken
		comment := ""
		for i < n && toks[i].kind != gmNewline {
			if toks[i].kind == gmLParen || toks[i].kind == gmRParen {
				return out, fmt.Errorf("go.mod 第 %d 行出现非法括号 %q", toks[i].line, toks[i].val)
			}
			entry = append(entry, toks[i])
			i++
		}
		if i < n && toks[i].kind == gmNewline {
			comment = toks[i].comment
			i++
		}
		if err := applyGoModDirective(&out, dir, entry, comment, dirLine); err != nil {
			return out, err
		}
	}
	return out, nil
}

func applyGoModDirective(out *parsedGoMod, dir string, entry []gmToken, comment string, line int) error {
	switch dir {
	case "go":
		if len(entry) != 1 || entry[0].kind != gmWord {
			return fmt.Errorf("go.mod 第 %d 行 go 指令格式无效", line)
		}
		out.GoVersion = entry[0].val
	case "require":
		if len(entry) != 2 || entry[0].kind != gmWord || entry[1].kind != gmWord {
			return fmt.Errorf("go.mod 第 %d 行 require 指令格式无效（期望 <module> <version>）", line)
		}
		out.Requires = append(out.Requires, goModRequire{
			Module:   entry[0].val,
			Version:  entry[1].val,
			Indirect: strings.Contains(comment, "indirect"),
		})
	case "replace":
		arrowIdx := -1
		for idx, tk := range entry {
			if tk.kind == gmArrow {
				if arrowIdx >= 0 {
					return fmt.Errorf("go.mod 第 %d 行 replace 指令包含多个 '=>'", line)
				}
				arrowIdx = idx
			} else if tk.kind != gmWord {
				return fmt.Errorf("go.mod 第 %d 行 replace 指令包含非法标记", line)
			}
		}
		if arrowIdx < 1 || arrowIdx > 2 || len(entry)-arrowIdx-1 < 1 || len(entry)-arrowIdx-1 > 2 {
			return fmt.Errorf("go.mod 第 %d 行 replace 指令格式无效（期望 <old> [ver] => <new> [ver]）", line)
		}
		rep := goModReplace{
			OldPath: entry[0].val,
			NewPath: entry[arrowIdx+1].val,
		}
		if arrowIdx == 2 {
			rep.OldVer = entry[1].val
		}
		if len(entry)-arrowIdx-1 == 2 {
			rep.NewVer = entry[arrowIdx+2].val
		}
		out.Replaces = append(out.Replaces, rep)
	}
	return nil
}

func copyHostGoDir(srcDir, dstDir string) (string, error) {
	if err := os.MkdirAll(dstDir, 0755); err != nil {
		return "", err
	}
	topPkgName := ""
	fset := token.NewFileSet()
	err := filepath.WalkDir(srcDir, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(srcDir, path)
		if err != nil {
			return err
		}
		if rel == "." {
			return nil
		}
		base := d.Name()
		if d.IsDir() {
			if base == ".git" || base == "testdata" {
				return filepath.SkipDir
			}
			return os.MkdirAll(filepath.Join(dstDir, rel), 0755)
		}
		if base == "go.mod" || base == "go.sum" || strings.HasSuffix(base, "_test.go") {
			return nil
		}
		isTop := !strings.Contains(filepath.ToSlash(rel), "/")
		if isTop && (strings.EqualFold(base, "dado_pkg_gen.go") || strings.EqualFold(base, "dado_bridge_gen.go")) {
			return fmt.Errorf("host/go/ 禁止自定义保留文件名 %s（该文件由 Dado 编译器自动生成）", base)
		}
		raw, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		if isTop && strings.HasSuffix(base, ".go") {
			f, pErr := parser.ParseFile(fset, path, raw, parser.PackageClauseOnly)
			if pErr != nil {
				return fmt.Errorf("解析 Go 源文件 %s 失败: %w", filepath.ToSlash(path), pErr)
			}
			if f.Name.Name == "main" {
				return fmt.Errorf("host/go/ 顶层源码 (%s) 禁止使用 package main，请改为非 main 包名以供桥接导入", filepath.ToSlash(path))
			}
			if topPkgName == "" {
				topPkgName = f.Name.Name
			} else if topPkgName != f.Name.Name {
				return fmt.Errorf("host/go/ 顶层存在多个不同的 Go 包名 (%s vs %s)", topPkgName, f.Name.Name)
			}
		}
		return os.WriteFile(filepath.Join(dstDir, rel), raw, 0644)
	})
	return topPkgName, err
}

func compareGoVersion(a, b string) int {
	pa := strings.Split(strings.TrimPrefix(a, "go"), ".")
	pb := strings.Split(strings.TrimPrefix(b, "go"), ".")
	n := len(pa)
	if len(pb) > n {
		n = len(pb)
	}
	for i := 0; i < n; i++ {
		sa, sb := "0", "0"
		if i < len(pa) && isASCIIUnsignedDigits(pa[i]) {
			sa = pa[i]
		}
		if i < len(pb) && isASCIIUnsignedDigits(pb[i]) {
			sb = pb[i]
		}
		if c := compareDecimalStrings(sa, sb); c != 0 {
			return c
		}
	}
	return 0
}

// compareSemver 严格按 SemVer 2.0.0 规范比较版本（无整数溢出、正确处理含 '-' 的非数字预发布段）
func compareSemver(a, b string) int {
	pa := parseSemver(a)
	pb := parseSemver(b)
	if c := compareDecimalStrings(pa.major, pb.major); c != 0 {
		return c
	}
	if c := compareDecimalStrings(pa.minor, pb.minor); c != 0 {
		return c
	}
	if c := compareDecimalStrings(pa.patch, pb.patch); c != 0 {
		return c
	}
	if pa.pre == "" && pb.pre == "" {
		return 0
	}
	if pa.pre == "" {
		return 1
	}
	if pb.pre == "" {
		return -1
	}
	sa := strings.Split(pa.pre, ".")
	sb := strings.Split(pb.pre, ".")
	n := len(sa)
	if len(sb) < n {
		n = len(sb)
	}
	for i := 0; i < n; i++ {
		if sa[i] == sb[i] {
			continue
		}
		numA := isASCIIUnsignedDigits(sa[i])
		numB := isASCIIUnsignedDigits(sb[i])
		switch {
		case numA && numB:
			return compareDecimalStrings(sa[i], sb[i])
		case numA:
			return -1
		case numB:
			return 1
		default:
			return strings.Compare(sa[i], sb[i])
		}
	}
	return cmpInt(len(sa), len(sb))
}

type semverParts struct {
	major string
	minor string
	patch string
	pre   string
}

func parseSemver(v string) semverParts {
	s := strings.TrimPrefix(strings.TrimSpace(v), "v")
	if idx := strings.IndexByte(s, '+'); idx >= 0 {
		s = s[:idx]
	}
	var pre string
	if idx := strings.IndexByte(s, '-'); idx >= 0 {
		pre = s[idx+1:]
		s = s[:idx]
	}
	nums := strings.Split(s, ".")
	p := semverParts{major: "0", minor: "0", patch: "0", pre: pre}
	if len(nums) >= 1 && isASCIIUnsignedDigits(nums[0]) {
		p.major = nums[0]
	}
	if len(nums) >= 2 && isASCIIUnsignedDigits(nums[1]) {
		p.minor = nums[1]
	}
	if len(nums) >= 3 && isASCIIUnsignedDigits(nums[2]) {
		p.patch = nums[2]
	}
	return p
}

func isASCIIUnsignedDigits(s string) bool {
	if s == "" {
		return false
	}
	for i := 0; i < len(s); i++ {
		if s[i] < '0' || s[i] > '9' {
			return false
		}
	}
	return true
}

func compareDecimalStrings(a, b string) int {
	a = strings.TrimLeft(a, "0")
	b = strings.TrimLeft(b, "0")
	if a == "" {
		a = "0"
	}
	if b == "" {
		b = "0"
	}
	if len(a) != len(b) {
		return cmpInt(len(a), len(b))
	}
	return strings.Compare(a, b)
}

func cmpInt(a, b int) int {
	if a < b {
		return -1
	}
	if a > b {
		return 1
	}
	return 0
}
