package loader

import (
	"dado/internal/ast"
	"dado/internal/parser"
	"dado/internal/stdlib"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"unicode"
)

const (
	PkgStdlib = "stdlib"
	PkgMain   = "main"
)

// PackageInfo 描述单个包（stdlib / main / 外部依赖）的元信息、直接依赖图与本地别名表
type PackageInfo struct {
	ID           string                       // "stdlib" | "main" | "dep:<name>"
	Name         string                       // 逻辑包名（main / stdlib / 依赖名）
	RootDir      string                       // 包根目录
	SourceSpec   string                       // "path:..." | "git:<url>@<ref>" | "local:deps/<name>" | "main" | "stdlib"
	CanonicalSrc string                       // 规范化来源键（菱形合并与版本冲突检查用）
	GitCommit    string                       // git 依赖精确 40 位 commit SHA
	ManifestUnit *ast.Unit                    // 该包根目录的 dado.dado（若有）
	Deps         map[string]string            // 直接依赖本地名 -> 目标 PackageID
	DepSpecs     map[string]string            // 直接依赖本地名 -> 原始来源声明
	Aliases      map[string]string            // "local_area.local_name" -> "<dep_name>::area.name"
	Bridges      map[string]map[string]string // target -> bridgeFullName -> hostSymbol
	UnitsByName  map[string]*ast.Unit         // 该包自身定义的单元（FullName -> Unit）
}

type Program struct {
	RootDir      string
	ManifestUnit *ast.Unit // 主项目根目录唯一清单 dado.dado（仅构建/工具期读取，不进入业务单元表）
	Units        []*ast.Unit
	ByID         map[ast.UnitID]*ast.Unit // 全局规范主键：(PackageID, FullName) -> Unit
	ByName       map[string]*ast.Unit     // 便捷索引（stdlib + main）
	Packages     map[string]*PackageInfo  // PackageID -> PackageInfo
	PackageOrder []string                 // 确定性包序：stdlib, dep:..., main
	LockPath     string                   // <root>/dado.lock.dado
	LockData     *LockFile                // 已加载的 dado.lock.dado（若有）
	HasExtDeps   bool                     // 主项目是否在 dado.dado 中声明了外部 deps
}

type ResolveKind int

const (
	ResolveNotFound ResolveKind = iota
	ResolveSelf
	ResolveAlias
	ResolveStdlib
	ResolveDirectDep
	ResolveLockedDep
	ResolveAmbiguous
	ResolveInternalForbidden
)

type ResolveOutcome struct {
	Kind       ResolveKind
	Unit       *ast.Unit
	DepName    string   // 当来自外部依赖时，记录命中的直接依赖名
	Candidates []string // ResolveAmbiguous 时的候选依赖名列表（已排序）
}

// DepNameOf 返回 PackageID 对应的外部依赖名（"dep:foo" -> "foo"；main/stdlib 返回 ""）
func DepNameOf(pkgID string) string {
	if strings.HasPrefix(pkgID, "dep:") {
		return strings.TrimPrefix(pkgID, "dep:")
	}
	return ""
}

