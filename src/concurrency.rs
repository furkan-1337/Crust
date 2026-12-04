use std::collections::VecDeque;
use std::time::Instant;

use crate::bytecode::ClassMeta;
use crate::heap::{Heap, HeapObject, ObjId};
use crate::std_ext::ParsedJson;
use crate::value::{
    value_hash, DefaultTag, EnumVal, Instance, JsonVal, MapVal, SetVal, SpanVal, StructVal, Value,
};
use crate::types::NumVal;

const MAX_TRANSFER_DEPTH: usize = 128;

#[derive(Debug, Clone)]
pub struct ChannelVal {
    pub capacity: usize,
    pub closed: bool,
    pub buffer: VecDeque<Value>,
    pub handoff: Option<(Option<usize>, Value)>,
    pub recv_waiters: VecDeque<usize>,
    pub send_waiters: VecDeque<usize>,
}

impl ChannelVal {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            closed: false,
            buffer: VecDeque::new(),
            handoff: None,
            recv_waiters: VecDeque::new(),
            send_waiters: VecDeque::new(),
        }
    }

    pub fn visible_count(&self) -> usize {
        if self.capacity == 0 {
            if self.handoff.is_some() {
                1
            } else {
                0
            }
        } else {
            self.buffer.len()
        }
    }
}

#[derive(Debug, Clone)]
pub enum TaskStatus {
    Pending,
    Completed(Value),
    Failed(Value),
}

#[derive(Debug, Clone)]
pub enum TaskWaitKind {
    Normal,
    Timer(Instant),
    WhenAll { is_void: bool },
    WhenAny,
}

#[derive(Debug, Clone)]
pub struct TaskVal {
    pub status: TaskStatus,
    pub wait_kind: TaskWaitKind,
    pub children: Vec<ObjId>,
    pub join_waiters: Vec<usize>,
}

impl TaskVal {
    pub fn pending() -> Self {
        Self {
            status: TaskStatus::Pending,
            wait_kind: TaskWaitKind::Normal,
            children: Vec::new(),
            join_waiters: Vec::new(),
        }
    }

    pub fn timer(deadline: Instant) -> Self {
        Self {
            status: TaskStatus::Pending,
            wait_kind: TaskWaitKind::Timer(deadline),
            children: Vec::new(),
            join_waiters: Vec::new(),
        }
    }

    pub fn when_all(children: Vec<ObjId>, is_void: bool) -> Self {
        Self {
            status: TaskStatus::Pending,
            wait_kind: TaskWaitKind::WhenAll { is_void },
            children,
            join_waiters: Vec::new(),
        }
    }

    pub fn when_any(children: Vec<ObjId>) -> Self {
        Self {
            status: TaskStatus::Pending,
            wait_kind: TaskWaitKind::WhenAny,
            children,
            join_waiters: Vec::new(),
        }
    }

    pub fn is_completed(&self) -> bool {
        !matches!(self.status, TaskStatus::Pending)
    }

