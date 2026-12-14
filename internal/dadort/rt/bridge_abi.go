package dado_rt

import (
	"context"
	"fmt"
	"math"
	"sync/atomic"
	"unicode/utf8"
)

// ---------- 源码调用位置追踪（供原生 dado test 精准报告用户测试 file:line） ----------

type assertLocKey struct{}

func WithLoc(ctx context.Context, loc string) context.Context {
	if ctx == nil {
		ctx = context.Background()
	}
	return context.WithValue(ctx, assertLocKey{}, loc)
}

func LocFromCtx(ctx context.Context) string {
	if ctx == nil {
		return ""
	}
	if s, ok := ctx.Value(assertLocKey{}).(string); ok {
		return s
	}
	return ""
}

// ---------- 公开稳定外部桥接句柄 ABI（host/go/ 导入 dado_gen/dado_rt） ----------

var nextHandleID atomic.Uint64

type Handle struct {
	ID        string
	PackageID string
	TypeName  string
	Data      any
}

func NewHandle(pkgID, typeName string, data any) *Handle {
	id := fmt.Sprintf("h-%d", nextHandleID.Add(1))
	return &Handle{
		ID:        id,
		PackageID: pkgID,
		TypeName:  typeName,
		Data:      data,
	}
}

func NewHandleWithID(id, pkgID, typeName string, data any) *Handle {
	return &Handle{
		ID:        id,
		PackageID: pkgID,
		TypeName:  typeName,
		Data:      data,
	}
}

func CloneHandle(h *Handle) *Handle {
	if h == nil {
		return nil
	}
	return &Handle{
		ID:        h.ID,
		PackageID: h.PackageID,
		TypeName:  h.TypeName,
		Data:      h.Data,
	}
}

func (h *Handle) DadoDebugStr() string {
	if h == nil || h.TypeName == "" {
		return "<handle invalid>"
	}
	return fmt.Sprintf("<handle %s>", h.TypeName)
}

func (h *Handle) DadoString() string { return h.DadoDebugStr() }
func (h *Handle) DadoFreeze()        {}

func CheckHandle(bridgeName string, h *Handle, wantPkgID, wantTypeName string) *Handle {
	if h == nil {
		RaiseAbort(fmt.Sprintf("[BRIDGE_INVALID_HANDLE] bridge %s 返回空句柄: 期望 (%s, %s)", bridgeName, wantPkgID, wantTypeName))
	}
	if h.ID == "" || !utf8.ValidString(h.ID) {
		RaiseAbort(fmt.Sprintf("[BRIDGE_INVALID_HANDLE] bridge %s 返回缺少合法 ID 的句柄: 期望 (%s, %s)", bridgeName, wantPkgID, wantTypeName))
	}
	if h.PackageID == "" || h.TypeName == "" || h.PackageID != wantPkgID || h.TypeName != wantTypeName {
		RaiseAbort(fmt.Sprintf("[BRIDGE_INVALID_HANDLE] bridge %s 返回非法句柄标签: 期望 (%s, %s)，实际 (%q, %q)",
			bridgeName, wantPkgID, wantTypeName, h.PackageID, h.TypeName))
	}
	// 返回独立包装拷贝，防止宿主在通过安检后篡改原指针的 ID/PackageID/TypeName/Data 槽位
	return CloneHandle(h)
}

// ---------- 公开稳定通用数据节点 ABI（与 core.Node 1:1 同构，零 reflect） ----------

type NodeKind int

const (
	NodeNull NodeKind = iota
	NodeBool
	NodeInt
	NodeFloat
	NodeStr
	NodeBytes
	NodeNone
	NodeSome
	NodeList
	NodeMap
	NodeRecord
	NodeVariant
)

type NodeField struct {
	Name string
	Val  Node
}

type NodeMapEntry struct {
	Key Node
	Val Node
}

type Node struct {
	Kind     NodeKind
	Bool     bool
	Int      int64
	Float    float64
	Str      string
	Bytes    []byte
	Inner    *Node
	List     []Node
	Map      []NodeMapEntry
	TypeName string
	Fields   []NodeField
	Tag      string
	Payload  *Node
}

