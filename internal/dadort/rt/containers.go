package dado_rt

import (
	"context"
	"fmt"
	"math"
	"strings"
	"sync/atomic"
	"unicode/utf8"
)

// ---------- Opt[T] ----------

type DadoOptMarker interface {
	DadoIsOpt()
}

type Opt[T any] struct {
	ptr *T
}

func (Opt[T]) DadoIsOpt() {}

func None[T any]() Opt[T] {
	return Opt[T]{}
}

func Some[T any](v T) Opt[T] {
	FreezeVal(v)
	cp := v
	return Opt[T]{ptr: &cp}
}

func (o Opt[T]) IsSome() bool { return o.ptr != nil }

func (o Opt[T]) Unwrap() T {
	if o.ptr == nil {
		RaiseAbort("[NONE_UNWRAP] 尝试解包 none")
	}
	return *o.ptr
}

func (o Opt[T]) DadoEqual(other any) bool {
	x, ok := other.(Opt[T])
	if !ok {
		return false
	}
	if o.ptr == nil && x.ptr == nil {
		return true
	}
	if o.ptr == nil || x.ptr == nil {
		return false
	}
	return Equal(*o.ptr, *x.ptr)
}

func (o Opt[T]) DadoHash() uint64 {
	if o.ptr == nil {
		return 0x1a2b3c4d5e6f7081
	}
	return HashCombine(0x2b3c4d5e6f708192, HashValue(*o.ptr))
}

func (o Opt[T]) DadoDebugStr() string {
	if o.ptr == nil {
		return "none"
	}
	return "some(" + DebugStr(*o.ptr) + ")"
}

func (o Opt[T]) DadoString() string {
	if o.ptr == nil {
		return "none"
	}
	return "some(" + FormatVal(*o.ptr) + ")"
}

func (o Opt[T]) DadoFreeze() {
	if o.ptr != nil {
		FreezeVal(*o.ptr)
	}
}

// ---------- Res[T, E] ----------

type Res[T any, E any] struct {
	ok    bool
	val   *T
	err   *E
	trace *ErrTrace // 隐藏不可变夹层（ok 路径恒为 nil；== / DadoHash / Codec / match 忽略）
}

func Ok[T any, E any](v T) Res[T, E] {
	FreezeVal(v)
	cp := v
	return Res[T, E]{ok: true, val: &cp}
}

func Err[T any, E any](e E) Res[T, E] {
	FreezeVal(e)
	cp := e
	return Res[T, E]{ok: false, err: &cp}
}

func ErrWithTrace[T any, E any](e E, trace *ErrTrace) Res[T, E] {
	FreezeVal(e)
	cp := e
	return Res[T, E]{ok: false, err: &cp, trace: trace}
}

// ForwardErr 在解码器/容器转发内层业务错误时原样保留隐藏 ? 错误传播链。
func ForwardErr[T any, U any, E any](src Res[U, E]) Res[T, E] {
	return ErrWithTrace[T, E](src.UnwrapErr(), src.ErrTrace())
}

func (r Res[T, E]) IsOk() bool          { return r.ok }
func (r Res[T, E]) IsResErr() bool      { return !r.ok }
func (r Res[T, E]) ErrTrace() *ErrTrace { return r.trace }

func (r Res[T, E]) UnwrapOk() T {
	if !r.ok || r.val == nil {
		RaiseAbort("[RES_UNWRAP] 尝试从 err 解包 ok 值")
	}
	return *r.val
}

func (r Res[T, E]) UnwrapErr() E {
	if r.ok || r.err == nil {
		RaiseAbort("[RES_UNWRAP] 尝试从 ok 解包 err 值")
	}
	return *r.err
}

func (r Res[T, E]) DadoEqual(other any) bool {
	x, ok := other.(Res[T, E])
	if !ok || r.ok != x.ok {
		return false
	}
	if r.ok {
		return Equal(r.UnwrapOk(), x.UnwrapOk())
	}
	return Equal(r.UnwrapErr(), x.UnwrapErr())
}