// ResolveInPkg 在指定包 fromPkgID 内部按规范 4.2 的 3 级作用域顺序解析 area.name：
// 1. 当前包自身定义的单元；
// 2. 当前包 dado.dado 的显式 aliases；
// 3. stdlib 与当前包直接声明的 deps（多个候选时先查主项目 dado.lock.dado 锁定表，否则报按需冲突）。
func (p *Program) ResolveInPkg(fromPkgID, fullName string) ResolveOutcome {
	if p == nil {
		return ResolveOutcome{Kind: ResolveNotFound}
	}
	if fromPkgID == "" {
		fromPkgID = PkgMain
	}
	pkg := p.Packages[fromPkgID]

	// 1. 当前包自身定义的单元
	if pkg != nil {
		if u, ok := pkg.UnitsByName[fullName]; ok {
			return ResolveOutcome{Kind: ResolveSelf, Unit: u}
		}
	}

	// 2. 当前包 dado.dado 显式声明的 aliases（"local_area.local_name": "dep_name::area.name"）
	if pkg != nil && len(pkg.Aliases) > 0 {
		if targetSpec, ok := pkg.Aliases[fullName]; ok {
			depName, targetName, valid := ParseDepSymbol(targetSpec)
			if valid {
				if depPkgID, hasDep := pkg.Deps[depName]; hasDep {
					if u, exists := p.ByID[ast.UnitID{PackageID: depPkgID, FullName: targetName}]; exists && u.Kind != ast.UnitTest {
						if u.Area == "internal" {
							return ResolveOutcome{Kind: ResolveInternalForbidden, Unit: u, DepName: depName, Candidates: []string{depName}}
						}
						return ResolveOutcome{Kind: ResolveAlias, Unit: u, DepName: depName}
					}
				}
			}
			// alias 存在但目标无效，交由 checker manifest 校验报错，不静默回退到其他依赖
			return ResolveOutcome{Kind: ResolveNotFound}
		}
	}

	// 3a. 内置标准库 stdlib（规矩 C 保证全局唯一不被外部覆盖；stdlib 内部 src/internal/ 仅对 stdlib 自身可见）
	var stdlibInternal *ast.Unit
	if u, ok := p.ByID[ast.UnitID{PackageID: PkgStdlib, FullName: fullName}]; ok {
		if u.Area != "internal" || fromPkgID == PkgStdlib {
			return ResolveOutcome{Kind: ResolveStdlib, Unit: u}
		}
		stdlibInternal = u
	}

	// 3b. 当前包直接声明的 deps（外部库绝不可见 main 或其未声明的兄弟依赖）
	if pkg == nil || len(pkg.Deps) == 0 {
		if stdlibInternal != nil {
			return ResolveOutcome{Kind: ResolveInternalForbidden, Unit: stdlibInternal, DepName: "stdlib", Candidates: []string{"stdlib"}}
		}
		return ResolveOutcome{Kind: ResolveNotFound}
	}
	depNames := make([]string, 0, len(pkg.Deps))
	for dn := range pkg.Deps {
		depNames = append(depNames, dn)
	}
	sort.Strings(depNames)

	type depCand struct {
		depName string
		unit    *ast.Unit
	}
	var cands []depCand
	var internalDeps []string
	for _, dn := range depNames {
		depPkgID := pkg.Deps[dn]
		if u, ok := p.ByID[ast.UnitID{PackageID: depPkgID, FullName: fullName}]; ok && u.Kind != ast.UnitTest {
			if u.Area == "internal" {
				internalDeps = append(internalDeps, dn)
				continue
			}
			cands = append(cands, depCand{depName: dn, unit: u})
		}
	}
	if len(cands) == 0 {
		if len(internalDeps) > 0 {
			return ResolveOutcome{Kind: ResolveInternalForbidden, DepName: internalDeps[0], Candidates: internalDeps}
		}
		if stdlibInternal != nil {
			return ResolveOutcome{Kind: ResolveInternalForbidden, Unit: stdlibInternal, DepName: "stdlib", Candidates: []string{"stdlib"}}
		}
		return ResolveOutcome{Kind: ResolveNotFound}
	}
	if len(cands) == 1 {
		return ResolveOutcome{Kind: ResolveDirectDep, Unit: cands[0].unit, DepName: cands[0].depName}
	}

	// 多个直接依赖均提供该符号：主项目优先查 dado.lock.dado 锁定映射（保证新增依赖不破坏既有代码）
	if fromPkgID == PkgMain && p.LockData != nil {
		if lockedTarget, ok := p.LockData.Symbols[fullName]; ok {
			lockDep, lockSym, valid := ParseDepSymbol(lockedTarget)
			if valid && lockSym == fullName {
				for _, c := range cands {
					if c.depName == lockDep {
						return ResolveOutcome{Kind: ResolveLockedDep, Unit: c.unit, DepName: c.depName}
					}
				}
			}
		}
	}

	candNames := make([]string, len(cands))
	for i, c := range cands {
		candNames[i] = c.depName
	}
	return ResolveOutcome{Kind: ResolveAmbiguous, Candidates: candNames}
}