func NodeNullVal() Node           { return Node{Kind: NodeNull} }
func NodeBoolVal(v bool) Node     { return Node{Kind: NodeBool, Bool: v} }
func NodeIntVal(v int64) Node     { return Node{Kind: NodeInt, Int: v} }
func NodeFloatVal(v float64) Node { return Node{Kind: NodeFloat, Float: v} }
func NodeStrVal(v string) Node    { return Node{Kind: NodeStr, Str: v} }
func NodeBytesVal(v []byte) Node  { return Node{Kind: NodeBytes, Bytes: append([]byte(nil), v...)} }
func NodeNoneVal() Node           { return Node{Kind: NodeNone} }
func NodeSomeVal(v Node) Node     { cp := v; return Node{Kind: NodeSome, Inner: &cp} }
func NodeListVal(xs ...Node) Node { return Node{Kind: NodeList, List: xs} }
func NodeMapVal(es ...NodeMapEntry) Node {
	return Node{Kind: NodeMap, Map: es}
}
func NodeRecordVal(typeName string, fields ...NodeField) Node {
	return Node{Kind: NodeRecord, TypeName: typeName, Fields: fields}
}
func NodeVariantVal(typeName, tag string, payload *Node) Node {
	return Node{Kind: NodeVariant, TypeName: typeName, Tag: tag, Payload: payload}
}

func (n Node) Field(name string) (Node, bool) {
	if n.Kind != NodeRecord {
		return Node{}, false
	}
	for _, f := range n.Fields {
		if f.Name == name {
			return f.Val, true
		}
	}
	return Node{}, false
}

func (n Node) DadoFreeze() {}

func (n Node) DadoEqual(other any) bool {
	o, ok := other.(Node)
	if !ok || n.Kind != o.Kind {
		return false
	}
	switch n.Kind {
	case NodeNull, NodeNone:
		return true
	case NodeBool:
		return n.Bool == o.Bool
	case NodeInt:
		return n.Int == o.Int
	case NodeFloat:
		return n.Float == o.Float
	case NodeStr:
		return n.Str == o.Str
	case NodeBytes:
		if len(n.Bytes) != len(o.Bytes) {
			return false
		}
		for i := range n.Bytes {
			if n.Bytes[i] != o.Bytes[i] {
				return false
			}
		}
		return true
	case NodeSome:
		if n.Inner == nil || o.Inner == nil {
			return n.Inner == nil && o.Inner == nil
		}
		return n.Inner.DadoEqual(*o.Inner)
	case NodeList:
		if len(n.List) != len(o.List) {
			return false
		}
		for i := range n.List {
			if !n.List[i].DadoEqual(o.List[i]) {
				return false
			}
		}
		return true
	case NodeMap:
		if len(n.Map) != len(o.Map) {
			return false
		}
		for i := range n.Map {
			if !n.Map[i].Key.DadoEqual(o.Map[i].Key) || !n.Map[i].Val.DadoEqual(o.Map[i].Val) {
				return false
			}
		}
		return true
	case NodeRecord:
		if n.TypeName != o.TypeName || len(n.Fields) != len(o.Fields) {
			return false
		}
		for i := range n.Fields {
			if n.Fields[i].Name != o.Fields[i].Name || !n.Fields[i].Val.DadoEqual(o.Fields[i].Val) {
				return false
			}
		}
		return true
	case NodeVariant:
		if n.TypeName != o.TypeName || n.Tag != o.Tag {
			return false
		}
		if n.Payload == nil || o.Payload == nil {
			return n.Payload == nil && o.Payload == nil
		}
		return n.Payload.DadoEqual(*o.Payload)
	}
	return false
}

func (n Node) DadoHash() uint64 {
	h := HashCombine(0x718293a4b5c6d7e8, uint64(n.Kind))
	switch n.Kind {
	case NodeBool:
		return HashCombine(h, HashValue(n.Bool))
	case NodeInt:
		return HashCombine(h, HashValue(n.Int))
	case NodeFloat:
		return HashCombine(h, math.Float64bits(n.Float))
	case NodeStr:
		return HashCombine(h, HashString(n.Str))
	case NodeBytes:
		return HashCombine(h, HashString(string(n.Bytes)))
	case NodeSome:
		if n.Inner != nil {
			return HashCombine(h, n.Inner.DadoHash())
		}
	case NodeList:
		for _, el := range n.List {
			h = HashCombine(h, el.DadoHash())
		}
	case NodeMap:
		for _, en := range n.Map {
			h = HashCombine(h, en.Key.DadoHash())
			h = HashCombine(h, en.Val.DadoHash())
		}
	case NodeRecord:
		h = HashCombine(h, HashString(n.TypeName))
		for _, f := range n.Fields {
			h = HashCombine(h, HashString(f.Name))
			h = HashCombine(h, f.Val.DadoHash())
		}
	case NodeVariant:
		h = HashCombine(h, HashString(n.TypeName))
		h = HashCombine(h, HashString(n.Tag))
		if n.Payload != nil {
			h = HashCombine(h, n.Payload.DadoHash())
		}
	}
	return h
}

