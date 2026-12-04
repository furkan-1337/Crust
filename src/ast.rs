use crate::span::Span;
use crate::token::{FloatSuffix, IntSuffix};
use crate::types::{OverloadOp, ParamPassMode};

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub items: Vec<TopLevel>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TopLevel {
    Using(UsingDecl),
    Namespace(NamespaceDecl),
    Class(ClassDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Interface(InterfaceDecl),
    Function(FuncDecl),
    Extern(ExternDecl),
    Stmt(Stmt),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsingKind {
    Namespace(Vec<String>),
    Alias { alias: String, path: Vec<String> },
    File(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsingDecl {
    pub kind: UsingKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamespaceDecl {
    pub path: Vec<String>,
    pub items: Vec<TopLevel>,
    pub is_file_scoped: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenericConstraint {
    BaseType(TypeExpr),
    Struct,
    Class,
    Unmanaged,
    NotNull,
    New,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeParam {
    pub name: String,
    pub constraints: Vec<(GenericConstraint, Span)>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Private,
    Protected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodModifier {
    Normal,
    Virtual,
    Override,
    Abstract,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub args: Vec<String>,
    pub named: Vec<(String, String)>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeExpr {
    SByte,
    Byte,
    Short,
    UShort,
    Int,
    UInt,
    Long,
    ULong,
    NInt,
    NUInt,
    Float,
    Double,
    Bool,
    String,
    Void,
    Named {
        path: Vec<String>,
        type_args: Vec<TypeExpr>,
    },
    Tuple(Vec<(Option<String>, TypeExpr)>),
    Array(Box<TypeExpr>),
    Nullable(Box<TypeExpr>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DtorDecl {
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OperatorDecl {
    pub visibility: Visibility,
    pub return_ty: TypeExpr,
    pub op: OverloadOp,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexerDecl {
    pub visibility: Visibility,
    pub value_ty: TypeExpr,
    pub key_param: Param,
    pub getter: Option<Vec<Stmt>>,
    pub setter: Option<Vec<Stmt>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyAccessorBody {
    Auto,
    Block(Vec<Stmt>),
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropertyAccessorDecl {
    pub visibility: Option<Visibility>,
    pub body: PropertyAccessorBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropertyDecl {
    pub visibility: Visibility,
    pub is_static: bool,
    pub modifier: MethodModifier,
    pub ty: TypeExpr,
    pub name: String,
    pub getter: Option<PropertyAccessorDecl>,
    pub setter: Option<PropertyAccessorDecl>,
    pub setter_is_init: bool,
    pub init: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InterfacePropertyDecl {
    pub ty: TypeExpr,
    pub name: String,
    pub has_get: bool,
    pub has_set: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassDecl {
    pub attrs: Vec<Attribute>,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub is_abstract: bool,
    pub bases: Vec<(TypeExpr, Span)>,
    pub fields: Vec<FieldDecl>,
    pub properties: Vec<PropertyDecl>,
    pub constructors: Vec<CtorDecl>,
    pub destructor: Option<DtorDecl>,
    pub methods: Vec<MethodDecl>,
    pub operators: Vec<OperatorDecl>,
    pub indexer: Option<IndexerDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructDecl {
    pub attrs: Vec<Attribute>,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub is_record: bool,
    pub interfaces: Vec<(TypeExpr, Span)>,
    pub fields: Vec<FieldDecl>,
    pub properties: Vec<PropertyDecl>,
    pub constructors: Vec<CtorDecl>,
    pub methods: Vec<MethodDecl>,
    pub operators: Vec<OperatorDecl>,
    pub indexer: Option<IndexerDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariantDecl {
    pub name: String,
    pub fields: Vec<Param>,
    pub value: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDecl {
    pub attrs: Vec<Attribute>,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub underlying_type: Option<(TypeExpr, Span)>,
    pub interfaces: Vec<(TypeExpr, Span)>,
    pub variants: Vec<EnumVariantDecl>,
    pub methods: Vec<MethodDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceMethodDecl {
    pub return_ty: TypeExpr,
    pub name: String,
    pub params: Vec<Param>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceDecl {
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub properties: Vec<InterfacePropertyDecl>,
    pub methods: Vec<InterfaceMethodDecl>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDecl {
    pub visibility: Visibility,
    pub is_static: bool,
    pub is_const: bool,
    pub is_weak: bool,
    pub ty: TypeExpr,
    pub name: String,
    pub init: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutVarDecl {
    pub ty: Option<TypeExpr>,
    pub name: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallArg {
    pub name: Option<String>,
    pub pass_mode: ParamPassMode,
    pub out_decl: Option<OutVarDecl>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CtorInit {
    Base(Vec<CallArg>, Span),
    This(Vec<CallArg>, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CtorDecl {
    pub visibility: Visibility,
    pub params: Vec<Param>,
    pub init: Option<CtorInit>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MethodDecl {
    pub attrs: Vec<Attribute>,
    pub visibility: Visibility,
    pub is_static: bool,
    pub is_extern: bool,
    pub modifier: MethodModifier,
    pub return_ty: TypeExpr,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub params: Vec<Param>,
    pub is_variadic: bool,
    pub body: Option<Vec<Stmt>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExternDecl {
    pub attrs: Vec<Attribute>,
    pub return_ty: TypeExpr,
    pub name: String,
    pub params: Vec<Param>,
    pub is_variadic: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FuncDecl {
    pub return_ty: TypeExpr,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub pass_mode: ParamPassMode,
    pub is_params: bool,
    pub ty: TypeExpr,
    pub name: String,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LambdaParam {
    pub ty: Option<TypeExpr>,
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LambdaBody {
    Expr(Box<Expr>),
    Block(Vec<Stmt>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DeconstructTarget {
    Var {
        ty: Option<TypeExpr>,
        name: String,
        span: Span,
    },
    Existing(Expr),
    Discard(Span),
    Nested(Vec<DeconstructTarget>, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ForEachBinding {
    Single {
        ty: Option<TypeExpr>,
        name: String,
    },
    Deconstruct {
        targets: Vec<DeconstructTarget>,
        is_var_prefix: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    VarDecl {
        is_const: bool,
        is_weak: bool,
        ty: Option<TypeExpr>,
        name: String,
        init: Option<Expr>,
        span: Span,
    },
    Deconstruct {
        targets: Vec<DeconstructTarget>,
        value: Expr,
        is_var_prefix: bool,
        span: Span,
    },
    Block(Vec<Stmt>, Span),
    If {
        cond: Expr,
        then_branch: Box<Stmt>,
        else_branch: Option<Box<Stmt>>,
        span: Span,
    },
    While {
        cond: Expr,
        body: Box<Stmt>,
        span: Span,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
        span: Span,
    },
    ForEach {
        binding: ForEachBinding,
        iterable: Expr,
        body: Box<Stmt>,
        span: Span,
    },
    Break(Span),
    Continue(Span),
    Return(Option<Expr>, Span),
    Try {
        try_block: Vec<Stmt>,
        catch_var: Option<String>,
        catch_type: Option<TypeExpr>,
        catch_block: Option<Vec<Stmt>>,
        finally_block: Option<Vec<Stmt>>,
        span: Span,
    },
    Throw(Expr, Span),
    ExprStmt(Expr, Span),
    UsingDecl {
        ty: Option<TypeExpr>,
        name: String,
        init: Expr,
        span: Span,
    },
    UsingBlock {
        var_decl: Option<(Option<TypeExpr>, String)>,
        resource: Expr,
        body: Box<Stmt>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Plus,
    BitNot,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    BitAndAssign,
    BitOrAssign,
    BitXorAssign,
    ShlAssign,
    ShrAssign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOp {
    Inc,
    Dec,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InterpPart {
    Literal(String),
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ValueBlockOrExpr {
    Expr(Box<Expr>),
    Block {
        stmts: Vec<Stmt>,
        tail: Option<Box<Expr>>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum EnumBind {
    Binding(String, Span),
    Wildcard(Span),
}

#[derive(Debug, Clone, PartialEq)]
pub enum WhenPattern {
    Wildcard(Span),
    Binding(String, Span),
    EnumVariant {
        enum_path: Vec<String>,
        enum_type_args: Vec<TypeExpr>,
        variant_name: String,
        bindings: Vec<EnumBind>,
        span: Span,
    },
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct WhenArm {
    pub patterns: Vec<WhenPattern>,
    pub guard: Option<Expr>,
    pub body: ValueBlockOrExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InitializerEntry {
    Member {
        name: String,
        value: Expr,
        span: Span,
    },
    Index {
        index: Expr,
        value: Expr,
        span: Span,
    },
    Add {
        args: Vec<Expr>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Int(u64, IntSuffix),
    Float(f64, FloatSuffix),
    Bool(bool),
    String(String),
    InterpolatedString(Vec<InterpPart>),
    Null,
    This,
    Base,
    Ident(String),
    SizeOf(TypeExpr),
    AlignOf(TypeExpr),
    OffsetOf {
        ty: TypeExpr,
        field: String,
    },
    IsType {
        expr: Box<Expr>,
        ty: TypeExpr,
        binding: Option<String>,
    },
    AsType {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    TypeApply {
        target: Box<Expr>,
        type_args: Vec<TypeExpr>,
    },
    Lambda {
        params: Vec<LambdaParam>,
        body: LambdaBody,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Assign {
        target: Box<Expr>,
        op: AssignOp,
        value: Box<Expr>,
    },
    Update {
        target: Box<Expr>,
        op: UpdateOp,
        prefix: bool,
    },
    Cast {
        ty: TypeExpr,
        expr: Box<Expr>,
    },
    Await(Box<Expr>),
    Call {
        callee: Box<Expr>,
        args: Vec<CallArg>,
    },
    Member {
        object: Box<Expr>,
        name: String,
    },
    NullConditionalMember {
        object: Box<Expr>,
        name: String,
    },
    NullConditionalCall {
        object: Box<Expr>,
        method: String,
        args: Vec<CallArg>,
    },
    NullCoalesce {
        left: Box<Expr>,
        right: Box<Expr>,
    },
    CatchExpr {
        expr: Box<Expr>,
        catch_var: Option<String>,
        handler: ValueBlockOrExpr,
    },
    WhenExpr {
        subject: Option<Box<Expr>>,
        arms: Vec<WhenArm>,
    },
    WithExpr {
        base: Box<Expr>,
        updates: Vec<(String, Expr, Span)>,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    NewObject {
        class_ty: TypeExpr,
        args: Vec<CallArg>,
        initializer: Option<Vec<InitializerEntry>>,
    },
    NewArray {
        elem_ty: TypeExpr,
        size: Box<Expr>,
    },
    StackAlloc {
        elem_ty: TypeExpr,
        size: Box<Expr>,
    },
    NewArrayInit {
        elem_ty: TypeExpr,
        elements: Vec<Expr>,
    },
    ArrayLit(Vec<Expr>),
    TupleLit(Vec<(Option<String>, Expr)>),
    Default(Option<TypeExpr>),
    Discard,
}