func (r Res[T, E]) DadoHash() uint64 {
	if r.ok {
		return HashCombine(0x3c4d5e6f708192a3, HashValue(r.UnwrapOk()))
	}
	return HashCombine(0x4d5e6f708192a3b4, HashValue(r.UnwrapErr()))
}

func (r Res[T, E]) DadoDebugStr() string {
	if r.ok {
		return "ok(" + DebugStr(r.UnwrapOk()) + ")"
	}
	return "err(" + DebugStr(r.UnwrapErr()) + ")"
}

func (r Res[T, E]) DadoString() string {
	if r.ok {
		return "ok(" + FormatVal(r.UnwrapOk()) + ")"
	}
	return "err(" + FormatVal(r.UnwrapErr()) + ")"
}

func (r Res[T, E]) DadoFreeze() {
	if r.ok && r.val != nil {
		FreezeVal(*r.val)
	} else if !r.ok && r.err != nil {
		FreezeVal(*r.err)
	}
}

// ---------- List[T] (线程安全单调写时拷贝 COW) ----------

type listData[T any] struct {
	elems  []T
	shared atomic.Bool
}

type List[T any] struct {
	d *listData[T]
}

func NewList[T any](elems ...T) List[T] {
	if len(elems) == 0 {
		return List[T]{}
	}
	cp := make([]T, len(elems))
	for i, e := range elems {
		FreezeVal(e)
		cp[i] = e
	}
	return List[T]{d: &listData[T]{elems: cp}}
}

func (l List[T]) rawElems() []T {
	if l.d == nil {
		return nil
	}
	return l.d.elems
}

func (l List[T]) Elems() []T {
	if l.d == nil || len(l.d.elems) == 0 {
		return nil
	}
	cp := make([]T, len(l.d.elems))
	for i, e := range l.d.elems {
		FreezeVal(e)
		cp[i] = e
	}
	return cp
}

func (l List[T]) DadoFreeze() {
	if l.d == nil || l.d.shared.Load() {
		return
	}
	for i := range l.d.elems {
		FreezeVal(l.d.elems[i])
	}
	l.d.shared.Store(true)
}

func (l List[T]) DadoEqual(other any) bool {
	o, ok := other.(List[T])
	if !ok {
		return false
	}
	a, b := l.rawElems(), o.rawElems()
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if !Equal(a[i], b[i]) {
			return false
		}
	}
	return true
}

func (l List[T]) DadoHash() uint64 {
	h := uint64(0x5e6f708192a3b4c5)
	for _, e := range l.rawElems() {
		h = HashCombine(h, HashValue(e))
	}
	return h
}

func (l List[T]) DadoDebugStr() string {
	es := l.rawElems()
	if len(es) == 0 {
		return "list {}"
	}
	parts := make([]string, len(es))
	for i, e := range es {
		parts[i] = DebugStr(e)
	}
	return "list { " + strings.Join(parts, ", ") + " }"
}

func (l List[T]) DadoString() string {
	es := l.rawElems()
	if len(es) == 0 {
		return "list {}"
	}
	parts := make([]string, len(es))
	for i, e := range es {
		parts[i] = FormatVal(e)
	}
	return "list { " + strings.Join(parts, ", ") + " }"
}

func ListLen[T any](_ context.Context, items List[T]) int64 {
	return int64(len(items.rawElems()))
}

func ListAt[T any](_ context.Context, items List[T], at int64) T {
	es := items.rawElems()
	if at < 0 || at >= int64(len(es)) {
		RaiseAbort(fmt.Sprintf("[INDEX_OUT_OF_BOUNDS] list.at 下标越界: at=%d, len=%d", at, len(es)))
	}
	v := es[at]
	FreezeVal(v)
	return v
}

func ListPush[T any](_ context.Context, items *List[T], val T) Unit {
	FreezeVal(val)
	if items.d == nil {
		items.d = &listData[T]{elems: []T{val}}
		return Unit{}
	}
	if items.d.shared.Load() {
		cp := make([]T, len(items.d.elems), len(items.d.elems)+1)
		copy(cp, items.d.elems)
		cp = append(cp, val)
		items.d = &listData[T]{elems: cp}
		return Unit{}
	}
	items.d.elems = append(items.d.elems, val)
	return Unit{}
}

