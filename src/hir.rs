use crate::ast::{AssignOp, UpdateOp};
use crate::span::Span;
use crate::types::{
    ClassKind, ExternMeta, FfiCallbackSig, NumKind, NumVal, StructLayoutInfo, Type,
    VariadicCallSig,
};

#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub classes: Vec<TypedClass>,
    pub enums: Vec<TypedEnum>,
    pub all_struct_class_ids: Vec<u16>,
    pub functions: Vec<TypedFunc>,
    pub total_globals: usize,
    pub global_names: Vec<String>,
    pub top_level: Vec<TypedStmt>,
    pub top_level_captured_locals: Vec<String>,
    pub entry_func: Option<u16>,
    pub exception_class_id: u16,
    pub permission_denied_class_id: u16,
    pub ffi_exception_class_id: u16,
    pub externs: Vec<ExternMeta>,
    pub variadic_sigs: Vec<VariadicCallSig>,
    pub callback_sigs: Vec<FfiCallbackSig>,
}

#[derive(Debug, Clone)]
pub struct TypedClass {
    pub id: u16,
    pub name: String,
    pub kind: ClassKind,
    pub layout: Option<StructLayoutInfo>,
    pub field_names: Vec<String>,
    pub field_types: Vec<Type>,
    pub field_is_weak: Vec<bool>,
    pub dtor_chain: Vec<u16>,
    pub ancestors: Vec<u16>,
    pub vtable: Vec<u16>,
    pub iface_tables: Vec<(u16, Vec<u16>)>,
}

#[derive(Debug, Clone)]
pub struct TypedEnum {
    pub id: u16,
    pub name: String,
    pub underlying: Option<NumKind>,
    pub is_flags: bool,
    pub variant_values: Vec<i128>,
    pub variant_names: Vec<String>,
    pub iface_tables: Vec<(u16, Vec<u16>)>,
}

#[derive(Debug, Clone)]
pub struct TypedFunc {
    pub id: u16,
    pub name: String,
    pub param_names: Vec<String>,
    pub param_count: u8,
    pub ref_param_indices: Vec<usize>,
    pub return_ty: Type,
    pub returns_this: bool,
    pub has_receiver: bool,
    pub is_closure: bool,
    pub captured_locals: Vec<String>,
    pub body: Vec<TypedStmt>,
}

#[derive(Debug, Clone)]
pub enum TypedCapture {
    Local(String),
    Upvalue(u16),
}

#[derive(Debug, Clone)]
pub enum TypedStmt {
    LocalDecl {
        name: String,
        ty: Type,
        is_const: bool,
        is_weak: bool,
        effectively_immutable: bool,
        init: Option<TypedExpr>,
    },
    GlobalDecl {
        slot: u16,
        ty: Type,
        is_const: bool,
        is_weak: bool,
        effectively_immutable: bool,
        init: Option<TypedExpr>,
    },
    Block(Vec<TypedStmt>),
    If {
        cond: TypedExpr,
        then_branch: Box<TypedStmt>,
        else_branch: Option<Box<TypedStmt>>,
    },
    While {
        cond: TypedExpr,
        body: Box<TypedStmt>,
    },
    For {
        init: Option<Box<TypedStmt>>,
        cond: Option<TypedExpr>,
        step: Option<TypedExpr>,
        body: Box<TypedStmt>,
    },
    Break,
    Continue,
    Return(Option<TypedExpr>),
    Try {
        try_block: Vec<TypedStmt>,
        catch_var: Option<String>,
        catch_class_id: Option<u16>,
        catch_block: Option<Vec<TypedStmt>>,
        finally_block: Option<Vec<TypedStmt>>,
    },
    Throw(TypedExpr),
    ExprStmt(TypedExpr),
}

#[derive(Debug, Clone)]
pub struct TypedExpr {
    pub kind: TypedExprKind,
    pub ty: Type,
    pub span: Span,
}