    pub fn is_faulted(&self) -> bool {
        matches!(self.status, TaskStatus::Failed(_))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TransferValue {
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
    String(String),
    Null,
    Array(Vec<TransferValue>),
    SpanView(Option<Vec<TransferValue>>),
    List(Vec<TransferValue>),
    Map(Vec<(TransferValue, TransferValue)>),
    Set(Vec<TransferValue>),
    Json(ParsedJson),
    Struct {
        class_id: u16,
        fields: Vec<TransferValue>,
    },
    Enum {
        enum_id: u16,
        variant_idx: u16,
        fields: Vec<TransferValue>,
    },
    IntEnum {
        enum_id: u16,
        val: NumVal,
    },
    Instance {
        class_id: u16,
        fields: Vec<TransferValue>,
    },
}

pub fn export_value(val: &Value, heap: &Heap) -> Result<TransferValue, String> {
    export_value_depth(val, heap, 0, MAX_TRANSFER_DEPTH)
}

pub fn export_value_depth(
    val: &Value,
    heap: &Heap,
    depth: usize,
    max_depth: usize,
) -> Result<TransferValue, String> {
    if depth > max_depth {
        return Err("value graph too deep or cyclic for parallel Task transfer".to_string());
    }
    match val {
        Value::SByte(v) => Ok(TransferValue::SByte(*v)),
        Value::Byte(v) => Ok(TransferValue::Byte(*v)),
        Value::Short(v) => Ok(TransferValue::Short(*v)),
        Value::UShort(v) => Ok(TransferValue::UShort(*v)),
        Value::Int(v) => Ok(TransferValue::Int(*v)),
        Value::UInt(v) => Ok(TransferValue::UInt(*v)),
        Value::Long(v) => Ok(TransferValue::Long(*v)),
        Value::ULong(v) => Ok(TransferValue::ULong(*v)),
        Value::NInt(v) => Ok(TransferValue::NInt(*v)),
        Value::NUInt(v) => Ok(TransferValue::NUInt(*v)),
        Value::Float(v) => Ok(TransferValue::Float(*v)),
        Value::Double(v) => Ok(TransferValue::Double(*v)),
        Value::Bool(v) => Ok(TransferValue::Bool(*v)),
        Value::String(s) => Ok(TransferValue::String(s.as_ref().clone())),
        Value::Null => Ok(TransferValue::Null),
        Value::Array(id) => {
            let elems = heap.get_array(*id);
            let mut out = Vec::with_capacity(elems.len());
            for el in elems {
                out.push(export_value_depth(el, heap, depth + 1, max_depth)?);
            }
            Ok(TransferValue::Array(out))
        }
        Value::SpanView(sv) => {
            let Some(oid) = sv.obj else {
                return Ok(TransferValue::SpanView(None));
            };
            let elems = heap.get_array(oid);
            let start = sv.start as usize;
            let len = sv.len as usize;
            let end = start.saturating_add(len).min(elems.len());
            let mut out = Vec::with_capacity(end.saturating_sub(start));
            for el in &elems[start..end] {
                out.push(export_value_depth(el, heap, depth + 1, max_depth)?);
            }
            Ok(TransferValue::SpanView(Some(out)))
        }
        Value::List(id) => {
            let elems = heap.get_list(*id);
            let mut out = Vec::with_capacity(elems.len());
            for el in elems {
                out.push(export_value_depth(el, heap, depth + 1, max_depth)?);
            }
            Ok(TransferValue::List(out))
        }
        Value::Map(id) => {
            let m = heap.get_map(*id);
            let mut out = Vec::with_capacity(m.live_count);
            for (k, v) in m.entries.iter().flatten() {
                out.push((
                    export_value_depth(k, heap, depth + 1, max_depth)?,
                    export_value_depth(v, heap, depth + 1, max_depth)?,
                ));
            }
            Ok(TransferValue::Map(out))
        }
        Value::Set(id) => {
            let s = heap.get_set(*id);
            let mut out = Vec::with_capacity(s.live_count);
            for v in s.entries.iter().flatten() {
                out.push(export_value_depth(v, heap, depth + 1, max_depth)?);
            }
            Ok(TransferValue::Set(out))
        }
        Value::Json(id) => Ok(TransferValue::Json(export_json(
            *id,
            heap,
            depth + 1,
            max_depth,
        )?)),
        Value::Struct(sv) => {
            let mut fields = Vec::with_capacity(sv.fields.len());
            for f in &sv.fields {
                fields.push(export_value_depth(f, heap, depth + 1, max_depth)?);
            }
            Ok(TransferValue::Struct {
                class_id: sv.class_id,
                fields,
            })
        }
        Value::Enum(id) => {
            let ev = heap.get_enum(*id);
            let mut fields = Vec::with_capacity(ev.fields.len());
            for f in &ev.fields {
                fields.push(export_value_depth(f, heap, depth + 1, max_depth)?);
            }
            Ok(TransferValue::Enum {
                enum_id: ev.enum_id,
                variant_idx: ev.variant_idx,
                fields,
            })
        }
        Value::IntEnum {
            enum_id,
            kind,
            bits,
        } => Ok(TransferValue::IntEnum {
            enum_id: *enum_id,
            val: NumVal::from_bits_u64(*kind, *bits),
        }),
        Value::Instance(id) => {
            let inst = heap.get_instance(*id);
            let mut fields = Vec::with_capacity(inst.fields.len());
            for f in &inst.fields {
                fields.push(export_value_depth(f, heap, depth + 1, max_depth)?);
            }
            Ok(TransferValue::Instance {
                class_id: inst.class_id,
                fields,
            })
        }
        Value::Channel(_)
        | Value::Task(_)
        | Value::Weak(_)
        | Value::Closure(_)
        | Value::FfiCallback(_)
        | Value::Resource(_)
        | Value::Cell(_) => {
            Err("cannot transfer non-sendable value across parallel Task boundary".to_string())
        }
    }
}

fn export_json(
    id: ObjId,
    heap: &Heap,
    depth: usize,
    max_depth: usize,
) -> Result<ParsedJson, String> {
    if depth > max_depth {
        return Err("value graph too deep or cyclic for parallel Task transfer".to_string());
    }
    match heap.get_json(id) {
        JsonVal::Null => Ok(ParsedJson::Null),
        JsonVal::Bool(b) => Ok(ParsedJson::Bool(*b)),
        JsonVal::Number(n) => Ok(ParsedJson::Number(*n)),
        JsonVal::String(s) => Ok(ParsedJson::String(s.clone())),
        JsonVal::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for child in items {
                out.push(export_json(*child, heap, depth + 1, max_depth)?);
            }
            Ok(ParsedJson::Array(out))
        }
        JsonVal::Object(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (k, child) in entries {
                out.push((k.clone(), export_json(*child, heap, depth + 1, max_depth)?));
            }
            Ok(ParsedJson::Object(out))
        }
    }
}

pub fn import_value(tv: TransferValue, heap: &mut Heap) -> Value {
    match tv {
        TransferValue::SByte(v) => Value::SByte(v),
        TransferValue::Byte(v) => Value::Byte(v),
        TransferValue::Short(v) => Value::Short(v),
        TransferValue::UShort(v) => Value::UShort(v),
        TransferValue::Int(v) => Value::Int(v),
        TransferValue::UInt(v) => Value::UInt(v),
        TransferValue::Long(v) => Value::Long(v),
        TransferValue::ULong(v) => Value::ULong(v),
        TransferValue::NInt(v) => Value::NInt(v),
        TransferValue::NUInt(v) => Value::NUInt(v),
        TransferValue::Float(v) => Value::Float(v),
        TransferValue::Double(v) => Value::Double(v),
        TransferValue::Bool(v) => Value::Bool(v),
        TransferValue::String(s) => Value::String(std::rc::Rc::new(s)),
        TransferValue::Null => Value::Null,
        TransferValue::Array(items) => {
            let elems: Vec<Value> = items.into_iter().map(|el| import_value(el, heap)).collect();
            Value::Array(heap.alloc(HeapObject::Array(elems)))
        }
        TransferValue::SpanView(None) => Value::SpanView(Box::new(SpanVal {
            obj: None,
            start: 0,
            len: 0,
        })),
        TransferValue::SpanView(Some(items)) => {
            let len = items.len() as u32;
            let elems: Vec<Value> = items.into_iter().map(|el| import_value(el, heap)).collect();
            let id = heap.alloc(HeapObject::Array(elems));
            Value::SpanView(Box::new(SpanVal {
                obj: Some(id),
                start: 0,
                len,
            }))
        }
        TransferValue::List(items) => {
            let elems: Vec<Value> = items.into_iter().map(|el| import_value(el, heap)).collect();
            Value::List(heap.alloc(HeapObject::List(elems)))
        }
        TransferValue::Map(entries) => {
            let mut m = MapVal::new();
            m.entries.reserve(entries.len());
            for (tk, tv) in entries {
                let k = import_value(tk, heap);
                let v = import_value(tv, heap);
                let h = value_hash(&k, heap);
                let idx = m.entries.len();
                m.entries.push(Some((k, v)));
                m.live_count += 1;
                m.buckets.entry(h).or_default().push(idx);
            }
            Value::Map(heap.alloc(HeapObject::Map(m)))
        }
        TransferValue::Set(items) => {
            let mut s = SetVal::new();
            s.entries.reserve(items.len());
            for tv in items {
                let v = import_value(tv, heap);
                let h = value_hash(&v, heap);
                let idx = s.entries.len();
                s.entries.push(Some(v));
                s.live_count += 1;
                s.buckets.entry(h).or_default().push(idx);
            }
            Value::Set(heap.alloc(HeapObject::Set(s)))
        }
        TransferValue::Json(pj) => Value::Json(import_json(pj, heap)),
        TransferValue::Struct { class_id, fields } => {
            let imported = fields
                .into_iter()
                .map(|f| import_value(f, heap))
                .collect();
            Value::Struct(Box::new(StructVal {
                class_id,
                fields: imported,
            }))
        }
        TransferValue::Enum {
            enum_id,
            variant_idx,
            fields,
        } => {
            let imported = fields
                .into_iter()
                .map(|f| import_value(f, heap))
                .collect();
            Value::Enum(heap.alloc(HeapObject::Enum(EnumVal {
                enum_id,
                variant_idx,
                fields: imported,
            })))
        }
        TransferValue::IntEnum { enum_id, val } => Value::int_enum(enum_id, val),
        TransferValue::Instance { class_id, fields } => {
            let imported = fields
                .into_iter()
                .map(|f| import_value(f, heap))
                .collect();
            Value::Instance(heap.alloc(HeapObject::Instance(Instance {
                class_id,
                fields: imported,
            })))
        }
    }
}

fn import_json(pj: ParsedJson, heap: &mut Heap) -> ObjId {
    let jv = match pj {
        ParsedJson::Null => JsonVal::Null,
        ParsedJson::Bool(b) => JsonVal::Bool(b),
        ParsedJson::Number(n) => JsonVal::Number(n),
        ParsedJson::String(s) => JsonVal::String(s),
        ParsedJson::Array(items) => {
            let ids = items.into_iter().map(|it| import_json(it, heap)).collect();
            JsonVal::Array(ids)
        }
        ParsedJson::Object(entries) => {
            let pairs = entries
                .into_iter()
                .map(|(k, v)| (k, import_json(v, heap)))
                .collect();
            JsonVal::Object(pairs)
        }
    };
    heap.alloc(HeapObject::Json(jv))
}

#[derive(Debug, Clone)]
pub enum FiberStatus {
    Running,
    Ready,
    Waiting,
    WaitingTimeout(Instant),
    WaitingHandoff(ObjId),
    Sleeping(Instant),
    Done,
}

pub fn new_default_struct(classes: &[ClassMeta], cid: u16) -> Value {
    let defaults = classes[cid as usize].field_defaults.clone();
    let fields = defaults
        .into_iter()
        .map(|t| match t {
            DefaultTag::Struct(nested_cid) => new_default_struct(classes, nested_cid),
            other => other.default_primitive_or_null(),
        })
        .collect();
    Value::Struct(Box::new(StructVal {
        class_id: cid,
        fields,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::value_eq;

    #[test]
    fn transfer_value_roundtrip_primitives_collections_and_json() {
        let mut src_heap = Heap::new();
        let list_id = src_heap.alloc(HeapObject::List(vec![
            Value::Int(42),
            Value::String(std::rc::Rc::new("hello".to_string())),
            Value::Struct(Box::new(StructVal {
                class_id: 3,
                fields: vec![Value::Double(2.5), Value::Bool(true)],
            })),
        ]));
        let enum_id = src_heap.alloc(HeapObject::Enum(EnumVal {
            enum_id: 1,
            variant_idx: 2,
            fields: vec![Value::List(list_id)],
        }));
        let j_num = src_heap.alloc(HeapObject::Json(JsonVal::Number(9.5)));
        let j_obj = src_heap.alloc(HeapObject::Json(JsonVal::Object(vec![(
            "n".to_string(),
            j_num,
        )])));

        let mut map = MapVal::new();
        let k = Value::String(std::rc::Rc::new("k".to_string()));
        let h = value_hash(&k, &src_heap);
        map.entries.push(Some((k, Value::Json(j_obj))));
        map.live_count = 1;
        map.buckets.insert(h, vec![0]);
        let map_id = src_heap.alloc(HeapObject::Map(map));

        let root = Value::Array(src_heap.alloc(HeapObject::Array(vec![
            Value::Enum(enum_id),
            Value::Map(map_id),
        ])));

        let tv = export_value(&root, &src_heap).expect("export");
        let mut dst_heap = Heap::new();
        let imported = import_value(tv, &mut dst_heap);

        let Value::Array(dst_arr_id) = imported else {
            panic!("expected Array");
        };
        let dst_arr = dst_heap.get_array(dst_arr_id);
        assert_eq!(dst_arr.len(), 2);

        let Value::Enum(dst_enum_id) = dst_arr[0] else {
            panic!("expected Enum");
        };
        let dst_ev = dst_heap.get_enum(dst_enum_id);
        assert_eq!(dst_ev.enum_id, 1);
        assert_eq!(dst_ev.variant_idx, 2);

        let Value::Map(dst_map_id) = dst_arr[1] else {
            panic!("expected Map");
        };
        assert_eq!(dst_heap.get_map(dst_map_id).live_count, 1);
        let key = Value::String(std::rc::Rc::new("k".to_string()));
        let kh = value_hash(&key, &dst_heap);
        let bucket = &dst_heap.get_map(dst_map_id).buckets[&kh];
        let entry = dst_heap.get_map(dst_map_id).entries[bucket[0]]
            .as_ref()
            .unwrap();
        assert!(value_eq(&entry.0, &key, &dst_heap));
    }

    #[test]
    fn transfer_value_rejects_non_sendable_handles() {
        let mut heap = Heap::new();
        let ch = heap.alloc(HeapObject::Channel(ChannelVal::new(4)));
        let task = heap.alloc(HeapObject::Task(TaskVal::pending()));
        let cell = heap.alloc(HeapObject::Cell(Value::Int(1)));

        assert!(export_value(&Value::Channel(ch), &heap)
            .unwrap_err()
            .contains("non-sendable"));
        assert!(export_value(&Value::Task(task), &heap)
            .unwrap_err()
            .contains("non-sendable"));
        assert!(export_value(&Value::Cell(cell), &heap)
            .unwrap_err()
            .contains("non-sendable"));
        assert!(export_value(&Value::Weak(None), &heap)
            .unwrap_err()
            .contains("non-sendable"));
    }

    #[test]
    fn transfer_value_rejects_cyclic_graphs() {
        let mut heap = Heap::new();
        let l = heap.alloc(HeapObject::List(Vec::new()));
        heap.get_list_mut(l).push(Value::List(l));
        let err = export_value(&Value::List(l), &heap).unwrap_err();
        assert!(err.contains("cyclic"));
    }
}
