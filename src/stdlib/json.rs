use std::rc::Rc;

use crate::heap::{HeapObject, ObjId};
use crate::std_ext::{parse_json, ParsedJson};
use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::types::NumKind;
use crate::value::{format_json_heap_val, JsonVal, Value};
use crate::vm::{RuntimeError, Vm};

pub const SYM_JSON_PARSE: &str = "json::Json.Parse";
pub const SYM_JSON_STRINGIFY: &str = "json::Json.Stringify";
pub const SYM_JSON_STRINGIFY_PRETTY: &str = "json::Json.StringifyPretty";
pub const SYM_JSON_NULL: &str = "json::Json.Null";
pub const SYM_JSON_BOOL: &str = "json::Json.Bool";
pub const SYM_JSON_NUMBER: &str = "json::Json.Number";
pub const SYM_JSON_STRING: &str = "json::Json.String";
pub const SYM_JSON_ARRAY: &str = "json::Json.Array";
pub const SYM_JSON_OBJECT: &str = "json::Json.Object";
pub const SYM_JSON_KIND: &str = "json::JsonValue.Kind";
pub const SYM_JSON_AS_BOOL: &str = "json::JsonValue.AsBool";
pub const SYM_JSON_AS_INT: &str = "json::JsonValue.AsInt";
pub const SYM_JSON_AS_LONG: &str = "json::JsonValue.AsLong";
pub const SYM_JSON_AS_DOUBLE: &str = "json::JsonValue.AsDouble";
pub const SYM_JSON_AS_STRING: &str = "json::JsonValue.AsString";
pub const SYM_JSON_COUNT: &str = "json::JsonValue.Count";
pub const SYM_JSON_HAS: &str = "json::JsonValue.Has";
pub const SYM_JSON_KEYS: &str = "json::JsonValue.Keys";
pub const SYM_JSON_PUSH: &str = "json::JsonValue.Push";
pub const SYM_JSON_GET_KEY: &str = "json::JsonValue.GetKey";
pub const SYM_JSON_SET_KEY: &str = "json::JsonValue.SetKey";
pub const SYM_JSON_REMOVE_KEY: &str = "json::JsonValue.Remove";
pub const SYM_JSON_GET_IDX: &str = "json::JsonValue.GetIdx";
pub const SYM_JSON_SET_IDX: &str = "json::JsonValue.SetIdx";

fn pop_json(vm: &mut Vm, ctx: &str) -> Result<ObjId, RuntimeError> {
    let val = vm.pop()?;
    match val {
        Value::Json(id) => Ok(id),
        other => {
            let _ = vm.release_value(other);
            Err(vm.runtime_error(format!("expected JsonValue in {}", ctx)))
        }
    }
}

fn alloc_json_from_parsed(vm: &mut Vm, pj: ParsedJson) -> ObjId {
    match pj {
        ParsedJson::Null => vm.heap.alloc(HeapObject::Json(JsonVal::Null)),
        ParsedJson::Bool(b) => vm.heap.alloc(HeapObject::Json(JsonVal::Bool(b))),
        ParsedJson::Number(n) => vm.heap.alloc(HeapObject::Json(JsonVal::Number(n))),
        ParsedJson::String(s) => vm.heap.alloc(HeapObject::Json(JsonVal::String(s))),
        ParsedJson::Array(items) => {
            let ids: Vec<ObjId> = items
                .into_iter()
                .map(|it| alloc_json_from_parsed(vm, it))
                .collect();
            vm.heap.alloc(HeapObject::Json(JsonVal::Array(ids)))
        }
        ParsedJson::Object(entries) => {
            let pairs: Vec<(String, ObjId)> = entries
                .into_iter()
                .map(|(k, v)| (k, alloc_json_from_parsed(vm, v)))
                .collect();
            vm.heap.alloc(HeapObject::Json(JsonVal::Object(pairs)))
        }
    }
}