// ParseDepSymbol 解析 "<dep_name>::<area>.<name>" 形式的跨库符号引用
func ParseDepSymbol(spec string) (depName, fullName string, ok bool) {
	idx := strings.Index(spec, "::")
	if idx <= 0 || idx+2 >= len(spec) {
		return "", "", false
	}
	depName = strings.TrimSpace(spec[:idx])
	fullName = strings.TrimSpace(spec[idx+2:])
	dot := strings.Index(fullName, ".")
	if depName == "" || dot <= 0 || dot == len(fullName)-1 || strings.Contains(fullName[dot+1:], ".") {
		return "", "", false
	}
	return depName, fullName, true
}

// ParseCallersTarget 解析 dado callers 目标：支持 2 段单元 (<area.name>) 与 3 段成员 (<area.Type.field> / <area.Enum.Variant>)，
// 两者均支持可选 "<dep>::" 前缀；4 段及以上或非法格式返回清晰错误提示（次中层规范 4.2）。
func ParseCallersTarget(spec string) (depName, unitFullName, member string, segments int, errMsg string) {
	raw := strings.TrimSpace(spec)
	if raw == "" {
		return "", "", "", 0, "目标不能为空；期望 <area.name> 或 <area.Type.field> / <area.Enum.Variant>"
	}
	rest := raw
	if idx := strings.Index(raw, "::"); idx >= 0 {
		depName = strings.TrimSpace(raw[:idx])
		rest = strings.TrimSpace(raw[idx+2:])
		if depName == "" || rest == "" || strings.Contains(rest, "::") {
			return "", "", "", 0, fmt.Sprintf("目标 %q 的跨库前缀格式无效；期望 <dep>::<area.name> 或 <dep>::<area.Type.member>", spec)
		}
	}
	parts := strings.Split(rest, ".")
	for _, p := range parts {
		if strings.TrimSpace(p) == "" {
			return "", "", "", 0, fmt.Sprintf("目标 %q 包含空路径段；期望 <area.name> 或 <area.Type.field> / <area.Enum.Variant>", spec)
		}
	}
	switch len(parts) {
	case 2:
		return depName, parts[0] + "." + parts[1], "", 2, ""
	case 3:
		return depName, parts[0] + "." + parts[1], parts[2], 3, ""
	default:
		if len(parts) >= 4 {
			return "", "", "", len(parts), fmt.Sprintf("目标 %q 包含 %d 段路径；dado callers 仅支持 2 段单元（<area.name>）或 3 段成员（<area.Type.field> / <area.Enum.Variant>）", spec, len(parts))
		}
		return "", "", "", len(parts), fmt.Sprintf("目标 %q 格式无效；期望 <area.name> 或 <area.Type.field> / <area.Enum.Variant>", spec)
	}
}

