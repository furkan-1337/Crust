use crate::heap::HeapObject;
use crate::stdlib::{StdFnSpec, StdModule};
use crate::value::{value_eq, SpanVal, Value};
use crate::vm::{RuntimeError, Vm};

pub const SYM_ARRAY_AS_SPAN: &str = "span::Array.AsSpan";
pub const SYM_SPAN_NEW: &str = "span::Span.New";
pub const SYM_SPAN_EMPTY: &str = "span::Span.Empty";
pub const SYM_SPAN_IS_EMPTY: &str = "span::Span.IsEmpty";
pub const SYM_SPAN_SLICE: &str = "span::Span.Slice";
pub const SYM_SPAN_TO_ARRAY: &str = "span::Span.ToArray";
pub const SYM_SPAN_FILL: &str = "span::Span.Fill";
pub const SYM_SPAN_REVERSE: &str = "span::Span.Reverse";
pub const SYM_SPAN_COPY_TO: &str = "span::Span.CopyTo";
pub const SYM_SPAN_TRY_COPY_TO: &str = "span::Span.TryCopyTo";
pub const SYM_SPAN_SEQUENCE_EQUAL: &str = "span::Span.SequenceEqual";
pub const SYM_SPAN_INDEX_OF: &str = "span::Span.IndexOf";
pub const SYM_SPAN_CONTAINS: &str = "span::Span.Contains";

fn make_span_impl(vm: &mut Vm, stop_depth: usize, allow_neg_one_len: bool) -> Result<(), RuntimeError> {
    let len = vm.pop_i32()?;
    let start = vm.pop_i32()?;
    let arr = vm.pop()?;
    match arr {
        Value::Null => vm.throw_exception("null reference exception on Span", stop_depth),
        Value::Array(id) => {
            let arr_len = vm.heap.array_len(id);
            if start < 0 || (start as usize) > arr_len {
                vm.release_obj(id)?;
                return vm.throw_exception(
                    format!("span start {} out of range (length {})", start, arr_len),
                    stop_depth,
                );
            }
            let start_u = start as usize;
            let actual_len = if allow_neg_one_len && len == -1 {
                arr_len - start_u
            } else if len < 0 || (len as usize) > arr_len - start_u {
                vm.release_obj(id)?;
                return vm.throw_exception(
                    format!(
                        "span length {} out of range for start {} and array length {}",
                        len, start, arr_len
                    ),
                    stop_depth,
                );
            } else {
                len as usize
            };
            vm.stack.push(Value::SpanView(Box::new(SpanVal {
                obj: Some(id),
                start: start_u as u32,
                len: actual_len as u32,
            })));
            Ok(())
        }
        other => {
            vm.release_value(other)?;
            Err(vm.runtime_error("expected array in AsSpan/SpanNew"))
        }
    }
}

fn array_as_span(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    make_span_impl(vm, stop_depth, true)
}

fn span_new(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    make_span_impl(vm, stop_depth, false)
}

fn span_empty(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    vm.stack.push(Value::SpanView(Box::new(SpanVal {
        obj: None,
        start: 0,
        len: 0,
    })));
    Ok(())
}

fn span_is_empty(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let sv = vm.pop_span("Span.IsEmpty")?;
    let empty = sv.len == 0;
    if let Some(oid) = sv.obj {
        vm.release_obj(oid)?;
    }
    vm.stack.push(Value::Bool(empty));
    Ok(())
}

fn span_slice(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let len = vm.pop_i32()?;
    let start = vm.pop_i32()?;
    let sv = vm.pop_span("Span.Slice")?;
    let span_len = sv.len as usize;
    if start < 0 || (start as usize) > span_len {
        if let Some(oid) = sv.obj {
            vm.release_obj(oid)?;
        }
        return vm.throw_exception(
            format!("span slice start {} out of range (length {})", start, span_len),
            stop_depth,
        );
    }
    let start_u = start as usize;
    let actual_len = if len == -1 {
        span_len - start_u
    } else if len < 0 || (len as usize) > span_len - start_u {
        if let Some(oid) = sv.obj {
            vm.release_obj(oid)?;
        }
        return vm.throw_exception(
            format!(
                "span slice length {} out of range for start {} and span length {}",
                len, start, span_len
            ),
            stop_depth,
        );
    } else {
        len as usize
    };
    vm.stack.push(Value::SpanView(Box::new(SpanVal {
        obj: sv.obj,
        start: sv.start + start_u as u32,
        len: actual_len as u32,
    })));
    Ok(())
}

