use crate::heap::{HeapObject, ObjId};
use crate::stdlib::{StdFnSpec, StdModule};
use crate::value::{format_value, value_eq, value_hash, MapVal, SetVal, Value};
use crate::vm::numerics::compare_sortable_values;
use crate::vm::{RuntimeError, Vm};

pub const SYM_LIST_NEW: &str = "collections::List.New";
pub const SYM_LIST_COUNT: &str = "collections::List.Count";
pub const SYM_LIST_ADD: &str = "collections::List.Add";
pub const SYM_LIST_INSERT: &str = "collections::List.Insert";
pub const SYM_LIST_REMOVE_AT: &str = "collections::List.RemoveAt";
pub const SYM_LIST_POP: &str = "collections::List.Pop";
pub const SYM_LIST_CLEAR: &str = "collections::List.Clear";
pub const SYM_LIST_CONTAINS: &str = "collections::List.Contains";
pub const SYM_LIST_INDEX_OF: &str = "collections::List.IndexOf";
pub const SYM_LIST_REVERSE: &str = "collections::List.Reverse";
pub const SYM_LIST_SLICE: &str = "collections::List.Slice";
pub const SYM_LIST_TO_ARRAY: &str = "collections::List.ToArray";
pub const SYM_LIST_CLONE: &str = "collections::List.Clone";
pub const SYM_LIST_SORT: &str = "collections::List.Sort";
pub const SYM_LIST_ADD_RANGE: &str = "collections::List.AddRange";
pub const SYM_LIST_GET: &str = "collections::List.Get";
pub const SYM_LIST_SET: &str = "collections::List.Set";

pub const SYM_MAP_NEW: &str = "collections::Dictionary.New";
pub const SYM_MAP_COUNT: &str = "collections::Dictionary.Count";
pub const SYM_MAP_GET: &str = "collections::Dictionary.Get";
pub const SYM_MAP_TRY_GET: &str = "collections::Dictionary.TryGet";
pub const SYM_MAP_TRY_GET_VALUE: &str = "collections::Dictionary.TryGetValue";
pub const SYM_MAP_GET_OR_DEFAULT: &str = "collections::Dictionary.GetOrDefault";
pub const SYM_MAP_SET: &str = "collections::Dictionary.Set";
pub const SYM_MAP_CONTAINS_KEY: &str = "collections::Dictionary.ContainsKey";
pub const SYM_MAP_REMOVE: &str = "collections::Dictionary.Remove";
pub const SYM_MAP_CLEAR: &str = "collections::Dictionary.Clear";
pub const SYM_MAP_KEYS: &str = "collections::Dictionary.Keys";
pub const SYM_MAP_VALUES: &str = "collections::Dictionary.Values";

pub const SYM_SET_NEW: &str = "collections::HashSet.New";
pub const SYM_SET_COUNT: &str = "collections::HashSet.Count";
pub const SYM_SET_ADD: &str = "collections::HashSet.Add";
pub const SYM_SET_REMOVE: &str = "collections::HashSet.Remove";
pub const SYM_SET_CONTAINS: &str = "collections::HashSet.Contains";
pub const SYM_SET_CLEAR: &str = "collections::HashSet.Clear";
pub const SYM_SET_TO_ARRAY: &str = "collections::HashSet.ToArray";
pub const SYM_SET_UNION: &str = "collections::HashSet.Union";
pub const SYM_SET_INTERSECT: &str = "collections::HashSet.Intersect";
pub const SYM_SET_EXCEPT: &str = "collections::HashSet.Except";

fn pop_list(vm: &mut Vm, ctx: &str) -> Result<ObjId, RuntimeError> {
    let val = vm.pop()?;
    match val {
        Value::List(id) => Ok(id),
        other => {
            let _ = vm.release_value(other);
            Err(vm.runtime_error(format!("expected List in {}", ctx)))
        }
    }
}

