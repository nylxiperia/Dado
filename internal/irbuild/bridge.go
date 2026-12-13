package irbuild

import (
	"dado/internal/ast"
	"dado/internal/checker"
	"dado/internal/loader"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// BridgeImport 描述需要拷贝并导入的自定义 host/go/ 子包
type BridgeImport struct {
	PkgID      string
	Alias      string
	ImportPath string
	HostGoDir  string
}

// BridgeConv 递归描述单个类型在 Dado 与 host/go/ 之间的封送与安检方案
type BridgeConv struct {
	Kind      string // Direct, Str, Bytes, CoreFail, ExecResult, Node, Handle, Codec, Opt, Res, List, Map
	DadoTy    *TypeRef
	PkgID     string
	TypeName  string
	Codec     *CodecExpr
	DadoA     *TypeRef
	DadoB     *TypeRef
	HostA     string
	HostB     string
	SubA      *BridgeConv
	SubB      *BridgeConv
}

type BridgeParam struct {
	GoName string
	DadoTy TypeRef
	Conv   BridgeConv
}

type BridgeDecl struct {
	GoName           string
	FullName         string
	PkgAlias         string
	HostFunc         string
	Params           []BridgeParam
	RetTy            TypeRef
	RetHostTy        string
	RetConv          BridgeConv
	RetIsCoreFailRes bool
	RetOkTy          TypeRef
}

func (b *builder) processExtBridge(uid ast.UnitID, u *ast.Unit) {
	sig := b.checked.UnitSigs[uid]
	if sig == nil {
		b.buildErr = fmt.Errorf("自定义 bridge %s 缺少已解析签名", uid.FullName)
		return
	}
	if len(u.TypeParams) > 0 {
		b.buildErr = fmt.Errorf("自定义 host/go/ bridge %s 暂不支持泛型类型参数，请通过具体类型或 core.Node 跨边界传输", uid.FullName)
		return
	}
	hostSym, ok := b.checked.Bridges[uid]
	if !ok || strings.TrimSpace(hostSym) == "" {
		b.buildErr = fmt.Errorf("bridge %s 未在 dado.dado 的 bridges[\"go\"] 中声明宿主函数映射", uid.FullName)
		return
	}
	if !isValidGoExportedIdent(hostSym) {
		b.buildErr = fmt.Errorf("bridge %s 绑定的 Go 宿主函数名 %q 必须是导出的 Go 标识符（首字母大写，不含路径或标点）", uid.FullName, hostSym)
		return
	}

	pkg := b.prog.Packages[uid.PackageID]
	if pkg == nil || pkg.RootDir == "" {
		b.buildErr = fmt.Errorf("bridge %s 所属包 %s 缺少源码根目录，无法定位 host/go/", uid.FullName, uid.PackageID)
		return
	}
	hostGoDir := filepath.Join(pkg.RootDir, "host", "go")
	if !hasGoSourceFiles(hostGoDir) {
		b.buildErr = fmt.Errorf("bridge %s 声明了外部 Go 桥接 %q，但在 %s 中未找到任何 .go 源码文件", uid.FullName, hostSym, filepath.ToSlash(hostGoDir))
		return
	}

	alias := b.ensureBridgeImport(uid.PackageID, hostGoDir)

	params := make([]BridgeParam, len(u.Params))
	for i, p := range u.Params {
		if p.Mut {
			b.buildErr = fmt.Errorf("自定义 host/go/ bridge %s 的参数 %q 暂不支持 mut 借改，请改用返回值或句柄", uid.FullName, p.Name)
			return
		}
		pTy := sig.Params[i].Type
		conv := b.buildBridgeConv(uid.FullName, pTy)
		if b.buildErr != nil {
			return
		}
		params[i] = BridgeParam{
			GoName: b.nextLocal(p.Name),
			DadoTy: b.lowerType(pTy),
			Conv:   conv,
		}
	}

	retConv := b.buildBridgeConv(uid.FullName, sig.Return)
	if b.buildErr != nil {
		return
	}
	retIsCF := false
	var retOkTy TypeRef
	if rt, isRes := sig.Return.(*checker.ResType); isRes && checker.IsCoreFail(rt.Err) {
		retIsCF = true
		retOkTy = b.lowerType(rt.Ok)
	}

	b.bridges = append(b.bridges, BridgeDecl{
		GoName:           MangleUnit(uid),
		FullName:         uid.FullName,
		PkgAlias:         alias,
		HostFunc:         hostSym,
		Params:           params,
		RetTy:            b.lowerType(sig.Return),
		RetHostTy:        b.hostGoTypeStr(sig.Return),
		RetConv:          retConv,
		RetIsCoreFailRes: retIsCF,
		RetOkTy:          retOkTy,
	})
}

func (b *builder) ensureBridgeImport(pkgID, hostGoDir string) string {
	if alias, exists := b.bridgeImportMap[pkgID]; exists {
		return alias
	}
	alias := MangleBridgePkg(pkgID)
	b.bridgeImportMap[pkgID] = alias
	b.bridgeImports = append(b.bridgeImports, BridgeImport{
		PkgID:      pkgID,
		Alias:      alias,
		ImportPath: "dado_gen/bridges/" + alias,
		HostGoDir:  hostGoDir,
	})
	return alias
}

func (b *builder) hostGoTypeStr(ty checker.Type) string {
	switch t := ty.(type) {
	case *checker.PrimType:
		switch t.Kind {
		case checker.PrimInt:
			return "int64"
		case checker.PrimFloat:
			return "float64"
		case checker.PrimBool:
			return "bool"
		case checker.PrimStr:
			return "string"
		default:
			return "dado_rt.Unit"
		}
	case *checker.ListType:
		return fmt.Sprintf("dado_rt.List[%s]", b.hostGoTypeStr(t.Elem))
	case *checker.MapType:
		return fmt.Sprintf("dado_rt.Map[%s, %s]", b.hostGoTypeStr(t.Key), b.hostGoTypeStr(t.Val))
	case *checker.OptType:
		return fmt.Sprintf("dado_rt.Opt[%s]", b.hostGoTypeStr(t.Inner))
	case *checker.ResType:
		return fmt.Sprintf("dado_rt.Res[%s, %s]", b.hostGoTypeStr(t.Ok), b.hostGoTypeStr(t.Err))
	case *checker.RecordType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes":
				return "[]byte"
			case "core.Fail":
				return "dado_rt.CoreFail"
			case "sys.ExecResult":
				return "dado_rt.ExecResult"
			case "task.Group":
				return "*dado_rt.TaskGroup"
			case "task.Job":
				if len(t.TypeArgs) == 1 {
					return fmt.Sprintf("*dado_rt.TaskJob[%s]", b.hostGoTypeStr(t.TypeArgs[0]))
				}
			case "sync.Box":
				if len(t.TypeArgs) == 1 {
					return fmt.Sprintf("*dado_rt.SyncBox[%s]", b.hostGoTypeStr(t.TypeArgs[0]))
				}
			case "sync.Chan":
				if len(t.TypeArgs) == 1 {
					return fmt.Sprintf("*dado_rt.SyncChan[%s]", b.hostGoTypeStr(t.TypeArgs[0]))
				}
			case "fs.File":
				return "*dado_rt.FSFile"
			}
		}
		if t.IsHandle {
			return "*dado_rt.Handle"
		}
		return "dado_rt.Node"
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib && t.FullName == "fs.OpenMode" {
			return "dado_rt.OpenMode"
		}
		return "dado_rt.Node"
	}
	return "dado_rt.Node"
}

