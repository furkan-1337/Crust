use std::collections::HashMap;
use std::rc::Rc;

use crate::bytecode::{ClassMeta, EnumMeta};
use crate::heap::{Heap, ObjId};
use crate::std_ext::{escape_json_string, format_json_number};
use crate::types::{ClassInfo, ClassKind, EnumInfo, NumKind, NumVal, Type};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultTag {
    Num(NumKind),
    Bool,
    String,
    Null,
    Weak,
    Struct(u16),
    IntEnum(u16, NumKind),
    EmptySpan,
}

impl DefaultTag {
    pub fn from_type(ty: &Type, classes: &[ClassInfo], enums: &[EnumInfo]) -> Self {
        if let Some(nk) = ty.num_kind() {
            return DefaultTag::Num(nk);
        }
        match ty {
            Type::Bool => DefaultTag::Bool,
            Type::String => DefaultTag::String,
            Type::Weak(_) => DefaultTag::Weak,
            Type::Enum(eid) => {
                if let Some(nk) = enums.get(eid.0).and_then(|e| e.underlying) {
                    DefaultTag::IntEnum(eid.0 as u16, nk)
                } else {
                    DefaultTag::Null
                }
            }
            Type::Class(cid) if classes[cid.0].kind != ClassKind::Class => {
                DefaultTag::Struct(cid.0 as u16)
            }
            Type::Tuple(tt) => DefaultTag::Struct(tt.class_id.0 as u16),
            Type::SpanView { .. } => DefaultTag::EmptySpan,
            Type::Class(_)
            | Type::Interface(_)
            | Type::Array(_)
            | Type::List(_)
            | Type::Map(_, _)
            | Type::Set(_)
            | Type::Json
            | Type::Channel(_)
            | Type::Task(_)
            | Type::Nullable(_)
            | Type::Func { .. }
            | Type::Null
            | Type::Void
            | Type::Never => DefaultTag::Null,
            _ => DefaultTag::Null,
        }
    }