// ---------- 门口运行时安检工具（UTF-8 / CoreFail / Node 结构与环路 / Bytes / 容器映射） ----------

const (
	maxNodeDepth = 512
	maxNodeCount = 1_000_000
)

func CheckUTF8(bridgeName, s string) string {
	if !utf8.ValidString(s) {
		RaiseAbort(fmt.Sprintf("[BRIDGE_INVALID_UTF8] bridge %s 返回了非法 UTF-8 字符串", bridgeName))
	}
	return s
}

func CheckCoreFailUTF8(bridgeName string, f CoreFail) CoreFail {
	return CheckCoreFailUTF8Depth(bridgeName, f, 0)
}

func CheckCoreFailUTF8Depth(bridgeName string, f CoreFail, startDepth int) CoreFail {
	cur := f
	depth := startDepth
	for {
		if depth > maxNodeDepth {
			RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回的 core.Fail cause 链嵌套深度超过上限 (%d)", bridgeName, maxNodeDepth))
		}
		CheckUTF8(bridgeName, cur.F_code)
		CheckUTF8(bridgeName, cur.F_msg)
		ca := Unbox(cur.F_cause)
		if !ca.IsSome() {
			break
		}
		cur = ca.Unwrap()
		depth++
	}
	return CloneCoreFail(f)
}

func CheckExecResultUTF8(bridgeName string, r ExecResult) ExecResult {
	CheckUTF8(bridgeName, r.F_stdout)
	CheckUTF8(bridgeName, r.F_stderr)
	return r
}

type nodeValidator struct {
	bridgeName  string
	count       int
	activeNode  map[*Node]bool
	activeList  map[*Node]bool
	activeMap   map[*NodeMapEntry]bool
	activeField map[*NodeField]bool
}

func (v *nodeValidator) walk(n Node, depth int) {
	if depth > maxNodeDepth {
		RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回的 Node 嵌套深度超过上限 (%d)", v.bridgeName, maxNodeDepth))
	}
	v.count++
	if v.count > maxNodeCount {
		RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回的 Node 总节点数超过上限 (%d)", v.bridgeName, maxNodeCount))
	}
	switch n.Kind {
	case NodeNull, NodeBool, NodeInt, NodeFloat, NodeBytes, NodeNone:
		return
	case NodeStr:
		CheckUTF8(v.bridgeName, n.Str)
	case NodeSome:
		if n.Inner == nil {
			RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回非法 NodeSome: Inner 不能为空", v.bridgeName))
		}
		if v.activeNode[n.Inner] {
			RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回含循环引用的 NodeSome", v.bridgeName))
		}
		v.activeNode[n.Inner] = true
		v.walk(*n.Inner, depth+1)
		delete(v.activeNode, n.Inner)
	case NodeList:
		if len(n.List) == 0 {
			return
		}
		key := &n.List[0]
		if v.activeList[key] {
			RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回含循环引用的 NodeList", v.bridgeName))
		}
		v.activeList[key] = true
		for _, el := range n.List {
			v.walk(el, depth+1)
		}
		delete(v.activeList, key)
	case NodeMap:
		if len(n.Map) == 0 {
			return
		}
		key := &n.Map[0]
		if v.activeMap[key] {
			RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回含循环引用的 NodeMap", v.bridgeName))
		}
		v.activeMap[key] = true
		for _, en := range n.Map {
			v.walk(en.Key, depth+1)
			v.walk(en.Val, depth+1)
		}
		delete(v.activeMap, key)
	case NodeRecord:
		CheckUTF8(v.bridgeName, n.TypeName)
		if len(n.Fields) == 0 {
			return
		}
		key := &n.Fields[0]
		if v.activeField[key] {
			RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回含循环引用的 NodeRecord", v.bridgeName))
		}
		v.activeField[key] = true
		for _, f := range n.Fields {
			CheckUTF8(v.bridgeName, f.Name)
			v.walk(f.Val, depth+1)
		}
		delete(v.activeField, key)
	case NodeVariant:
		CheckUTF8(v.bridgeName, n.TypeName)
		CheckUTF8(v.bridgeName, n.Tag)
		if n.Tag == "" {
			RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回非法 NodeVariant: Tag 不能为空", v.bridgeName))
		}
		if n.Payload != nil {
			if v.activeNode[n.Payload] {
				RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回含循环引用的 NodeVariant", v.bridgeName))
			}
			v.activeNode[n.Payload] = true
			v.walk(*n.Payload, depth+1)
			delete(v.activeNode, n.Payload)
		}
	default:
		RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回非法 NodeKind: %d", v.bridgeName, int(n.Kind)))
	}
}