// MainDepConflicts 返回主项目直接依赖中存在多候选且未被主项目自身/aliases/lock 消歧的同名符号集合（供 dado find 标 [冲突]）
func (p *Program) MainDepConflicts() map[string][]string {
	conflicts := make(map[string][]string)
	mainPkg := p.Packages[PkgMain]
	if mainPkg == nil || len(mainPkg.Deps) < 2 {
		return conflicts
	}
	byName := make(map[string][]string)
	depNames := make([]string, 0, len(mainPkg.Deps))
	for dn := range mainPkg.Deps {
		depNames = append(depNames, dn)
	}
	sort.Strings(depNames)
	for _, dn := range depNames {
		depPkg := p.Packages[mainPkg.Deps[dn]]
		if depPkg == nil {
			continue
		}
		for full, u := range depPkg.UnitsByName {
			if u.Kind == ast.UnitTest || u.Area == "internal" {
				continue
			}
			byName[full] = append(byName[full], dn)
		}
	}
	for full, dns := range byName {
		if len(dns) < 2 {
			continue
		}
		if _, owned := mainPkg.UnitsByName[full]; owned {
			continue
		}
		if _, aliased := mainPkg.Aliases[full]; aliased {
			continue
		}
		if p.LockData != nil {
			if lockedTarget, locked := p.LockData.Symbols[full]; locked {
				if lockDep, lockSym, valid := ParseDepSymbol(lockedTarget); valid && lockSym == full {
					stillPresent := false
					for _, dn := range dns {
						if dn == lockDep {
							stillPresent = true
							break
						}
					}
					if stillPresent {
						continue
					}
				}
			}
		}
		conflicts[full] = dns
	}
	return conflicts
}

// MainAliasesForUnit 返回主项目 dado.dado 中指向目标单元的所有本地别名列表（已排序）
func (p *Program) MainAliasesForUnit(target ast.UnitID) []string {
	mainPkg := p.Packages[PkgMain]
	if mainPkg == nil || len(mainPkg.Aliases) == 0 {
		return nil
	}
	var out []string
	for localName, spec := range mainPkg.Aliases {
		depName, fullName, ok := ParseDepSymbol(spec)
		if !ok {
			continue
		}
		if depPkgID, exists := mainPkg.Deps[depName]; exists && depPkgID == target.PackageID && fullName == target.FullName {
			out = append(out, localName)
		}
	}
	sort.Strings(out)
	return out
}