func ListPop[T any](_ context.Context, items *List[T]) Opt[T] {
	if items.d == nil || len(items.d.elems) == 0 {
		return None[T]()
	}
	last := items.d.elems[len(items.d.elems)-1]
	FreezeVal(last)
	if items.d.shared.Load() {
		cp := make([]T, len(items.d.elems)-1)
		copy(cp, items.d.elems[:len(items.d.elems)-1])
		items.d = &listData[T]{elems: cp}
		return Some(last)
	}
	var zero T
	items.d.elems[len(items.d.elems)-1] = zero
	items.d.elems = items.d.elems[:len(items.d.elems)-1]
	return Some(last)
}

func ListSet[T any](_ context.Context, items *List[T], at int64, val T) Unit {
	es := items.rawElems()
	if at < 0 || at >= int64(len(es)) {
		RaiseAbort(fmt.Sprintf("[INDEX_OUT_OF_BOUNDS] list.set 下标越界: at=%d, len=%d", at, len(es)))
	}
	FreezeVal(val)
	if items.d.shared.Load() {
		cp := make([]T, len(es))
		copy(cp, es)
		cp[at] = val
		items.d = &listData[T]{elems: cp}
		return Unit{}
	}
	items.d.elems[at] = val
	return Unit{}
}

// ---------- Map[K, V] (保持严格插入顺序 + 哈希桶 O(1) 查找 + 单调 COW，零 Go comparable 限制) ----------

type MapEntry[K any, V any] struct {
	Key K
	Val V
}

type mapData[K any, V any] struct {
	entries []MapEntry[K, V]
	buckets map[uint64][]int
	shared  atomic.Bool
}

type Map[K any, V any] struct {
	d *mapData[K, V]
}

func NewMap[K any, V any](entries ...MapEntry[K, V]) Map[K, V] {
	var m Map[K, V]
	if len(entries) == 0 {
		return m
	}
	m.d = &mapData[K, V]{
		entries: make([]MapEntry[K, V], 0, len(entries)),
		buckets: make(map[uint64][]int, len(entries)),
	}
	for _, e := range entries {
		m.setInPlace(e.Key, e.Val)
	}
	return m
}

func (m *Map[K, V]) ensureMutable() {
	if m.d == nil {
		m.d = &mapData[K, V]{buckets: make(map[uint64][]int)}
		return
	}
	if !m.d.shared.Load() {
		return
	}
	cpEntries := make([]MapEntry[K, V], len(m.d.entries))
	copy(cpEntries, m.d.entries)
	cpBuckets := make(map[uint64][]int, len(m.d.buckets))
	for h, idxs := range m.d.buckets {
		c := make([]int, len(idxs))
		copy(c, idxs)
		cpBuckets[h] = c
	}
	m.d = &mapData[K, V]{entries: cpEntries, buckets: cpBuckets}
}

func (m *Map[K, V]) setInPlace(key K, val V) {
	FreezeVal(key)
	FreezeVal(val)
	h := HashValue(key)
	if idxs, ok := m.d.buckets[h]; ok {
		for _, idx := range idxs {
			if Equal(m.d.entries[idx].Key, key) {
				m.d.entries[idx].Val = val
				return
			}
		}
	}
	idx := len(m.d.entries)
	m.d.entries = append(m.d.entries, MapEntry[K, V]{Key: key, Val: val})
	m.d.buckets[h] = append(m.d.buckets[h], idx)
}

func (m Map[K, V]) lookup(key K) (int, bool) {
	if m.d == nil || len(m.d.entries) == 0 {
		return -1, false
	}
	h := HashValue(key)
	for _, idx := range m.d.buckets[h] {
		if Equal(m.d.entries[idx].Key, key) {
			return idx, true
		}
	}
	return -1, false
}

func (m Map[K, V]) rawEntries() []MapEntry[K, V] {
	if m.d == nil {
		return nil
	}
	return m.d.entries
}