fn span_to_array(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let sv = vm.pop_span("Span.ToArray")?;
    let out_elems = if sv.len == 0 {
        Vec::new()
    } else {
        let oid = sv.obj.expect("non-empty span has array");
        let start = sv.start as usize;
        let len = sv.len as usize;
        let copied: Vec<Value> = vm.heap.get_array(oid)[start..start + len].to_vec();
        for v in &copied {
            vm.retain_value(v);
        }
        copied
    };
    if let Some(oid) = sv.obj {
        vm.release_obj(oid)?;
    }
    let new_id = vm.heap.alloc(HeapObject::Array(out_elems));
    vm.stack.push(Value::Array(new_id));
    Ok(())
}

fn span_fill(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let sv = vm.pop_span("Span.Fill")?;
    if sv.len > 0 {
        let oid = sv.obj.expect("non-empty span has array");
        let start = sv.start as usize;
        let len = sv.len as usize;
        for i in 0..len {
            vm.retain_value(&val);
            let old = vm.heap.array_replace(oid, start + i, val.clone());
            vm.release_value(old)?;
        }
    }
    vm.release_value(val)?;
    if let Some(oid) = sv.obj {
        vm.release_obj(oid)?;
    }
    vm.stack.push(Value::Null);
    Ok(())
}

fn span_reverse(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let sv = vm.pop_span("Span.Reverse")?;
    if sv.len > 1 {
        let oid = sv.obj.expect("non-empty span has array");
        let start = sv.start as usize;
        let len = sv.len as usize;
        vm.heap.get_array_mut(oid)[start..start + len].reverse();
    }
    if let Some(oid) = sv.obj {
        vm.release_obj(oid)?;
    }
    vm.stack.push(Value::Null);
    Ok(())
}

fn span_copy_impl(vm: &mut Vm, stop_depth: usize, throw_on_short: bool) -> Result<(), RuntimeError> {
    let ctx = if throw_on_short { "Span.CopyTo" } else { "Span.TryCopyTo" };
    let dest = vm.pop_span(ctx)?;
    let src = vm.pop_span(ctx)?;
    if dest.len < src.len {
        let src_len = src.len;
        let dest_len = dest.len;
        if let Some(oid) = dest.obj {
            vm.release_obj(oid)?;
        }
        if let Some(oid) = src.obj {
            vm.release_obj(oid)?;
        }
        if throw_on_short {
            return vm.throw_exception(
                format!(
                    "Span.CopyTo destination too short: source length {}, destination length {}",
                    src_len, dest_len
                ),
                stop_depth,
            );
        }
        vm.stack.push(Value::Bool(false));
    } else {
        if src.len > 0 {
            let src_oid = src.obj.expect("non-empty src span");
            let dest_oid = dest.obj.expect("non-empty dest span");
            let s_start = src.start as usize;
            let s_len = src.len as usize;
            let d_start = dest.start as usize;
            let temp: Vec<Value> = vm.heap.get_array(src_oid)[s_start..s_start + s_len].to_vec();
            for (i, v) in temp.into_iter().enumerate() {
                vm.retain_value(&v);
                let old = vm.heap.array_replace(dest_oid, d_start + i, v);
                vm.release_value(old)?;
            }
        }
        if let Some(oid) = dest.obj {
            vm.release_obj(oid)?;
        }
        if let Some(oid) = src.obj {
            vm.release_obj(oid)?;
        }
        vm.stack.push(if throw_on_short {
            Value::Null
        } else {
            Value::Bool(true)
        });
    }
    Ok(())
}

fn span_copy_to(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    span_copy_impl(vm, stop_depth, true)
}

fn span_try_copy_to(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    span_copy_impl(vm, stop_depth, false)
}

