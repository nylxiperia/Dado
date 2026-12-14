package loader

import (
	"crypto/sha256"
	"dado/internal/ast"
	"dado/internal/parser"
	"encoding/hex"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
)

type quickManifest struct {
	Deps    map[string]string
	Aliases map[string]string
	Bridges map[string]map[string]string
}

func extractQuickManifest(u *ast.Unit) *quickManifest {
	qm := &quickManifest{
		Deps:    make(map[string]string),
		Aliases: make(map[string]string),
		Bridges: make(map[string]map[string]string),
	}
	if u == nil || u.DataExpr == nil {
		return qm
	}
	rec, ok := u.DataExpr.(*ast.RecordLit)
	if !ok {
		return qm
	}
	for _, f := range rec.Fields {
		switch f.Name {
		case "deps":
			if m, ok := f.Value.(*ast.MapLit); ok {
				for _, en := range m.Entries {
					ks, ok1 := evalLiteralStr(en.Key)
					vs, ok2 := evalLiteralStr(en.Value)
					if ok1 && ok2 {
						qm.Deps[ks] = vs
					}
				}
			}
		case "aliases":
			if m, ok := f.Value.(*ast.MapLit); ok {
				for _, en := range m.Entries {
					ks, ok1 := evalLiteralStr(en.Key)
					vs, ok2 := evalLiteralStr(en.Value)
					if ok1 && ok2 {
						qm.Aliases[ks] = vs
					}
				}
			}
		case "bridges":
			if outer, ok := f.Value.(*ast.MapLit); ok {
				for _, te := range outer.Entries {
					outerKey, ok1 := evalLiteralStr(te.Key)
					inner, ok2 := te.Value.(*ast.MapLit)
					if !ok1 || !ok2 {
						continue
					}
					bm := make(map[string]string)
					for _, be := range inner.Entries {
						bk, ok3 := evalLiteralStr(be.Key)
						bv, ok4 := evalLiteralStr(be.Value)
						if ok3 && ok4 {
							bm[bk] = bv
						}
					}
					if strings.Contains(outerKey, ".") {
						hostName := strings.TrimSpace(bm["host"])
						funcName := strings.TrimSpace(bm["func"])
						if hostName != "" {
							if qm.Bridges[hostName] == nil {
								qm.Bridges[hostName] = make(map[string]string)
							}
							qm.Bridges[hostName][outerKey] = funcName
						}
					} else {
						if qm.Bridges[outerKey] == nil {
							qm.Bridges[outerKey] = make(map[string]string)
						}
						for bk, bv := range bm {
							qm.Bridges[outerKey][bk] = bv
						}
					}
				}
			}
		}
	}
	return qm
}

func evalLiteralStr(e ast.Expr) (string, bool) {
	switch x := e.(type) {
	case *ast.StrLit:
		return x.Value, true
	case *ast.BinaryExpr:
		if x.Op == "+" {
			l, ok1 := evalLiteralStr(x.Left)
			r, ok2 := evalLiteralStr(x.Right)
			if ok1 && ok2 {
				return l + r, true
			}
		}
	}
	return "", false
}

func loadManifestFile(pkgDir string) (*ast.Unit, []string) {
	manifestPath := filepath.Join(pkgDir, "dado.dado")
	st, err := os.Stat(manifestPath)
	if err != nil || st.IsDir() {
		return nil, nil
	}
	raw, rerr := os.ReadFile(manifestPath)
	if rerr != nil {
		return nil, []string{fmt.Sprintf("%s: 读取项目清单失败: %v", manifestPath, rerr)}
	}
	src := string(raw)
	mUnit, parseErrs := parser.ParseFile(manifestPath, src)
	if mUnit != nil {
		mUnit.Source = src
		if mUnit.Kind != ast.UnitData || mUnit.FullName() != "dado.manifest" {
			parseErrs = append(parseErrs, fmt.Sprintf("%s: [INVALID_MANIFEST] 项目根目录清单 dado.dado 必须声明为 data dado.manifest", manifestPath))
			return nil, parseErrs
		}
	}
	return mUnit, parseErrs
}