fn pop_map(vm: &mut Vm, ctx: &str) -> Result<ObjId, RuntimeError> {
    let val = vm.pop()?;
    match val {
        Value::Map(id) => Ok(id),
        other => {
            let _ = vm.release_value(other);
            Err(vm.runtime_error(format!("expected Dictionary in {}", ctx)))
        }
    }
}

fn pop_set(vm: &mut Vm, ctx: &str) -> Result<ObjId, RuntimeError> {
    let val = vm.pop()?;
    match val {
        Value::Set(id) => Ok(id),
        other => {
            let _ = vm.release_value(other);
            Err(vm.runtime_error(format!("expected HashSet in {}", ctx)))
        }
    }
}

fn map_find_entry(vm: &Vm, map_id: ObjId, key: &Value) -> Option<usize> {
    let h = value_hash(key, &vm.heap);
    let m = vm.heap.get_map(map_id);
    let bucket = m.buckets.get(&h)?;
    for &idx in bucket {
        if let Some((ek, _)) = &m.entries[idx] {
            if value_eq(ek, key, &vm.heap) {
                return Some(idx);
            }
        }
    }
    None
}

fn set_find_entry(vm: &Vm, set_id: ObjId, elem: &Value) -> Option<usize> {
    let h = value_hash(elem, &vm.heap);
    let s = vm.heap.get_set(set_id);
    let bucket = s.buckets.get(&h)?;
    for &idx in bucket {
        if let Some(ev) = &s.entries[idx] {
            if value_eq(ev, elem, &vm.heap) {
                return Some(idx);
            }
        }
    }
    None
}

fn map_compact_if_needed(vm: &mut Vm, map_id: ObjId) {
    let need = {
        let m = vm.heap.get_map(map_id);
        m.entries.len() > 16 && m.live_count * 2 < m.entries.len()
    };
    if !need {
        return;
    }
    let raw_entries = {
        let m = vm.heap.get_map_mut(map_id);
        m.buckets.clear();
        let taken = std::mem::take(&mut m.entries);
        taken.into_iter().flatten().collect::<Vec<_>>()
    };
    let hashes: Vec<u64> = raw_entries
        .iter()
        .map(|(k, _)| value_hash(k, &vm.heap))
        .collect();
    let m = vm.heap.get_map_mut(map_id);
    m.live_count = raw_entries.len();
    for (i, (entry, h)) in raw_entries.into_iter().zip(hashes.into_iter()).enumerate() {
        m.entries.push(Some(entry));
        m.buckets.entry(h).or_default().push(i);
    }
}

fn set_compact_if_needed(vm: &mut Vm, set_id: ObjId) {
    let need = {
        let s = vm.heap.get_set(set_id);
        s.entries.len() > 16 && s.live_count * 2 < s.entries.len()
    };
    if !need {
        return;
    }
    let raw_entries = {
        let s = vm.heap.get_set_mut(set_id);
        s.buckets.clear();
        let taken = std::mem::take(&mut s.entries);
        taken.into_iter().flatten().collect::<Vec<_>>()
    };
    let hashes: Vec<u64> = raw_entries
        .iter()
        .map(|v| value_hash(v, &vm.heap))
        .collect();
    let s = vm.heap.get_set_mut(set_id);
    s.live_count = raw_entries.len();
    for (i, (entry, h)) in raw_entries.into_iter().zip(hashes.into_iter()).enumerate() {
        s.entries.push(Some(entry));
        s.buckets.entry(h).or_default().push(i);
    }
}

fn list_new(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = vm.heap.alloc(HeapObject::List(Vec::new()));
    vm.stack.push(Value::List(id));
    Ok(())
}

fn list_count(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_list(vm, "List.Count")?;
    let len = vm.heap.get_list(id).len() as i32;
    vm.release_obj(id)?;
    vm.stack.push(Value::Int(len));
    Ok(())
}

