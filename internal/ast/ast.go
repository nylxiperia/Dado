package ast

import "dado/internal/token"

type UnitKind string

const (
	UnitType   UnitKind = "type"
	UnitData   UnitKind = "data"
	UnitPack   UnitKind = "pack"
	UnitBridge UnitKind = "bridge"
	UnitApp    UnitKind = "app"
	UnitTest   UnitKind = "test"
)

// DefaultEntry 表示 type 底部 defaults { core.Ord: shop.order_by_id } 中的一条默认转接头登记
type DefaultEntry struct {
	ContractArea string
	ContractName string
	ImplArea     string
	ImplName     string
	Span         token.Span
}

func (d DefaultEntry) ContractFullName() string {
	return d.ContractArea + "." + d.ContractName
}

func (d DefaultEntry) ImplFullName() string {
	return d.ImplArea + "." + d.ImplName
}

// UnitID 表示跨多项目的全局唯一规范单元身份 (PackageID, FullName)（中层规范 4.1）
type UnitID struct {
	PackageID string // "main" / "stdlib" / "dep:<name>"
	FullName  string // "area.name"
}

func (id UnitID) String() string {
	if id.PackageID == "" {
		return id.FullName
	}
	return id.PackageID + "::" + id.FullName
}

func (id UnitID) IsZero() bool {
	return id.PackageID == "" && id.FullName == ""
}

// Unit 表示一个 .dado 文件对应的唯一顶层包单元
type Unit struct {
	Kind       UnitKind
	Sealed     bool     // 仅 type 支持 sealed type
	Area       string
	Name       string
	TypeParams []string // 泛型参数列表 [T, U]，仅 type / data / pack / bridge 支持
	Doc        string
	File       string
	Source     string // 原始源码文本（供第 2 层质检包 dado.UnitInfo 使用）
	PackageID       string // 所属包源："main" / "stdlib" / "dep:<name>"，用于规矩 C 与规范 UnitID 隔离
	Span            token.Span
	EndSpan         token.Span
	TypeDef         TypeDef        // UnitType
	Defaults        []DefaultEntry // UnitType 可选 defaults { ... } 默认转接头登记
	DefaultsSpan    token.Span
	DefaultsEndSpan token.Span
	DataExpr        Expr       // UnitData
	Params          []Param    // UnitPack / UnitBridge / UnitApp
	InSpan          token.Span // in (...) 起止行
	InEndSpan       token.Span
	ReturnType      TypeExpr   // UnitPack / UnitBridge / UnitApp
	OutSpan         token.Span // out 行
	Body            *BlockExpr // UnitPack / UnitApp / UnitTest
}

func (u *Unit) FullName() string {
	return u.Area + "." + u.Name
}

func (u *Unit) ID() UnitID {
	return UnitID{PackageID: u.PackageID, FullName: u.FullName()}
}

type Param struct {
	Mut     bool
	Name    string
	Type    TypeExpr
	Default Expr // 可选默认值，nil 表示必填（除非 IsAuto=true）
	IsAuto  bool // `= auto` 自动配对转接头参数
	Span    token.Span
}

// ---------- TypeDef (type 单元体) ----------

type TypeDef interface {
	typeDefNode()
	GetSpan() token.Span
}

type RecordField struct {
	Name string
	Type TypeExpr
	Span token.Span
}

type RecordTypeDef struct {
	Fields  []RecordField
	Span    token.Span
	EndSpan token.Span
}

func (*RecordTypeDef) typeDefNode()          {}
func (r *RecordTypeDef) GetSpan() token.Span { return r.Span }

type VariantKind int

const (
	VariantUnit   VariantKind = iota // Pending
	VariantTuple                     // Failed(str)
	VariantRecord                    // Paid { amount: int, tx_id: str }
)

type EnumVariantDef struct {
	Name      string
	Kind      VariantKind
	TupleType TypeExpr      // VariantTuple
	Fields    []RecordField // VariantRecord
	Span      token.Span
	EndSpan   token.Span
}

type EnumTypeDef struct {
	Variants []EnumVariantDef
	Span     token.Span
	EndSpan  token.Span
}

func (*EnumTypeDef) typeDefNode()          {}
func (e *EnumTypeDef) GetSpan() token.Span { return e.Span }

type AliasTypeDef struct {
	Target TypeExpr
	Span   token.Span
}

func (*AliasTypeDef) typeDefNode()          {}
func (a *AliasTypeDef) GetSpan() token.Span { return a.Span }

// ---------- TypeExpr (类型表达式) ----------

type TypeExpr interface {
	typeExprNode()
	GetSpan() token.Span
}

type NamedTypeExpr struct {
	Area     string     // 空表示基础类型或泛型类型参数如 T
	Name     string
	TypeArgs []TypeExpr // 泛型实参，如 api.Page[shop.Order]
	Span     token.Span
}