func canonicalPathKey(p string) string {
	abs, err := filepath.Abs(p)
	if err == nil {
		p = abs
	}
	if real, err := filepath.EvalSymlinks(p); err == nil {
		p = real
	}
	p = filepath.ToSlash(filepath.Clean(p))
	if runtime.GOOS == "windows" {
		p = strings.ToLower(p)
	}
	return "path:" + p
}

func normalizeGitURL(u string) string {
	u = strings.TrimSpace(u)
	u = strings.TrimSuffix(u, "/")
	u = strings.TrimSuffix(u, ".git")
	if runtime.GOOS == "windows" && strings.HasPrefix(strings.ToLower(u), "file://") {
		u = strings.ToLower(u)
	}
	return u
}

func resolveGitDep(cacheRoot, rawSpec string) (localDir, canonURL, commitSHA string, err error) {
	body := strings.TrimPrefix(rawSpec, "git:")
	atIdx := strings.LastIndex(body, "@")
	if atIdx <= 0 || atIdx == len(body)-1 {
		return "", "", "", fmt.Errorf("[INVALID_DEP_SPEC] git 依赖 %q 必须使用 git:<url>@<ref> 格式", rawSpec)
	}
	repoURL := strings.TrimSpace(body[:atIdx])
	ref := strings.TrimSpace(body[atIdx+1:])
	if repoURL == "" || strings.HasPrefix(repoURL, "-") || ref == "" || strings.HasPrefix(ref, "-") {
		return "", "", "", fmt.Errorf("[INVALID_DEP_SPEC] git 依赖 %q 包含非法的空字段或以 '-' 开头的参数", rawSpec)
	}
	canonURL = "git:" + normalizeGitURL(repoURL)

	h := sha256.Sum256([]byte(canonURL + "@" + ref))
	dirName := hex.EncodeToString(h[:8])
	localDir = filepath.Join(cacheRoot, dirName)

	if _, stErr := os.Stat(filepath.Join(localDir, ".git")); stErr != nil {
		if mkErr := os.MkdirAll(filepath.Dir(localDir), 0755); mkErr != nil {
			return "", "", "", fmt.Errorf("创建 git 依赖缓存目录失败: %w", mkErr)
		}
		cmd := exec.Command("git", "clone", "--quiet", "--", repoURL, localDir)
		if out, cErr := cmd.CombinedOutput(); cErr != nil {
			return "", "", "", fmt.Errorf("拉取 git 依赖 %q 失败: %v (%s)", rawSpec, cErr, strings.TrimSpace(string(out)))
		}
	} else {
		fetchCmd := exec.Command("git", "-C", localDir, "fetch", "--quiet", "--tags", "origin")
		_, _ = fetchCmd.CombinedOutput()
	}

	// 优先以分离头指针检出远程跟踪分支 origin/<ref>（避免缓存目录停留在旧本地分支），若不存在再回退检出 tag/SHA
	checkedOut := false
	var lastOut []byte
	var lastErr error
	verifyRemote := exec.Command("git", "-C", localDir, "rev-parse", "--verify", "--quiet", "refs/remotes/origin/"+ref)
	if verifyRemote.Run() == nil {
		coRemote := exec.Command("git", "-C", localDir, "checkout", "--quiet", "--detach", "origin/"+ref)
		if out, cErr := coRemote.CombinedOutput(); cErr == nil {
			checkedOut = true
		} else {
			lastOut, lastErr = out, cErr
		}
	}
	if !checkedOut {
		coCmd := exec.Command("git", "-C", localDir, "checkout", "--quiet", "--detach", ref)
		if out, cErr := coCmd.CombinedOutput(); cErr != nil {
			if lastErr != nil {
				return "", "", "", fmt.Errorf("检出 git 依赖 %q 的版本 %q 失败: %v (%s / %s)", rawSpec, ref, cErr, strings.TrimSpace(string(lastOut)), strings.TrimSpace(string(out)))
			}
			return "", "", "", fmt.Errorf("检出 git 依赖 %q 的版本 %q 失败: %v (%s)", rawSpec, ref, cErr, strings.TrimSpace(string(out)))
		}
	}

	revCmd := exec.Command("git", "-C", localDir, "rev-parse", "HEAD")
	revOut, revErr := revCmd.CombinedOutput()
	if revErr != nil {
		return "", "", "", fmt.Errorf("解析 git 依赖 %q 提交哈希失败: %v", rawSpec, revErr)
	}
	commitSHA = strings.TrimSpace(string(revOut))
	return localDir, canonURL, commitSHA, nil
}