func (m Map[K, V]) Entries() []MapEntry[K, V] {
	if m.d == nil || len(m.d.entries) == 0 {
		return nil
	}
	cp := make([]MapEntry[K, V], len(m.d.entries))
	for i, en := range m.d.entries {
		FreezeVal(en.Key)
		FreezeVal(en.Val)
		cp[i] = en
	}
	return cp
}

func (m Map[K, V]) KeysSlice() []K {
	es := m.rawEntries()
	keys := make([]K, len(es))
	for i, e := range es {
		FreezeVal(e.Key)
		keys[i] = e.Key
	}
	return keys
}

func (m Map[K, V]) DadoFreeze() {
	if m.d == nil || m.d.shared.Load() {
		return
	}
	for i := range m.d.entries {
		FreezeVal(m.d.entries[i].Key)
		FreezeVal(m.d.entries[i].Val)
	}
	m.d.shared.Store(true)
}

func (m Map[K, V]) DadoEqual(other any) bool {
	o, ok := other.(Map[K, V])
	if !ok {
		return false
	}
	a, b := m.rawEntries(), o.rawEntries()
	if len(a) != len(b) {
		return false
	}
	for _, en := range a {
		idx, exists := o.lookup(en.Key)
		if !exists || !Equal(en.Val, b[idx].Val) {
			return false
		}
	}
	return true
}

func (m Map[K, V]) DadoHash() uint64 {
	// 与键插入顺序无关的组合哈希，保证两个相等 map 哈希一致
	var acc uint64 = 0x6f708192a3b4c5d6
	for _, en := range m.rawEntries() {
		eh := HashCombine(HashValue(en.Key), HashValue(en.Val))
		acc ^= eh
	}
	return acc
}

func (m Map[K, V]) DadoDebugStr() string {
	es := m.rawEntries()
	if len(es) == 0 {
		return "map {}"
	}
	parts := make([]string, len(es))
	for i, en := range es {
		parts[i] = DebugStr(en.Key) + ": " + DebugStr(en.Val)
	}
	return "map { " + strings.Join(parts, ", ") + " }"
}

func (m Map[K, V]) DadoString() string {
	es := m.rawEntries()
	if len(es) == 0 {
		return "map {}"
	}
	parts := make([]string, len(es))
	for i, en := range es {
		parts[i] = FormatVal(en.Key) + ": " + FormatVal(en.Val)
	}
	return "map { " + strings.Join(parts, ", ") + " }"
}

func MapLen[K any, V any](_ context.Context, items Map[K, V]) int64 {
	return int64(len(items.rawEntries()))
}

func MapGet[K any, V any](_ context.Context, items Map[K, V], key K) Opt[V] {
	return items.Get(key)
}

func (items Map[K, V]) Get(key K) Opt[V] {
	idx, ok := items.lookup(key)
	if !ok {
		return None[V]()
	}
	v := items.d.entries[idx].Val
	FreezeVal(v)
	return Some(v)
}

func MapSet[K any, V any](_ context.Context, items *Map[K, V], key K, val V) Unit {
	items.ensureMutable()
	items.setInPlace(key, val)
	return Unit{}
}

func MapDel[K any, V any](_ context.Context, items *Map[K, V], key K) Unit {
	idx, ok := items.lookup(key)
	if !ok {
		return Unit{}
	}
	items.ensureMutable()
	copy(items.d.entries[idx:], items.d.entries[idx+1:])
	var zero MapEntry[K, V]
	items.d.entries[len(items.d.entries)-1] = zero
	items.d.entries = items.d.entries[:len(items.d.entries)-1]
	// 重建哈希桶索引（保持严格插入序）
	nb := make(map[uint64][]int, len(items.d.entries))
	for i, en := range items.d.entries {
		h := HashValue(en.Key)
		nb[h] = append(nb[h], i)
	}
	items.d.buckets = nb
	return Unit{}
}

func MapKeys[K any, V any](_ context.Context, items Map[K, V]) List[K] {
	es := items.rawEntries()
	if len(es) == 0 {
		return List[K]{}
	}
	keys := make([]K, len(es))
	for i, e := range es {
		FreezeVal(e.Key)
		keys[i] = e.Key
	}
	return List[K]{d: &listData[K]{elems: keys}}
}

