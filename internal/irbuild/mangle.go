package irbuild

import (
	"dado/internal/ast"
	"dado/internal/loader"
	"fmt"
	"strings"
	"unicode"
)

// mangleIdent 实现规范 §3.2 的单射标识符转义：
// '_' -> "_u", '.' -> "_d", ':' -> "_c", '-' -> "_h"，其余非字母数字转为 "_x<hex>_"。
// 因为单下划线全部被转义为 "_u"，所以双下划线 "__" 绝不会出现在转义段内部，保证多段拼接严格单射无碰撞。
func mangleIdent(s string) string {
	var b strings.Builder
	b.Grow(len(s) + 8)
	for _, r := range s {
		switch r {
		case '_':
			b.WriteString("_u")
		case '.':
			b.WriteString("_d")
		case ':':
			b.WriteString("_c")
		case '-':
			b.WriteString("_h")
		default:
			if unicode.IsLetter(r) || unicode.IsDigit(r) {
				b.WriteRune(r)
			} else {
				fmt.Fprintf(&b, "_x%x_", r)
			}
		}
	}
	return b.String()
}

func MangleUnit(uid ast.UnitID) string {
	pkg := uid.PackageID
	if pkg == "" {
		pkg = loader.PkgMain
	}
	return "U_" + mangleIdent(pkg) + "__" + mangleIdent(uid.FullName)
}

func MangleField(name string) string {
	return "F_" + mangleIdent(name)
}

func MangleLocal(name string, id int) string {
	return fmt.Sprintf("v_%s_%d", mangleIdent(name), id)
}

func MangleVariant(typeGo, variant string) string {
	return "V_" + typeGo + "__" + mangleIdent(variant)
}

func MangleEnumVariant(uid ast.UnitID, variant string) string {
	if uid.PackageID == loader.PkgStdlib {
		switch uid.FullName {
		case "fs.OpenMode":
			return "dado_rt.OpenMode" + variant
		case "sync.SendStatus":
			return "dado_rt.SendStatus" + variant
		case "sync.RecvStatus":
			return "dado_rt.RecvStatus" + variant
		}
	}
	return MangleVariant(MangleUnit(uid), variant)
}

func MangleAnonRec(sortedFields []string) string {
	if len(sortedFields) == 0 {
		return "Rec__"
	}
	parts := make([]string, len(sortedFields))
	for i, f := range sortedFields {
		parts[i] = mangleIdent(f)
	}
	return "Rec_" + strings.Join(parts, "__")
}

func MangleTypeParam(name string) string {
	return "TP_" + mangleIdent(name)
}