// LoadProject 依次加载内置 stdlib、主项目 dado.dado 声明的 path:/git: 依赖（含菱形去重与循环/冲突拦截）、
// 兼容旧式 deps/<dep>/src 目录与主项目 src/，全程使用规范主键 UnitID = (PackageID, FullName)。
func LoadProject(rootDir string) (*Program, []string) {
	prog := &Program{
		RootDir:  rootDir,
		ByID:     make(map[ast.UnitID]*ast.Unit),
		ByName:   make(map[string]*ast.Unit),
		Packages: make(map[string]*PackageInfo),
		LockPath: filepath.Join(rootDir, "dado.lock.dado"),
	}

	dl := &depLoader{
		prog:        prog,
		cacheRoot:   filepath.Join(rootDir, ".dado", "cache", "git"),
		stdlibNames: make(map[string]string),
		byCanonSrc:  make(map[string]*PackageInfo),
		byDepName:   make(map[string]*PackageInfo),
		byGitURL:    make(map[string]*PackageInfo),
	}

	// 1. 加载内置标准库 stdlib（PackageID = "stdlib"）
	stdPkg := &PackageInfo{
		ID:          PkgStdlib,
		Name:        "stdlib",
		SourceSpec:  "stdlib",
		UnitsByName: make(map[string]*ast.Unit),
		Deps:        make(map[string]string),
		Aliases:     make(map[string]string),
		Bridges:     make(map[string]map[string]string),
	}
	prog.Packages[PkgStdlib] = stdPkg
	prog.PackageOrder = append(prog.PackageOrder, PkgStdlib)

	var stdFiles []string
	_ = fs.WalkDir(stdlib.FS, "src", func(path string, d fs.DirEntry, err error) error {
		if err == nil && !d.IsDir() && strings.HasSuffix(d.Name(), ".dado") {
			stdFiles = append(stdFiles, path)
		}
		return nil
	})
	sort.Strings(stdFiles)
	for _, relPath := range stdFiles {
		raw, err := stdlib.FS.ReadFile(relPath)
		if err != nil {
			dl.errs = append(dl.errs, fmt.Sprintf("stdlib/%s: 读取失败: %v", relPath, err))
			continue
		}
		displayPath := "stdlib/" + relPath
		src := string(raw)
		unit, parseErrs := parser.ParseFile(displayPath, src)
		dl.errs = append(dl.errs, parseErrs...)
		if unit == nil {
			continue
		}
		unit.Source = src
		dl.registerUnit(stdPkg, unit, displayPath)
	}

	// 2. 预加载主项目 dado.dado 与可选 dado.lock.dado
	mainPkg := &PackageInfo{
		ID:           PkgMain,
		Name:         "main",
		RootDir:      rootDir,
		SourceSpec:   "main",
		CanonicalSrc: canonicalPathKey(rootDir),
		Deps:         make(map[string]string),
		DepSpecs:     make(map[string]string),
		Aliases:      make(map[string]string),
		Bridges:      make(map[string]map[string]string),
		UnitsByName:  make(map[string]*ast.Unit),
	}

	mUnit, mErrs := loadManifestFile(rootDir)
	dl.errs = append(dl.errs, mErrs...)
	if mUnit != nil {
		mUnit.PackageID = PkgMain
		prog.ManifestUnit = mUnit
		mainPkg.ManifestUnit = mUnit
		qm := extractQuickManifest(mUnit)
		mainPkg.DepSpecs = qm.Deps
		mainPkg.Aliases = qm.Aliases
		mainPkg.Bridges = qm.Bridges
		if len(qm.Deps) > 0 {
			prog.HasExtDeps = true
		}
	}

	if st, err := os.Stat(prog.LockPath); err == nil && !st.IsDir() {
		lf, lErrs := ParseLockFile(prog.LockPath)
		dl.errs = append(dl.errs, lErrs...)
		prog.LockData = lf
	}

	// 3. 递归加载 dado.dado 声明的外部依赖（将主项目自身压入 visiting 栈以拦截间接回指主项目的包级循环）
	dl.visiting = []string{mainPkg.CanonicalSrc}
	dl.visitingNames = []string{"main"}
	depNames := make([]string, 0, len(mainPkg.DepSpecs))
	for dn := range mainPkg.DepSpecs {
		depNames = append(depNames, dn)
	}
	sort.Strings(depNames)
	for _, dn := range depNames {
		if depPkgID, ok := dl.loadDep(mainPkg, dn, mainPkg.DepSpecs[dn]); ok {
			mainPkg.Deps[dn] = depPkgID
		}
	}
	dl.visiting = nil
	dl.visitingNames = nil

	// 4. 向后兼容旧式本地目录 <root>/deps/<depName>/src/（若未在 dado.dado deps 中显式声明）
	depsDir := filepath.Join(rootDir, "deps")
	if entries, err := os.ReadDir(depsDir); err == nil {
		sort.Slice(entries, func(i, j int) bool { return entries[i].Name() < entries[j].Name() })
		for _, dep := range entries {
			if !dep.IsDir() {
				continue
			}
			dn := dep.Name()
			if _, declared := mainPkg.Deps[dn]; declared {
				continue
			}
			depRoot := filepath.Join(depsDir, dn)
			depSrc := filepath.Join(depRoot, "src")
			if info, err := os.Stat(depSrc); err != nil || !info.IsDir() {
				continue
			}
			canonSrc := canonicalPathKey(depRoot)
			pkgID := "dep:" + dn
			if existing, exists := prog.Packages[pkgID]; exists {
				if existing.CanonicalSrc != canonSrc {
					dl.errs = append(dl.errs, fmt.Sprintf("%s: [DEP_VERSION_CONFLICT] 本地目录依赖 %q (%s) 与已加载的传递依赖 %q (%s) 同名但来源不同", depRoot, dn, canonSrc, existing.Name, existing.CanonicalSrc))
				} else {
					mainPkg.Deps[dn] = existing.ID
				}
				continue
			}
			if existing, exists := dl.byDepName[dn]; exists {
				if existing.CanonicalSrc != canonSrc {
					dl.errs = append(dl.errs, fmt.Sprintf("%s: [DEP_VERSION_CONFLICT] 本地目录依赖 %q (%s) 与已加载的传递依赖 %q (%s) 同名但来源不同", depRoot, dn, canonSrc, existing.Name, existing.CanonicalSrc))
				} else {
					mainPkg.Deps[dn] = existing.ID
				}
				continue
			}
			if existing, exists := dl.byCanonSrc[canonSrc]; exists {
				mainPkg.Deps[dn] = existing.ID
				continue
			}
			pkg := &PackageInfo{
				ID:           pkgID,
				Name:         dn,
				RootDir:      depRoot,
				SourceSpec:   "local:deps/" + dn,
				CanonicalSrc: canonSrc,
				Deps:         make(map[string]string),
				DepSpecs:     make(map[string]string),
				Aliases:      make(map[string]string),
				Bridges:      make(map[string]map[string]string),
				UnitsByName:  make(map[string]*ast.Unit),
			}
			depUnits, depErrs := loadSrcDir(depSrc)
			dl.errs = append(dl.errs, depErrs...)
			for _, u := range depUnits {
				dl.registerUnit(pkg, u, u.File)
			}
			prog.Packages[pkgID] = pkg
			prog.PackageOrder = append(prog.PackageOrder, pkgID)
			dl.byCanonSrc[canonSrc] = pkg
			dl.byDepName[dn] = pkg
			mainPkg.Deps[dn] = pkgID
		}
	}

	// 5. 加载主项目 <root>/src/<area>/<name>.dado（PackageID = "main"）
	prog.Packages[PkgMain] = mainPkg
	prog.PackageOrder = append(prog.PackageOrder, PkgMain)

	srcDir := filepath.Join(rootDir, "src")
	info, err := os.Stat(srcDir)
	if err != nil || !info.IsDir() {
		return prog, append(dl.errs, fmt.Sprintf("找不到源码目录: %s", srcDir))
	}
	mainUnits, mainErrs := loadSrcDir(srcDir)
	dl.errs = append(dl.errs, mainErrs...)
	for _, u := range mainUnits {
		dl.registerUnit(mainPkg, u, u.File)
	}

	return prog, dl.errs
}

