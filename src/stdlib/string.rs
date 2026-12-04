use std::rc::Rc;

use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_STR_TRIM: &str = "string::string.Trim";
pub const SYM_STR_TRIM_START: &str = "string::string.TrimStart";
pub const SYM_STR_TRIM_END: &str = "string::string.TrimEnd";
pub const SYM_STR_TO_UPPER: &str = "string::string.ToUpper";
pub const SYM_STR_TO_LOWER: &str = "string::string.ToLower";
pub const SYM_STR_CONTAINS: &str = "string::string.Contains";
pub const SYM_STR_STARTS_WITH: &str = "string::string.StartsWith";
pub const SYM_STR_ENDS_WITH: &str = "string::string.EndsWith";
pub const SYM_STR_INDEX_OF: &str = "string::string.IndexOf";
pub const SYM_STR_REPLACE: &str = "string::string.Replace";
pub const SYM_STR_SUBSTRING: &str = "string::string.Substring";
pub const SYM_STR_SPLIT: &str = "string::string.Split";
pub const SYM_STR_CHARS: &str = "string::string.Chars";
pub const SYM_STR_CHAR_AT: &str = "string::string.CharAt";
pub const SYM_STR_TO_BYTES: &str = "string::string.ToBytes";
pub const SYM_STR_FROM_BYTES: &str = "string::string.FromBytes";
pub const SYM_STR_JOIN: &str = "string::string.Join";
pub const SYM_STR_IS_EMPTY: &str = "string::string.IsEmpty";

fn str_is_empty(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("string.IsEmpty")?;
    vm.stack.push(Value::Bool(s.is_empty()));
    Ok(())
}

fn str_trim(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("string.Trim")?;
    vm.stack.push(Value::String(Rc::new(s.trim().to_string())));
    Ok(())
}

fn str_trim_start(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("string.TrimStart")?;
    vm.stack.push(Value::String(Rc::new(s.trim_start().to_string())));
    Ok(())
}

fn str_trim_end(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("string.TrimEnd")?;
    vm.stack.push(Value::String(Rc::new(s.trim_end().to_string())));
    Ok(())
}

fn str_to_upper(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("string.ToUpper")?;
    vm.stack.push(Value::String(Rc::new(s.to_uppercase())));
    Ok(())
}

fn str_to_lower(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("string.ToLower")?;
    vm.stack.push(Value::String(Rc::new(s.to_lowercase())));
    Ok(())
}

fn str_contains(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let sub = vm.pop_string("string.Contains")?;
    let s = vm.pop_string("string.Contains")?;
    vm.stack.push(Value::Bool(s.contains(sub.as_str())));
    Ok(())
}

fn str_starts_with(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let sub = vm.pop_string("string.StartsWith")?;
    let s = vm.pop_string("string.StartsWith")?;
    vm.stack.push(Value::Bool(s.starts_with(sub.as_str())));
    Ok(())
}

fn str_ends_with(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let sub = vm.pop_string("string.EndsWith")?;
    let s = vm.pop_string("string.EndsWith")?;
    vm.stack.push(Value::Bool(s.ends_with(sub.as_str())));
    Ok(())
}

fn str_index_of(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let sub = vm.pop_string("string.IndexOf")?;
    let s = vm.pop_string("string.IndexOf")?;
    let res = s
        .find(sub.as_str())
        .map(|byte_idx| s[..byte_idx].chars().count() as i32)
        .unwrap_or(-1);
    vm.stack.push(Value::Int(res));
    Ok(())
}

fn str_replace(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let to = vm.pop_string("string.Replace")?;
    let from = vm.pop_string("string.Replace")?;
    let s = vm.pop_string("string.Replace")?;
    vm.stack
        .push(Value::String(Rc::new(s.replace(from.as_str(), to.as_str()))));
    Ok(())
}

fn str_substring(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let len = vm.pop_i32()?;
    let start = vm.pop_i32()?;
    let s = vm.pop_string("string.Substring")?;
    let chars: Vec<char> = s.chars().collect();
    let total = chars.len();
    if start < 0 || start as usize > total {
        return vm.throw_exception(
            format!(
                "string.Substring start index {} out of bounds (length {})",
                start, total
            ),
            stop_depth,
        );
    }
    let st = start as usize;
    let end = if len == -1 {
        total
    } else if len < 0 || st.checked_add(len as usize).map_or(true, |e| e > total) {
        return vm.throw_exception(
            format!(
                "string.Substring({}, {}) out of bounds (length {})",
                start, len, total
            ),
            stop_depth,
        );
    } else {
        st + len as usize
    };
    let slice: String = chars[st..end].iter().collect();
    vm.stack.push(Value::String(Rc::new(slice)));
    Ok(())
}

fn str_split(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let sep = vm.pop_string("string.Split")?;
    let s = vm.pop_string("string.Split")?;
    let parts: Vec<String> = if sep.is_empty() {
        s.chars().map(|c| c.to_string()).collect()
    } else {
        s.split(sep.as_str()).map(|p| p.to_string()).collect()
    };
    let arr = vm.alloc_string_array(parts);
    vm.stack.push(arr);
    Ok(())
}

fn str_chars(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("string.Chars")?;
    let chars: Vec<String> = s.chars().map(|c| c.to_string()).collect();
    let arr = vm.alloc_string_array(chars);
    vm.stack.push(arr);
    Ok(())
}