func (*NamedTypeExpr) typeExprNode()          {}
func (n *NamedTypeExpr) GetSpan() token.Span  { return n.Span }
func (n *NamedTypeExpr) FullName() string {
	if n.Area == "" {
		return n.Name
	}
	return n.Area + "." + n.Name
}

type UnitTypeExpr struct {
	Span token.Span
}

func (*UnitTypeExpr) typeExprNode()         {}
func (u *UnitTypeExpr) GetSpan() token.Span { return u.Span }

type ListTypeExpr struct {
	Elem TypeExpr
	Span token.Span
}

func (*ListTypeExpr) typeExprNode()         {}
func (l *ListTypeExpr) GetSpan() token.Span { return l.Span }

type MapTypeExpr struct {
	Key  TypeExpr
	Val  TypeExpr
	Span token.Span
}

func (*MapTypeExpr) typeExprNode()         {}
func (m *MapTypeExpr) GetSpan() token.Span { return m.Span }

type RecordTypeExpr struct {
	Fields  []RecordField
	Span    token.Span
	EndSpan token.Span
}

func (*RecordTypeExpr) typeExprNode()         {}
func (r *RecordTypeExpr) GetSpan() token.Span { return r.Span }

type FnParamType struct {
	Mut  bool
	Name string // 2+ 参数时必填并纳入类型身份
	Type TypeExpr
	Span token.Span
}

type FnTypeExpr struct {
	TypeParams []string // 第 3 阶显式泛型名片 fn[T](list[T]) -> T?
	Params     []FnParamType
	Return     TypeExpr
	Span       token.Span
}

func (*FnTypeExpr) typeExprNode()         {}
func (f *FnTypeExpr) GetSpan() token.Span { return f.Span }

type OptTypeExpr struct {
	Inner TypeExpr
	Span  token.Span
}

func (*OptTypeExpr) typeExprNode()         {}
func (o *OptTypeExpr) GetSpan() token.Span { return o.Span }

type ResTypeExpr struct {
	Ok   TypeExpr
	Err  TypeExpr // nil 表示 core.Fail
	Span token.Span
}

func (*ResTypeExpr) typeExprNode()         {}
func (r *ResTypeExpr) GetSpan() token.Span { return r.Span }

// ---------- Stmt ----------

type Stmt interface {
	stmtNode()
	GetSpan() token.Span
}

type LetStmt struct {
	Mut     bool
	Name    string
	Type    TypeExpr // 可选显式类型标注
	Value   Expr
	Span    token.Span
	EndSpan token.Span
}

func (*LetStmt) stmtNode()             {}
func (s *LetStmt) GetSpan() token.Span { return s.Span }

type AssignStmt struct {
	Target  Expr // ident 或 ident.field...
	Value   Expr
	Span    token.Span
	EndSpan token.Span
}

func (*AssignStmt) stmtNode()             {}
func (s *AssignStmt) GetSpan() token.Span { return s.Span }

type ExprStmt struct {
	Expr    Expr
	Span    token.Span
	EndSpan token.Span
}

func (*ExprStmt) stmtNode()             {}
func (s *ExprStmt) GetSpan() token.Span { return s.Span }

// ---------- Expr ----------

type Expr interface {
	exprNode()
	GetSpan() token.Span
}

type IntLit struct {
	Value int64
	Span  token.Span
}

func (*IntLit) exprNode()             {}
func (e *IntLit) GetSpan() token.Span { return e.Span }

type FloatLit struct {
	Value float64
	Raw   string // 原始词法文本，保真 1.0 / 1e5 等格式（次中层规范 4.1）
	Span  token.Span
}

func (*FloatLit) exprNode()             {}
func (e *FloatLit) GetSpan() token.Span { return e.Span }

type BoolLit struct {
	Value bool
	Span  token.Span
}

func (*BoolLit) exprNode()             {}
func (e *BoolLit) GetSpan() token.Span { return e.Span }

type StrLit struct {
	Value string
	Span  token.Span
}

func (*StrLit) exprNode()             {}
func (e *StrLit) GetSpan() token.Span { return e.Span }

type FStringPart struct {
	IsExpr bool
	Text   string // IsExpr == false
	Expr   Expr   // IsExpr == true
	Span   token.Span
}

type FStringExpr struct {
	Parts []FStringPart
	Span  token.Span
}

func (*FStringExpr) exprNode()             {}
func (e *FStringExpr) GetSpan() token.Span { return e.Span }

type NoneLit struct {
	Span token.Span
}

func (*NoneLit) exprNode()             {}
func (e *NoneLit) GetSpan() token.Span { return e.Span }

type UnitLit struct {
	Span token.Span
}

func (*UnitLit) exprNode()             {}
func (e *UnitLit) GetSpan() token.Span { return e.Span }