fn list_add(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let item = vm.pop()?;
    let id = pop_list(vm, "List.Add")?;
    vm.heap.get_list_mut(id).push(item);
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn list_insert(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let item = vm.pop()?;
    let idx = vm.pop_i32()?;
    let id = pop_list(vm, "List.Insert")?;
    let len = vm.heap.get_list(id).len();
    if idx < 0 || idx as usize > len {
        vm.release_value(item)?;
        vm.release_obj(id)?;
        return vm.throw_exception(
            format!("List.Insert index {} out of bounds (count {})", idx, len),
            stop_depth,
        );
    }
    vm.heap.get_list_mut(id).insert(idx as usize, item);
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn list_remove_at(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let idx = vm.pop_i32()?;
    let id = pop_list(vm, "List.RemoveAt")?;
    let len = vm.heap.get_list(id).len();
    if idx < 0 || idx as usize >= len {
        vm.release_obj(id)?;
        return vm.throw_exception(
            format!("List.RemoveAt index {} out of bounds (count {})", idx, len),
            stop_depth,
        );
    }
    let removed = vm.heap.get_list_mut(id).remove(idx as usize);
    vm.release_obj(id)?;
    vm.stack.push(removed);
    Ok(())
}

fn list_pop(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_list(vm, "List.Pop")?;
    let popped = vm.heap.get_list_mut(id).pop();
    vm.release_obj(id)?;
    match popped {
        Some(v) => {
            vm.stack.push(v);
            Ok(())
        }
        None => vm.throw_exception("List.Pop on empty list", stop_depth),
    }
}

fn list_clear(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_list(vm, "List.Clear")?;
    let drained = std::mem::take(vm.heap.get_list_mut(id));
    for v in drained {
        vm.release_value(v)?;
    }
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn list_find_impl(vm: &mut Vm, is_contains: bool) -> Result<(), RuntimeError> {
    let needle = vm.pop()?;
    let id = pop_list(vm, if is_contains { "List.Contains" } else { "List.IndexOf" })?;
    let found_idx = {
        let elems = vm.heap.get_list(id);
        elems.iter().position(|e| value_eq(e, &needle, &vm.heap))
    };
    vm.release_value(needle)?;
    vm.release_obj(id)?;
    if is_contains {
        vm.stack.push(Value::Bool(found_idx.is_some()));
    } else {
        vm.stack
            .push(Value::Int(found_idx.map(|i| i as i32).unwrap_or(-1)));
    }
    Ok(())
}

fn list_contains(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    list_find_impl(vm, true)
}

fn list_index_of(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    list_find_impl(vm, false)
}

fn list_reverse(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_list(vm, "List.Reverse")?;
    vm.heap.get_list_mut(id).reverse();
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn list_slice(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let slice_len = vm.pop_i32()?;
    let start = vm.pop_i32()?;
    let id = pop_list(vm, "List.Slice")?;
    let total = vm.heap.get_list(id).len();
    if start < 0
        || slice_len < 0
        || (start as usize)
            .checked_add(slice_len as usize)
            .map_or(true, |end| end > total)
    {
        vm.release_obj(id)?;
        return vm.throw_exception(
            format!(
                "List.Slice({}, {}) out of bounds for count {}",
                start, slice_len, total
            ),
            stop_depth,
        );
    }
    let s = start as usize;
    let e = s + slice_len as usize;
    let cloned: Vec<Value> = vm.heap.get_list(id)[s..e].to_vec();
    for item in &cloned {
        vm.retain_value(item);
    }
    vm.release_obj(id)?;
    let out_id = vm.heap.alloc(HeapObject::List(cloned));
    vm.stack.push(Value::List(out_id));
    Ok(())
}

fn list_to_array(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_list(vm, "List.ToArray")?;
    let cloned = vm.heap.get_list(id).to_vec();
    for item in &cloned {
        vm.retain_value(item);
    }
    vm.release_obj(id)?;
    let out_id = vm.heap.alloc(HeapObject::Array(cloned));
    vm.stack.push(Value::Array(out_id));
    Ok(())
}

fn list_clone(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_list(vm, "List.Clone")?;
    let cloned = vm.heap.get_list(id).to_vec();
    for item in &cloned {
        vm.retain_value(item);
    }
    vm.release_obj(id)?;
    let list_id = vm.heap.alloc(HeapObject::List(cloned));
    vm.stack.push(Value::List(list_id));
    Ok(())
}

fn list_sort(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_list(vm, "List.Sort")?;
    let elems = vm.heap.get_list_mut(id);
    if elems.len() > 1 {
        elems.sort_by(compare_sortable_values);
    }
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn list_add_range(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let other_id = pop_list(vm, "List.AddRange arg")?;
    let id = pop_list(vm, "List.AddRange")?;
    let extra = vm.heap.get_list(other_id).to_vec();
    for item in &extra {
        vm.retain_value(item);
    }
    vm.heap.get_list_mut(id).extend(extra);
    vm.release_obj(other_id)?;
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn list_get(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let idx = vm.pop_i32()?;
    let id = pop_list(vm, "List[i]")?;
    let len = vm.heap.get_list(id).len();
    if idx < 0 || idx as usize >= len {
        vm.release_obj(id)?;
        return vm.throw_exception(
            format!("list index {} out of bounds (count {})", idx, len),
            stop_depth,
        );
    }
    let val = vm.heap.get_list(id)[idx as usize].clone();
    vm.retain_value(&val);
    vm.release_obj(id)?;
    vm.stack.push(val);
    Ok(())
}

fn list_set(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let idx = vm.pop_i32()?;
    let id = pop_list(vm, "List[i]=")?;
    let len = vm.heap.get_list(id).len();
    if idx < 0 || idx as usize >= len {
        vm.release_value(val)?;
        vm.release_obj(id)?;
        return vm.throw_exception(
            format!("list index {} out of bounds (count {})", idx, len),
            stop_depth,
        );
    }
    let old = std::mem::replace(&mut vm.heap.get_list_mut(id)[idx as usize], val);
    vm.release_value(old)?;
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn map_new(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = vm.heap.alloc(HeapObject::Map(MapVal::new()));
    vm.stack.push(Value::Map(id));
    Ok(())
}

fn map_count(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_map(vm, "Dictionary.Count")?;
    let count = vm.heap.get_map(id).live_count as i32;
    vm.release_obj(id)?;
    vm.stack.push(Value::Int(count));
    Ok(())
}

fn map_get(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let key = vm.pop()?;
    let id = pop_map(vm, "Dictionary[k]")?;
    let found = map_find_entry(vm, id, &key);
    if let Some(idx) = found {
        let val = vm.heap.get_map(id).entries[idx].as_ref().unwrap().1.clone();
        vm.retain_value(&val);
        vm.release_value(key)?;
        vm.release_obj(id)?;
        vm.stack.push(val);
        Ok(())
    } else {
        let key_str = format_value(&key, &vm.heap, &vm.classes, &vm.enums);
        vm.release_value(key)?;
        vm.release_obj(id)?;
        vm.throw_exception(format!("key '{}' not found in Dictionary", key_str), stop_depth)
    }
}

fn map_try_get(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let key = vm.pop()?;
    let id = pop_map(vm, "Dictionary.TryGet")?;
    let found = map_find_entry(vm, id, &key);
    let out = if let Some(idx) = found {
        let val = vm.heap.get_map(id).entries[idx].as_ref().unwrap().1.clone();
        vm.retain_value(&val);
        val
    } else {
        Value::Null
    };
    vm.release_value(key)?;
    vm.release_obj(id)?;
    vm.stack.push(out);
    Ok(())
}

fn map_try_get_value(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let default_val = vm.pop()?;
    let cid = match vm.pop_cell("Dictionary.TryGetValue") {
        Ok(c) => c,
        Err(e) => {
            let _ = vm.release_value(default_val);
            return Err(e);
        }
    };
    let key = match vm.pop() {
        Ok(k) => k,
        Err(e) => {
            let _ = vm.release_obj(cid);
            let _ = vm.release_value(default_val);
            return Err(e);
        }
    };
    let id = match pop_map(vm, "Dictionary.TryGetValue") {
        Ok(m) => m,
        Err(e) => {
            let _ = vm.release_value(key);
            let _ = vm.release_obj(cid);
            let _ = vm.release_value(default_val);
            return Err(e);
        }
    };
    let found = map_find_entry(vm, id, &key);
    if let Some(idx) = found {
        let val = vm.heap.get_map(id).entries[idx].as_ref().unwrap().1.clone();
        vm.retain_value(&val);
        let old = vm.heap.cell_replace(cid, val);
        vm.release_value(old)?;
        vm.release_value(default_val)?;
        vm.release_obj(cid)?;
        vm.release_value(key)?;
        vm.release_obj(id)?;
        vm.stack.push(Value::Bool(true));
    } else {
        let old = vm.heap.cell_replace(cid, default_val);
        vm.release_value(old)?;
        vm.release_obj(cid)?;
        vm.release_value(key)?;
        vm.release_obj(id)?;
        vm.stack.push(Value::Bool(false));
    }
    Ok(())
}

fn map_get_or_default(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let def = vm.pop()?;
    let key = vm.pop()?;
    let id = pop_map(vm, "Dictionary.GetOrDefault")?;
    let found = map_find_entry(vm, id, &key);
    if let Some(idx) = found {
        let val = vm.heap.get_map(id).entries[idx].as_ref().unwrap().1.clone();
        vm.retain_value(&val);
        vm.release_value(def)?;
        vm.release_value(key)?;
        vm.release_obj(id)?;
        vm.stack.push(val);
    } else {
        vm.release_value(key)?;
        vm.release_obj(id)?;
        vm.stack.push(def);
    }
    Ok(())
}

fn map_set(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let key = vm.pop()?;
    let id = pop_map(vm, "Dictionary.Set")?;
    if let Some(idx) = map_find_entry(vm, id, &key) {
        let old_val = {
            let m = vm.heap.get_map_mut(id);
            std::mem::replace(&mut m.entries[idx].as_mut().unwrap().1, val)
        };
        vm.release_value(old_val)?;
        vm.release_value(key)?;
    } else {
        let h = value_hash(&key, &vm.heap);
        let m = vm.heap.get_map_mut(id);
        let new_idx = m.entries.len();
        m.entries.push(Some((key, val)));
        m.live_count += 1;
        m.buckets.entry(h).or_default().push(new_idx);
    }
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn map_contains_key(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let key = vm.pop()?;
    let id = pop_map(vm, "Dictionary.ContainsKey")?;
    let has = map_find_entry(vm, id, &key).is_some();
    vm.release_value(key)?;
    vm.release_obj(id)?;
    vm.stack.push(Value::Bool(has));
    Ok(())
}

fn map_remove(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let key = vm.pop()?;
    let id = pop_map(vm, "Dictionary.Remove")?;
    if let Some(idx) = map_find_entry(vm, id, &key) {
        let h = value_hash(&key, &vm.heap);
        let taken = {
            let m = vm.heap.get_map_mut(id);
            if let Some(bucket) = m.buckets.get_mut(&h) {
                bucket.retain(|&i| i != idx);
                if bucket.is_empty() {
                    m.buckets.remove(&h);
                }
            }
            m.live_count -= 1;
            m.entries[idx].take()
        };
        map_compact_if_needed(vm, id);
        if let Some((ok, ov)) = taken {
            vm.release_value(ok)?;
            vm.release_value(ov)?;
        }
        vm.release_value(key)?;
        vm.release_obj(id)?;
        vm.stack.push(Value::Bool(true));
    } else {
        vm.release_value(key)?;
        vm.release_obj(id)?;
        vm.stack.push(Value::Bool(false));
    }
    Ok(())
}

fn map_clear(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_map(vm, "Dictionary.Clear")?;
    let drained = {
        let m = vm.heap.get_map_mut(id);
        m.live_count = 0;
        m.buckets.clear();
        std::mem::take(&mut m.entries)
    };
    for entry in drained.into_iter().flatten() {
        vm.release_value(entry.0)?;
        vm.release_value(entry.1)?;
    }
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn map_keys_or_values(vm: &mut Vm, keys: bool) -> Result<(), RuntimeError> {
    let id = pop_map(vm, if keys { "Dictionary.Keys" } else { "Dictionary.Values" })?;
    let items: Vec<Value> = {
        let m = vm.heap.get_map(id);
        m.entries
            .iter()
            .flatten()
            .map(|(k, v)| if keys { k.clone() } else { v.clone() })
            .collect()
    };
    for it in &items {
        vm.retain_value(it);
    }
    vm.release_obj(id)?;
    let arr_id = vm.heap.alloc(HeapObject::Array(items));
    vm.stack.push(Value::Array(arr_id));
    Ok(())
}

fn map_keys(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    map_keys_or_values(vm, true)
}

fn map_values(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    map_keys_or_values(vm, false)
}

fn set_new(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = vm.heap.alloc(HeapObject::Set(SetVal::new()));
    vm.stack.push(Value::Set(id));
    Ok(())
}

fn set_count(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_set(vm, "HashSet.Count")?;
    let count = vm.heap.get_set(id).live_count as i32;
    vm.release_obj(id)?;
    vm.stack.push(Value::Int(count));
    Ok(())
}

fn set_add(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let item = vm.pop()?;
    let id = pop_set(vm, "HashSet.Add")?;
    let added = if set_find_entry(vm, id, &item).is_some() {
        vm.release_value(item)?;
        false
    } else {
        let h = value_hash(&item, &vm.heap);
        let s = vm.heap.get_set_mut(id);
        let new_idx = s.entries.len();
        s.entries.push(Some(item));
        s.live_count += 1;
        s.buckets.entry(h).or_default().push(new_idx);
        true
    };
    vm.release_obj(id)?;
    vm.stack.push(Value::Bool(added));
    Ok(())
}

fn set_remove(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let item = vm.pop()?;
    let id = pop_set(vm, "HashSet.Remove")?;
    let removed = if let Some(idx) = set_find_entry(vm, id, &item) {
        let h = value_hash(&item, &vm.heap);
        let taken = {
            let s = vm.heap.get_set_mut(id);
            if let Some(bucket) = s.buckets.get_mut(&h) {
                bucket.retain(|&i| i != idx);
                if bucket.is_empty() {
                    s.buckets.remove(&h);
                }
            }
            s.live_count -= 1;
            s.entries[idx].take()
        };
        set_compact_if_needed(vm, id);
        if let Some(old) = taken {
            vm.release_value(old)?;
        }
        true
    } else {
        false
    };
    vm.release_value(item)?;
    vm.release_obj(id)?;
    vm.stack.push(Value::Bool(removed));
    Ok(())
}

fn set_contains(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let item = vm.pop()?;
    let id = pop_set(vm, "HashSet.Contains")?;
    let has = set_find_entry(vm, id, &item).is_some();
    vm.release_value(item)?;
    vm.release_obj(id)?;
    vm.stack.push(Value::Bool(has));
    Ok(())
}

fn set_clear(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_set(vm, "HashSet.Clear")?;
    let drained = {
        let s = vm.heap.get_set_mut(id);
        s.live_count = 0;
        s.buckets.clear();
        std::mem::take(&mut s.entries)
    };
    for v in drained.into_iter().flatten() {
        vm.release_value(v)?;
    }
    vm.release_obj(id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn set_to_array(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let id = pop_set(vm, "HashSet.ToArray")?;
    let items: Vec<Value> = vm
        .heap
        .get_set(id)
        .entries
        .iter()
        .flatten()
        .cloned()
        .collect();
    for it in &items {
        vm.retain_value(it);
    }
    vm.release_obj(id)?;
    let arr_id = vm.heap.alloc(HeapObject::Array(items));
    vm.stack.push(Value::Array(arr_id));
    Ok(())
}

enum SetAlgebra {
    Union,
    Intersect,
    Except,
}

fn set_algebra_impl(vm: &mut Vm, op: SetAlgebra, ctx: &str) -> Result<(), RuntimeError> {
    let b_id = pop_set(vm, ctx)?;
    let a_id = pop_set(vm, ctx)?;
    let out_id = vm.heap.alloc(HeapObject::Set(SetVal::new()));
    let a_items: Vec<Value> = vm
        .heap
        .get_set(a_id)
        .entries
        .iter()
        .flatten()
        .cloned()
        .collect();
    let push_to_out = |vm: &mut Vm, item: Value| {
        vm.retain_value(&item);
        let h = value_hash(&item, &vm.heap);
        let os = vm.heap.get_set_mut(out_id);
        let idx = os.entries.len();
        os.entries.push(Some(item));
        os.live_count += 1;
        os.buckets.entry(h).or_default().push(idx);
    };
    match op {
        SetAlgebra::Union => {
            for item in a_items {
                push_to_out(vm, item);
            }
            let b_items: Vec<Value> = vm
                .heap
                .get_set(b_id)
                .entries
                .iter()
                .flatten()
                .cloned()
                .collect();
            for item in b_items {
                if set_find_entry(vm, out_id, &item).is_none() {
                    push_to_out(vm, item);
                }
            }
        }
        SetAlgebra::Intersect => {
            for item in a_items {
                if set_find_entry(vm, b_id, &item).is_some() {
                    push_to_out(vm, item);
                }
            }
        }
        SetAlgebra::Except => {
            for item in a_items {
                if set_find_entry(vm, b_id, &item).is_none() {
                    push_to_out(vm, item);
                }
            }
        }
    }
    vm.release_obj(b_id)?;
    vm.release_obj(a_id)?;
    vm.stack.push(Value::Set(out_id));
    Ok(())
}

fn set_union(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    set_algebra_impl(vm, SetAlgebra::Union, "HashSet.Union")
}

fn set_intersect(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    set_algebra_impl(vm, SetAlgebra::Intersect, "HashSet.Intersect")
}

fn set_except(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    set_algebra_impl(vm, SetAlgebra::Except, "HashSet.Except")
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_LIST_NEW, display_name: "List.New", arity: 0, permission: None, handler: list_new },
    StdFnSpec { symbol: SYM_LIST_COUNT, display_name: "List.Count", arity: 1, permission: None, handler: list_count },
    StdFnSpec { symbol: SYM_LIST_ADD, display_name: "List.Add", arity: 2, permission: None, handler: list_add },
    StdFnSpec { symbol: SYM_LIST_INSERT, display_name: "List.Insert", arity: 3, permission: None, handler: list_insert },
    StdFnSpec { symbol: SYM_LIST_REMOVE_AT, display_name: "List.RemoveAt", arity: 2, permission: None, handler: list_remove_at },
    StdFnSpec { symbol: SYM_LIST_POP, display_name: "List.Pop", arity: 1, permission: None, handler: list_pop },
    StdFnSpec { symbol: SYM_LIST_CLEAR, display_name: "List.Clear", arity: 1, permission: None, handler: list_clear },
    StdFnSpec { symbol: SYM_LIST_CONTAINS, display_name: "List.Contains", arity: 2, permission: None, handler: list_contains },
    StdFnSpec { symbol: SYM_LIST_INDEX_OF, display_name: "List.IndexOf", arity: 2, permission: None, handler: list_index_of },
    StdFnSpec { symbol: SYM_LIST_REVERSE, display_name: "List.Reverse", arity: 1, permission: None, handler: list_reverse },
    StdFnSpec { symbol: SYM_LIST_SLICE, display_name: "List.Slice", arity: 3, permission: None, handler: list_slice },
    StdFnSpec { symbol: SYM_LIST_TO_ARRAY, display_name: "List.ToArray", arity: 1, permission: None, handler: list_to_array },
    StdFnSpec { symbol: SYM_LIST_CLONE, display_name: "List.Clone", arity: 1, permission: None, handler: list_clone },
    StdFnSpec { symbol: SYM_LIST_SORT, display_name: "List.Sort", arity: 1, permission: None, handler: list_sort },
    StdFnSpec { symbol: SYM_LIST_ADD_RANGE, display_name: "List.AddRange", arity: 2, permission: None, handler: list_add_range },
    StdFnSpec { symbol: SYM_LIST_GET, display_name: "List.Get", arity: 2, permission: None, handler: list_get },
    StdFnSpec { symbol: SYM_LIST_SET, display_name: "List.Set", arity: 3, permission: None, handler: list_set },
    StdFnSpec { symbol: SYM_MAP_NEW, display_name: "Dictionary.New", arity: 0, permission: None, handler: map_new },
    StdFnSpec { symbol: SYM_MAP_COUNT, display_name: "Dictionary.Count", arity: 1, permission: None, handler: map_count },
    StdFnSpec { symbol: SYM_MAP_GET, display_name: "Dictionary.Get", arity: 2, permission: None, handler: map_get },
    StdFnSpec { symbol: SYM_MAP_TRY_GET, display_name: "Dictionary.TryGet", arity: 2, permission: None, handler: map_try_get },
    StdFnSpec { symbol: SYM_MAP_TRY_GET_VALUE, display_name: "Dictionary.TryGetValue", arity: 4, permission: None, handler: map_try_get_value },
    StdFnSpec { symbol: SYM_MAP_GET_OR_DEFAULT, display_name: "Dictionary.GetOrDefault", arity: 3, permission: None, handler: map_get_or_default },
    StdFnSpec { symbol: SYM_MAP_SET, display_name: "Dictionary.Set", arity: 3, permission: None, handler: map_set },
    StdFnSpec { symbol: SYM_MAP_CONTAINS_KEY, display_name: "Dictionary.ContainsKey", arity: 2, permission: None, handler: map_contains_key },
    StdFnSpec { symbol: SYM_MAP_REMOVE, display_name: "Dictionary.Remove", arity: 2, permission: None, handler: map_remove },
    StdFnSpec { symbol: SYM_MAP_CLEAR, display_name: "Dictionary.Clear", arity: 1, permission: None, handler: map_clear },
    StdFnSpec { symbol: SYM_MAP_KEYS, display_name: "Dictionary.Keys", arity: 1, permission: None, handler: map_keys },
    StdFnSpec { symbol: SYM_MAP_VALUES, display_name: "Dictionary.Values", arity: 1, permission: None, handler: map_values },
    StdFnSpec { symbol: SYM_SET_NEW, display_name: "HashSet.New", arity: 0, permission: None, handler: set_new },
    StdFnSpec { symbol: SYM_SET_COUNT, display_name: "HashSet.Count", arity: 1, permission: None, handler: set_count },
    StdFnSpec { symbol: SYM_SET_ADD, display_name: "HashSet.Add", arity: 2, permission: None, handler: set_add },
    StdFnSpec { symbol: SYM_SET_REMOVE, display_name: "HashSet.Remove", arity: 2, permission: None, handler: set_remove },
    StdFnSpec { symbol: SYM_SET_CONTAINS, display_name: "HashSet.Contains", arity: 2, permission: None, handler: set_contains },
    StdFnSpec { symbol: SYM_SET_CLEAR, display_name: "HashSet.Clear", arity: 1, permission: None, handler: set_clear },
    StdFnSpec { symbol: SYM_SET_TO_ARRAY, display_name: "HashSet.ToArray", arity: 1, permission: None, handler: set_to_array },
    StdFnSpec { symbol: SYM_SET_UNION, display_name: "HashSet.Union", arity: 2, permission: None, handler: set_union },
    StdFnSpec { symbol: SYM_SET_INTERSECT, display_name: "HashSet.Intersect", arity: 2, permission: None, handler: set_intersect },
    StdFnSpec { symbol: SYM_SET_EXCEPT, display_name: "HashSet.Except", arity: 2, permission: None, handler: set_except },
];

pub struct CollectionsModule;
pub static MODULE: CollectionsModule = CollectionsModule;

impl StdModule for CollectionsModule {
    fn name(&self) -> &'static str {
        "collections"
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }
}