fn json_parse(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let text = vm.pop_string("Json.Parse")?;
    match parse_json(&text) {
        Ok(parsed) => {
            let id = alloc_json_from_parsed(vm, parsed);
            vm.stack.push(Value::Json(id));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_stringify_impl(vm: &mut Vm, stop_depth: usize, pretty: bool) -> Result<(), RuntimeError> {
    let id = pop_json(vm, if pretty { "Json.StringifyPretty" } else { "Json.Stringify" })?;
    let mut out = String::new();
    let mut visiting = Vec::new();
    let indent = if pretty { Some(0) } else { None };
    let res = format_json_heap_val(id, &vm.heap, indent, &mut visiting, &mut out);
    vm.release_obj(id)?;
    match res {
        Ok(()) => {
            vm.stack.push(Value::String(Rc::new(out)));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_stringify(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    json_stringify_impl(vm, stop_depth, false)
}

fn json_stringify_pretty(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    json_stringify_impl(vm, stop_depth, true)
}

fn json_null(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = vm.heap.alloc(HeapObject::Json(JsonVal::Null));
    vm.stack.push(Value::Json(id));
    Ok(())
}

fn json_bool(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let b = vm.pop_bool()?;
    let id = vm.heap.alloc(HeapObject::Json(JsonVal::Bool(b)));
    vm.stack.push(Value::Json(id));
    Ok(())
}

fn json_number(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let n = vm.pop_f64()?;
    if !n.is_finite() {
        return vm.throw_exception("JSON does not support non-finite numbers", stop_depth);
    }
    let id = vm.heap.alloc(HeapObject::Json(JsonVal::Number(n)));
    vm.stack.push(Value::Json(id));
    Ok(())
}

fn json_string(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("Json.String")?;
    let id = vm.heap.alloc(HeapObject::Json(JsonVal::String(s.as_ref().clone())));
    vm.stack.push(Value::Json(id));
    Ok(())
}

fn json_array(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = vm.heap.alloc(HeapObject::Json(JsonVal::Array(Vec::new())));
    vm.stack.push(Value::Json(id));
    Ok(())
}

fn json_object(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = vm.heap.alloc(HeapObject::Json(JsonVal::Object(Vec::new())));
    vm.stack.push(Value::Json(id));
    Ok(())
}

fn json_kind(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_json(vm, "JsonValue.Kind")?;
    let kind = match vm.heap.get_json(id) {
        JsonVal::Null => "null",
        JsonVal::Bool(_) => "bool",
        JsonVal::Number(_) => "number",
        JsonVal::String(_) => "string",
        JsonVal::Array(_) => "array",
        JsonVal::Object(_) => "object",
    };
    vm.release_obj(id)?;
    vm.stack.push(Value::String(Rc::new(kind.to_string())));
    Ok(())
}

fn json_as_bool(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_json(vm, "JsonValue.AsBool")?;
    let val = match vm.heap.get_json(id) {
        JsonVal::Bool(b) => Ok(*b),
        _ => Err("JSON value is not a bool"),
    };
    vm.release_obj(id)?;
    match val {
        Ok(b) => {
            vm.stack.push(Value::Bool(b));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_as_int(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_json(vm, "JsonValue.AsInt")?;
    let val = match vm.heap.get_json(id) {
        JsonVal::Number(n)
            if n.is_finite() && *n >= i32::MIN as f64 && *n <= i32::MAX as f64 =>
        {
            Ok(*n as i32)
        }
        JsonVal::Number(_) => Err("JSON number out of int range"),
        _ => Err("JSON value is not a number"),
    };
    vm.release_obj(id)?;
    match val {
        Ok(v) => {
            vm.stack.push(Value::Int(v));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_as_long(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_json(vm, "JsonValue.AsLong")?;
    let val = match vm.heap.get_json(id) {
        JsonVal::Number(n)
            if n.is_finite() && *n >= i64::MIN as f64 && *n < 9_223_372_036_854_775_808.0 =>
        {
            Ok(*n as i64)
        }
        JsonVal::Number(_) => Err("JSON number out of long range"),
        _ => Err("JSON value is not a number"),
    };
    vm.release_obj(id)?;
    match val {
        Ok(v) => {
            vm.stack.push(Value::Long(v));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_as_double(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_json(vm, "JsonValue.AsDouble")?;
    let val = match vm.heap.get_json(id) {
        JsonVal::Number(n) => Ok(*n),
        _ => Err("JSON value is not a number"),
    };
    vm.release_obj(id)?;
    match val {
        Ok(v) => {
            vm.stack.push(Value::Double(v));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_as_string(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_json(vm, "JsonValue.AsString")?;
    let val = match vm.heap.get_json(id) {
        JsonVal::String(s) => Ok(s.clone()),
        _ => Err("JSON value is not a string"),
    };
    vm.release_obj(id)?;
    match val {
        Ok(s) => {
            vm.stack.push(Value::String(Rc::new(s)));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_count(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_json(vm, "JsonValue.Count")?;
    let res = match vm.heap.get_json(id) {
        JsonVal::Array(items) => Ok(items.len() as i32),
        JsonVal::Object(entries) => Ok(entries.len() as i32),
        _ => Err("JSON Count is only valid on array or object"),
    };
    vm.release_obj(id)?;
    match res {
        Ok(n) => {
            vm.stack.push(Value::Int(n));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_has(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let key = vm.pop_string("JsonValue.Has")?;
    let id = pop_json(vm, "JsonValue.Has")?;
    let has = match vm.heap.get_json(id) {
        JsonVal::Object(entries) => entries.iter().any(|(k, _)| k == key.as_str()),
        _ => false,
    };
    vm.release_obj(id)?;
    vm.stack.push(Value::Bool(has));
    Ok(())
}

fn json_keys(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_json(vm, "JsonValue.Keys")?;
    let res = match vm.heap.get_json(id) {
        JsonVal::Object(entries) => Ok(entries.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>()),
        _ => Err("JSON Keys is only valid on object"),
    };
    vm.release_obj(id)?;
    match res {
        Ok(keys) => {
            let arr = vm.alloc_string_array(keys);
            vm.stack.push(arr);
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn json_push(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let item_id = pop_json(vm, "JsonValue.Push arg")?;
    let id = pop_json(vm, "JsonValue.Push")?;
    match vm.heap.get_json_mut(id) {
        JsonVal::Array(items) => {
            items.push(item_id);
            vm.release_obj(id)?;
            vm.stack.push(Value::Null);
            Ok(())
        }
        _ => {
            vm.release_obj(item_id)?;
            vm.release_obj(id)?;
            vm.throw_exception("JsonValue.Push requires array", stop_depth)
        }
    }
}

fn json_get_key(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let key = vm.pop_string("JsonValue[key]")?;
    let id = pop_json(vm, "JsonValue[key]")?;
    let found = match vm.heap.get_json(id) {
        JsonVal::Object(entries) => entries
            .iter()
            .find(|(k, _)| k == key.as_str())
            .map(|(_, cid)| Ok(*cid))
            .unwrap_or_else(|| Err(format!("JSON key '{}' not found", key))),
        _ => Err("JSON string indexing requires object".to_string()),
    };
    match found {
        Ok(cid) => {
            vm.heap.retain_strong(cid);
            vm.release_obj(id)?;
            vm.stack.push(Value::Json(cid));
            Ok(())
        }
        Err(msg) => {
            vm.release_obj(id)?;
            vm.throw_exception(msg, stop_depth)
        }
    }
}

fn json_set_key(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let val_id = pop_json(vm, "JsonValue.Set value")?;
    let key = vm.pop_string("JsonValue.Set key")?;
    let id = pop_json(vm, "JsonValue.Set")?;
    let old_opt = match vm.heap.get_json_mut(id) {
        JsonVal::Object(entries) => {
            if let Some(existing) = entries.iter_mut().find(|(k, _)| k == key.as_str()) {
                Some(std::mem::replace(&mut existing.1, val_id))
            } else {
                entries.push((key.as_ref().clone(), val_id));
                None
            }
        }
        _ => {
            vm.release_obj(val_id)?;
            vm.release_obj(id)?;
            return vm.throw_exception("JSON key assignment requires object", stop_depth);
        }
    };
    if let Some(old_id) = old_opt {
        vm.release_obj(old_id)?;
    }
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn json_remove_key(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let key = vm.pop_string("JsonValue.Remove")?;
    let id = pop_json(vm, "JsonValue.Remove")?;
    let removed = match vm.heap.get_json_mut(id) {
        JsonVal::Object(entries) => {
            if let Some(pos) = entries.iter().position(|(k, _)| k == key.as_str()) {
                let (_, old_id) = entries.remove(pos);
                Ok(Some(old_id))
            } else {
                Ok(None)
            }
        }
        _ => Err("JsonValue.Remove requires object"),
    };
    match removed {
        Ok(Some(old_id)) => {
            vm.release_obj(old_id)?;
            vm.release_obj(id)?;
            vm.stack.push(Value::Bool(true));
            Ok(())
        }
        Ok(None) => {
            vm.release_obj(id)?;
            vm.stack.push(Value::Bool(false));
            Ok(())
        }
        Err(msg) => {
            vm.release_obj(id)?;
            vm.throw_exception(msg, stop_depth)
        }
    }
}

fn json_get_idx(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let idx = vm.pop_i32()?;
    let id = pop_json(vm, "JsonValue[i]")?;
    let found = match vm.heap.get_json(id) {
        JsonVal::Array(items) => {
            if idx < 0 || idx as usize >= items.len() {
                Err(format!(
                    "JSON array index {} out of bounds (count {})",
                    idx,
                    items.len()
                ))
            } else {
                Ok(items[idx as usize])
            }
        }
        _ => Err("JSON integer indexing requires array".to_string()),
    };
    match found {
        Ok(cid) => {
            vm.heap.retain_strong(cid);
            vm.release_obj(id)?;
            vm.stack.push(Value::Json(cid));
            Ok(())
        }
        Err(msg) => {
            vm.release_obj(id)?;
            vm.throw_exception(msg, stop_depth)
        }
    }
}

fn json_set_idx(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let val_id = pop_json(vm, "JsonValue[i]= value")?;
    let idx = vm.pop_i32()?;
    let id = pop_json(vm, "JsonValue[i]=")?;
    let old_res = match vm.heap.get_json_mut(id) {
        JsonVal::Array(items) => {
            if idx < 0 || idx as usize >= items.len() {
                Err(format!(
                    "JSON array index {} out of bounds (count {})",
                    idx,
                    items.len()
                ))
            } else {
                Ok(std::mem::replace(&mut items[idx as usize], val_id))
            }
        }
        _ => Err("JSON array element assignment requires array".to_string()),
    };
    match old_res {
        Ok(old_id) => {
            vm.release_obj(old_id)?;
            vm.release_obj(id)?;
            vm.stack.push(Value::Null);
            Ok(())
        }
        Err(msg) => {
            vm.release_obj(val_id)?;
            vm.release_obj(id)?;
            vm.throw_exception(msg, stop_depth)
        }
    }
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_JSON_PARSE, display_name: "Json.Parse", arity: 1, permission: None, handler: json_parse },
    StdFnSpec { symbol: SYM_JSON_STRINGIFY, display_name: "Json.Stringify", arity: 1, permission: None, handler: json_stringify },
    StdFnSpec { symbol: SYM_JSON_STRINGIFY_PRETTY, display_name: "Json.StringifyPretty", arity: 1, permission: None, handler: json_stringify_pretty },
    StdFnSpec { symbol: SYM_JSON_NULL, display_name: "Json.Null", arity: 0, permission: None, handler: json_null },
    StdFnSpec { symbol: SYM_JSON_BOOL, display_name: "Json.Bool", arity: 1, permission: None, handler: json_bool },
    StdFnSpec { symbol: SYM_JSON_NUMBER, display_name: "Json.Number", arity: 1, permission: None, handler: json_number },
    StdFnSpec { symbol: SYM_JSON_STRING, display_name: "Json.String", arity: 1, permission: None, handler: json_string },
    StdFnSpec { symbol: SYM_JSON_ARRAY, display_name: "Json.Array", arity: 0, permission: None, handler: json_array },
    StdFnSpec { symbol: SYM_JSON_OBJECT, display_name: "Json.Object", arity: 0, permission: None, handler: json_object },
    StdFnSpec { symbol: SYM_JSON_KIND, display_name: "JsonValue.Kind", arity: 1, permission: None, handler: json_kind },
    StdFnSpec { symbol: SYM_JSON_AS_BOOL, display_name: "JsonValue.AsBool", arity: 1, permission: None, handler: json_as_bool },
    StdFnSpec { symbol: SYM_JSON_AS_INT, display_name: "JsonValue.AsInt", arity: 1, permission: None, handler: json_as_int },
    StdFnSpec { symbol: SYM_JSON_AS_LONG, display_name: "JsonValue.AsLong", arity: 1, permission: None, handler: json_as_long },
    StdFnSpec { symbol: SYM_JSON_AS_DOUBLE, display_name: "JsonValue.AsDouble", arity: 1, permission: None, handler: json_as_double },
    StdFnSpec { symbol: SYM_JSON_AS_STRING, display_name: "JsonValue.AsString", arity: 1, permission: None, handler: json_as_string },
    StdFnSpec { symbol: SYM_JSON_COUNT, display_name: "JsonValue.Count", arity: 1, permission: None, handler: json_count },
    StdFnSpec { symbol: SYM_JSON_HAS, display_name: "JsonValue.Has", arity: 2, permission: None, handler: json_has },
    StdFnSpec { symbol: SYM_JSON_KEYS, display_name: "JsonValue.Keys", arity: 1, permission: None, handler: json_keys },
    StdFnSpec { symbol: SYM_JSON_PUSH, display_name: "JsonValue.Push", arity: 2, permission: None, handler: json_push },
    StdFnSpec { symbol: SYM_JSON_GET_KEY, display_name: "JsonValue.GetKey", arity: 2, permission: None, handler: json_get_key },
    StdFnSpec { symbol: SYM_JSON_SET_KEY, display_name: "JsonValue.SetKey", arity: 3, permission: None, handler: json_set_key },
    StdFnSpec { symbol: SYM_JSON_REMOVE_KEY, display_name: "JsonValue.Remove", arity: 2, permission: None, handler: json_remove_key },
    StdFnSpec { symbol: SYM_JSON_GET_IDX, display_name: "JsonValue.GetIdx", arity: 2, permission: None, handler: json_get_idx },
    StdFnSpec { symbol: SYM_JSON_SET_IDX, display_name: "JsonValue.SetIdx", arity: 3, permission: None, handler: json_set_idx },
];

const P_TEXT: &[StdParamSpec] = &[StdParamSpec::new("text", StdTypeRef::String)];
const P_VAL_JSON: &[StdParamSpec] = &[StdParamSpec::new("val", StdTypeRef::Json)];
const P_VAL_BOOL: &[StdParamSpec] = &[StdParamSpec::new("value", StdTypeRef::Bool)];
const P_VAL_DOUBLE: &[StdParamSpec] = &[StdParamSpec::new("value", StdTypeRef::Num(NumKind::Double))];
const P_VAL_STR: &[StdParamSpec] = &[StdParamSpec::new("value", StdTypeRef::String)];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "Json", method: "Parse", params: P_TEXT, ret: StdTypeRef::Json, symbol: SYM_JSON_PARSE },
    StdMethodSig { namespace: "Json", method: "Stringify", params: P_VAL_JSON, ret: StdTypeRef::String, symbol: SYM_JSON_STRINGIFY },
    StdMethodSig { namespace: "Json", method: "StringifyPretty", params: P_VAL_JSON, ret: StdTypeRef::String, symbol: SYM_JSON_STRINGIFY_PRETTY },
    StdMethodSig { namespace: "Json", method: "Null", params: &[], ret: StdTypeRef::Json, symbol: SYM_JSON_NULL },
    StdMethodSig { namespace: "Json", method: "Bool", params: P_VAL_BOOL, ret: StdTypeRef::Json, symbol: SYM_JSON_BOOL },
    StdMethodSig { namespace: "Json", method: "Number", params: P_VAL_DOUBLE, ret: StdTypeRef::Json, symbol: SYM_JSON_NUMBER },
    StdMethodSig { namespace: "Json", method: "String", params: P_VAL_STR, ret: StdTypeRef::Json, symbol: SYM_JSON_STRING },
    StdMethodSig { namespace: "Json", method: "Array", params: &[], ret: StdTypeRef::Json, symbol: SYM_JSON_ARRAY },
    StdMethodSig { namespace: "Json", method: "Object", params: &[], ret: StdTypeRef::Json, symbol: SYM_JSON_OBJECT },
];

pub struct JsonModule;
pub static MODULE: JsonModule = JsonModule;

impl StdModule for JsonModule {
    fn name(&self) -> &'static str {
        "json"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Json"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
