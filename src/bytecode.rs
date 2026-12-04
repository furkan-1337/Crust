use std::fmt::Write;
use std::sync::Arc;

use crate::permissions::PermissionManifest;
use crate::types::{
    ClassKind, ExternMeta, FfiCallbackSig, NumKind, NumVal, StructLayoutInfo, VariadicCallSig,
};
use crate::value::DefaultTag;

#[derive(Debug, Clone)]
pub enum Constant {
    Num(NumVal),
    String(Arc<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpCode {
    Const(u16),
    Null,
    True,
    False,
    Pop,
    Dup,

    GetLocal(u16),
    SetLocal(u16),
    StoreLocal(u16),
    ClearLocals(u16, u16),
    GetGlobal(u16),
    SetGlobal(u16),
    StoreGlobal(u16),

    MakeWeak,
    UpgradeWeak,
    WeakIsAlive,

    NewCell,
    LoadCell,
    StoreCell,
    MakeClosure(u16, u16),
    GetUpvalue(u16),
    SetUpvalue(u16),
    GetUpvalueCell(u16),
    CallClosure(u8),

    CastNum(u8, u8),
    ToString,

    AddNum(u8),
    SubNum(u8),
    MulNum(u8),
    DivNum(u8),
    ModNum(u8),
    NegNum(u8),

    AddInt,
    SubInt,
    MulInt,
    LtInt,
    LeInt,
    GtInt,
    GeInt,
    AddDouble,
    SubDouble,
    MulDouble,
    IncLocalInt(u16, i16),
    LtIntJumpIfFalse(u32),
    LeIntJumpIfFalse(u32),

    DivDouble,
    NegDouble,
    LtDouble,
    LeDouble,
    GtDouble,
    GeDouble,
    SqrtDouble,
    BitAndInt,
    LeDoubleJumpIfFalse(u32),
    LtDoubleJumpIfFalse(u32),
    LtLocalsIntJumpIfFalse(u8, u8, u32),
    LeLocalsIntJumpIfFalse(u8, u8, u32),
    LeLocalIntConstJumpIfFalse(u8, i8, u32),
    AddLocalIntConst(u16, i16),
    AddAssignLocalInt(u16, u16),
    IncLocalLong(u16, i16),
    AddLocalsDouble(u16, u16),
    SubLocalsDouble(u16, u16),
    MulLocalsDouble(u16, u16),
    AddLocalDouble(u16),
    SubLocalDouble(u16),
    MulLocalDouble(u16),
    CopyLocal(u16, u16),
    ReturnLocal(u16),
    GetLocalField(u16, u16),
    StoreField(u16),
    AddAssignLocalFieldDouble(u16, u16),
    SubAssignLocalFieldDouble(u16, u16),
    GetLocalIndex(u16, u16),
    StoreIndex,
    StoreLocalIndexBool(u16, u16, bool),

    LtLocalIntConstIdxJumpIfFalse(u8, u8, u32),
    LeLocalIntConstIdxJumpIfFalse(u8, u8, u32),
    LeDoubleConstJumpIfFalse(u8, u32),
    GetLocalIndexJumpIfFalse(u8, u8, u32),
    AddMulLocalsDouble(u16, u16),
    SubMulLocalsDouble(u16, u16),
    MulConstLocalDouble(u16, u16),
    StoreAddLocalDouble(u16, u16),
    BitAndLocalIntConst(u16, i16),
    GetLocalIndexPop(u16),
    SubLocalFieldsDouble(u8, u8, u16),
    MulLocalAndFieldDouble(u8, u8, u16),

    BitAnd(u8),
    BitOr(u8),
    BitXor(u8),
    BitNot(u8),
    Shl(u8),
    Shr(u8),

    LtNum(u8),
    LeNum(u8),
    GtNum(u8),
    GeNum(u8),

    Concat,
    StringLen,
    Eq,
    Ne,
    Not,

    Jump(u32),
    JumpIfFalse(u32),
    JumpIfTrue(u32),
    JumpIfFalseKeep(u32),
    JumpIfTrueKeep(u32),
    JumpIfNullKeep(u32),
    JumpIfNotNullKeep(u32),

    PushHandler(u32),
    PopHandler,
    Throw,

    Call(u16, u8),
    CallVirtual(u16, u8),
    CallInterface(u16, u16, u8),
    CallStd(u16, u8),
    Return,
    ReturnVoid,

    NewInstance(u16),
    NewStruct(u16),
    GetField(u16),
    SetField(u16),
    SetStructFieldCopy(u16),

    IsClass(u16),
    IsEnum(u16),
    IsInterface(u16),
    IsPrimitive(u8),

    MakeEnum(u16, u16, u8),
    CheckEnumTag(u16),
    GetEnumField(u16),
    MakeIntEnum(u16),
    UnboxIntEnum,
    NewIntEnumArray(u16),

    NewArray(u8),
    NewStructArray(u16),
    MakeArray(u16),
    GetIndex,
    SetIndex,
    ArrayLen,

    ToBytes,
    FromBytesPrim(u8),
    FromBytesStruct(u16),

    CallExtern(u16, u8),
    CallExternVar(u16, u8),
    PinCallback(u16),
}

const _: () = assert!(std::mem::size_of::<OpCode>() <= 8);

pub const OPCODE_KIND_COUNT: usize = 146;

impl OpCode {
    #[inline(always)]
    pub fn kind_id(self) -> usize {
        match self {
            OpCode::Const(_) => 0,
            OpCode::Null => 1,
            OpCode::True => 2,
            OpCode::False => 3,
            OpCode::Pop => 4,
            OpCode::Dup => 5,
            OpCode::GetLocal(_) => 6,
            OpCode::SetLocal(_) => 7,
            OpCode::StoreLocal(_) => 8,
            OpCode::ClearLocals(_, _) => 9,
            OpCode::GetGlobal(_) => 10,
            OpCode::SetGlobal(_) => 11,
            OpCode::StoreGlobal(_) => 12,
            OpCode::MakeWeak => 13,
            OpCode::UpgradeWeak => 14,
            OpCode::WeakIsAlive => 15,
            OpCode::NewCell => 16,
            OpCode::LoadCell => 17,
            OpCode::StoreCell => 18,
            OpCode::MakeClosure(_, _) => 19,
            OpCode::GetUpvalue(_) => 20,
            OpCode::SetUpvalue(_) => 21,
            OpCode::GetUpvalueCell(_) => 22,
            OpCode::CallClosure(_) => 23,
            OpCode::CastNum(_, _) => 24,
            OpCode::ToString => 25,
            OpCode::AddNum(_) => 26,
            OpCode::SubNum(_) => 27,
            OpCode::MulNum(_) => 28,
            OpCode::DivNum(_) => 29,
            OpCode::ModNum(_) => 30,
            OpCode::NegNum(_) => 31,
            OpCode::AddInt => 32,
            OpCode::SubInt => 33,
            OpCode::MulInt => 34,
            OpCode::LtInt => 35,
            OpCode::LeInt => 36,
            OpCode::GtInt => 37,
            OpCode::GeInt => 38,
            OpCode::AddDouble => 39,
            OpCode::SubDouble => 40,
            OpCode::MulDouble => 41,
            OpCode::IncLocalInt(_, _) => 42,
            OpCode::LtIntJumpIfFalse(_) => 43,
            OpCode::LeIntJumpIfFalse(_) => 44,
            OpCode::BitAnd(_) => 45,
            OpCode::BitOr(_) => 46,
            OpCode::BitXor(_) => 47,
            OpCode::BitNot(_) => 48,
            OpCode::Shl(_) => 49,
            OpCode::Shr(_) => 50,
            OpCode::LtNum(_) => 51,
            OpCode::LeNum(_) => 52,
            OpCode::GtNum(_) => 53,
            OpCode::GeNum(_) => 54,
            OpCode::Concat => 55,
            OpCode::StringLen => 56,
            OpCode::Eq => 57,
            OpCode::Ne => 58,
            OpCode::Not => 59,
            OpCode::Jump(_) => 60,
            OpCode::JumpIfFalse(_) => 61,
            OpCode::JumpIfTrue(_) => 62,
            OpCode::JumpIfFalseKeep(_) => 63,
            OpCode::JumpIfTrueKeep(_) => 64,
            OpCode::JumpIfNullKeep(_) => 65,
            OpCode::JumpIfNotNullKeep(_) => 66,
            OpCode::PushHandler(_) => 67,
            OpCode::PopHandler => 68,
            OpCode::Throw => 69,
            OpCode::Call(_, _) => 70,
            OpCode::CallVirtual(_, _) => 71,
            OpCode::CallInterface(_, _, _) => 72,
            OpCode::CallStd(_, _) => 73,
            OpCode::Return => 74,
            OpCode::ReturnVoid => 75,
            OpCode::NewInstance(_) => 76,
            OpCode::NewStruct(_) => 77,
            OpCode::GetField(_) => 78,
            OpCode::SetField(_) => 79,
            OpCode::SetStructFieldCopy(_) => 80,
            OpCode::IsClass(_) => 81,
            OpCode::IsEnum(_) => 82,
            OpCode::IsInterface(_) => 83,
            OpCode::IsPrimitive(_) => 84,
            OpCode::MakeEnum(_, _, _) => 85,
            OpCode::CheckEnumTag(_) => 86,
            OpCode::GetEnumField(_) => 87,
            OpCode::MakeIntEnum(_) => 88,
            OpCode::UnboxIntEnum => 89,
            OpCode::NewIntEnumArray(_) => 90,
            OpCode::NewArray(_) => 91,
            OpCode::NewStructArray(_) => 92,
            OpCode::MakeArray(_) => 93,
            OpCode::GetIndex => 94,
            OpCode::SetIndex => 95,
            OpCode::ArrayLen => 96,
            OpCode::ToBytes => 97,
            OpCode::FromBytesPrim(_) => 98,
            OpCode::FromBytesStruct(_) => 99,
            OpCode::CallExtern(_, _) => 100,
            OpCode::CallExternVar(_, _) => 101,
            OpCode::PinCallback(_) => 102,
            OpCode::DivDouble => 103,
            OpCode::NegDouble => 104,
            OpCode::LtDouble => 105,
            OpCode::LeDouble => 106,
            OpCode::GtDouble => 107,
            OpCode::GeDouble => 108,
            OpCode::SqrtDouble => 109,
            OpCode::BitAndInt => 110,
            OpCode::LeDoubleJumpIfFalse(_) => 111,
            OpCode::LtDoubleJumpIfFalse(_) => 112,
            OpCode::LtLocalsIntJumpIfFalse(_, _, _) => 113,
            OpCode::LeLocalsIntJumpIfFalse(_, _, _) => 114,
            OpCode::LeLocalIntConstJumpIfFalse(_, _, _) => 115,
            OpCode::AddLocalIntConst(_, _) => 116,
            OpCode::AddAssignLocalInt(_, _) => 117,
            OpCode::IncLocalLong(_, _) => 118,
            OpCode::AddLocalsDouble(_, _) => 119,
            OpCode::SubLocalsDouble(_, _) => 120,
            OpCode::MulLocalsDouble(_, _) => 121,
            OpCode::AddLocalDouble(_) => 122,
            OpCode::SubLocalDouble(_) => 123,
            OpCode::MulLocalDouble(_) => 124,
            OpCode::CopyLocal(_, _) => 125,
            OpCode::ReturnLocal(_) => 126,
            OpCode::GetLocalField(_, _) => 127,
            OpCode::StoreField(_) => 128,
            OpCode::AddAssignLocalFieldDouble(_, _) => 129,
            OpCode::SubAssignLocalFieldDouble(_, _) => 130,
            OpCode::GetLocalIndex(_, _) => 131,
            OpCode::StoreIndex => 132,
            OpCode::StoreLocalIndexBool(_, _, _) => 133,
            OpCode::LtLocalIntConstIdxJumpIfFalse(_, _, _) => 134,
            OpCode::LeLocalIntConstIdxJumpIfFalse(_, _, _) => 135,
            OpCode::LeDoubleConstJumpIfFalse(_, _) => 136,
            OpCode::GetLocalIndexJumpIfFalse(_, _, _) => 137,
            OpCode::AddMulLocalsDouble(_, _) => 138,
            OpCode::SubMulLocalsDouble(_, _) => 139,
            OpCode::MulConstLocalDouble(_, _) => 140,
            OpCode::StoreAddLocalDouble(_, _) => 141,
            OpCode::BitAndLocalIntConst(_, _) => 142,
            OpCode::GetLocalIndexPop(_) => 143,
            OpCode::SubLocalFieldsDouble(_, _, _) => 144,
            OpCode::MulLocalAndFieldDouble(_, _, _) => 145,
        }
    }

    pub fn kind_name(id: usize) -> &'static str {
        const NAMES: [&str; OPCODE_KIND_COUNT] = [
            "CONST",
            "NULL",
            "TRUE",
            "FALSE",
            "POP",
            "DUP",
            "GET_LOCAL",
            "SET_LOCAL",
            "STORE_LOCAL",
            "CLEAR_LOCALS",
            "GET_GLOBAL",
            "SET_GLOBAL",
            "STORE_GLOBAL",
            "MAKE_WEAK",
            "UPGRADE_WEAK",
            "WEAK_IS_ALIVE",
            "NEW_CELL",
            "LOAD_CELL",
            "STORE_CELL",
            "MAKE_CLOSURE",
            "GET_UPVALUE",
            "SET_UPVALUE",
            "GET_UPVALUE_CELL",
            "CALL_CLOSURE",
            "CAST_NUM",
            "TO_STRING",
            "ADD_NUM",
            "SUB_NUM",
            "MUL_NUM",
            "DIV_NUM",
            "MOD_NUM",
            "NEG_NUM",
            "ADD_INT",
            "SUB_INT",
            "MUL_INT",
            "LT_INT",
            "LE_INT",
            "GT_INT",
            "GE_INT",
            "ADD_DOUBLE",
            "SUB_DOUBLE",
            "MUL_DOUBLE",
            "INC_LOCAL_INT",
            "LT_INT_JUMP_IF_FALSE",
            "LE_INT_JUMP_IF_FALSE",
            "BIT_AND",
            "BIT_OR",
            "BIT_XOR",
            "BIT_NOT",
            "SHL",
            "SHR",
            "LT_NUM",
            "LE_NUM",
            "GT_NUM",
            "GE_NUM",
            "CONCAT",
            "STRING_LEN",
            "EQ",
            "NE",
            "NOT",
            "JUMP",
            "JUMP_IF_FALSE",
            "JUMP_IF_TRUE",
            "JUMP_IF_FALSE_KEEP",
            "JUMP_IF_TRUE_KEEP",
            "JUMP_IF_NULL_KEEP",
            "JUMP_IF_NOT_NULL_KEEP",
            "PUSH_HANDLER",
            "POP_HANDLER",
            "THROW",
            "CALL",
            "CALL_VIRTUAL",
            "CALL_INTERFACE",
            "CALL_STD",
            "RETURN",
            "RETURN_VOID",
            "NEW_INSTANCE",
            "NEW_STRUCT",
            "GET_FIELD",
            "SET_FIELD",
            "SET_STRUCT_FIELD_COPY",
            "IS_CLASS",
            "IS_ENUM",
            "IS_INTERFACE",
            "IS_PRIMITIVE",
            "MAKE_ENUM",
            "CHECK_ENUM_TAG",
            "GET_ENUM_FIELD",
            "MAKE_INT_ENUM",
            "UNBOX_INT_ENUM",
            "NEW_INT_ENUM_ARRAY",
            "NEW_ARRAY",
            "NEW_STRUCT_ARRAY",
            "MAKE_ARRAY",
            "GET_INDEX",
            "SET_INDEX",
            "ARRAY_LEN",
            "TO_BYTES",
            "FROM_BYTES_PRIM",
            "FROM_BYTES_STRUCT",
            "CALL_EXTERN",
            "CALL_EXTERN_VAR",
            "PIN_CALLBACK",
            "DIV_DOUBLE",
            "NEG_DOUBLE",
            "LT_DOUBLE",
            "LE_DOUBLE",
            "GT_DOUBLE",
            "GE_DOUBLE",
            "SQRT_DOUBLE",
            "BIT_AND_INT",
            "LE_DOUBLE_JUMP_IF_FALSE",
            "LT_DOUBLE_JUMP_IF_FALSE",
            "LT_LOCALS_INT_JUMP_IF_FALSE",
            "LE_LOCALS_INT_JUMP_IF_FALSE",
            "LE_LOCAL_INT_CONST_JUMP_IF_FALSE",
            "ADD_LOCAL_INT_CONST",
            "ADD_ASSIGN_LOCAL_INT",
            "INC_LOCAL_LONG",
            "ADD_LOCALS_DOUBLE",
            "SUB_LOCALS_DOUBLE",
            "MUL_LOCALS_DOUBLE",
            "ADD_LOCAL_DOUBLE",
            "SUB_LOCAL_DOUBLE",
            "MUL_LOCAL_DOUBLE",
            "COPY_LOCAL",
            "RETURN_LOCAL",
            "GET_LOCAL_FIELD",
            "STORE_FIELD",
            "ADD_ASSIGN_LOCAL_FIELD_DOUBLE",
            "SUB_ASSIGN_LOCAL_FIELD_DOUBLE",
            "GET_LOCAL_INDEX",
            "STORE_INDEX",
            "STORE_LOCAL_INDEX_BOOL",
            "LT_LOCAL_INT_CONST_IDX_JUMP_IF_FALSE",
            "LE_LOCAL_INT_CONST_IDX_JUMP_IF_FALSE",
            "LE_DOUBLE_CONST_JUMP_IF_FALSE",
            "GET_LOCAL_INDEX_JUMP_IF_FALSE",
            "ADD_MUL_LOCALS_DOUBLE",
            "SUB_MUL_LOCALS_DOUBLE",
            "MUL_CONST_LOCAL_DOUBLE",
            "STORE_ADD_LOCAL_DOUBLE",
            "BIT_AND_LOCAL_INT_CONST",
            "GET_LOCAL_INDEX_POP",
            "SUB_LOCAL_FIELDS_DOUBLE",
            "MUL_LOCAL_AND_FIELD_DOUBLE",
        ];
        NAMES.get(id).copied().unwrap_or("UNKNOWN")
    }
}

#[derive(Debug, Clone)]
pub struct ClassMeta {
    pub name: String,
    pub kind: ClassKind,
    pub layout: Option<StructLayoutInfo>,
    pub field_names: Vec<String>,
    pub field_defaults: Vec<DefaultTag>,
    pub dtor_chain: Vec<u16>,
    pub ancestors: Vec<u16>,
    pub vtable: Vec<u16>,
    pub iface_tables: Vec<(u16, Vec<u16>)>,
}

#[derive(Debug, Clone)]
pub struct EnumMeta {
    pub name: String,
    pub underlying: Option<NumKind>,
    pub is_flags: bool,
    pub variant_values: Vec<i128>,
    pub variant_names: Vec<String>,
    pub iface_tables: Vec<(u16, Vec<u16>)>,
}

#[derive(Debug, Clone)]
pub struct FunctionChunk {
    pub name: String,
    pub arity: u8,
    pub local_count: u16,
    pub has_receiver: bool,
    pub code: Vec<OpCode>,
    pub lines: Vec<usize>,
    pub constants: Vec<Constant>,
}

#[derive(Debug, Clone)]
pub struct CompiledProgram {
    pub classes: Vec<ClassMeta>,
    pub enums: Vec<EnumMeta>,
    pub functions: Vec<FunctionChunk>,
    pub global_count: usize,
    pub global_names: Vec<String>,
    pub script: Option<FunctionChunk>,
    pub entry_func: Option<u16>,
    pub exception_class_id: u16,
    pub permission_denied_class_id: u16,
    pub ffi_exception_class_id: u16,
    pub externs: Vec<ExternMeta>,
    pub variadic_sigs: Vec<VariadicCallSig>,
    pub callback_sigs: Vec<FfiCallbackSig>,
    pub std_imports: Vec<String>,
    pub manifest: PermissionManifest,
    pub optimized: bool,
}

pub fn disassemble_program(program: &CompiledProgram) -> String {
    let mut out = String::new();
    for (idx, chunk) in program.functions.iter().enumerate() {
        let _ = writeln!(
            out,
            "== fn[{}] {} (arity {}, locals {}) ==",
            idx, chunk.name, chunk.arity, chunk.local_count
        );
        out.push_str(&disassemble_chunk(
            chunk,
            &program.functions,
            &program.std_imports,
        ));
        out.push('\n');
    }
    if let Some(script) = &program.script {
        let _ = writeln!(out, "== $script (locals {}) ==", script.local_count);
        out.push_str(&disassemble_chunk(
            script,
            &program.functions,
            &program.std_imports,
        ));
    }
    out
}

pub fn disassemble_chunk(
    chunk: &FunctionChunk,
    functions: &[FunctionChunk],
    std_imports: &[String],
) -> String {
    let mut out = String::new();
    for (offset, op) in chunk.code.iter().enumerate() {
        let line = chunk.lines.get(offset).copied().unwrap_or(0);
        let line_str = if offset > 0 && chunk.lines.get(offset - 1).copied().unwrap_or(0) == line {
            "   |".to_string()
        } else {
            format!("{:4}", line)
        };
        let detail = format_op(*op, chunk, functions, std_imports);
        let _ = writeln!(out, "{:04} {} {}", offset, line_str, detail);
    }
    out
}

fn nk_name(tag: u8) -> &'static str {
    NumKind::from_u8(tag).map(|k| k.name()).unwrap_or("?")
}