// LoadEmbeddedProject 从内嵌 fs.FS（含 stdlib + fs 内的 src/*/*.dado）直接加载内存项目（供内嵌纯 Dado 转译器使用）
func LoadEmbeddedProject(fsys fs.FS) (*Program, []string) {
	prog := &Program{
		ByID:     make(map[ast.UnitID]*ast.Unit),
		ByName:   make(map[string]*ast.Unit),
		Packages: make(map[string]*PackageInfo),
	}
	dl := &depLoader{
		prog:        prog,
		stdlibNames: make(map[string]string),
		byCanonSrc:  make(map[string]*PackageInfo),
		byDepName:   make(map[string]*PackageInfo),
		byGitURL:    make(map[string]*PackageInfo),
	}
	stdPkg := &PackageInfo{
		ID:          PkgStdlib,
		Name:        "stdlib",
		SourceSpec:  "stdlib",
		UnitsByName: make(map[string]*ast.Unit),
		Deps:        make(map[string]string),
		Aliases:     make(map[string]string),
		Bridges:     make(map[string]map[string]string),
	}
	prog.Packages[PkgStdlib] = stdPkg
	prog.PackageOrder = append(prog.PackageOrder, PkgStdlib)

	loadFSInto := func(targetFS fs.FS, prefix string, pkg *PackageInfo) {
		var files []string
		_ = fs.WalkDir(targetFS, "src", func(path string, d fs.DirEntry, err error) error {
			if err == nil && !d.IsDir() && strings.HasSuffix(d.Name(), ".dado") {
				files = append(files, path)
			}
			return nil
		})
		sort.Strings(files)
		for _, relPath := range files {
			raw, err := fs.ReadFile(targetFS, relPath)
			if err != nil {
				dl.errs = append(dl.errs, fmt.Sprintf("%s%s: 读取失败: %v", prefix, relPath, err))
				continue
			}
			displayPath := prefix + relPath
			src := string(raw)
			unit, parseErrs := parser.ParseFile(displayPath, src)
			dl.errs = append(dl.errs, parseErrs...)
			if unit == nil {
				continue
			}
			unit.Source = src
			dl.registerUnit(pkg, unit, displayPath)
		}
	}

	loadFSInto(stdlib.FS, "stdlib/", stdPkg)

	mainPkg := &PackageInfo{
		ID:          PkgMain,
		Name:        "main",
		SourceSpec:  "embedded",
		UnitsByName: make(map[string]*ast.Unit),
		Deps:        make(map[string]string),
		Aliases:     make(map[string]string),
		Bridges:     make(map[string]map[string]string),
	}
	prog.Packages[PkgMain] = mainPkg
	prog.PackageOrder = append(prog.PackageOrder, PkgMain)

	loadFSInto(fsys, "compiler_go/", mainPkg)
	return prog, dl.errs
}

