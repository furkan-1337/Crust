use std::collections::HashMap;

use crate::ast::{
    ClassDecl, EnumDecl, FuncDecl, InterfaceDecl, MethodDecl, MethodModifier, StructDecl,
    UsingDecl, Visibility,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClassId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnumId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InterfaceId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FuncId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlobalId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassKind {
    Class,
    Struct,
    Record,
    Tuple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MethodOwner {
    Class(ClassId),
    Enum(EnumId),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NameScope {
    pub namespace: Vec<String>,
    pub usings: Vec<UsingDecl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NumKind {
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
}

impl NumKind {
    pub fn to_u8(self) -> u8 {
        match self {
            NumKind::SByte => 0,
            NumKind::Byte => 1,
            NumKind::Short => 2,
            NumKind::UShort => 3,
            NumKind::Int => 4,
            NumKind::UInt => 5,
            NumKind::Long => 6,
            NumKind::ULong => 7,
            NumKind::NInt => 8,
            NumKind::NUInt => 9,
            NumKind::Float => 10,
            NumKind::Double => 11,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(NumKind::SByte),
            1 => Some(NumKind::Byte),
            2 => Some(NumKind::Short),
            3 => Some(NumKind::UShort),
            4 => Some(NumKind::Int),
            5 => Some(NumKind::UInt),
            6 => Some(NumKind::Long),
            7 => Some(NumKind::ULong),
            8 => Some(NumKind::NInt),
            9 => Some(NumKind::NUInt),
            10 => Some(NumKind::Float),
            11 => Some(NumKind::Double),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            NumKind::SByte => "sbyte",
            NumKind::Byte => "byte",
            NumKind::Short => "short",
            NumKind::UShort => "ushort",
            NumKind::Int => "int",
            NumKind::UInt => "uint",
            NumKind::Long => "long",
            NumKind::ULong => "ulong",
            NumKind::NInt => "nint",
            NumKind::NUInt => "nuint",
            NumKind::Float => "float",
            NumKind::Double => "double",
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self, NumKind::Float | NumKind::Double)
    }

    pub fn is_int(self) -> bool {
        !self.is_float()
    }

    pub fn is_signed_int(self) -> bool {
        matches!(
            self,
            NumKind::SByte | NumKind::Short | NumKind::Int | NumKind::Long | NumKind::NInt
        )
    }

    pub fn is_unsigned_int(self) -> bool {
        matches!(
            self,
            NumKind::Byte | NumKind::UShort | NumKind::UInt | NumKind::ULong | NumKind::NUInt
        )
    }

    pub fn byte_size(self) -> u32 {
        match self {
            NumKind::SByte | NumKind::Byte => 1,
            NumKind::Short | NumKind::UShort => 2,
            NumKind::Int | NumKind::UInt | NumKind::Float => 4,
            NumKind::Long | NumKind::ULong | NumKind::Double => 8,
            NumKind::NInt | NumKind::NUInt => std::mem::size_of::<usize>() as u32,
        }
    }

    pub fn align(self) -> u32 {
        self.byte_size()
    }

    pub fn bit_width(self) -> u32 {
        self.byte_size() * 8
    }

    /// Official C# §10.2.3 implicit numeric conversion rules.
    pub fn can_implicitly_widen_to(self, target: NumKind) -> bool {
        if self == target {
            return true;
        }
        match self {
            NumKind::SByte => matches!(
                target,
                NumKind::Short
                    | NumKind::Int
                    | NumKind::Long
                    | NumKind::NInt
                    | NumKind::Float
                    | NumKind::Double
            ),
            NumKind::Byte => matches!(
                target,
                NumKind::Short
                    | NumKind::UShort
                    | NumKind::Int
                    | NumKind::UInt
                    | NumKind::Long
                    | NumKind::ULong
                    | NumKind::NInt
                    | NumKind::NUInt
                    | NumKind::Float
                    | NumKind::Double
            ),
            NumKind::Short => matches!(
                target,
                NumKind::Int | NumKind::Long | NumKind::NInt | NumKind::Float | NumKind::Double
            ),
            NumKind::UShort => matches!(
                target,
                NumKind::Int
                    | NumKind::UInt
                    | NumKind::Long
                    | NumKind::ULong
                    | NumKind::NInt
                    | NumKind::NUInt
                    | NumKind::Float
                    | NumKind::Double
            ),
            NumKind::Int => matches!(
                target,
                NumKind::Long | NumKind::NInt | NumKind::Float | NumKind::Double
            ),
            NumKind::UInt => matches!(
                target,
                NumKind::Long | NumKind::ULong | NumKind::NUInt | NumKind::Float | NumKind::Double
            ),
            NumKind::Long => matches!(target, NumKind::Float | NumKind::Double),
            NumKind::ULong => matches!(target, NumKind::Float | NumKind::Double),
            NumKind::NInt => matches!(target, NumKind::Long | NumKind::Float | NumKind::Double),
            NumKind::NUInt => matches!(target, NumKind::ULong | NumKind::Float | NumKind::Double),
            NumKind::Float => matches!(target, NumKind::Double),
            NumKind::Double => false,
        }
    }

    pub fn fits_u64(self, v: u64) -> bool {
        match self {
            NumKind::SByte => v <= i8::MAX as u64,
            NumKind::Byte => v <= u8::MAX as u64,
            NumKind::Short => v <= i16::MAX as u64,
            NumKind::UShort => v <= u16::MAX as u64,
            NumKind::Int => v <= i32::MAX as u64,
            NumKind::UInt => v <= u32::MAX as u64,
            NumKind::Long => v <= i64::MAX as u64,
            NumKind::ULong => true,
            NumKind::NInt => v <= isize::MAX as u64,
            NumKind::NUInt => v <= usize::MAX as u64,
            NumKind::Float | NumKind::Double => true,
        }
    }

    pub fn fits_i128(self, v: i128) -> bool {
        match self {
            NumKind::SByte => v >= i8::MIN as i128 && v <= i8::MAX as i128,
            NumKind::Byte => v >= u8::MIN as i128 && v <= u8::MAX as i128,
            NumKind::Short => v >= i16::MIN as i128 && v <= i16::MAX as i128,
            NumKind::UShort => v >= u16::MIN as i128 && v <= u16::MAX as i128,
            NumKind::Int => v >= i32::MIN as i128 && v <= i32::MAX as i128,
            NumKind::UInt => v >= u32::MIN as i128 && v <= u32::MAX as i128,
            NumKind::Long => v >= i64::MIN as i128 && v <= i64::MAX as i128,
            NumKind::ULong => v >= 0 && v <= u64::MAX as i128,
            NumKind::NInt => v >= isize::MIN as i128 && v <= isize::MAX as i128,
            NumKind::NUInt => v >= 0 && v <= usize::MAX as i128,
            NumKind::Float | NumKind::Double => true,
        }
    }

    pub fn common_binary_type(a: NumKind, b: NumKind) -> Option<NumKind> {
        if a == b {
            return Some(a);
        }
        if a.can_implicitly_widen_to(b) {
            return Some(b);
        }
        if b.can_implicitly_widen_to(a) {
            return Some(a);
        }
        if a == NumKind::Double || b == NumKind::Double {
            return Some(NumKind::Double);
        }
        if a == NumKind::Float || b == NumKind::Float {
            return Some(NumKind::Float);
        }
        match (a, b) {
            (NumKind::SByte | NumKind::Short, NumKind::Byte | NumKind::UShort)
            | (NumKind::Byte | NumKind::UShort, NumKind::SByte | NumKind::Short) => {
                Some(NumKind::Int)
            }
            (NumKind::SByte | NumKind::Short | NumKind::Int, NumKind::UInt)
            | (NumKind::UInt, NumKind::SByte | NumKind::Short | NumKind::Int) => {
                Some(NumKind::Long)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NumVal {
    SByte(i8),
    Byte(u8),
    Short(i16),
    UShort(u16),
    Int(i32),
    UInt(u32),
    Long(i64),
    ULong(u64),
    NInt(i64),
    NUInt(u64),
    Float(f32),
    Double(f64),
}

impl NumVal {
    pub fn num_kind(self) -> NumKind {
        match self {
            NumVal::SByte(_) => NumKind::SByte,
            NumVal::Byte(_) => NumKind::Byte,
            NumVal::Short(_) => NumKind::Short,
            NumVal::UShort(_) => NumKind::UShort,
            NumVal::Int(_) => NumKind::Int,
            NumVal::UInt(_) => NumKind::UInt,
            NumVal::Long(_) => NumKind::Long,
            NumVal::ULong(_) => NumKind::ULong,
            NumVal::NInt(_) => NumKind::NInt,
            NumVal::NUInt(_) => NumKind::NUInt,
            NumVal::Float(_) => NumKind::Float,
            NumVal::Double(_) => NumKind::Double,
        }
    }

    pub fn from_i128(kind: NumKind, v: i128) -> Self {
        match kind {
            NumKind::SByte => NumVal::SByte(v as i8),
            NumKind::Byte => NumVal::Byte(v as u8),
            NumKind::Short => NumVal::Short(v as i16),
            NumKind::UShort => NumVal::UShort(v as u16),
            NumKind::Int => NumVal::Int(v as i32),
            NumKind::UInt => NumVal::UInt(v as u32),
            NumKind::Long => NumVal::Long(v as i64),
            NumKind::ULong => NumVal::ULong(v as u64),
            NumKind::NInt => NumVal::NInt(v as i64),
            NumKind::NUInt => NumVal::NUInt(v as u64),
            NumKind::Float => NumVal::Float(v as f32),
            NumKind::Double => NumVal::Double(v as f64),
        }
    }

    pub fn from_f64(kind: NumKind, v: f64) -> Self {
        match kind {
            NumKind::Float => NumVal::Float(v as f32),
            NumKind::Double => NumVal::Double(v),
            other => Self::from_i128(other, v as i128),
        }
    }

    pub fn to_bits_u64(self) -> u64 {
        match self {
            NumVal::SByte(v) => v as u8 as u64,
            NumVal::Byte(v) => v as u64,
            NumVal::Short(v) => v as u16 as u64,
            NumVal::UShort(v) => v as u64,
            NumVal::Int(v) => v as u32 as u64,
            NumVal::UInt(v) => v as u64,
            NumVal::Long(v) => v as u64,
            NumVal::ULong(v) => v,
            NumVal::NInt(v) => v as u64,
            NumVal::NUInt(v) => v,
            NumVal::Float(v) => v.to_bits() as u64,
            NumVal::Double(v) => v.to_bits(),
        }
    }

    pub fn from_bits_u64(kind: NumKind, bits: u64) -> Self {
        match kind {
            NumKind::SByte => NumVal::SByte(bits as u8 as i8),
            NumKind::Byte => NumVal::Byte(bits as u8),
            NumKind::Short => NumVal::Short(bits as u16 as i16),
            NumKind::UShort => NumVal::UShort(bits as u16),
            NumKind::Int => NumVal::Int(bits as u32 as i32),
            NumKind::UInt => NumVal::UInt(bits as u32),
            NumKind::Long => NumVal::Long(bits as i64),
            NumKind::ULong => NumVal::ULong(bits),
            NumKind::NInt => NumVal::NInt(bits as i64),
            NumKind::NUInt => NumVal::NUInt(bits),
            NumKind::Float => NumVal::Float(f32::from_bits(bits as u32)),
            NumKind::Double => NumVal::Double(f64::from_bits(bits)),
        }
    }

    pub fn to_i128(self) -> i128 {
        match self {
            NumVal::SByte(v) => v as i128,
            NumVal::Byte(v) => v as i128,
            NumVal::Short(v) => v as i128,
            NumVal::UShort(v) => v as i128,
            NumVal::Int(v) => v as i128,
            NumVal::UInt(v) => v as i128,
            NumVal::Long(v) => v as i128,
            NumVal::ULong(v) => v as i128,
            NumVal::NInt(v) => v as i128,
            NumVal::NUInt(v) => v as i128,
            NumVal::Float(v) => v as i128,
            NumVal::Double(v) => v as i128,
        }
    }
}

impl std::fmt::Display for NumVal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NumVal::SByte(v) => write!(f, "{}", v),
            NumVal::Byte(v) => write!(f, "{}", v),
            NumVal::Short(v) => write!(f, "{}", v),
            NumVal::UShort(v) => write!(f, "{}", v),
            NumVal::Int(v) => write!(f, "{}", v),
            NumVal::UInt(v) => write!(f, "{}", v),
            NumVal::Long(v) => write!(f, "{}", v),
            NumVal::ULong(v) => write!(f, "{}", v),
            NumVal::NInt(v) => write!(f, "{}", v),
            NumVal::NUInt(v) => write!(f, "{}", v),
            NumVal::Float(v) => write!(f, "{}", v),
            NumVal::Double(v) => write!(f, "{}", v),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StructLayoutKind {
    Auto,
    C,
    Packed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructLayoutInfo {
    pub kind: StructLayoutKind,
    pub size: u32,
    pub align: u32,
    pub field_offsets: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverloadOp {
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
    UnaryNeg,
    UnaryPos,
    BitNot,
    Not,
}

impl OverloadOp {
    pub fn symbol(self) -> &'static str {
        match self {
            OverloadOp::Add | OverloadOp::UnaryPos => "+",
            OverloadOp::Sub | OverloadOp::UnaryNeg => "-",
            OverloadOp::Mul => "*",
            OverloadOp::Div => "/",
            OverloadOp::Mod => "%",
            OverloadOp::BitAnd => "&",
            OverloadOp::BitOr => "|",
            OverloadOp::BitXor => "^",
            OverloadOp::Shl => "<<",
            OverloadOp::Shr => ">>",
            OverloadOp::Eq => "==",
            OverloadOp::Ne => "!=",
            OverloadOp::Lt => "<",
            OverloadOp::Le => "<=",
            OverloadOp::Gt => ">",
            OverloadOp::Ge => ">=",
            OverloadOp::BitNot => "~",
            OverloadOp::Not => "!",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OperatorSig {
    pub op: OverloadOp,
    pub func_id: FuncId,
    pub params: Vec<Type>,
    pub return_ty: Type,
}

#[derive(Debug, Clone)]
pub struct IndexerInfo {
    pub key_ty: Type,
    pub value_ty: Type,
    pub getter: Option<FuncId>,
    pub setter: Option<FuncId>,
}

#[derive(Debug, Clone)]
pub struct TupleType {
    pub class_id: ClassId,
    pub elems: Vec<(Option<String>, Type)>,
}

impl PartialEq for TupleType {
    fn eq(&self, other: &Self) -> bool {
        self.elems.len() == other.elems.len()
            && self
                .elems
                .iter()
                .zip(other.elems.iter())
                .all(|((_, a), (_, b))| a == b)
    }
}

impl Eq for TupleType {}

impl std::hash::Hash for TupleType {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.elems.len().hash(state);
        for (_, ty) in &self.elems {
            ty.hash(state);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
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
    Class(ClassId),
    Enum(EnumId),
    Interface(InterfaceId),
    Tuple(Box<TupleType>),
    Array(Box<Type>),
    List(Box<Type>),
    Map(Box<Type>, Box<Type>),
    Set(Box<Type>),
    Json,
    Channel(Box<Type>),
    Task(Box<Type>),
    Weak(Box<Type>),
    SpanView {
        elem: Box<Type>,
        readonly: bool,
    },
    FfiCallback,
    Nullable(Box<Type>),
    Func {
        params: Vec<Type>,
        return_ty: Box<Type>,
    },
    Null,
    Never,
}

impl Type {
    pub fn num_kind(&self) -> Option<NumKind> {
        match self {
            Type::SByte => Some(NumKind::SByte),
            Type::Byte => Some(NumKind::Byte),
            Type::Short => Some(NumKind::Short),
            Type::UShort => Some(NumKind::UShort),
            Type::Int => Some(NumKind::Int),
            Type::UInt => Some(NumKind::UInt),
            Type::Long => Some(NumKind::Long),
            Type::ULong => Some(NumKind::ULong),
            Type::NInt => Some(NumKind::NInt),
            Type::NUInt => Some(NumKind::NUInt),
            Type::Float => Some(NumKind::Float),
            Type::Double => Some(NumKind::Double),
            _ => None,
        }
    }

    pub fn from_num_kind(nk: NumKind) -> Self {
        match nk {
            NumKind::SByte => Type::SByte,
            NumKind::Byte => Type::Byte,
            NumKind::Short => Type::Short,
            NumKind::UShort => Type::UShort,
            NumKind::Int => Type::Int,
            NumKind::UInt => Type::UInt,
            NumKind::Long => Type::Long,
            NumKind::ULong => Type::ULong,
            NumKind::NInt => Type::NInt,
            NumKind::NUInt => Type::NUInt,
            NumKind::Float => Type::Float,
            NumKind::Double => Type::Double,
        }
    }

    pub fn nullable(inner: Type) -> Type {
        match inner {
            Type::Nullable(_) | Type::Null | Type::Void | Type::Never => inner,
            other => Type::Nullable(Box::new(other)),
        }
    }

    pub fn unwrap_nullable(&self) -> Option<&Type> {
        match self {
            Type::Nullable(inner) => Some(inner),
            _ => None,
        }
    }

    pub fn is_numeric(&self) -> bool {
        self.num_kind().is_some()
    }

    pub fn is_integer(&self) -> bool {
        self.num_kind().is_some_and(NumKind::is_int)
    }

    pub fn is_float(&self) -> bool {
        self.num_kind().is_some_and(NumKind::is_float)
    }

    pub fn is_reference(&self) -> bool {
        matches!(
            self,
            Type::Class(_)
                | Type::Array(_)
                | Type::List(_)
                | Type::Map(_, _)
                | Type::Set(_)
                | Type::Json
                | Type::Channel(_)
                | Type::Task(_)
                | Type::Interface(_)
                | Type::Func { .. }
        )
    }

    pub fn is_heap_reference(&self, classes: &[ClassInfo]) -> bool {
        match self {
            Type::Class(cid) => classes
                .get(cid.0)
                .is_some_and(|c| c.kind == ClassKind::Class),
            Type::Interface(_)
            | Type::Array(_)
            | Type::List(_)
            | Type::Map(_, _)
            | Type::Set(_)
            | Type::Json
            | Type::Channel(_)
            | Type::Task(_)
            | Type::Func { .. } => true,
            _ => false,
        }
    }

    /// Returns true if a variable/field/array-element of this type cannot safely
    /// start with a default value and requires explicit initialization.
    pub fn requires_explicit_init(&self, classes: &[ClassInfo], enums: &[EnumInfo]) -> bool {
        if self.is_numeric() {
            return false;
        }
        match self {
            Type::Bool | Type::String | Type::Nullable(_) | Type::Weak(_) | Type::SpanView { .. } => false,
            Type::Enum(eid) => !enums.get(eid.0).is_some_and(|e| e.underlying.is_some()),
            Type::Array(_)
            | Type::List(_)
            | Type::Map(_, _)
            | Type::Set(_)
            | Type::Json
            | Type::Channel(_)
            | Type::Task(_)
            | Type::Interface(_)
            | Type::Func { .. }
            | Type::FfiCallback => true,
            Type::Class(cid) => {
                let cls = &classes[cid.0];
                if cls.kind == ClassKind::Class {
                    true
                } else {
                    cls.fields
                        .iter()
                        .any(|f| f.ty.requires_explicit_init(classes, enums))
                }
            }
            Type::Tuple(tt) => tt
                .elems
                .iter()
                .any(|(_, t)| t.requires_explicit_init(classes, enums)),
            Type::Void | Type::Null | Type::Never => false,
            _ => false,
        }
    }

    pub fn is_value_type(&self, classes: &[ClassInfo], enums: &[EnumInfo]) -> bool {
        if self.is_numeric() {
            return true;
        }
        match self {
            Type::Bool | Type::Tuple(_) | Type::SpanView { .. } => true,
            Type::Enum(eid) => enums.get(eid.0).is_some_and(|e| e.underlying.is_some()),
            Type::Class(cid) => classes
                .get(cid.0)
                .is_some_and(|c| c.kind != ClassKind::Class),
            _ => false,
        }
    }

    pub fn is_class_constraint_match(&self, classes: &[ClassInfo]) -> bool {
        match self {
            Type::Class(cid) => classes
                .get(cid.0)
                .is_some_and(|c| c.kind == ClassKind::Class),
            Type::String
            | Type::Array(_)
            | Type::List(_)
            | Type::Map(_, _)
            | Type::Set(_)
            | Type::Json
            | Type::Channel(_)
            | Type::Task(_)
            | Type::Interface(_)
            | Type::Func { .. }
            | Type::FfiCallback => true,
            _ => false,
        }
    }

    pub fn is_unmanaged(&self, classes: &[ClassInfo], enums: &[EnumInfo]) -> bool {
        let mut visited = Vec::new();
        self.is_unmanaged_inner(classes, enums, &mut visited)
    }

    fn is_unmanaged_inner(
        &self,
        classes: &[ClassInfo],
        enums: &[EnumInfo],
        visited: &mut Vec<ClassId>,
    ) -> bool {
        if self.is_numeric() {
            return true;
        }
        match self {
            Type::Bool => true,
            Type::Enum(eid) => enums.get(eid.0).is_some_and(|e| e.underlying.is_some()),
            Type::Class(cid) => {
                let Some(cls) = classes.get(cid.0) else {
                    return false;
                };
                if cls.kind == ClassKind::Class {
                    return false;
                }
                if visited.contains(cid) {
                    return false;
                }
                visited.push(*cid);
                let ok = cls
                    .fields
                    .iter()
                    .all(|f| f.ty.is_unmanaged_inner(classes, enums, visited));
                visited.pop();
                ok
            }
            Type::Tuple(tt) => tt
                .elems
                .iter()
                .all(|(_, t)| t.is_unmanaged_inner(classes, enums, visited)),
            _ => false,
        }
    }

    pub fn is_notnull(&self) -> bool {
        !matches!(
            self,
            Type::Nullable(_) | Type::Weak(_) | Type::Null | Type::Void | Type::Never
        )
    }

    pub fn format(
        &self,
        classes: &[ClassInfo],
        enums: &[EnumInfo],
        interfaces: &[InterfaceInfo],
    ) -> String {
        if let Some(nk) = self.num_kind() {
            return nk.name().to_string();
        }
        match self {
            Type::Bool => "bool".to_string(),
            Type::String => "string".to_string(),
            Type::Void => "void".to_string(),
            Type::Class(id) => classes
                .get(id.0)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| format!("class#{}", id.0)),
            Type::Enum(id) => enums
                .get(id.0)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| format!("enum#{}", id.0)),
            Type::Interface(id) => interfaces
                .get(id.0)
                .map(|i| i.name.clone())
                .unwrap_or_else(|| format!("interface#{}", id.0)),
            Type::Tuple(tt) => {
                let parts: Vec<String> = tt
                    .elems
                    .iter()
                    .map(|(name, ty)| {
                        let tstr = ty.format(classes, enums, interfaces);
                        match name {
                            Some(n) => format!("{} {}", tstr, n),
                            None => tstr,
                        }
                    })
                    .collect();
                format!("({})", parts.join(", "))
            }
            Type::Array(inner) => format!("{}[]", inner.format(classes, enums, interfaces)),
            Type::List(inner) => format!("List<{}>", inner.format(classes, enums, interfaces)),
            Type::Map(k, v) => format!(
                "Dictionary<{}, {}>",
                k.format(classes, enums, interfaces),
                v.format(classes, enums, interfaces)
            ),
            Type::Set(inner) => format!("HashSet<{}>", inner.format(classes, enums, interfaces)),
            Type::Json => "JsonValue".to_string(),
            Type::Channel(inner) => {
                format!("Channel<{}>", inner.format(classes, enums, interfaces))
            }
            Type::Task(inner) => {
                format!("Task<{}>", inner.format(classes, enums, interfaces))
            }
            Type::Weak(inner) => format!("Weak<{}>", inner.format(classes, enums, interfaces)),
            Type::SpanView { elem, readonly } => {
                if *readonly {
                    format!("ReadOnlySpan<{}>", elem.format(classes, enums, interfaces))
                } else {
                    format!("Span<{}>", elem.format(classes, enums, interfaces))
                }
            }
            Type::FfiCallback => "FfiCallback".to_string(),
            Type::Nullable(inner) => format!("{}?", inner.format(classes, enums, interfaces)),
            Type::Func { params, return_ty } => {
                if matches!(return_ty.as_ref(), Type::Void) {
                    if params.is_empty() {
                        "Action".to_string()
                    } else {
                        let pstrs: Vec<String> = params
                            .iter()
                            .map(|p| p.format(classes, enums, interfaces))
                            .collect();
                        format!("Action<{}>", pstrs.join(", "))
                    }
                } else {
                    let mut parts: Vec<String> = params
                        .iter()
                        .map(|p| p.format(classes, enums, interfaces))
                        .collect();
                    parts.push(return_ty.format(classes, enums, interfaces));
                    format!("Func<{}>", parts.join(", "))
                }
            }
            Type::Null => "null".to_string(),
            Type::Never => "never".to_string(),
            _ => unreachable!("numeric types handled above"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GenericClassTemplate {
    pub name: String,
    pub scope: NameScope,
    pub decl: ClassDecl,
}

#[derive(Debug, Clone)]
pub struct GenericStructTemplate {
    pub name: String,
    pub scope: NameScope,
    pub decl: StructDecl,
}

#[derive(Debug, Clone)]
pub struct GenericEnumTemplate {
    pub name: String,
    pub scope: NameScope,
    pub decl: EnumDecl,
}

#[derive(Debug, Clone)]
pub struct GenericInterfaceTemplate {
    pub name: String,
    pub scope: NameScope,
    pub decl: InterfaceDecl,
}

#[derive(Debug, Clone)]
pub struct GenericFuncTemplate {
    pub name: String,
    pub scope: NameScope,
    pub decl: FuncDecl,
}

#[derive(Debug, Clone)]
pub struct GenericMethodTemplate {
    pub owner_scope: NameScope,
    pub owner_subst: HashMap<String, Type>,
    pub decl: MethodDecl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamPassMode {
    Value,
    Ref,
    In,
    Out,
}

impl ParamPassMode {
    pub fn is_by_ref(self) -> bool {
        !matches!(self, ParamPassMode::Value)
    }

    pub fn keyword_str(self) -> &'static str {
        match self {
            ParamPassMode::Value => "",
            ParamPassMode::Ref => "ref",
            ParamPassMode::In => "in",
            ParamPassMode::Out => "out",
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            ParamPassMode::Value => 0,
            ParamPassMode::Ref => 1,
            ParamPassMode::In => 2,
            ParamPassMode::Out => 3,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(ParamPassMode::Value),
            1 => Some(ParamPassMode::Ref),
            2 => Some(ParamPassMode::In),
            3 => Some(ParamPassMode::Out),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParamInfo {
    pub name: String,
    pub ty: Type,
    pub has_default: bool,
    pub is_params: bool,
    pub pass_mode: ParamPassMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MethodSigKey {
    pub name: String,
    pub param_types: Vec<Type>,
    pub by_ref: Vec<bool>,
}

impl MethodSigKey {
    pub fn from_params(name: impl Into<String>, params: &[ParamInfo]) -> Self {
        Self {
            name: name.into(),
            param_types: params.iter().map(|p| p.ty.clone()).collect(),
            by_ref: params.iter().map(|p| p.pass_mode.is_by_ref()).collect(),
        }
    }

    pub fn from_types(name: impl Into<String>, param_types: Vec<Type>) -> Self {
        let len = param_types.len();
        Self {
            name: name.into(),
            param_types,
            by_ref: vec![false; len],
        }
    }
}

#[derive(Debug, Clone)]
pub struct FieldInfo {
    pub name: String,
    pub ty: Type,
    pub visibility: Visibility,
    pub is_const: bool,
    pub is_weak: bool,
    pub owner_class: ClassId,
    pub index: usize,
}

#[derive(Debug, Clone)]
pub struct StaticFieldInfo {
    pub name: String,
    pub ty: Type,
    pub visibility: Visibility,
    pub is_const: bool,
    pub is_weak: bool,
    pub owner_class: ClassId,
    pub global_id: GlobalId,
}

#[derive(Debug, Clone)]
pub struct PropertyInfo {
    pub name: String,
    pub ty: Type,
    pub visibility: Visibility,
    pub is_static: bool,
    pub modifier: MethodModifier,
    pub owner_class: ClassId,
    pub getter: Option<(FuncId, Visibility)>,
    pub setter: Option<(FuncId, Visibility)>,
    pub setter_is_init: bool,
    pub backing_field_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InterfacePropertyInfo {
    pub name: String,
    pub ty: Type,
    pub getter_idx: Option<usize>,
    pub setter_idx: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct ClassInfo {
    pub id: ClassId,
    pub name: String,
    pub kind: ClassKind,
    pub is_abstract: bool,
    pub base_class: Option<ClassId>,
    pub interfaces: Vec<InterfaceId>,
    pub layout: Option<StructLayoutInfo>,
    pub fields: Vec<FieldInfo>,
    pub field_map: HashMap<String, usize>,
    pub static_fields: Vec<StaticFieldInfo>,
    pub static_field_map: HashMap<String, usize>,
    pub properties: HashMap<String, PropertyInfo>,
    pub ctors: Vec<FuncId>,
    pub dtor: Option<FuncId>,
    pub methods: HashMap<String, Vec<FuncId>>,
    pub static_methods: HashMap<String, Vec<FuncId>>,
    pub method_by_sig: HashMap<MethodSigKey, FuncId>,
    pub generic_methods: HashMap<String, GenericMethodTemplate>,
    pub generic_static_methods: HashMap<String, GenericMethodTemplate>,
    pub operators: Vec<OperatorSig>,
    pub indexer: Option<IndexerInfo>,
    pub method_modifiers: HashMap<MethodSigKey, MethodModifier>,
    pub method_owners: HashMap<MethodSigKey, ClassId>,
    pub vtable: Vec<Option<FuncId>>,
    pub vtable_slots: HashMap<MethodSigKey, usize>,
    pub iface_tables: HashMap<InterfaceId, Vec<Option<FuncId>>>,
}

#[derive(Debug, Clone)]
pub struct EnumVariantInfo {
    pub name: String,
    pub field_types: Vec<Type>,
    pub index: usize,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub id: EnumId,
    pub name: String,
    pub underlying: Option<NumKind>,
    pub is_flags: bool,
    pub variant_values: Vec<i128>,
    pub interfaces: Vec<InterfaceId>,
    pub variants: Vec<EnumVariantInfo>,
    pub variant_map: HashMap<String, usize>,
    pub methods: HashMap<String, Vec<FuncId>>,
    pub static_methods: HashMap<String, Vec<FuncId>>,
    pub generic_methods: HashMap<String, GenericMethodTemplate>,
    pub generic_static_methods: HashMap<String, GenericMethodTemplate>,
    pub iface_tables: HashMap<InterfaceId, Vec<FuncId>>,
}

#[derive(Debug, Clone)]
pub struct InterfaceMethodSig {
    pub name: String,
    pub params: Vec<ParamInfo>,
    pub return_ty: Type,
    pub index: usize,
}

#[derive(Debug, Clone)]
pub struct InterfaceInfo {
    pub id: InterfaceId,
    pub name: String,
    pub properties: HashMap<String, InterfacePropertyInfo>,
    pub methods: Vec<InterfaceMethodSig>,
    pub method_map: HashMap<String, Vec<usize>>,
}

#[derive(Debug, Clone)]
pub struct FuncSig {
    pub id: FuncId,
    pub name: String,
    pub visibility: Visibility,
    pub is_static: bool,
    pub owner: Option<MethodOwner>,
    pub params: Vec<ParamInfo>,
    pub return_ty: Type,
    pub extern_id: Option<u16>,
    pub is_variadic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FfiCharSet {
    Utf8,
    Utf16,
}

impl FfiCharSet {
    pub fn to_u8(self) -> u8 {
        match self {
            FfiCharSet::Utf8 => 0,
            FfiCharSet::Utf16 => 1,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(FfiCharSet::Utf8),
            1 => Some(FfiCharSet::Utf16),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FfiType {
    Void,
    Num(NumKind),
    Bool,
    CString(FfiCharSet),
    CStringNullable(FfiCharSet),
    Array {
        elem: Box<FfiType>,
        readonly: bool,
        nullable: bool,
    },
    Span {
        elem: Box<FfiType>,
        readonly: bool,
    },
    Struct(u16),
    ByRef {
        inner: Box<FfiType>,
        mode: ParamPassMode,
    },
    Callback(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternMeta {
    pub name: String,
    pub symbol: String,
    pub lib_default: Option<String>,
    pub lib_windows: Option<String>,
    pub lib_linux: Option<String>,
    pub lib_macos: Option<String>,
    pub charset: FfiCharSet,
    pub params: Vec<FfiType>,
    pub return_ty: FfiType,
    pub is_variadic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariadicCallSig {
    pub extern_id: u16,
    pub vararg_types: Vec<FfiType>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiCallbackSig {
    pub params: Vec<FfiType>,
    pub return_ty: FfiType,
}

#[derive(Debug, Clone)]
pub struct GlobalInfo {
    pub id: GlobalId,
    pub name: String,
    pub ty: Type,
    pub is_const: bool,
    pub is_weak: bool,
    pub mutated: bool,
}