type IdentExpr struct {
	Name string
	Span token.Span
}

func (*IdentExpr) exprNode()             {}
func (e *IdentExpr) GetSpan() token.Span { return e.Span }

type FieldExpr struct {
	X     Expr
	Field string
	Span  token.Span
}

func (*FieldExpr) exprNode()             {}
func (e *FieldExpr) GetSpan() token.Span { return e.Span }

// GenericInstExpr 表示显式泛型实例化，如 list.first[int] / api.Page[int] / box.Maybe[int]
type GenericInstExpr struct {
	X        Expr
	TypeArgs []TypeExpr
	Span     token.Span
}

func (*GenericInstExpr) exprNode()             {}
func (e *GenericInstExpr) GetSpan() token.Span { return e.Span }

type RecordFieldInit struct {
	Name      string
	Value     Expr
	Shorthand bool // true 表示同名简写 `amount:`
	Span      token.Span
	EndSpan   token.Span
}

// RecordLit 表示 rec { ... } 匿名记录、area.Type { ... } / area.Type[T] { ... } 具名记录、
// 或带数据枚举记录变体构造 area.Enum.Variant { ... } / area.Enum[T].Variant { ... }
type RecordLit struct {
	TypeName *NamedTypeExpr // 具名记录构造（可含 TypeArgs）
	Variant  string         // 非空表示构造枚举的具名记录变体（如 pay.Status.Paid { ... }）
	Fields   []RecordFieldInit
	Span     token.Span
	EndSpan  token.Span
}

func (*RecordLit) exprNode()             {}
func (e *RecordLit) GetSpan() token.Span { return e.Span }

type ListLit struct {
	ElemType TypeExpr // 可选，如 list[int] { 1, 2 } 或 list { 1, 2 }
	Elems    []Expr
	Span     token.Span
	EndSpan  token.Span
}

func (*ListLit) exprNode()             {}
func (e *ListLit) GetSpan() token.Span { return e.Span }

type MapEntry struct {
	Key     Expr
	Value   Expr
	Span    token.Span
	EndSpan token.Span
}

type MapLit struct {
	KeyType TypeExpr // 可选，如 map[str, int] { ... } 或 map { ... }
	ValType TypeExpr // 可选
	Entries []MapEntry
	Span    token.Span
	EndSpan token.Span
}

func (*MapLit) exprNode()             {}
func (e *MapLit) GetSpan() token.Span { return e.Span }

type FnLit struct {
	Params        []Param
	ParamsEndSpan token.Span
	ReturnType    TypeExpr
	Body          *BlockExpr
	Span          token.Span
	EndSpan       token.Span
}

func (*FnLit) exprNode()             {}
func (e *FnLit) GetSpan() token.Span { return e.Span }

type CallArg struct {
	Mut       bool
	Name      string // 空表示位置参数（仅单实参调用合法）
	Value     Expr
	Shorthand bool // true 表示同名简写 `amount:` / `mut items:`
	Span      token.Span
	EndSpan   token.Span
}

type CallExpr struct {
	Callee  Expr
	Args    []CallArg
	Span    token.Span
	EndSpan token.Span
}

func (*CallExpr) exprNode()             {}
func (e *CallExpr) GetSpan() token.Span { return e.Span }

type PipeExpr struct {
	Left  Expr
	Right Expr
	Span  token.Span
}

func (*PipeExpr) exprNode()             {}
func (e *PipeExpr) GetSpan() token.Span { return e.Span }

type UnaryExpr struct {
	Op   token.Kind
	X    Expr
	Span token.Span
}

func (*UnaryExpr) exprNode()             {}
func (e *UnaryExpr) GetSpan() token.Span { return e.Span }

type BinaryExpr struct {
	Op    token.Kind
	Left  Expr
	Right Expr
	Span  token.Span
}

func (*BinaryExpr) exprNode()             {}
func (e *BinaryExpr) GetSpan() token.Span { return e.Span }

type TryExpr struct {
	X    Expr
	Span token.Span
}

func (*TryExpr) exprNode()             {}
func (e *TryExpr) GetSpan() token.Span { return e.Span }

type OkExpr struct {
	X    Expr
	Span token.Span
}

func (*OkExpr) exprNode()             {}
func (e *OkExpr) GetSpan() token.Span { return e.Span }

type ErrExpr struct {
	X    Expr
	Span token.Span
}

func (*ErrExpr) exprNode()             {}
func (e *ErrExpr) GetSpan() token.Span { return e.Span }

type SomeExpr struct {
	X    Expr
	Span token.Span
}

func (*SomeExpr) exprNode()             {}
func (e *SomeExpr) GetSpan() token.Span { return e.Span }

type BlockExpr struct {
	Stmts   []Stmt
	Tail    Expr // 块末尾求值表达式，可为 nil（此时求值为 ()）
	Span    token.Span
	EndSpan token.Span
}