func (b *builder) buildBridgeConv(bridgeName string, ty checker.Type) BridgeConv {
	switch t := ty.(type) {
	case *checker.PrimType:
		if t.Kind == checker.PrimStr {
			return BridgeConv{Kind: "Str"}
		}
		return BridgeConv{Kind: "Direct"}
	case *checker.ListType:
		elC := b.buildBridgeConv(bridgeName, t.Elem)
		elT := b.lowerType(t.Elem)
		return BridgeConv{
			Kind:  "List",
			DadoA: &elT,
			HostA: b.hostGoTypeStr(t.Elem),
			SubA:  &elC,
		}
	case *checker.MapType:
		kC := b.buildBridgeConv(bridgeName, t.Key)
		vC := b.buildBridgeConv(bridgeName, t.Val)
		kT := b.lowerType(t.Key)
		vT := b.lowerType(t.Val)
		return BridgeConv{
			Kind:  "Map",
			DadoA: &kT,
			DadoB: &vT,
			HostA: b.hostGoTypeStr(t.Key),
			HostB: b.hostGoTypeStr(t.Val),
			SubA:  &kC,
			SubB:  &vC,
		}
	case *checker.OptType:
		inC := b.buildBridgeConv(bridgeName, t.Inner)
		inT := b.lowerType(t.Inner)
		return BridgeConv{
			Kind:  "Opt",
			DadoA: &inT,
			HostA: b.hostGoTypeStr(t.Inner),
			SubA:  &inC,
		}
	case *checker.ResType:
		okC := b.buildBridgeConv(bridgeName, t.Ok)
		errC := b.buildBridgeConv(bridgeName, t.Err)
		okT := b.lowerType(t.Ok)
		errT := b.lowerType(t.Err)
		return BridgeConv{
			Kind:  "Res",
			DadoA: &okT,
			DadoB: &errT,
			HostA: b.hostGoTypeStr(t.Ok),
			HostB: b.hostGoTypeStr(t.Err),
			SubA:  &okC,
			SubB:  &errC,
		}
	case *checker.RecordType:
		if t.PackageID == loader.PkgStdlib {
			switch t.FullName {
			case "bytes.Bytes":
				return BridgeConv{Kind: "Bytes"}
			case "core.Fail":
				return BridgeConv{Kind: "CoreFail"}
			case "sys.ExecResult":
				return BridgeConv{Kind: "ExecResult"}
			case "task.Group", "task.Job", "sync.Box", "sync.Chan", "fs.File":
				b.buildErr = fmt.Errorf("自定义 host/go/ bridge %s 禁止将内置运行时句柄 %s 跨 FFI 边界传递", bridgeName, t.FullName)
				return BridgeConv{Kind: "Direct"}
			}
		}
		if t.IsHandle {
			dt := b.lowerType(t)
			return BridgeConv{
				Kind:     "Handle",
				DadoTy:   &dt,
				PkgID:    t.PackageID,
				TypeName: t.FullName,
			}
		}
		return b.buildBridgeCodecConv(bridgeName, t)
	case *checker.EnumType:
		if t.PackageID == loader.PkgStdlib && t.FullName == "fs.OpenMode" {
			return BridgeConv{Kind: "Direct"}
		}
		if t.PackageID == loader.PkgStdlib && t.FullName == "core.Node" {
			b.hasCoreNode = true
			b.hasNodeBridge = true
			b.enqueueType(ast.UnitID{PackageID: loader.PkgStdlib, FullName: "core.Node"})
			return BridgeConv{Kind: "Node"}
		}
		return b.buildBridgeCodecConv(bridgeName, t)
	case *checker.FnType:
		b.buildErr = fmt.Errorf("自定义 host/go/ bridge %s 暂不支持函数类型 %s 跨 FFI 边界传递", bridgeName, t.String())
		return BridgeConv{Kind: "Direct"}
	}
	return BridgeConv{Kind: "Direct"}
}