func MangleBridgePkg(pkgID string) string {
	if pkgID == "" {
		pkgID = loader.PkgMain
	}
	// 全小写单射编码，彻底杜绝 Windows/macOS 大小写不敏感文件系统上的桥接目录名碰撞
	var b strings.Builder
	b.Grow(len(pkgID) + 8)
	b.WriteString("b_")
	for _, r := range pkgID {
		switch {
		case (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9'):
			b.WriteRune(r)
		case r == '_':
			b.WriteString("_u")
		case r == '.':
			b.WriteString("_d")
		case r == ':':
			b.WriteString("_c")
		case r == '-':
			b.WriteString("_h")
		default:
			fmt.Fprintf(&b, "_x%x_", r)
		}
	}
	return b.String()
}

var stdlibBridgeGoMap = map[string]string{
	"core.debug_str":     "dado_rt.CoreDebugStr",
	"core.with_cleanup":  "dado_rt.WithCleanup",
	"int.to_str":         "dado_rt.IntToStr",
	"int.to_float":       "dado_rt.IntToFloat",
	"float.to_str":       "dado_rt.FloatToStr",
	"float.to_int":       "dado_rt.FloatToInt",
	"str.to_int":         "dado_rt.StrToInt",
	"str.to_float":       "dado_rt.StrToFloat",
	"str.len_chars":      "dado_rt.StrLenChars",
	"str.len_bytes":      "dado_rt.StrLenBytes",
	"str.slice_chars":    "dado_rt.StrSliceChars",
	"str.from_code":      "dado_rt.StrFromCode",
	"str.code_at":        "dado_rt.StrCodeAt",
	"str.join":           "dado_rt.StrJoin",
	"str.to_lower":       "dado_rt.StrToLower",
	"str.to_upper":       "dado_rt.StrToUpper",
	"str.chars":          "dado_rt.StrChars",
	"bytes.len":          "dado_rt.BytesLen",
	"bytes.at":           "dado_rt.BytesAt",
	"bytes.from_str":     "dado_rt.BytesFromStr",
	"bytes.from_list":    "dado_rt.BytesFromList",
	"bytes.to_str":       "dado_rt.BytesToStr",
	"bytes.concat":                 "dado_rt.BytesConcat",
	"bytes.slice":                  "dado_rt.BytesSlice",
	"internal.__dado_bytes_clone":  "dado_rt.BytesClone",
	"internal.__dado_rt_abort":     "dado_rt.InternalAbort",
	"list.len":           "dado_rt.ListLen",
	"list.at":            "dado_rt.ListAt",
	"list.push":          "dado_rt.ListPush",
	"list.pop":           "dado_rt.ListPop",
	"list.set":           "dado_rt.ListSet",
	"map.len":            "dado_rt.MapLen",
	"map.get":            "dado_rt.MapGet",
	"map.set":            "dado_rt.MapSet",
	"map.del":            "dado_rt.MapDel",
	"map.keys":           "dado_rt.MapKeys",
	"assert.fail":        "dado_rt.AssertFail",
	"fs.read_text":       "dado_rt.FSReadText",
	"fs.write_text":      "dado_rt.FSWriteText",
	"fs.read_bytes":      "dado_rt.FSReadBytes",
	"fs.write_bytes":     "dado_rt.FSWriteBytes",
	"fs.exists":          "dado_rt.FSExists",
	"fs.list_dir":        "dado_rt.FSListDir",
	"fs.mkdir_all":       "dado_rt.FSMkdirAll",
	"fs.remove":          "dado_rt.FSRemove",
	"fs.rename":          "dado_rt.FSRename",
	"fs.with_open":       "dado_rt.FSWithOpen",
	"fs.read":            "dado_rt.FSRead",
	"fs.write":           "dado_rt.FSWrite",
	"fs.flush":           "dado_rt.FSFlush",
	"sys.print":          "dado_rt.SysPrint",
	"sys.eprint":         "dado_rt.SysEprint",
	"sys.read_stdin":     "dado_rt.SysReadStdin",
	"sys.env":            "dado_rt.SysEnv",
	"sys.args":           "dado_rt.SysArgs",
	"sys.clock_now":      "dado_rt.SysClockNow",
	"sys.cpu_count":      "dado_rt.SysCpuCount",
	"sys.exec":           "dado_rt.SysExec",
	"sys.stop_chan":      "dado_rt.SysStopChan",
	"task.scope":         "dado_rt.TaskScope",
	"task.spawn":         "dado_rt.TaskSpawn",
	"task.await":         "dado_rt.TaskAwait",
	"task.cancel":        "dado_rt.TaskCancel",
	"task.is_cancelled":  "dado_rt.TaskIsCancelled",
	"task.sleep_ms":      "dado_rt.TaskSleepMs",
	"sync.box_new":       "dado_rt.SyncBoxNew",
	"sync.box_get":       "dado_rt.SyncBoxGet",
	"sync.box_update":    "dado_rt.SyncBoxUpdate",
	"sync.chan_new":      "dado_rt.SyncChanNew",
	"sync.chan_try_send": "dado_rt.SyncChanTrySend",
	"sync.chan_try_recv": "dado_rt.SyncChanTryRecv",
	"sync.chan_send":     "dado_rt.SyncChanSend",
	"sync.chan_recv":     "dado_rt.SyncChanRecv",
	"sync.chan_close":    "dado_rt.SyncChanClose",
	"sync.on_recv":       "dado_rt.SyncOnRecv",
	"sync.on_send":       "dado_rt.SyncOnSend",
	"sync.select":        "dado_rt.SyncSelect",
}

func stdlibBridgeGoName(uid ast.UnitID) (string, bool) {
	if uid.PackageID != loader.PkgStdlib {
		return "", false
	}
	name, ok := stdlibBridgeGoMap[uid.FullName]
	return name, ok
}

// isReadOnlyNoFreezeBridge 标记只读且不逃逸容器的原语，避免循环内误冻结容器导致 COW 退化
func isReadOnlyNoFreezeBridge(uid ast.UnitID) bool {
	if uid.PackageID != loader.PkgStdlib {
		return false
	}
	switch uid.FullName {
	case "list.len", "list.at", "map.len", "map.get", "bytes.len", "bytes.at", "bytes.concat", "bytes.slice", "internal.__dado_bytes_clone":
		return true
	}
	return false
}