func (*BlockExpr) exprNode()             {}
func (e *BlockExpr) GetSpan() token.Span { return e.Span }

type IfExpr struct {
	Cond    Expr
	Then    *BlockExpr
	Else    Expr // *IfExpr 或 *BlockExpr 或 nil
	Span    token.Span
	EndSpan token.Span
}

func (*IfExpr) exprNode()             {}
func (e *IfExpr) GetSpan() token.Span { return e.Span }

type MatchArm struct {
	Pattern Pattern
	Guard   Expr // 可选 `if <bool expr>` 分支守卫
	Body    Expr
	Span    token.Span
	EndSpan token.Span
}

type MatchExpr struct {
	Target  Expr
	Arms    []MatchArm
	Span    token.Span
	EndSpan token.Span
}

func (*MatchExpr) exprNode()             {}
func (e *MatchExpr) GetSpan() token.Span { return e.Span }

type ForExpr struct {
	Var     string
	Iter    Expr
	Body    *BlockExpr
	Span    token.Span
	EndSpan token.Span
}

func (*ForExpr) exprNode()             {}
func (e *ForExpr) GetSpan() token.Span { return e.Span }

type WhileExpr struct {
	Cond    Expr
	Body    *BlockExpr
	Span    token.Span
	EndSpan token.Span
}

func (*WhileExpr) exprNode()             {}
func (e *WhileExpr) GetSpan() token.Span { return e.Span }

type RetExpr struct {
	Value Expr // 可为 nil，此时返回 ()
	Span  token.Span
}

func (*RetExpr) exprNode()             {}
func (e *RetExpr) GetSpan() token.Span { return e.Span }

type BreakExpr struct {
	Span token.Span
}

func (*BreakExpr) exprNode()             {}
func (e *BreakExpr) GetSpan() token.Span { return e.Span }

type ContinueExpr struct {
	Span token.Span
}

func (*ContinueExpr) exprNode()             {}
func (e *ContinueExpr) GetSpan() token.Span { return e.Span }

// ---------- Pattern（支持任意层嵌套拆包 + 开放字段匹配） ----------

type Pattern interface {
	patternNode()
	GetSpan() token.Span
}

type WildcardPat struct {
	Span token.Span
}

func (*WildcardPat) patternNode()          {}
func (p *WildcardPat) GetSpan() token.Span { return p.Span }

// FieldPat 表示记录/枚举记录变体的单个字段匹配项（支持 `{ let amount }` 或 `{ amount: 0 }` 或 `{ amount: some(let a) }`）
type FieldPat struct {
	Name      string
	Pat       Pattern
	Shorthand bool // true 表示同名简写 `{ let amount }`
	Span      token.Span
}

// EnumPat 支持三种变体拆包：
// - .Pending (VariantUnit)
// - .Failed(let reason) / .Failed("err") (VariantTuple)
// - .Paid { let amount, tx_id: "01" } / .Paid {} (VariantRecord)
type EnumPat struct {
	Variant string
	Kind    VariantKind
	Inner   Pattern    // VariantTuple
	Fields  []FieldPat // VariantRecord
	Span    token.Span
}

func (*EnumPat) patternNode()          {}
func (p *EnumPat) GetSpan() token.Span { return p.Span }

// RecordPat 支持对匿名或具名记录做开放字段拆包：`rec { let x, y: 0 }` / `shop.Order { let id }`
type RecordPat struct {
	TypeName *NamedTypeExpr // nil 表示 rec { ... }
	Fields   []FieldPat
	Span     token.Span
}

func (*RecordPat) patternNode()          {}
func (p *RecordPat) GetSpan() token.Span { return p.Span }

type SomePat struct {
	Inner Pattern
	Span  token.Span
}

func (*SomePat) patternNode()          {}
func (p *SomePat) GetSpan() token.Span { return p.Span }

type NonePat struct {
	Span token.Span
}

func (*NonePat) patternNode()          {}
func (p *NonePat) GetSpan() token.Span { return p.Span }

type OkPat struct {
	Inner Pattern
	Span  token.Span
}

func (*OkPat) patternNode()          {}
func (p *OkPat) GetSpan() token.Span { return p.Span }

type ErrPat struct {
	Inner Pattern
	Span  token.Span
}

func (*ErrPat) patternNode()          {}
func (p *ErrPat) GetSpan() token.Span { return p.Span }

type LitPat struct {
	Value Expr // IntLit / StrLit / BoolLit
	Span  token.Span
}

func (*LitPat) patternNode()          {}
func (p *LitPat) GetSpan() token.Span { return p.Span }

// BindPat 仅通过显式 `let x` 构造
type BindPat struct {
	Name string
	Span token.Span
}

func (*BindPat) patternNode()          {}
func (p *BindPat) GetSpan() token.Span { return p.Span }