// ---------- Bytes (sealed type bytes.Bytes) ----------

type Bytes struct {
	Data []byte
}

func NewBytes(b []byte) Bytes {
	if len(b) == 0 {
		return Bytes{}
	}
	cp := make([]byte, len(b))
	copy(cp, b)
	return Bytes{Data: cp}
}

func (b Bytes) DadoEqual(other any) bool {
	o, ok := other.(Bytes)
	if !ok || len(b.Data) != len(o.Data) {
		return false
	}
	for i := range b.Data {
		if b.Data[i] != o.Data[i] {
			return false
		}
	}
	return true
}

func (b Bytes) DadoHash() uint64 {
	return HashString(string(b.Data))
}

func (b Bytes) DadoDebugStr() string { return "bytes.Bytes (sealed)" }

func (b Bytes) DadoString() string {
	parts := make([]string, len(b.Data))
	for i, x := range b.Data {
		parts[i] = fmt.Sprintf("%d", x)
	}
	if len(parts) == 0 {
		return "bytes.Bytes { raw: list {} }"
	}
	return "bytes.Bytes { raw: list { " + strings.Join(parts, ", ") + " } }"
}

func (b Bytes) DadoErrCode() string { return "bytes.Bytes" }

func (b Bytes) DadoFreeze() {}

func BytesLen(_ context.Context, raw Bytes) int64 {
	return int64(len(raw.Data))
}

func BytesAt(_ context.Context, raw Bytes, at int64) int64 {
	if at < 0 || at >= int64(len(raw.Data)) {
		RaiseAbort(fmt.Sprintf("[INDEX_OUT_OF_BOUNDS] bytes.at 下标越界: at=%d, len=%d", at, len(raw.Data)))
	}
	return int64(raw.Data[at])
}

func BytesFromStr(_ context.Context, text string) Bytes {
	return NewBytes([]byte(text))
}

func BytesFromList(_ context.Context, items List[int64]) Res[Bytes, CoreFail] {
	es := items.rawElems()
	buf := make([]byte, len(es))
	for i, v := range es {
		if v < 0 || v > 255 {
			return Err[Bytes, CoreFail](MakeFail("BYTE_OUT_OF_RANGE", fmt.Sprintf("字节值越界: %d (要求 0..255)", v), None[CoreFail]()))
		}
		buf[i] = byte(v)
	}
	return Ok[Bytes, CoreFail](Bytes{Data: buf})
}

func BytesToStr(_ context.Context, raw Bytes) Res[string, CoreFail] {
	if !utf8.Valid(raw.Data) {
		return Err[string, CoreFail](MakeFail("INVALID_UTF8", "字节序列不是合法 UTF-8 编码", None[CoreFail]()))
	}
	return Ok[string, CoreFail](string(raw.Data))
}

func BytesConcat(_ context.Context, items List[Bytes]) Bytes {
	es := items.rawElems()
	total := 0
	for _, b := range es {
		n := len(b.Data)
		if n > math.MaxInt-total {
			RaiseAbort("[INT_OVERFLOW] bytes.concat 总字节长度溢出")
		}
		total += n
	}
	if total == 0 {
		return Bytes{}
	}
	buf := make([]byte, total)
	off := 0
	for _, b := range es {
		off += copy(buf[off:], b.Data)
	}
	return Bytes{Data: buf}
}

func BytesSlice(_ context.Context, raw Bytes, start, end int64) Bytes {
	n := int64(len(raw.Data))
	if start < 0 || end < 0 || start > end || end > n {
		RaiseAbort(fmt.Sprintf("[INDEX_OUT_OF_BOUNDS] bytes.slice 区间越界: start=%d, end=%d, len=%d", start, end, n))
	}
	if start == end {
		return Bytes{}
	}
	// 必须独立拷贝，避免小切片永久钉死大底层数组
	buf := make([]byte, end-start)
	copy(buf, raw.Data[start:end])
	return Bytes{Data: buf}
}