fn format_op(
    op: OpCode,
    chunk: &FunctionChunk,
    functions: &[FunctionChunk],
    std_imports: &[String],
) -> String {
    match op {
        OpCode::Const(idx) => {
            let val = match chunk.constants.get(idx as usize) {
                Some(Constant::Num(nv)) => format!("{} ({})", nv, nv.num_kind().name()),
                Some(Constant::String(s)) => format!("{:?}", s.as_str()),
                None => "<invalid>".to_string(),
            };
            format!("{:<24} #{:<4} ({})", "CONST", idx, val)
        }
        OpCode::Null => "NULL".to_string(),
        OpCode::True => "TRUE".to_string(),
        OpCode::False => "FALSE".to_string(),
        OpCode::Pop => "POP".to_string(),
        OpCode::Dup => "DUP".to_string(),
        OpCode::GetLocal(slot) => format!("{:<24} {}", "GET_LOCAL", slot),
        OpCode::SetLocal(slot) => format!("{:<24} {}", "SET_LOCAL", slot),
        OpCode::StoreLocal(slot) => format!("{:<24} {}", "STORE_LOCAL", slot),
        OpCode::ClearLocals(start, end) => {
            format!("{:<24} {}..{}", "CLEAR_LOCALS", start, end)
        }
        OpCode::GetGlobal(slot) => format!("{:<24} {}", "GET_GLOBAL", slot),
        OpCode::SetGlobal(slot) => format!("{:<24} {}", "SET_GLOBAL", slot),
        OpCode::StoreGlobal(slot) => format!("{:<24} {}", "STORE_GLOBAL", slot),
        OpCode::MakeWeak => "MAKE_WEAK".to_string(),
        OpCode::UpgradeWeak => "UPGRADE_WEAK".to_string(),
        OpCode::WeakIsAlive => "WEAK_IS_ALIVE".to_string(),
        OpCode::NewCell => "NEW_CELL".to_string(),
        OpCode::LoadCell => "LOAD_CELL".to_string(),
        OpCode::StoreCell => "STORE_CELL".to_string(),
        OpCode::MakeClosure(fid, caps) => {
            let fname = functions
                .get(fid as usize)
                .map(|f| f.name.as_str())
                .unwrap_or("?");
            format!(
                "{:<24} fn[{}] ({}, caps={})",
                "MAKE_CLOSURE", fid, fname, caps
            )
        }
        OpCode::GetUpvalue(idx) => format!("{:<24} {}", "GET_UPVALUE", idx),
        OpCode::SetUpvalue(idx) => format!("{:<24} {}", "SET_UPVALUE", idx),
        OpCode::GetUpvalueCell(idx) => format!("{:<24} {}", "GET_UPVALUE_CELL", idx),
        OpCode::CallClosure(argc) => format!("{:<24} argc={}", "CALL_CLOSURE", argc),
        OpCode::CastNum(from, to) => {
            format!("{:<24} {} -> {}", "CAST_NUM", nk_name(from), nk_name(to))
        }
        OpCode::ToString => "TO_STRING".to_string(),
        OpCode::AddNum(nk) => format!("{:<24} {}", "ADD_NUM", nk_name(nk)),
        OpCode::SubNum(nk) => format!("{:<24} {}", "SUB_NUM", nk_name(nk)),
        OpCode::MulNum(nk) => format!("{:<24} {}", "MUL_NUM", nk_name(nk)),
        OpCode::DivNum(nk) => format!("{:<24} {}", "DIV_NUM", nk_name(nk)),
        OpCode::ModNum(nk) => format!("{:<24} {}", "MOD_NUM", nk_name(nk)),
        OpCode::NegNum(nk) => format!("{:<24} {}", "NEG_NUM", nk_name(nk)),
        OpCode::AddInt => "ADD_INT".to_string(),
        OpCode::SubInt => "SUB_INT".to_string(),
        OpCode::MulInt => "MUL_INT".to_string(),
        OpCode::LtInt => "LT_INT".to_string(),
        OpCode::LeInt => "LE_INT".to_string(),
        OpCode::GtInt => "GT_INT".to_string(),
        OpCode::GeInt => "GE_INT".to_string(),
        OpCode::AddDouble => "ADD_DOUBLE".to_string(),
        OpCode::SubDouble => "SUB_DOUBLE".to_string(),
        OpCode::MulDouble => "MUL_DOUBLE".to_string(),
        OpCode::IncLocalInt(slot, delta) => {
            format!("{:<24} {}, {:+}", "INC_LOCAL_INT", slot, delta)
        }
        OpCode::LtIntJumpIfFalse(target) => {
            format!("{:<24} -> {:04}", "LT_INT_JUMP_IF_FALSE", target)
        }
        OpCode::LeIntJumpIfFalse(target) => {
            format!("{:<24} -> {:04}", "LE_INT_JUMP_IF_FALSE", target)
        }
        OpCode::BitAnd(nk) => format!("{:<24} {}", "BIT_AND", nk_name(nk)),
        OpCode::BitOr(nk) => format!("{:<24} {}", "BIT_OR", nk_name(nk)),
        OpCode::BitXor(nk) => format!("{:<24} {}", "BIT_XOR", nk_name(nk)),
        OpCode::BitNot(nk) => format!("{:<24} {}", "BIT_NOT", nk_name(nk)),
        OpCode::Shl(nk) => format!("{:<24} {}", "SHL", nk_name(nk)),
        OpCode::Shr(nk) => format!("{:<24} {}", "SHR", nk_name(nk)),
        OpCode::LtNum(nk) => format!("{:<24} {}", "LT_NUM", nk_name(nk)),
        OpCode::LeNum(nk) => format!("{:<24} {}", "LE_NUM", nk_name(nk)),
        OpCode::GtNum(nk) => format!("{:<24} {}", "GT_NUM", nk_name(nk)),
        OpCode::GeNum(nk) => format!("{:<24} {}", "GE_NUM", nk_name(nk)),
        OpCode::Concat => "CONCAT".to_string(),
        OpCode::StringLen => "STRING_LEN".to_string(),
        OpCode::Eq => "EQ".to_string(),
        OpCode::Ne => "NE".to_string(),
        OpCode::Not => "NOT".to_string(),
        OpCode::Jump(target) => format!("{:<24} -> {:04}", "JUMP", target),
        OpCode::JumpIfFalse(target) => format!("{:<24} -> {:04}", "JUMP_IF_FALSE", target),
        OpCode::JumpIfTrue(target) => format!("{:<24} -> {:04}", "JUMP_IF_TRUE", target),
        OpCode::JumpIfFalseKeep(target) => {
            format!("{:<24} -> {:04}", "JUMP_IF_FALSE_KEEP", target)
        }
        OpCode::JumpIfTrueKeep(target) => {
            format!("{:<24} -> {:04}", "JUMP_IF_TRUE_KEEP", target)
        }
        OpCode::JumpIfNullKeep(target) => {
            format!("{:<24} -> {:04}", "JUMP_IF_NULL_KEEP", target)
        }
        OpCode::JumpIfNotNullKeep(target) => {
            format!("{:<24} -> {:04}", "JUMP_IF_NOT_NULL_KEEP", target)
        }
        OpCode::PushHandler(target) => format!("{:<24} -> {:04}", "PUSH_HANDLER", target),
        OpCode::PopHandler => "POP_HANDLER".to_string(),
        OpCode::Throw => "THROW".to_string(),
        OpCode::Call(fid, argc) => {
            let fname = functions
                .get(fid as usize)
                .map(|f| f.name.as_str())
                .unwrap_or("?");
            format!("{:<24} fn[{}] ({}, argc={})", "CALL", fid, fname, argc)
        }
        OpCode::CallVirtual(slot, argc) => {
            format!("{:<24} slot#{} (argc={})", "CALL_VIRTUAL", slot, argc)
        }
        OpCode::CallInterface(iid, midx, argc) => {
            format!(
                "{:<24} iface#{}::m{} (argc={})",
                "CALL_INTERFACE", iid, midx, argc
            )
        }
        OpCode::CallStd(idx, argc) => {
            let sym = std_imports
                .get(idx as usize)
                .map(String::as_str)
                .unwrap_or("?");
            let bname = crate::stdlib::global_registry()
                .display_name(sym)
                .unwrap_or(sym);
            format!("{:<24} {} (argc={})", "CALL_STD", bname, argc)
        }
        OpCode::Return => "RETURN".to_string(),
        OpCode::ReturnVoid => "RETURN_VOID".to_string(),
        OpCode::NewInstance(cid) => format!("{:<24} class#{}", "NEW_INSTANCE", cid),
        OpCode::NewStruct(cid) => format!("{:<24} struct#{}", "NEW_STRUCT", cid),
        OpCode::GetField(idx) => format!("{:<24} field#{}", "GET_FIELD", idx),
        OpCode::SetField(idx) => format!("{:<24} field#{}", "SET_FIELD", idx),
        OpCode::SetStructFieldCopy(idx) => format!("{:<24} field#{}", "SET_STRUCT_FIELD_COPY", idx),
        OpCode::IsClass(cid) => format!("{:<24} class#{}", "IS_CLASS", cid),
        OpCode::IsEnum(eid) => format!("{:<24} enum#{}", "IS_ENUM", eid),
        OpCode::IsInterface(iid) => format!("{:<24} iface#{}", "IS_INTERFACE", iid),
        OpCode::IsPrimitive(tag) => format!("{:<24} tag={}", "IS_PRIMITIVE", tag),
        OpCode::MakeEnum(eid, vidx, argc) => {
            format!("{:<24} enum#{}::v{} (argc={})", "MAKE_ENUM", eid, vidx, argc)
        }
        OpCode::CheckEnumTag(vidx) => format!("{:<24} v{}", "CHECK_ENUM_TAG", vidx),
        OpCode::GetEnumField(idx) => format!("{:<24} field#{}", "GET_ENUM_FIELD", idx),
        OpCode::MakeIntEnum(eid) => format!("{:<24} enum#{}", "MAKE_INT_ENUM", eid),
        OpCode::UnboxIntEnum => "UNBOX_INT_ENUM".to_string(),
        OpCode::NewIntEnumArray(eid) => format!("{:<24} enum#{}", "NEW_INT_ENUM_ARRAY", eid),
        OpCode::NewArray(tag) => format!("{:<24} tag={}", "NEW_ARRAY", tag),
        OpCode::NewStructArray(cid) => format!("{:<24} struct#{}", "NEW_STRUCT_ARRAY", cid),
        OpCode::MakeArray(count) => format!("{:<24} len={}", "MAKE_ARRAY", count),
        OpCode::GetIndex => "GET_INDEX".to_string(),
        OpCode::SetIndex => "SET_INDEX".to_string(),
        OpCode::ArrayLen => "ARRAY_LEN".to_string(),
        OpCode::ToBytes => "TO_BYTES".to_string(),
        OpCode::FromBytesPrim(tag) => format!("{:<24} tag={}", "FROM_BYTES_PRIM", tag),
        OpCode::FromBytesStruct(cid) => format!("{:<24} struct#{}", "FROM_BYTES_STRUCT", cid),
        OpCode::CallExtern(eid, argc) => {
            format!("{:<24} extern#{} (argc={})", "CALL_EXTERN", eid, argc)
        }
        OpCode::CallExternVar(vsig, argc) => {
            format!("{:<24} var_sig#{} (argc={})", "CALL_EXTERN_VAR", vsig, argc)
        }
        OpCode::PinCallback(sig) => format!("{:<24} cb_sig#{}", "PIN_CALLBACK", sig),
        OpCode::DivDouble => "DIV_DOUBLE".to_string(),
        OpCode::NegDouble => "NEG_DOUBLE".to_string(),
        OpCode::LtDouble => "LT_DOUBLE".to_string(),
        OpCode::LeDouble => "LE_DOUBLE".to_string(),
        OpCode::GtDouble => "GT_DOUBLE".to_string(),
        OpCode::GeDouble => "GE_DOUBLE".to_string(),
        OpCode::SqrtDouble => "SQRT_DOUBLE".to_string(),
        OpCode::BitAndInt => "BIT_AND_INT".to_string(),
        OpCode::LeDoubleJumpIfFalse(target) => {
            format!("{:<24} -> {:04}", "LE_DOUBLE_JUMP_IF_FALSE", target)
        }
        OpCode::LtDoubleJumpIfFalse(target) => {
            format!("{:<24} -> {:04}", "LT_DOUBLE_JUMP_IF_FALSE", target)
        }
        OpCode::LtLocalsIntJumpIfFalse(a, b, target) => {
            format!("{:<24} {}, {} -> {:04}", "LT_LOCALS_INT_JUMP_IF_FALSE", a, b, target)
        }
        OpCode::LeLocalsIntJumpIfFalse(a, b, target) => {
            format!("{:<24} {}, {} -> {:04}", "LE_LOCALS_INT_JUMP_IF_FALSE", a, b, target)
        }
        OpCode::LeLocalIntConstJumpIfFalse(a, c, target) => {
            format!(
                "{:<24} {}, {} -> {:04}",
                "LE_LOCAL_INT_CONST_JUMP_IF_FALSE", a, c, target
            )
        }
        OpCode::AddLocalIntConst(slot, k) => {
            format!("{:<24} {}, {:+}", "ADD_LOCAL_INT_CONST", slot, k)
        }
        OpCode::AddAssignLocalInt(dst, src) => {
            format!("{:<24} {}, {}", "ADD_ASSIGN_LOCAL_INT", dst, src)
        }
        OpCode::IncLocalLong(slot, k) => {
            format!("{:<24} {}, {:+}", "INC_LOCAL_LONG", slot, k)
        }
        OpCode::AddLocalsDouble(a, b) => format!("{:<24} {}, {}", "ADD_LOCALS_DOUBLE", a, b),
        OpCode::SubLocalsDouble(a, b) => format!("{:<24} {}, {}", "SUB_LOCALS_DOUBLE", a, b),
        OpCode::MulLocalsDouble(a, b) => format!("{:<24} {}, {}", "MUL_LOCALS_DOUBLE", a, b),
        OpCode::AddLocalDouble(slot) => format!("{:<24} {}", "ADD_LOCAL_DOUBLE", slot),
        OpCode::SubLocalDouble(slot) => format!("{:<24} {}", "SUB_LOCAL_DOUBLE", slot),
        OpCode::MulLocalDouble(slot) => format!("{:<24} {}", "MUL_LOCAL_DOUBLE", slot),
        OpCode::CopyLocal(dst, src) => format!("{:<24} {} <- {}", "COPY_LOCAL", dst, src),
        OpCode::ReturnLocal(slot) => format!("{:<24} {}", "RETURN_LOCAL", slot),
        OpCode::GetLocalField(obj, f) => format!("{:<24} {}, field#{}", "GET_LOCAL_FIELD", obj, f),
        OpCode::StoreField(f) => format!("{:<24} field#{}", "STORE_FIELD", f),
        OpCode::AddAssignLocalFieldDouble(obj, f) => {
            format!("{:<24} {}, field#{}", "ADD_ASSIGN_LOCAL_FIELD_DOUBLE", obj, f)
        }
        OpCode::SubAssignLocalFieldDouble(obj, f) => {
            format!("{:<24} {}, field#{}", "SUB_ASSIGN_LOCAL_FIELD_DOUBLE", obj, f)
        }
        OpCode::GetLocalIndex(arr, idx) => {
            format!("{:<24} {}, {}", "GET_LOCAL_INDEX", arr, idx)
        }
        OpCode::StoreIndex => "STORE_INDEX".to_string(),
        OpCode::StoreLocalIndexBool(arr, idx, val) => {
            format!("{:<24} {}, {}, {}", "STORE_LOCAL_INDEX_BOOL", arr, idx, val)
        }
        OpCode::LtLocalIntConstIdxJumpIfFalse(a, c, target) => {
            format!(
                "{:<24} {}, #{} -> {:04}",
                "LT_LOCAL_INT_CONST_IDX_JUMP_IF_FALSE", a, c, target
            )
        }
        OpCode::LeLocalIntConstIdxJumpIfFalse(a, c, target) => {
            format!(
                "{:<24} {}, #{} -> {:04}",
                "LE_LOCAL_INT_CONST_IDX_JUMP_IF_FALSE", a, c, target
            )
        }
        OpCode::LeDoubleConstJumpIfFalse(c, target) => {
            format!("{:<24} #{} -> {:04}", "LE_DOUBLE_CONST_JUMP_IF_FALSE", c, target)
        }
        OpCode::GetLocalIndexJumpIfFalse(arr, idx, target) => {
            format!(
                "{:<24} {}, {} -> {:04}",
                "GET_LOCAL_INDEX_JUMP_IF_FALSE", arr, idx, target
            )
        }
        OpCode::AddMulLocalsDouble(a, b) => {
            format!("{:<24} {}, {}", "ADD_MUL_LOCALS_DOUBLE", a, b)
        }
        OpCode::SubMulLocalsDouble(a, b) => {
            format!("{:<24} {}, {}", "SUB_MUL_LOCALS_DOUBLE", a, b)
        }
        OpCode::MulConstLocalDouble(c, s) => {
            format!("{:<24} #{}, {}", "MUL_CONST_LOCAL_DOUBLE", c, s)
        }
        OpCode::StoreAddLocalDouble(dst, rhs) => {
            format!("{:<24} {} <- +{}", "STORE_ADD_LOCAL_DOUBLE", dst, rhs)
        }
        OpCode::BitAndLocalIntConst(s, mask) => {
            format!("{:<24} {}, {}", "BIT_AND_LOCAL_INT_CONST", s, mask)
        }
        OpCode::GetLocalIndexPop(arr) => {
            format!("{:<24} {}", "GET_LOCAL_INDEX_POP", arr)
        }
        OpCode::SubLocalFieldsDouble(a, b, f) => {
            format!("{:<24} {}, {}, field#{}", "SUB_LOCAL_FIELDS_DOUBLE", a, b, f)
        }
        OpCode::MulLocalAndFieldDouble(l, obj, f) => {
            format!("{:<24} {}, {}, field#{}", "MUL_LOCAL_AND_FIELD_DOUBLE", l, obj, f)
        }
    }
}