func ValidateNode(bridgeName string, n Node) Node {
	v := &nodeValidator{
		bridgeName:  bridgeName,
		activeNode:  make(map[*Node]bool),
		activeList:  make(map[*Node]bool),
		activeMap:   make(map[*NodeMapEntry]bool),
		activeField: make(map[*NodeField]bool),
	}
	v.walk(n, 0)
	return n
}

func ValidateNodeUTF8(bridgeName string, n Node) Node {
	return ValidateNode(bridgeName, n)
}

func BytesCopySlice(b Bytes) []byte {
	if len(b.Data) == 0 {
		return []byte{}
	}
	out := make([]byte, len(b.Data))
	copy(out, b.Data)
	return out
}

func BytesFromCopy(raw []byte) Bytes {
	if len(raw) == 0 {
		return Bytes{}
	}
	out := make([]byte, len(raw))
	copy(out, raw)
	return Bytes{Data: out}
}

func MapOpt[A, B any](o Opt[A], fn func(A) B) Opt[B] {
	if !o.IsSome() {
		return None[B]()
	}
	return Some(fn(o.Unwrap()))
}

func MapRes[A, B, C, D any](r Res[A, B], fnOk func(A) C, fnErr func(B) D) Res[C, D] {
	if r.IsOk() {
		return Ok[C, D](fnOk(r.UnwrapOk()))
	}
	return ErrWithTrace[C, D](fnErr(r.UnwrapErr()), r.ErrTrace())
}

func MapList[A, B any](l List[A], fn func(A) B) List[B] {
	es := l.rawElems()
	if len(es) == 0 {
		return List[B]{}
	}
	out := make([]B, len(es))
	for i, el := range es {
		out[i] = fn(el)
	}
	return NewList(out...)
}

func MapMap[K1, V1, K2, V2 any](m Map[K1, V1], fnK func(K1) K2, fnV func(V1) V2) Map[K2, V2] {
	es := m.rawEntries()
	if len(es) == 0 {
		return Map[K2, V2]{}
	}
	entries := make([]MapEntry[K2, V2], len(es))
	for i, en := range es {
		entries[i] = MapEntry[K2, V2]{Key: fnK(en.Key), Val: fnV(en.Val)}
	}
	return NewMap(entries...)
}

func CheckBridgeDepth(bridgeName string, depth int) {
	if depth > maxNodeDepth {
		RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回数据结构嵌套深度超过上限 (%d)", bridgeName, maxNodeDepth))
	}
}

func CheckOpenMode(bridgeName string, v OpenMode) OpenMode {
	switch v.(type) {
	case OpenModeRead, OpenModeWrite, OpenModeAppend, OpenModeReadWrite:
		return v
	default:
		RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回了非法或空/指针 fs.OpenMode 变体 (%T)", bridgeName, v))
		return OpenModeRead{}
	}
}

func CheckSendStatus(bridgeName string, v SendStatus) SendStatus {
	switch v.(type) {
	case SendStatusSent, SendStatusFull, SendStatusClosed:
		return v
	default:
		RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回了非法或空/指针 sync.SendStatus 变体 (%T)", bridgeName, v))
		return SendStatusClosed{}
	}
}

func MapRecvStatusIn[D, H any](v RecvStatus[D], fn func(D) H) RecvStatus[H] {
	switch x := v.(type) {
	case RecvStatusVal[D]:
		return RecvStatusVal[H]{V: fn(x.V)}
	case RecvStatusEmpty[D]:
		return RecvStatusEmpty[H]{}
	case RecvStatusClosed[D]:
		return RecvStatusClosed[H]{}
	default:
		RaiseAbort("[BRIDGE_CONTRACT_VIOLATION] 未知 sync.RecvStatus 变体")
		return RecvStatusClosed[H]{}
	}
}

func MapRecvStatusOut[H, D any](bridgeName string, v RecvStatus[H], fn func(H) D) RecvStatus[D] {
	switch x := v.(type) {
	case RecvStatusVal[H]:
		return RecvStatusVal[D]{V: fn(x.V)}
	case RecvStatusEmpty[H]:
		return RecvStatusEmpty[D]{}
	case RecvStatusClosed[H]:
		return RecvStatusClosed[D]{}
	default:
		RaiseAbort(fmt.Sprintf("[BRIDGE_CONTRACT_VIOLATION] bridge %s 返回了非法或空/指针 sync.RecvStatus 变体 (%T)", bridgeName, v))
		return RecvStatusClosed[D]{}
	}
}