func loadSrcDir(srcDir string) ([]*ast.Unit, []string) {
	var files []string
	var errs []string
	walkErr := filepath.WalkDir(srcDir, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if !d.IsDir() && strings.HasSuffix(d.Name(), ".dado") {
			files = append(files, path)
		}
		return nil
	})
	if walkErr != nil {
		return nil, []string{fmt.Sprintf("扫描源码目录失败: %v", walkErr)}
	}
	sort.Strings(files)

	var units []*ast.Unit
	for _, fullPath := range files {
		rel, err := filepath.Rel(srcDir, fullPath)
		if err != nil {
			errs = append(errs, fmt.Sprintf("%s: 计算相对路径失败: %v", fullPath, err))
			continue
		}
		parts := strings.Split(filepath.ToSlash(rel), "/")
		if len(parts) != 2 {
			errs = append(errs, fmt.Sprintf("%s: [PATH_MAPPING] 文件必须严格位于 src/<area>/<name>.dado（当前路径: src/%s）", fullPath, filepath.ToSlash(rel)))
			continue
		}
		dirArea := parts[0]
		fileBase := strings.TrimSuffix(parts[1], ".dado")

		raw, err := os.ReadFile(fullPath)
		if err != nil {
			errs = append(errs, fmt.Sprintf("%s: 读取失败: %v", fullPath, err))
			continue
		}

		src := string(raw)
		unit, parseErrs := parser.ParseFile(fullPath, src)
		errs = append(errs, parseErrs...)
		if unit == nil {
			continue
		}
		unit.Source = src

		if unit.Area != dirArea {
			errs = append(errs, fmt.Sprintf("%s: [PATH_MAPPING] 声明领域 %q 与目录名 %q 不一致", fullPath, unit.Area, dirArea))
		}
		if !matchFileAndUnitName(unit.Kind, fileBase, unit.Name) {
			errs = append(errs, fmt.Sprintf("%s: [PATH_MAPPING] 声明名称 %q 与文件名 %q 不一致", fullPath, unit.Name, fileBase))
		}
		units = append(units, unit)
	}
	return units, errs
}

// matchFileAndUnitName 校验文件名与单元名一致：
// type 允许 snake_case 文件名映射到 PascalCase 类型名（如 box.dado <-> Box，user_info.dado <-> UserInfo）
func matchFileAndUnitName(kind ast.UnitKind, fileBase, unitName string) bool {
	if fileBase == unitName {
		return true
	}
	if kind == ast.UnitType {
		snake := toSnakeCase(unitName)
		return strings.EqualFold(fileBase, unitName) || snake == fileBase || snake+"_type" == fileBase
	}
	return false
}

func toSnakeCase(s string) string {
	var b strings.Builder
	for i, r := range s {
		if unicode.IsUpper(r) {
			if i > 0 {
				b.WriteByte('_')
			}
			b.WriteRune(unicode.ToLower(r))
		} else {
			b.WriteRune(r)
		}
	}
	return b.String()
}