fn span_sequence_equal(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let b = vm.pop_span("Span.SequenceEqual")?;
    let a = vm.pop_span("Span.SequenceEqual")?;
    let eq = if a.len != b.len {
        false
    } else if a.len == 0 {
        true
    } else {
        let a_oid = a.obj.expect("non-empty span a");
        let b_oid = b.obj.expect("non-empty span b");
        let a_slice = &vm.heap.get_array(a_oid)[a.start as usize..(a.start + a.len) as usize];
        let b_slice = &vm.heap.get_array(b_oid)[b.start as usize..(b.start + b.len) as usize];
        a_slice
            .iter()
            .zip(b_slice.iter())
            .all(|(x, y)| value_eq(x, y, &vm.heap))
    };
    if let Some(oid) = b.obj {
        vm.release_obj(oid)?;
    }
    if let Some(oid) = a.obj {
        vm.release_obj(oid)?;
    }
    vm.stack.push(Value::Bool(eq));
    Ok(())
}

fn span_find_impl(vm: &mut Vm, is_contains: bool) -> Result<(), RuntimeError> {
    let item = vm.pop()?;
    let sv = vm.pop_span(if is_contains { "Span.Contains" } else { "Span.IndexOf" })?;
    let mut found: i32 = -1;
    if sv.len > 0 {
        let oid = sv.obj.expect("non-empty span");
        let slice = &vm.heap.get_array(oid)[sv.start as usize..(sv.start + sv.len) as usize];
        for (i, el) in slice.iter().enumerate() {
            if value_eq(el, &item, &vm.heap) {
                found = i as i32;
                break;
            }
        }
    }
    vm.release_value(item)?;
    if let Some(oid) = sv.obj {
        vm.release_obj(oid)?;
    }
    if is_contains {
        vm.stack.push(Value::Bool(found >= 0));
    } else {
        vm.stack.push(Value::Int(found));
    }
    Ok(())
}

fn span_index_of(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    span_find_impl(vm, false)
}

fn span_contains(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    span_find_impl(vm, true)
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_ARRAY_AS_SPAN, display_name: "Array.AsSpan", arity: 3, permission: None, handler: array_as_span },
    StdFnSpec { symbol: SYM_SPAN_NEW, display_name: "Span.New", arity: 3, permission: None, handler: span_new },
    StdFnSpec { symbol: SYM_SPAN_EMPTY, display_name: "Span.Empty", arity: 0, permission: None, handler: span_empty },
    StdFnSpec { symbol: SYM_SPAN_IS_EMPTY, display_name: "Span.IsEmpty", arity: 1, permission: None, handler: span_is_empty },
    StdFnSpec { symbol: SYM_SPAN_SLICE, display_name: "Span.Slice", arity: 3, permission: None, handler: span_slice },
    StdFnSpec { symbol: SYM_SPAN_TO_ARRAY, display_name: "Span.ToArray", arity: 1, permission: None, handler: span_to_array },
    StdFnSpec { symbol: SYM_SPAN_FILL, display_name: "Span.Fill", arity: 2, permission: None, handler: span_fill },
    StdFnSpec { symbol: SYM_SPAN_REVERSE, display_name: "Span.Reverse", arity: 1, permission: None, handler: span_reverse },
    StdFnSpec { symbol: SYM_SPAN_COPY_TO, display_name: "Span.CopyTo", arity: 2, permission: None, handler: span_copy_to },
    StdFnSpec { symbol: SYM_SPAN_TRY_COPY_TO, display_name: "Span.TryCopyTo", arity: 2, permission: None, handler: span_try_copy_to },
    StdFnSpec { symbol: SYM_SPAN_SEQUENCE_EQUAL, display_name: "Span.SequenceEqual", arity: 2, permission: None, handler: span_sequence_equal },
    StdFnSpec { symbol: SYM_SPAN_INDEX_OF, display_name: "Span.IndexOf", arity: 2, permission: None, handler: span_index_of },
    StdFnSpec { symbol: SYM_SPAN_CONTAINS, display_name: "Span.Contains", arity: 2, permission: None, handler: span_contains },
];

pub struct SpanModule;
pub static MODULE: SpanModule = SpanModule;

impl StdModule for SpanModule {
    fn name(&self) -> &'static str {
        "span"
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }
}