    pub fn from_hir_type(
        ty: &Type,
        classes: &[crate::hir::TypedClass],
        enums: &[crate::hir::TypedEnum],
    ) -> Self {
        if let Some(nk) = ty.num_kind() {
            return DefaultTag::Num(nk);
        }
        match ty {
            Type::Bool => DefaultTag::Bool,
            Type::String => DefaultTag::String,
            Type::Weak(_) => DefaultTag::Weak,
            Type::Enum(eid) => {
                if let Some(nk) = enums.get(eid.0).and_then(|e| e.underlying) {
                    DefaultTag::IntEnum(eid.0 as u16, nk)
                } else {
                    DefaultTag::Null
                }
            }
            Type::Class(cid)
                if classes
                    .iter()
                    .find(|c| c.id == cid.0 as u16)
                    .is_some_and(|c| c.kind != ClassKind::Class) =>
            {
                DefaultTag::Struct(cid.0 as u16)
            }
            Type::Tuple(tt) => DefaultTag::Struct(tt.class_id.0 as u16),
            Type::SpanView { .. } => DefaultTag::EmptySpan,
            Type::Class(_)
            | Type::Interface(_)
            | Type::Array(_)
            | Type::List(_)
            | Type::Map(_, _)
            | Type::Set(_)
            | Type::Json
            | Type::Channel(_)
            | Type::Task(_)
            | Type::Nullable(_)
            | Type::Func { .. }
            | Type::Null
            | Type::Void
            | Type::Never => DefaultTag::Null,
            _ => DefaultTag::Null,
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            DefaultTag::Num(nk) => nk.to_u8(),
            DefaultTag::Bool => 12,
            DefaultTag::String => 13,
            DefaultTag::Null | DefaultTag::Struct(_) | DefaultTag::IntEnum(_, _) => 14,
            DefaultTag::Weak => 15,
            DefaultTag::EmptySpan => 18,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        if let Some(nk) = NumKind::from_u8(v) {
            return Some(DefaultTag::Num(nk));
        }
        match v {
            12 => Some(DefaultTag::Bool),
            13 => Some(DefaultTag::String),
            14 => Some(DefaultTag::Null),
            15 => Some(DefaultTag::Weak),
            18 => Some(DefaultTag::EmptySpan),
            _ => None,
        }
    }

    pub fn default_primitive_or_null(self) -> Value {
        match self {
            DefaultTag::Num(nk) => match nk {
                NumKind::SByte => Value::SByte(0),
                NumKind::Byte => Value::Byte(0),
                NumKind::Short => Value::Short(0),
                NumKind::UShort => Value::UShort(0),
                NumKind::Int => Value::Int(0),
                NumKind::UInt => Value::UInt(0),
                NumKind::Long => Value::Long(0),
                NumKind::ULong => Value::ULong(0),
                NumKind::NInt => Value::NInt(0),
                NumKind::NUInt => Value::NUInt(0),
                NumKind::Float => Value::Float(0.0),
                NumKind::Double => Value::Double(0.0),
            },
            DefaultTag::Bool => Value::Bool(false),
            DefaultTag::String => Value::String(Rc::new(String::new())),
            DefaultTag::Weak => Value::Weak(None),
            DefaultTag::IntEnum(enum_id, nk) => Value::int_enum(enum_id, NumVal::from_i128(nk, 0)),
            DefaultTag::Null | DefaultTag::Struct(_) => Value::Null,
            DefaultTag::EmptySpan => Value::SpanView(Box::new(SpanVal {
                obj: None,
                start: 0,
                len: 0,
            })),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanVal {
    pub obj: Option<ObjId>,
    pub start: u32,
    pub len: u32,
}

#[derive(Debug, Clone)]
pub struct Instance {
    pub class_id: u16,
    pub fields: Vec<Value>,
}

#[derive(Debug, Clone)]
pub struct StructVal {
    pub class_id: u16,
    pub fields: Vec<Value>,
}

#[derive(Debug, Clone)]
pub struct EnumVal {
    pub enum_id: u16,
    pub variant_idx: u16,
    pub fields: Vec<Value>,
}

#[derive(Debug, Clone)]
pub struct ClosureVal {
    pub func_id: u16,
    pub upvalues: Vec<ObjId>,
}

#[derive(Debug, Clone)]
pub struct FfiCallbackObj {
    pub closure_obj: ObjId,
    pub handle_id: u64,
    pub code_ptr: isize,
    pub disposed: bool,
}

#[derive(Debug, Clone)]
pub struct MapVal {
    pub entries: Vec<Option<(Value, Value)>>,
    pub live_count: usize,
    pub buckets: HashMap<u64, Vec<usize>>,
}

impl MapVal {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            live_count: 0,
            buckets: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SetVal {
    pub entries: Vec<Option<Value>>,
    pub live_count: usize,
    pub buckets: HashMap<u64, Vec<usize>>,
}

impl SetVal {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            live_count: 0,
            buckets: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum JsonVal {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<ObjId>),
    Object(Vec<(String, ObjId)>),
}

#[derive(Debug)]
pub enum Value {
    SByte(i8),
    Byte(u8),
    Short(i16),
    UShort(u16),
    Int(i32),
    UInt(u32),
    Long(i64),
    ULong(u64),
    NInt(isize),
    NUInt(usize),
    Float(f32),
    Double(f64),
    Bool(bool),
    String(Rc<String>),
    Array(ObjId),
    List(ObjId),
    Map(ObjId),
    Set(ObjId),
    Json(ObjId),
    Channel(ObjId),
    Task(ObjId),
    Instance(ObjId),
    Struct(Box<StructVal>),
    Enum(ObjId),
    IntEnum { enum_id: u16, kind: NumKind, bits: u64 },
    Closure(ObjId),
    FfiCallback(ObjId),
    Resource(ObjId),
    Cell(ObjId),
    Weak(Option<ObjId>),
    SpanView(Box<SpanVal>),
    Null,
}

const _: () = assert!(std::mem::size_of::<Value>() == 16);

impl Clone for Value {
    #[inline(always)]
    fn clone(&self) -> Self {
        match self {
            Value::Int(v) => Value::Int(*v),
            Value::Double(v) => Value::Double(*v),
            Value::Bool(v) => Value::Bool(*v),
            Value::Long(v) => Value::Long(*v),
            Value::Null => Value::Null,
            Value::Array(id) => Value::Array(*id),
            Value::Instance(id) => Value::Instance(*id),
            Value::SByte(v) => Value::SByte(*v),
            Value::Byte(v) => Value::Byte(*v),
            Value::Short(v) => Value::Short(*v),
            Value::UShort(v) => Value::UShort(*v),
            Value::UInt(v) => Value::UInt(*v),
            Value::ULong(v) => Value::ULong(*v),
            Value::NInt(v) => Value::NInt(*v),
            Value::NUInt(v) => Value::NUInt(*v),
            Value::Float(v) => Value::Float(*v),
            Value::String(s) => Value::String(Rc::clone(s)),
            Value::List(id) => Value::List(*id),
            Value::Map(id) => Value::Map(*id),
            Value::Set(id) => Value::Set(*id),
            Value::Json(id) => Value::Json(*id),
            Value::Channel(id) => Value::Channel(*id),
            Value::Task(id) => Value::Task(*id),
            Value::Struct(sv) => Value::Struct(sv.clone()),
            Value::Enum(id) => Value::Enum(*id),
            Value::IntEnum {
                enum_id,
                kind,
                bits,
            } => Value::IntEnum {
                enum_id: *enum_id,
                kind: *kind,
                bits: *bits,
            },
            Value::Closure(id) => Value::Closure(*id),
            Value::FfiCallback(id) => Value::FfiCallback(*id),
            Value::Resource(id) => Value::Resource(*id),
            Value::Cell(id) => Value::Cell(*id),
            Value::Weak(id) => Value::Weak(*id),
            Value::SpanView(sv) => Value::SpanView(sv.clone()),
        }
    }
}

impl Value {
    #[inline(always)]
    pub fn int_enum(enum_id: u16, val: NumVal) -> Self {
        Value::IntEnum {
            enum_id,
            kind: val.num_kind(),
            bits: val.to_bits_u64(),
        }
    }

    #[inline(always)]
    pub fn is_trivial_drop(&self) -> bool {
        matches!(
            self,
            Value::Int(_)
                | Value::Double(_)
                | Value::Bool(_)
                | Value::Long(_)
                | Value::Null
                | Value::SByte(_)
                | Value::Byte(_)
                | Value::Short(_)
                | Value::UShort(_)
                | Value::UInt(_)
                | Value::ULong(_)
                | Value::NInt(_)
                | Value::NUInt(_)
                | Value::Float(_)
                | Value::Weak(None)
                | Value::IntEnum { .. }
        )
    }

    pub fn from_num_val(nv: NumVal) -> Self {
        match nv {
            NumVal::SByte(v) => Value::SByte(v),
            NumVal::Byte(v) => Value::Byte(v),
            NumVal::Short(v) => Value::Short(v),
            NumVal::UShort(v) => Value::UShort(v),
            NumVal::Int(v) => Value::Int(v),
            NumVal::UInt(v) => Value::UInt(v),
            NumVal::Long(v) => Value::Long(v),
            NumVal::ULong(v) => Value::ULong(v),
            NumVal::NInt(v) => Value::NInt(v as isize),
            NumVal::NUInt(v) => Value::NUInt(v as usize),
            NumVal::Float(v) => Value::Float(v),
            NumVal::Double(v) => Value::Double(v),
        }
    }

    pub fn to_num_val(&self) -> Option<NumVal> {
        match self {
            Value::SByte(v) => Some(NumVal::SByte(*v)),
            Value::Byte(v) => Some(NumVal::Byte(*v)),
            Value::Short(v) => Some(NumVal::Short(*v)),
            Value::UShort(v) => Some(NumVal::UShort(*v)),
            Value::Int(v) => Some(NumVal::Int(*v)),
            Value::UInt(v) => Some(NumVal::UInt(*v)),
            Value::Long(v) => Some(NumVal::Long(*v)),
            Value::ULong(v) => Some(NumVal::ULong(*v)),
            Value::NInt(v) => Some(NumVal::NInt(*v as i64)),
            Value::NUInt(v) => Some(NumVal::NUInt(*v as u64)),
            Value::Float(v) => Some(NumVal::Float(*v)),
            Value::Double(v) => Some(NumVal::Double(*v)),
            _ => None,
        }
    }

    #[inline(always)]
    pub fn needs_arc(&self) -> bool {
        match self {
            Value::SByte(_)
            | Value::Byte(_)
            | Value::Short(_)
            | Value::UShort(_)
            | Value::Int(_)
            | Value::UInt(_)
            | Value::Long(_)
            | Value::ULong(_)
            | Value::NInt(_)
            | Value::NUInt(_)
            | Value::Float(_)
            | Value::Double(_)
            | Value::Bool(_)
            | Value::String(_)
            | Value::Weak(None)
            | Value::IntEnum { .. }
            | Value::Null => false,
            Value::SpanView(sv) => sv.obj.is_some(),
            Value::Array(_)
            | Value::List(_)
            | Value::Map(_)
            | Value::Set(_)
            | Value::Json(_)
            | Value::Channel(_)
            | Value::Task(_)
            | Value::Instance(_)
            | Value::Struct(_)
            | Value::Enum(_)
            | Value::Closure(_)
            | Value::FfiCallback(_)
            | Value::Resource(_)
            | Value::Cell(_)
            | Value::Weak(Some(_)) => true,
        }
    }
}

pub fn value_eq(a: &Value, b: &Value, heap: &Heap) -> bool {
    match (a, b) {
        (Value::SByte(x), Value::SByte(y)) => x == y,
        (Value::Byte(x), Value::Byte(y)) => x == y,
        (Value::Short(x), Value::Short(y)) => x == y,
        (Value::UShort(x), Value::UShort(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::UInt(x), Value::UInt(y)) => x == y,
        (Value::Long(x), Value::Long(y)) => x == y,
        (Value::ULong(x), Value::ULong(y)) => x == y,
        (Value::NInt(x), Value::NInt(y)) => x == y,
        (Value::NUInt(x), Value::NUInt(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Double(x), Value::Double(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y))
        | (Value::List(x), Value::List(y))
        | (Value::Map(x), Value::Map(y))
        | (Value::Set(x), Value::Set(y))
        | (Value::Json(x), Value::Json(y))
        | (Value::Channel(x), Value::Channel(y))
        | (Value::Task(x), Value::Task(y))
        | (Value::Instance(x), Value::Instance(y))
        | (Value::Closure(x), Value::Closure(y))
        | (Value::FfiCallback(x), Value::FfiCallback(y))
        | (Value::Resource(x), Value::Resource(y)) => x == y,
        (Value::Weak(x), Value::Weak(y)) => heap.weak_eq(*x, *y),
        (Value::SpanView(x), Value::SpanView(y)) => x == y,
        (Value::Struct(x), Value::Struct(y)) => {
            x.class_id == y.class_id
                && x.fields.len() == y.fields.len()
                && x.fields
                    .iter()
                    .zip(y.fields.iter())
                    .all(|(fa, fb)| value_eq(fa, fb, heap))
        }
        (Value::Enum(x), Value::Enum(y)) => {
            if x == y {
                return true;
            }
            let ex = heap.get_enum(*x);
            let ey = heap.get_enum(*y);
            ex.enum_id == ey.enum_id
                && ex.variant_idx == ey.variant_idx
                && ex.fields.len() == ey.fields.len()
                && ex.fields
                    .iter()
                    .zip(ey.fields.iter())
                    .all(|(fa, fb)| value_eq(fa, fb, heap))
        }
        (
            Value::IntEnum {
                enum_id: ea,
                kind: ka,
                bits: ba,
            },
            Value::IntEnum {
                enum_id: eb,
                kind: kb,
                bits: bb,
            },
        ) => ea == eb && NumVal::from_bits_u64(*ka, *ba) == NumVal::from_bits_u64(*kb, *bb),
        (Value::Null, Value::Null) => true,
        _ => false,
    }
}

pub fn format_value(
    val: &Value,
    heap: &Heap,
    classes: &[ClassMeta],
    enums: &[EnumMeta],
) -> String {
    format_value_inner(val, heap, classes, enums, 0)
}

fn format_value_inner(
    val: &Value,
    heap: &Heap,
    classes: &[ClassMeta],
    enums: &[EnumMeta],
    depth: usize,
) -> String {
    if let Some(nv) = val.to_num_val() {
        return nv.to_string();
    }
    match val {
        Value::Bool(b) => b.to_string(),
        Value::String(s) => s.as_ref().clone(),
        Value::Null => "null".to_string(),
        Value::Closure(_) => "<closure>".to_string(),
        Value::FfiCallback(_) => "<FfiCallback>".to_string(),
        Value::Resource(id) => format!("<{}>", heap.resource_type_name(*id)),
        Value::Cell(_) => "<cell>".to_string(),
        Value::Weak(None) => "<weak:null>".to_string(),
        Value::Weak(Some(id)) => match heap.weak_label(*id, classes) {
            Some(label) => format!("<weak:{}>", label),
            None => "<weak:null>".to_string(),
        },
        Value::Instance(id) => {
            let cid = heap.get_instance(*id).class_id;
            let cname = classes
                .get(cid as usize)
                .map(|c| c.name.as_str())
                .unwrap_or("Object");
            format!("<{}>", cname)
        }
        Value::Struct(sv) => {
            let meta = classes.get(sv.class_id as usize);
            if meta.is_some_and(|m| m.kind == ClassKind::Tuple) {
                if depth >= 4 {
                    return "(...)".to_string();
                }
                let parts: Vec<String> = sv
                    .fields
                    .iter()
                    .map(|fv| format_value_inner(fv, heap, classes, enums, depth + 1))
                    .collect();
                return format!("({})", parts.join(", "));
            }
            let cname = meta.map(|m| m.name.as_str()).unwrap_or("Struct");
            if sv.fields.is_empty() {
                return format!("{} {{}}", cname);
            }
            if depth >= 4 {
                return format!("{} {{ ... }}", cname);
            }
            let parts: Vec<String> = sv
                .fields
                .iter()
                .enumerate()
                .map(|(i, fv)| {
                    let fname = meta
                        .and_then(|m| m.field_names.get(i))
                        .map(|s| s.as_str())
                        .unwrap_or("_");
                    format!(
                        "{} = {}",
                        fname,
                        format_value_inner(fv, heap, classes, enums, depth + 1)
                    )
                })
                .collect();
            format!("{} {{ {} }}", cname, parts.join(", "))
        }
        Value::Enum(id) => {
            let ev = heap.get_enum(*id);
            let meta = enums.get(ev.enum_id as usize);
            let vname = meta
                .and_then(|m| m.variant_names.get(ev.variant_idx as usize))
                .map(|s| s.as_str())
                .unwrap_or("Variant");
            if ev.fields.is_empty() {
                vname.to_string()
            } else {
                let parts: Vec<String> = ev
                    .fields
                    .iter()
                    .map(|fv| format_value_inner(fv, heap, classes, enums, depth + 1))
                    .collect();
                format!("{}({})", vname, parts.join(", "))
            }
        }
        Value::IntEnum { enum_id, kind, bits } => {
            format_int_enum(*enum_id, NumVal::from_bits_u64(*kind, *bits), enums)
        }
        Value::Array(id) => {
            if depth >= 3 {
                return "[...]".to_string();
            }
            let elems = heap.get_array(*id);
            let parts: Vec<String> = elems
                .iter()
                .map(|el| format_value_inner(el, heap, classes, enums, depth + 1))
                .collect();
            format!("[{}]", parts.join(", "))
        }
        Value::List(id) => {
            if depth >= 3 {
                return "List[...]".to_string();
            }
            let elems = heap.get_list(*id);
            let parts: Vec<String> = elems
                .iter()
                .map(|el| format_value_inner(el, heap, classes, enums, depth + 1))
                .collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Map(id) => {
            if depth >= 3 {
                return "Dictionary{...}".to_string();
            }
            let m = heap.get_map(*id);
            let parts: Vec<String> = m
                .entries
                .iter()
                .flatten()
                .map(|(k, v)| {
                    format!(
                        "{}: {}",
                        format_value_inner(k, heap, classes, enums, depth + 1),
                        format_value_inner(v, heap, classes, enums, depth + 1)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Set(id) => {
            if depth >= 3 {
                return "HashSet{...}".to_string();
            }
            let s = heap.get_set(*id);
            let parts: Vec<String> = s
                .entries
                .iter()
                .flatten()
                .map(|v| format_value_inner(v, heap, classes, enums, depth + 1))
                .collect();
            format!("HashSet{{{}}}", parts.join(", "))
        }
        Value::Json(id) => {
            let mut out = String::new();
            let mut visiting = Vec::new();
            let _ = format_json_heap_val(*id, heap, None, &mut visiting, &mut out);
            out
        }
        Value::Channel(_) => "<Channel>".to_string(),
        Value::Task(_) => "<Task>".to_string(),
        Value::SpanView(sv) => format!("Span[{}]", sv.len),
        Value::SByte(_)
        | Value::Byte(_)
        | Value::Short(_)
        | Value::UShort(_)
        | Value::Int(_)
        | Value::UInt(_)
        | Value::Long(_)
        | Value::ULong(_)
        | Value::NInt(_)
        | Value::NUInt(_)
        | Value::Float(_)
        | Value::Double(_) => unreachable!(),
    }
}

pub fn format_json_heap_val(
    id: ObjId,
    heap: &Heap,
    pretty_indent: Option<usize>,
    visiting: &mut Vec<ObjId>,
    out: &mut String,
) -> Result<(), &'static str> {
    if visiting.contains(&id) {
        return Err("circular reference in JsonValue");
    }
    visiting.push(id);
    let jv = heap.get_json(id);
    let res = match jv {
        JsonVal::Null => {
            out.push_str("null");
            Ok(())
        }
        JsonVal::Bool(b) => {
            out.push_str(if *b { "true" } else { "false" });
            Ok(())
        }
        JsonVal::Number(n) => {
            out.push_str(&format_json_number(*n));
            Ok(())
        }
        JsonVal::String(s) => {
            escape_json_string(s, out);
            Ok(())
        }
        JsonVal::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                Ok(())
            } else {
                out.push('[');
                let next_indent = pretty_indent.map(|n| n + 2);
                for (i, child) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(ind) = next_indent {
                        out.push('\n');
                        for _ in 0..ind {
                            out.push(' ');
                        }
                    }
                    format_json_heap_val(*child, heap, next_indent, visiting, out)?;
                }
                if let Some(ind) = pretty_indent {
                    out.push('\n');
                    for _ in 0..ind {
                        out.push(' ');
                    }
                }
                out.push(']');
                Ok(())
            }
        }
        JsonVal::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                Ok(())
            } else {
                out.push('{');
                let next_indent = pretty_indent.map(|n| n + 2);
                for (i, (k, child)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if let Some(ind) = next_indent {
                        out.push('\n');
                        for _ in 0..ind {
                            out.push(' ');
                        }
                    }
                    escape_json_string(k, out);
                    if pretty_indent.is_some() {
                        out.push_str(": ");
                    } else {
                        out.push(':');
                    }
                    format_json_heap_val(*child, heap, next_indent, visiting, out)?;
                }
                if let Some(ind) = pretty_indent {
                    out.push('\n');
                    for _ in 0..ind {
                        out.push(' ');
                    }
                }
                out.push('}');
                Ok(())
            }
        }
    };
    visiting.pop();
    res
}

fn fnv1a_mix(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x1000_0000_01B3);
    }
    h
}

pub fn value_hash(val: &Value, heap: &Heap) -> u64 {
    value_hash_depth(val, heap, 0)
}

fn value_hash_depth(val: &Value, heap: &Heap, depth: usize) -> u64 {
    const BASE: u64 = 0xCBF2_9CE4_8422_2325;
    if depth >= 32 {
        return BASE;
    }
    match val {
        Value::SByte(v) => fnv1a_mix(BASE, &[0, *v as u8]),
        Value::Byte(v) => fnv1a_mix(BASE, &[1, *v]),
        Value::Short(v) => {
            let h = fnv1a_mix(BASE, &[2]);
            fnv1a_mix(h, &v.to_le_bytes())
        }
        Value::UShort(v) => {
            let h = fnv1a_mix(BASE, &[3]);
            fnv1a_mix(h, &v.to_le_bytes())
        }
        Value::Int(v) => {
            let h = fnv1a_mix(BASE, &[4]);
            fnv1a_mix(h, &v.to_le_bytes())
        }
        Value::UInt(v) => {
            let h = fnv1a_mix(BASE, &[5]);
            fnv1a_mix(h, &v.to_le_bytes())
        }
        Value::Long(v) => {
            let h = fnv1a_mix(BASE, &[6]);
            fnv1a_mix(h, &v.to_le_bytes())
        }
        Value::ULong(v) => {
            let h = fnv1a_mix(BASE, &[7]);
            fnv1a_mix(h, &v.to_le_bytes())
        }
        Value::NInt(v) => {
            let h = fnv1a_mix(BASE, &[8]);
            fnv1a_mix(h, &(*v as i64).to_le_bytes())
        }
        Value::NUInt(v) => {
            let h = fnv1a_mix(BASE, &[9]);
            fnv1a_mix(h, &(*v as u64).to_le_bytes())
        }
        Value::Float(v) => {
            let bits = if *v == 0.0 { 0u32 } else { v.to_bits() };
            let h = fnv1a_mix(BASE, &[10]);
            fnv1a_mix(h, &bits.to_le_bytes())
        }
        Value::Double(v) => {
            let bits = if *v == 0.0 { 0u64 } else { v.to_bits() };
            let h = fnv1a_mix(BASE, &[11]);
            fnv1a_mix(h, &bits.to_le_bytes())
        }
        Value::Bool(b) => fnv1a_mix(BASE, &[12, u8::from(*b)]),
        Value::String(s) => {
            let h = fnv1a_mix(BASE, &[13]);
            fnv1a_mix(h, s.as_bytes())
        }
        Value::Array(id) => fnv1a_mix(fnv1a_mix(BASE, &[14]), &id.0.to_le_bytes()),
        Value::List(id) => fnv1a_mix(fnv1a_mix(BASE, &[15]), &id.0.to_le_bytes()),
        Value::Map(id) => fnv1a_mix(fnv1a_mix(BASE, &[16]), &id.0.to_le_bytes()),
        Value::Set(id) => fnv1a_mix(fnv1a_mix(BASE, &[17]), &id.0.to_le_bytes()),
        Value::Json(id) => fnv1a_mix(fnv1a_mix(BASE, &[18]), &id.0.to_le_bytes()),
        Value::Channel(id) => fnv1a_mix(fnv1a_mix(BASE, &[26]), &id.0.to_le_bytes()),
        Value::Task(id) => fnv1a_mix(fnv1a_mix(BASE, &[27]), &id.0.to_le_bytes()),
        Value::Instance(id) => fnv1a_mix(fnv1a_mix(BASE, &[19]), &id.0.to_le_bytes()),
        Value::Closure(id) => fnv1a_mix(fnv1a_mix(BASE, &[20]), &id.0.to_le_bytes()),
        Value::FfiCallback(id) => fnv1a_mix(fnv1a_mix(BASE, &[30]), &id.0.to_le_bytes()),
        Value::Resource(id) => fnv1a_mix(fnv1a_mix(BASE, &[31]), &id.0.to_le_bytes()),
        Value::Cell(id) => fnv1a_mix(fnv1a_mix(BASE, &[21]), &id.0.to_le_bytes()),
        Value::Weak(opt) => {
            let norm = opt.filter(|id| heap.is_alive(*id)).map(|id| id.0).unwrap_or(u32::MAX);
            fnv1a_mix(fnv1a_mix(BASE, &[22]), &norm.to_le_bytes())
        }
        Value::SpanView(sv) => {
            let mut h = fnv1a_mix(BASE, &[29]);
            let oid = sv.obj.map(|id| id.0).unwrap_or(u32::MAX);
            h = fnv1a_mix(h, &oid.to_le_bytes());
            h = fnv1a_mix(h, &sv.start.to_le_bytes());
            fnv1a_mix(h, &sv.len.to_le_bytes())
        }
        Value::Struct(sv) => {
            let mut h = fnv1a_mix(BASE, &[23]);
            h = fnv1a_mix(h, &sv.class_id.to_le_bytes());
            for f in &sv.fields {
                let fh = value_hash_depth(f, heap, depth + 1);
                h = fnv1a_mix(h, &fh.to_le_bytes());
            }
            h
        }
        Value::Enum(id) => {
            let ev = heap.get_enum(*id);
            let mut h = fnv1a_mix(BASE, &[24]);
            h = fnv1a_mix(h, &ev.enum_id.to_le_bytes());
            h = fnv1a_mix(h, &ev.variant_idx.to_le_bytes());
            for f in &ev.fields {
                let fh = value_hash_depth(f, heap, depth + 1);
                h = fnv1a_mix(h, &fh.to_le_bytes());
            }
            h
        }
        Value::IntEnum { enum_id, bits, .. } => {
            let mut h = fnv1a_mix(BASE, &[28]);
            h = fnv1a_mix(h, &enum_id.to_le_bytes());
            h = fnv1a_mix(h, &bits.to_le_bytes());
            h
        }
        Value::Null => fnv1a_mix(BASE, &[25]),
    }
}

fn format_int_enum(enum_id: u16, val: NumVal, enums: &[EnumMeta]) -> String {
    let Some(meta) = enums.get(enum_id as usize) else {
        return val.to_string();
    };
    let raw_i = val.to_i128();
    if !meta.is_flags {
        if let Some(idx) = meta.variant_values.iter().position(|&v| v == raw_i) {
            if let Some(name) = meta.variant_names.get(idx) {
                return name.clone();
            }
        }
        return val.to_string();
    }
    if raw_i == 0 {
        if let Some(idx) = meta.variant_values.iter().position(|&v| v == 0) {
            if let Some(name) = meta.variant_names.get(idx) {
                return name.clone();
            }
        }
        return "0".to_string();
    }
    let nk = val.num_kind();
    let uval = val.to_bits_u64();
    let mut candidates: Vec<(usize, &str, u64)> = meta
        .variant_values
        .iter()
        .enumerate()
        .filter_map(|(idx, &v)| {
            let mask = NumVal::from_i128(nk, v).to_bits_u64();
            if mask != 0 && (uval & mask) == mask {
                meta.variant_names.get(idx).map(|name| (idx, name.as_str(), mask))
            } else {
                None
            }
        })
        .collect();
    candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    let mut rem = uval;
    let mut chosen: Vec<(usize, &str)> = Vec::new();
    for (idx, name, mask) in candidates {
        if (rem & mask) == mask {
            chosen.push((idx, name));
            rem &= !mask;
        }
    }
    if rem != 0 || chosen.is_empty() {
        return val.to_string();
    }
    chosen.sort_by_key(|(idx, _)| *idx);
    let names: Vec<&str> = chosen.into_iter().map(|(_, n)| n).collect();
    names.join(", ")
}