type depLoader struct {
	prog          *Program
	cacheRoot     string
	errs          []string
	stdlibNames   map[string]string // fullName -> file
	byCanonSrc    map[string]*PackageInfo
	byDepName     map[string]*PackageInfo
	byGitURL      map[string]*PackageInfo
	visiting      []string // canonical source stack for cycle detection
	visitingNames []string // display name stack
}

func (dl *depLoader) registerUnit(pkg *PackageInfo, unit *ast.Unit, fullPath string) {
	unit.PackageID = pkg.ID
	fullName := unit.FullName()
	// 规矩 C：任何非 stdlib 包严禁撞名覆盖 stdlib
	if pkg.ID != PkgStdlib {
		if stdFile, clash := dl.stdlibNames[fullName]; clash {
			dl.errs = append(dl.errs, fmt.Sprintf("%s: [DUPLICATE_UNIT] 规矩 C 禁止撞名覆盖标准库：单元 %s 已在 %s 中定义", fullPath, fullName, stdFile))
			return
		}
	}
	// 同包内严禁重复定义同名单元
	if prev, dup := pkg.UnitsByName[fullName]; dup {
		dl.errs = append(dl.errs, fmt.Sprintf("%s: [DUPLICATE_UNIT] 规矩 C 禁止撞名覆盖：单元 %s 已在 %s 中定义", fullPath, fullName, prev.File))
		return
	}
	pkg.UnitsByName[fullName] = unit
	dl.prog.Units = append(dl.prog.Units, unit)
	dl.prog.ByID[unit.ID()] = unit
	if pkg.ID == PkgStdlib {
		if unit.Area != "internal" {
			dl.stdlibNames[fullName] = fullPath
			dl.prog.ByName[fullName] = unit
		}
	} else if pkg.ID == PkgMain {
		dl.prog.ByName[fullName] = unit
	}
}