fn str_char_at(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let idx = vm.pop_i32()?;
    let s = vm.pop_string("string[i]")?;
    if idx < 0 {
        return vm.throw_exception(format!("string index {} out of bounds", idx), stop_depth);
    }
    match s.chars().nth(idx as usize) {
        Some(ch) => {
            vm.stack.push(Value::String(Rc::new(ch.to_string())));
            Ok(())
        }
        None => vm.throw_exception(
            format!(
                "string index {} out of bounds (length {})",
                idx,
                s.chars().count()
            ),
            stop_depth,
        ),
    }
}

fn str_to_bytes(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("string.ToBytes")?;
    let arr = vm.alloc_bytes_array(s.as_bytes().to_vec());
    vm.stack.push(arr);
    Ok(())
}

fn str_from_bytes(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let bytes = match vm.pop_byte_slice("string.FromBytes")? {
        Ok(b) => b,
        Err(msg) => return vm.throw_exception(msg, stop_depth),
    };
    match String::from_utf8(bytes) {
        Ok(text) => {
            vm.stack.push(Value::String(Rc::new(text)));
            Ok(())
        }
        Err(e) => vm.throw_exception(format!("invalid UTF-8 bytes: {}", e), stop_depth),
    }
}

fn str_join(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let arr_val = vm.pop()?;
    let items = match arr_val {
        Value::Null => {
            let _ = vm.pop();
            return vm.throw_exception("null reference exception in string.Join", stop_depth);
        }
        Value::Array(id) => {
            let len = vm.heap.array_len(id);
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                match vm.heap.array_get(id, i) {
                    Value::String(s) => out.push(s.as_ref().clone()),
                    other => {
                        vm.release_obj(id)?;
                        return Err(vm.runtime_error(format!(
                            "expected string[] in string.Join, found {:?}",
                            other
                        )));
                    }
                }
            }
            vm.release_obj(id)?;
            out
        }
        other => {
            vm.release_value(other)?;
            return Err(vm.runtime_error("expected string[] in string.Join"));
        }
    };
    let sep = vm.pop_string("string.Join")?;
    vm.stack
        .push(Value::String(Rc::new(items.join(sep.as_str()))));
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_STR_TRIM, display_name: "string.Trim", arity: 1, permission: None, handler: str_trim },
    StdFnSpec { symbol: SYM_STR_TRIM_START, display_name: "string.TrimStart", arity: 1, permission: None, handler: str_trim_start },
    StdFnSpec { symbol: SYM_STR_TRIM_END, display_name: "string.TrimEnd", arity: 1, permission: None, handler: str_trim_end },
    StdFnSpec { symbol: SYM_STR_TO_UPPER, display_name: "string.ToUpper", arity: 1, permission: None, handler: str_to_upper },
    StdFnSpec { symbol: SYM_STR_TO_LOWER, display_name: "string.ToLower", arity: 1, permission: None, handler: str_to_lower },
    StdFnSpec { symbol: SYM_STR_CONTAINS, display_name: "string.Contains", arity: 2, permission: None, handler: str_contains },
    StdFnSpec { symbol: SYM_STR_STARTS_WITH, display_name: "string.StartsWith", arity: 2, permission: None, handler: str_starts_with },
    StdFnSpec { symbol: SYM_STR_ENDS_WITH, display_name: "string.EndsWith", arity: 2, permission: None, handler: str_ends_with },
    StdFnSpec { symbol: SYM_STR_INDEX_OF, display_name: "string.IndexOf", arity: 2, permission: None, handler: str_index_of },
    StdFnSpec { symbol: SYM_STR_REPLACE, display_name: "string.Replace", arity: 3, permission: None, handler: str_replace },
    StdFnSpec { symbol: SYM_STR_SUBSTRING, display_name: "string.Substring", arity: 3, permission: None, handler: str_substring },
    StdFnSpec { symbol: SYM_STR_SPLIT, display_name: "string.Split", arity: 2, permission: None, handler: str_split },
    StdFnSpec { symbol: SYM_STR_CHARS, display_name: "string.Chars", arity: 1, permission: None, handler: str_chars },
    StdFnSpec { symbol: SYM_STR_CHAR_AT, display_name: "string.CharAt", arity: 2, permission: None, handler: str_char_at },
    StdFnSpec { symbol: SYM_STR_TO_BYTES, display_name: "string.ToBytes", arity: 1, permission: None, handler: str_to_bytes },
    StdFnSpec { symbol: SYM_STR_FROM_BYTES, display_name: "string.FromBytes", arity: 1, permission: None, handler: str_from_bytes },
    StdFnSpec { symbol: SYM_STR_JOIN, display_name: "string.Join", arity: 2, permission: None, handler: str_join },
    StdFnSpec { symbol: SYM_STR_IS_EMPTY, display_name: "string.IsEmpty", arity: 1, permission: None, handler: str_is_empty },
];

const P_JOIN: &[StdParamSpec] = &[
    StdParamSpec::new("sep", StdTypeRef::String),
    StdParamSpec::new("items", StdTypeRef::StringArray),
];
const P_FROM_BYTES: &[StdParamSpec] = &[StdParamSpec::new("bytes", StdTypeRef::ByteArray)];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "string", method: "Join", params: P_JOIN, ret: StdTypeRef::String, symbol: SYM_STR_JOIN },
    StdMethodSig { namespace: "string", method: "FromBytes", params: P_FROM_BYTES, ret: StdTypeRef::String, symbol: SYM_STR_FROM_BYTES },
];

pub struct StringModule;
pub static MODULE: StringModule = StringModule;

impl StdModule for StringModule {
    fn name(&self) -> &'static str {
        "string"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["string"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