func (b *builder) buildBridgeCodecConv(bridgeName string, ty checker.Type) BridgeConv {
	resolved, err := checker.ResolveBridgeCodec(b.prog, b.checked, ty)
	if err != nil {
		b.buildErr = fmt.Errorf("bridge %s 跨边界类型 %s 无法自动封送: %w", bridgeName, ty.String(), err)
		return BridgeConv{Kind: "Direct"}
	}

	b.hasCoreNode = true
	b.hasCodecs = true
	b.hasNodeBridge = true
	b.enqueueType(ast.UnitID{PackageID: loader.PkgStdlib, FullName: "core.Node"})
	b.enqueueType(ast.UnitID{PackageID: loader.PkgStdlib, FullName: "core.Codec"})

	ce := b.lowerAutoArgAsCodecExpr(resolved, nil)
	dt := b.lowerType(ty)
	return BridgeConv{
		Kind:   "Codec",
		DadoTy: &dt,
		Codec:  &ce,
	}
}

func isValidGoExportedIdent(s string) bool {
	if s == "" {
		return false
	}
	for i, r := range s {
		if i == 0 {
			if r < 'A' || r > 'Z' {
				return false
			}
		} else {
			if !((r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') || (r >= '0' && r <= '9') || r == '_') {
				return false
			}
		}
	}
	return true
}

func hasGoSourceFiles(dir string) bool {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return false
	}
	for _, e := range entries {
		if !e.IsDir() && strings.HasSuffix(e.Name(), ".go") && !strings.HasSuffix(e.Name(), "_test.go") {
			return true
		}
	}
	return false
}