func (dl *depLoader) loadDep(parentPkg *PackageInfo, depName, rawSpec string) (string, bool) {
	if depName == "" || strings.Contains(depName, "::") {
		dl.errs = append(dl.errs, fmt.Sprintf("%s: [INVALID_DEP_SPEC] 非法依赖名 %q", parentPkg.RootDir, depName))
		return "", false
	}

	var depDir, canonSrc, gitURL, commitSHA string
	switch {
	case strings.HasPrefix(rawSpec, "path:"):
		rel := strings.TrimPrefix(rawSpec, "path:")
		if filepath.IsAbs(rel) {
			depDir = filepath.Clean(rel)
		} else {
			depDir = filepath.Clean(filepath.Join(parentPkg.RootDir, rel))
		}
		if st, err := os.Stat(depDir); err != nil || !st.IsDir() {
			dl.errs = append(dl.errs, fmt.Sprintf("%s: [DEP_NOT_FOUND] 找不到 path 依赖 %q 指向的目录 %s", parentPkg.RootDir, depName, depDir))
			return "", false
		}
		canonSrc = canonicalPathKey(depDir)
	case strings.HasPrefix(rawSpec, "git:"):
		var err error
		depDir, gitURL, commitSHA, err = resolveGitDep(dl.cacheRoot, rawSpec)
		if err != nil {
			dl.errs = append(dl.errs, fmt.Sprintf("%s: %v", parentPkg.RootDir, err))
			return "", false
		}
		canonSrc = gitURL + "@" + commitSHA
	default:
		dl.errs = append(dl.errs, fmt.Sprintf("%s: [INVALID_DEP_SPEC] 依赖 %q 的来源 %q 仅支持 path:... 或 git:<url>@<ref>", parentPkg.RootDir, depName, rawSpec))
		return "", false
	}

	// 1. 包级循环依赖检测（[DEP_CYCLE]）
	for i, prev := range dl.visiting {
		if prev == canonSrc {
			cycle := append(append([]string{}, dl.visitingNames[i:]...), depName)
			dl.errs = append(dl.errs, fmt.Sprintf("%s: [DEP_CYCLE] 检测到包级循环依赖：%s", parentPkg.RootDir, strings.Join(cycle, " -> ")))
			return "", false
		}
	}

	// 2. 菱形依赖版本冲突检测（同 git URL 不同 commit，或同依赖名不同来源）
	if gitURL != "" {
		if existing, ok := dl.byGitURL[gitURL]; ok && existing.GitCommit != commitSHA {
			dl.errs = append(dl.errs, fmt.Sprintf("%s: [DEP_VERSION_CONFLICT] 依赖 %q 与已加载依赖 %q 指向同一仓库 %s 但版本不一致（%s vs %s）",
				parentPkg.RootDir, depName, existing.Name, gitURL, commitSHA, existing.GitCommit))
			return "", false
		}
	}
	if existing, ok := dl.byDepName[depName]; ok && existing.CanonicalSrc != canonSrc {
		dl.errs = append(dl.errs, fmt.Sprintf("%s: [DEP_VERSION_CONFLICT] 依赖名 %q 在依赖图中指向不同版本/来源（%s vs %s）",
			parentPkg.RootDir, depName, existing.SourceSpec, rawSpec))
		return "", false
	}

	// 3. 菱形依赖合并：同一规范来源直接复用已加载的 PackageID
	if existing, ok := dl.byCanonSrc[canonSrc]; ok {
		return existing.ID, true
	}

	pkgID := "dep:" + depName
	pkg := &PackageInfo{
		ID:           pkgID,
		Name:         depName,
		RootDir:      depDir,
		SourceSpec:   rawSpec,
		CanonicalSrc: canonSrc,
		GitCommit:    commitSHA,
		Deps:         make(map[string]string),
		DepSpecs:     make(map[string]string),
		Aliases:      make(map[string]string),
		Bridges:      make(map[string]map[string]string),
		UnitsByName:  make(map[string]*ast.Unit),
	}

	// 加载依赖的 dado.dado（若有）
	mUnit, mErrs := loadManifestFile(depDir)
	dl.errs = append(dl.errs, mErrs...)
	if mUnit != nil {
		mUnit.PackageID = pkgID
		pkg.ManifestUnit = mUnit
		qm := extractQuickManifest(mUnit)
		pkg.DepSpecs = qm.Deps
		pkg.Aliases = qm.Aliases
		pkg.Bridges = qm.Bridges
	}

	// 先压栈递归加载该依赖的子依赖（后序注册包顺序）
	dl.visiting = append(dl.visiting, canonSrc)
	dl.visitingNames = append(dl.visitingNames, depName)

	subNames := make([]string, 0, len(pkg.DepSpecs))
	for k := range pkg.DepSpecs {
		subNames = append(subNames, k)
	}
	sort.Strings(subNames)
	for _, subName := range subNames {
		if subPkgID, ok := dl.loadDep(pkg, subName, pkg.DepSpecs[subName]); ok {
			pkg.Deps[subName] = subPkgID
		}
	}

	dl.visiting = dl.visiting[:len(dl.visiting)-1]
	dl.visitingNames = dl.visitingNames[:len(dl.visitingNames)-1]

	// 加载依赖的 src/ 源码
	depSrc := filepath.Join(depDir, "src")
	if st, err := os.Stat(depSrc); err != nil || !st.IsDir() {
		dl.errs = append(dl.errs, fmt.Sprintf("%s: [DEP_NOT_FOUND] 依赖 %q 缺少源码目录 %s", parentPkg.RootDir, depName, depSrc))
	} else {
		depUnits, depErrs := loadSrcDir(depSrc)
		dl.errs = append(dl.errs, depErrs...)
		for _, u := range depUnits {
			dl.registerUnit(pkg, u, u.File)
		}
	}

	dl.byCanonSrc[canonSrc] = pkg
	dl.byDepName[depName] = pkg
	if gitURL != "" {
		dl.byGitURL[gitURL] = pkg
	}
	dl.prog.Packages[pkgID] = pkg
	dl.prog.PackageOrder = append(dl.prog.PackageOrder, pkgID)
	return pkgID, true
}