impl TypedExpr {
    pub fn new(kind: TypedExprKind, ty: Type, span: Span) -> Self {
        Self { kind, ty, span }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedUnaryOp {
    NegNum(NumKind),
    BitNot(NumKind),
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedBinOp {
    AddNum(NumKind),
    SubNum(NumKind),
    MulNum(NumKind),
    DivNum(NumKind),
    ModNum(NumKind),
    BitAnd(NumKind),
    BitOr(NumKind),
    BitXor(NumKind),
    Shl(NumKind),
    Shr(NumKind),
    LtNum(NumKind),
    LeNum(NumKind),
    GtNum(NumKind),
    GeNum(NumKind),
    ConcatString,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedCompoundOp {
    BinOp(TypedBinOp),
    OverloadFunc(u16),
    ConcatString,
}

#[derive(Debug, Clone)]
pub enum TypedTarget {
    Local(String),
    Global(u16),
    Upvalue(u16),
    Field {
        object: Box<TypedExpr>,
        field_idx: u16,
    },
    StructField {
        owner: Box<TypedTarget>,
        field_idx: u16,
    },
    Index {
        object: Box<TypedExpr>,
        index: Box<TypedExpr>,
    },
}

#[derive(Debug, Clone)]
pub enum TypedWhenPattern {
    Wildcard,
    Binding,
    EnumVariant {
        variant_idx: u16,
        bindings: Vec<Option<String>>,
    },
    Equals(TypedExpr),
    Cond(TypedExpr),
}

#[derive(Debug, Clone)]
pub struct TypedWhenArm {
    pub patterns: Vec<TypedWhenPattern>,
    pub binding: Option<String>,
    pub guard: Option<TypedExpr>,
    pub stmts: Vec<TypedStmt>,
    pub tail: Option<Box<TypedExpr>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedTypeTest {
    Class(u16),
    Enum(u16),
    Interface(u16),
    Num(NumKind),
    Bool,
    String,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedPropertyDispatch {
    Static {
        get_func_id: Option<u16>,
        set_func_id: u16,
    },
    Direct {
        get_func_id: Option<u16>,
        set_func_id: u16,
    },
    Virtual {
        get_vtable_slot: Option<u16>,
        set_vtable_slot: u16,
        set_func_id: u16,
    },
    Interface {
        iface_id: u16,
        get_method_idx: Option<u16>,
        set_method_idx: u16,
    },
}

#[derive(Debug, Clone)]
pub enum TypedExprKind {
    Num(NumVal),
    Bool(bool),
    String(String),
    Null,
    This,
    LocalGet {
        name: String,
        is_weak: bool,
    },
    GlobalGet {
        slot: u16,
        is_weak: bool,
    },
    UpvalueGet {
        idx: u16,
        is_weak: bool,
    },
    MakeClosure {
        func_id: u16,
        captures: Vec<TypedCapture>,
    },
    CallClosure {
        callee: Box<TypedExpr>,
        args: Vec<TypedExpr>,
    },
    CastNum {
        expr: Box<TypedExpr>,
        from: NumKind,
        to: NumKind,
    },
    ToString(Box<TypedExpr>),
    Unary {
        op: TypedUnaryOp,
        expr: Box<TypedExpr>,
    },
    Binary {
        op: TypedBinOp,
        left: Box<TypedExpr>,
        right: Box<TypedExpr>,
    },
    Assign {
        target: TypedTarget,
        op: AssignOp,
        value: Box<TypedExpr>,
        compound_op: Option<TypedCompoundOp>,
        is_weak_target: bool,
    },
    Update {
        target: TypedTarget,
        op: UpdateOp,
        prefix: bool,
        num_kind: NumKind,
    },
    FieldGet {
        object: Box<TypedExpr>,
        field_idx: u16,
        is_weak: bool,
    },
    ArrayLength(Box<TypedExpr>),
    StringLength(Box<TypedExpr>),
    WeakTarget(Box<TypedExpr>),
    WeakIsAlive(Box<TypedExpr>),
    NullConditionalField {
        object: Box<TypedExpr>,
        field_idx: u16,
        is_weak: bool,
    },
    NullConditionalArrayLen(Box<TypedExpr>),
    NullConditionalStringLen(Box<TypedExpr>),
    NullConditionalWeakTarget(Box<TypedExpr>),
    NullConditionalWeakIsAlive(Box<TypedExpr>),
    NullConditionalMethod {
        receiver: Box<TypedExpr>,
        func_id: u16,
        args: Vec<TypedExpr>,
    },
    NullConditionalVirtual {
        receiver: Box<TypedExpr>,
        vtable_slot: u16,
        args: Vec<TypedExpr>,
    },
    NullConditionalInterface {
        receiver: Box<TypedExpr>,
        iface_id: u16,
        method_idx: u16,
        args: Vec<TypedExpr>,
    },
    NullCoalesce {
        left: Box<TypedExpr>,
        right: Box<TypedExpr>,
    },
    CatchExpr {
        expr: Box<TypedExpr>,
        catch_var: Option<String>,
        handler_stmts: Vec<TypedStmt>,
        handler_tail: Option<Box<TypedExpr>>,
    },
    WhenExpr {
        subject: Option<Box<TypedExpr>>,
        arms: Vec<TypedWhenArm>,
        result_is_void: bool,
    },
    IsType {
        expr: Box<TypedExpr>,
        test: TypedTypeTest,
        binding: Option<String>,
    },
    AsType {
        expr: Box<TypedExpr>,
        test: TypedTypeTest,
    },
    IndexGet {
        object: Box<TypedExpr>,
        index: Box<TypedExpr>,
    },
    BuiltinIndexSet {
        object: Box<TypedExpr>,
        index: Box<TypedExpr>,
        value: Box<TypedExpr>,
        get_std: Option<&'static str>,
        set_std: &'static str,
        compound_op: Option<TypedCompoundOp>,
    },
    IndexerSet {
        receiver: Box<TypedExpr>,
        set_func_id: u16,
        get_func_id: Option<u16>,
        compound_op: Option<TypedCompoundOp>,
        index: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    StructIndexerSet {
        owner: Box<TypedTarget>,
        set_func_id: u16,
        get_func_id: Option<u16>,
        compound_op: Option<TypedCompoundOp>,
        index: Box<TypedExpr>,
        value: Box<TypedExpr>,
    },
    BlockExpr {
        stmts: Vec<TypedStmt>,
        tail: Box<TypedExpr>,
    },
    PropertySet {
        dispatch: TypedPropertyDispatch,
        receiver: Option<Box<TypedExpr>>,
        value: Box<TypedExpr>,
        compound_op: Option<TypedCompoundOp>,
    },
    StructPropertySet {
        owner: Box<TypedTarget>,
        set_func_id: u16,
        get_func_id: Option<u16>,
        compound_op: Option<TypedCompoundOp>,
        value: Box<TypedExpr>,
    },
    PropertyUpdate {
        dispatch: TypedPropertyDispatch,
        receiver: Option<Box<TypedExpr>>,
        op: UpdateOp,
        prefix: bool,
        num_kind: NumKind,
    },
    StructPropertyUpdate {
        owner: Box<TypedTarget>,
        set_func_id: u16,
        get_func_id: u16,
        op: UpdateOp,
        prefix: bool,
        num_kind: NumKind,
    },
    CallFunc {
        func_id: u16,
        args: Vec<TypedExpr>,
    },
    CallMethod {
        receiver: Box<TypedExpr>,
        func_id: u16,
        args: Vec<TypedExpr>,
    },
    CallVirtual {
        receiver: Box<TypedExpr>,
        vtable_slot: u16,
        args: Vec<TypedExpr>,
    },
    CallInterface {
        receiver: Box<TypedExpr>,
        iface_id: u16,
        method_idx: u16,
        args: Vec<TypedExpr>,
    },
    CallStd {
        symbol: &'static str,
        args: Vec<TypedExpr>,
    },
    NewObject {
        class_id: u16,
        ctor_id: Option<u16>,
        args: Vec<TypedExpr>,
    },
    MakeWeak(Option<Box<TypedExpr>>),
    NewStruct {
        class_id: u16,
        ctor_id: Option<u16>,
        args: Vec<TypedExpr>,
    },
    WithStruct {
        base: Box<TypedExpr>,
        updates: Vec<(u16, TypedExpr)>,
    },
    MakeEnum {
        enum_id: u16,
        variant_idx: u16,
        args: Vec<TypedExpr>,
    },
    MakeIntEnum {
        enum_id: u16,
        value: Box<TypedExpr>,
    },
    UnboxIntEnum(Box<TypedExpr>),
    LocalCell(String),
    UpvalueCell(u16),
    MakeCell(Box<TypedExpr>),
    DerefCell(Box<TypedExpr>),
    NewArray {
        elem_ty: Type,
        size: Box<TypedExpr>,
    },
    NewIntEnumArray {
        enum_id: u16,
        size: Box<TypedExpr>,
    },
    StackAlloc {
        elem_ty: Type,
        size: Box<TypedExpr>,
    },
    ArrayLit {
        elem_ty: Type,
        elements: Vec<TypedExpr>,
    },
    MemoryToBytes(Box<TypedExpr>),
    MemoryFromBytes {
        target_ty: Type,
        bytes: Box<TypedExpr>,
        offset: Box<TypedExpr>,
    },
    CallExtern {
        extern_id: u16,
        variadic_sig_id: Option<u16>,
        args: Vec<TypedExpr>,
    },
    PinCallback {
        sig_id: u16,
        func: Box<TypedExpr>,
    },
}
