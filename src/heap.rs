use crate::bytecode::ClassMeta;
use crate::concurrency::{ChannelVal, TaskStatus, TaskVal};
use crate::stdlib::HostResource;
use crate::value::{
    ClosureVal, EnumVal, FfiCallbackObj, Instance, JsonVal, MapVal, SetVal, Value,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Black,
    Gray,
    White,
    Purple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjState {
    Alive,
    Finalizing,
    Dead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecrementOutcome {
    Keep,
    Zero,
}

#[derive(Debug)]
pub enum HeapObject {
    Instance(Instance),
    Array(Vec<Value>),
    List(Vec<Value>),
    Map(MapVal),
    Set(SetVal),
    Json(JsonVal),
    Channel(ChannelVal),
    Task(TaskVal),
    Closure(ClosureVal),
    FfiCallback(FfiCallbackObj),
    Resource(Box<dyn HostResource>),
    Cell(Value),
    Enum(EnumVal),
    Dead,
}

#[derive(Debug)]
struct HeapSlot {
    strong_count: u32,
    weak_count: u32,
    trial_rc: u32,
    color: Color,
    buffered: bool,
    state: ObjState,
    finalized: bool,
    obj: HeapObject,
}

pub struct Heap {
    slots: Vec<HeapSlot>,
    free_list: Vec<ObjId>,
    possible_roots: Vec<ObjId>,
    live_count: usize,
    peak_live: usize,
    total_allocs: u64,
    total_frees: u64,
    cycles_collected: usize,
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

impl Heap {
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            free_list: Vec::new(),
            possible_roots: Vec::new(),
            live_count: 0,
            peak_live: 0,
            total_allocs: 0,
            total_frees: 0,
            cycles_collected: 0,
        }
    }

    pub fn live_objects(&self) -> usize {
        self.live_count
    }

    pub fn peak_live_objects(&self) -> usize {
        self.peak_live
    }

    pub fn total_allocs(&self) -> u64 {
        self.total_allocs
    }

    pub fn total_frees(&self) -> u64 {
        self.total_frees
    }

    pub fn cycles_collected(&self) -> usize {
        self.cycles_collected
    }

    pub fn add_cycles_collected(&mut self, n: usize) {
        self.cycles_collected += n;
    }

    pub fn possible_roots_len(&self) -> usize {
        self.possible_roots.len()
    }

    pub fn alloc(&mut self, obj: HeapObject) -> ObjId {
        self.total_allocs += 1;
        self.live_count += 1;
        if self.live_count > self.peak_live {
            self.peak_live = self.live_count;
        }
        if let Some(id) = self.free_list.pop() {
            let slot = &mut self.slots[id.0 as usize];
            slot.strong_count = 1;
            slot.weak_count = 0;
            slot.trial_rc = 0;
            slot.color = Color::Black;
            // Preserve `slot.buffered`: if `id` is still sitting in `possible_roots`
            // from before it was freed, keeping `buffered = true` prevents duplicate entries.
            slot.state = ObjState::Alive;
            slot.finalized = false;
            slot.obj = obj;
            id
        } else {
            let id = ObjId(self.slots.len() as u32);
            self.slots.push(HeapSlot {
                strong_count: 1,
                weak_count: 0,
                trial_rc: 0,
                color: Color::Black,
                buffered: false,
                state: ObjState::Alive,
                finalized: false,
                obj,
            });
            id
        }
    }

    #[inline(always)]
    pub fn retain_strong(&mut self, id: ObjId) {
        let slot = &mut self.slots[id.0 as usize];
        slot.strong_count = slot.strong_count.saturating_add(1);
        if slot.state == ObjState::Alive {
            slot.color = Color::Black;
        }
    }

    pub fn retain_weak(&mut self, id: ObjId) {
        let slot = &mut self.slots[id.0 as usize];
        slot.weak_count = slot.weak_count.saturating_add(1);
    }

    pub fn release_weak(&mut self, id: ObjId) {
        let slot = &mut self.slots[id.0 as usize];
        slot.weak_count = slot.weak_count.saturating_sub(1);
        if slot.state == ObjState::Dead && slot.strong_count == 0 && slot.weak_count == 0 {
            self.free_list.push(id);
        }
    }

    pub fn is_alive(&self, id: ObjId) -> bool {
        self.slots
            .get(id.0 as usize)
            .is_some_and(|s| s.state == ObjState::Alive)
    }

    #[inline(always)]
    fn heap_obj_to_value(id: ObjId, obj: &HeapObject) -> Value {
        match obj {
            HeapObject::Instance(_) => Value::Instance(id),
            HeapObject::Array(_) => Value::Array(id),
            HeapObject::List(_) => Value::List(id),
            HeapObject::Map(_) => Value::Map(id),
            HeapObject::Set(_) => Value::Set(id),
            HeapObject::Json(_) => Value::Json(id),
            HeapObject::Channel(_) => Value::Channel(id),
            HeapObject::Task(_) => Value::Task(id),
            HeapObject::Closure(_) => Value::Closure(id),
            HeapObject::FfiCallback(_) => Value::FfiCallback(id),
            HeapObject::Resource(_) => Value::Resource(id),
            HeapObject::Cell(_) => Value::Cell(id),
            HeapObject::Enum(_) => Value::Enum(id),
            HeapObject::Dead => unreachable!("alive slot cannot contain Dead object"),
        }
    }

    #[inline(always)]
    pub fn value_for_obj_id(&self, id: ObjId) -> Value {
        Self::heap_obj_to_value(id, &self.slots[id.0 as usize].obj)
    }

    pub fn upgrade_weak(&mut self, id: ObjId) -> Option<Value> {
        let slot = self.slots.get_mut(id.0 as usize)?;
        if slot.state != ObjState::Alive {
            return None;
        }
        slot.strong_count = slot.strong_count.saturating_add(1);
        slot.color = Color::Black;
        Some(Self::heap_obj_to_value(id, &slot.obj))
    }

    pub fn weak_eq(&self, a: Option<ObjId>, b: Option<ObjId>) -> bool {
        let na = a.filter(|id| self.is_alive(*id));
        let nb = b.filter(|id| self.is_alive(*id));
        na == nb
    }

    pub fn weak_label(&self, id: ObjId, classes: &[ClassMeta]) -> Option<String> {
        let slot = self.slots.get(id.0 as usize)?;
        if slot.state != ObjState::Alive {
            return None;
        }
        Some(match &slot.obj {
            HeapObject::Instance(inst) => classes
                .get(inst.class_id as usize)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "Object".to_string()),
            HeapObject::Array(_) => "array".to_string(),
            HeapObject::List(_) => "List".to_string(),
            HeapObject::Map(_) => "Dictionary".to_string(),
            HeapObject::Set(_) => "HashSet".to_string(),
            HeapObject::Json(_) => "JsonValue".to_string(),
            HeapObject::Channel(_) => "Channel".to_string(),
            HeapObject::Task(_) => "Task".to_string(),
            HeapObject::Closure(_) => "closure".to_string(),
            HeapObject::FfiCallback(_) => "FfiCallback".to_string(),
            HeapObject::Resource(res) => res.type_name().to_string(),
            HeapObject::Cell(_) => "cell".to_string(),
            HeapObject::Enum(_) => "enum".to_string(),
            HeapObject::Dead => return None,
        })
    }

    #[inline(always)]
    pub fn decrement_strong(&mut self, id: ObjId) -> DecrementOutcome {
        let slot = &mut self.slots[id.0 as usize];
        debug_assert!(slot.strong_count > 0, "double release on {:?}", id);
        slot.strong_count = slot.strong_count.saturating_sub(1);
        if slot.state != ObjState::Alive {
            return DecrementOutcome::Keep;
        }
        if slot.strong_count == 0 {
            DecrementOutcome::Zero
        } else {
            slot.color = Color::Purple;
            if !slot.buffered {
                slot.buffered = true;
                self.possible_roots.push(id);
            }
            DecrementOutcome::Keep
        }
    }

    pub fn strong_count(&self, id: ObjId) -> u32 {
        self.slots[id.0 as usize].strong_count
    }

    pub fn is_finalized(&self, id: ObjId) -> bool {
        self.slots[id.0 as usize].finalized
    }

    pub fn mark_finalizing(&mut self, id: ObjId) {
        let slot = &mut self.slots[id.0 as usize];
        slot.state = ObjState::Finalizing;
        slot.color = Color::Black;
    }

    pub fn mark_finalized(&mut self, id: ObjId) {
        self.slots[id.0 as usize].finalized = true;
    }

    pub fn resurrect(&mut self, id: ObjId) {
        let slot = &mut self.slots[id.0 as usize];
        slot.state = ObjState::Alive;
        slot.color = Color::Black;
    }

    pub fn take_dead_payload(&mut self, id: ObjId) -> HeapObject {
        let slot = &mut self.slots[id.0 as usize];
        let old = std::mem::replace(&mut slot.obj, HeapObject::Dead);
        if slot.state != ObjState::Dead {
            self.live_count = self.live_count.saturating_sub(1);
            self.total_frees += 1;
        }
        slot.state = ObjState::Dead;
        slot.strong_count = 0;
        slot.color = Color::Black;
        old
    }

    pub fn try_reclaim_slot(&mut self, id: ObjId) {
        let slot = &self.slots[id.0 as usize];
        if slot.state == ObjState::Dead && slot.strong_count == 0 && slot.weak_count == 0 {
            self.free_list.push(id);
        }
    }

    #[inline(always)]
    pub fn get_instance(&self, id: ObjId) -> &Instance {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Instance(inst) => inst,
            _ => panic!("expected Instance at {:?}", id),
        }
    }

    #[inline(always)]
    pub fn instance_class_id(&self, id: ObjId) -> u16 {
        self.get_instance(id).class_id
    }

    #[inline]
    pub fn instance_class_id_opt(&self, id: ObjId) -> Option<u16> {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Instance(inst) => Some(inst.class_id),
            _ => None,
        }
    }

    #[inline(always)]
    pub fn instance_get_field(&self, id: ObjId, field_idx: usize) -> Value {
        self.get_instance(id).fields[field_idx].clone()
    }

    #[inline(always)]
    pub fn instance_field_mut(&mut self, id: ObjId, field_idx: usize) -> &mut Value {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Instance(inst) => &mut inst.fields[field_idx],
            _ => panic!("expected Instance at {:?}", id),
        }
    }

    #[inline(always)]
    pub fn instance_replace_field(
        &mut self,
        id: ObjId,
        field_idx: usize,
        val: Value,
    ) -> Value {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Instance(inst) => std::mem::replace(&mut inst.fields[field_idx], val),
            _ => panic!("expected Instance at {:?}", id),
        }
    }

    #[inline(always)]
    pub fn array_len(&self, id: ObjId) -> usize {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Array(elems) => elems.len(),
            _ => panic!("expected Array at {:?}", id),
        }
    }

    #[inline(always)]
    pub fn get_array(&self, id: ObjId) -> &[Value] {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Array(elems) => elems,
            _ => panic!("expected Array at {:?}", id),
        }
    }

    #[inline(always)]
    pub fn array_get(&self, id: ObjId, index: usize) -> Value {
        self.get_array(id)[index].clone()
    }

    #[inline(always)]
    pub fn array_replace(&mut self, id: ObjId, index: usize, val: Value) -> Value {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Array(elems) => std::mem::replace(&mut elems[index], val),
            _ => panic!("expected Array at {:?}", id),
        }
    }

    #[inline(always)]
    pub fn get_array_mut(&mut self, id: ObjId) -> &mut [Value] {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Array(elems) => elems.as_mut_slice(),
            _ => panic!("expected Array at {:?}", id),
        }
    }

    pub fn get_closure(&self, id: ObjId) -> &ClosureVal {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Closure(c) => c,
            _ => panic!("expected Closure at {:?}", id),
        }
    }

    pub fn get_ffi_callback(&self, id: ObjId) -> &FfiCallbackObj {
        match &self.slots[id.0 as usize].obj {
            HeapObject::FfiCallback(cb) => cb,
            _ => panic!("expected FfiCallback at {:?}", id),
        }
    }

    pub fn get_ffi_callback_mut(&mut self, id: ObjId) -> &mut FfiCallbackObj {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::FfiCallback(cb) => cb,
            _ => panic!("expected FfiCallback at {:?}", id),
        }
    }

    pub fn alloc_resource(&mut self, res: Box<dyn HostResource>) -> ObjId {
        self.alloc(HeapObject::Resource(res))
    }

    pub fn resource_type_name(&self, id: ObjId) -> &'static str {
        match self.slots.get(id.0 as usize).map(|s| &s.obj) {
            Some(HeapObject::Resource(res)) => res.type_name(),
            _ => "Resource",
        }
    }

    pub fn get_resource(&self, id: ObjId) -> &dyn HostResource {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Resource(res) => res.as_ref(),
            _ => panic!("expected Resource at {:?}", id),
        }
    }

    pub fn get_resource_mut(&mut self, id: ObjId) -> &mut dyn HostResource {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Resource(res) => res.as_mut(),
            _ => panic!("expected Resource at {:?}", id),
        }
    }

    pub fn get_cell(&self, id: ObjId) -> &Value {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Cell(v) => v,
            _ => panic!("expected Cell at {:?}", id),
        }
    }

    pub fn cell_replace(&mut self, id: ObjId, val: Value) -> Value {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Cell(v) => std::mem::replace(v, val),
            _ => panic!("expected Cell at {:?}", id),
        }
    }

    pub fn get_enum(&self, id: ObjId) -> &EnumVal {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Enum(ev) => ev,
            _ => panic!("expected Enum at {:?}", id),
        }
    }

    pub fn get_list(&self, id: ObjId) -> &[Value] {
        match &self.slots[id.0 as usize].obj {
            HeapObject::List(elems) => elems,
            _ => panic!("expected List at {:?}", id),
        }
    }

    pub fn get_list_mut(&mut self, id: ObjId) -> &mut Vec<Value> {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::List(elems) => elems,
            _ => panic!("expected List at {:?}", id),
        }
    }

    pub fn get_map(&self, id: ObjId) -> &MapVal {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Map(m) => m,
            _ => panic!("expected Map at {:?}", id),
        }
    }

    pub fn get_map_mut(&mut self, id: ObjId) -> &mut MapVal {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Map(m) => m,
            _ => panic!("expected Map at {:?}", id),
        }
    }

    pub fn get_set(&self, id: ObjId) -> &SetVal {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Set(s) => s,
            _ => panic!("expected Set at {:?}", id),
        }
    }

    pub fn get_set_mut(&mut self, id: ObjId) -> &mut SetVal {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Set(s) => s,
            _ => panic!("expected Set at {:?}", id),
        }
    }

    pub fn get_json(&self, id: ObjId) -> &JsonVal {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Json(jv) => jv,
            _ => panic!("expected Json at {:?}", id),
        }
    }

    pub fn get_json_mut(&mut self, id: ObjId) -> &mut JsonVal {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Json(jv) => jv,
            _ => panic!("expected Json at {:?}", id),
        }
    }

    pub fn get_channel(&self, id: ObjId) -> &ChannelVal {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Channel(ch) => ch,
            _ => panic!("expected Channel at {:?}", id),
        }
    }

    pub fn get_channel_mut(&mut self, id: ObjId) -> &mut ChannelVal {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Channel(ch) => ch,
            _ => panic!("expected Channel at {:?}", id),
        }
    }

    pub fn get_task(&self, id: ObjId) -> &TaskVal {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Task(t) => t,
            _ => panic!("expected Task at {:?}", id),
        }
    }

    pub fn get_task_mut(&mut self, id: ObjId) -> &mut TaskVal {
        match &mut self.slots[id.0 as usize].obj {
            HeapObject::Task(t) => t,
            _ => panic!("expected Task at {:?}", id),
        }
    }

    pub fn collect_strong_children(&self, id: ObjId, out: &mut Vec<ObjId>) {
        match &self.slots[id.0 as usize].obj {
            HeapObject::Instance(inst) => {
                for v in &inst.fields {
                    collect_strong_in_value(v, out);
                }
            }
            HeapObject::Array(elems) | HeapObject::List(elems) => {
                for v in elems {
                    collect_strong_in_value(v, out);
                }
            }
            HeapObject::Map(m) => {
                for (k, v) in m.entries.iter().flatten() {
                    collect_strong_in_value(k, out);
                    collect_strong_in_value(v, out);
                }
            }
            HeapObject::Set(s) => {
                for v in s.entries.iter().flatten() {
                    collect_strong_in_value(v, out);
                }
            }
            HeapObject::Json(jv) => match jv {
                JsonVal::Array(ids) => out.extend(ids.iter().copied()),
                JsonVal::Object(entries) => {
                    for (_, cid) in entries {
                        out.push(*cid);
                    }
                }
                JsonVal::Null | JsonVal::Bool(_) | JsonVal::Number(_) | JsonVal::String(_) => {}
            },
            HeapObject::Channel(ch) => {
                for v in &ch.buffer {
                    collect_strong_in_value(v, out);
                }
                if let Some((_, v)) = &ch.handoff {
                    collect_strong_in_value(v, out);
                }
            }
            HeapObject::Task(t) => {
                for &cid in &t.children {
                    out.push(cid);
                }
                match &t.status {
                    TaskStatus::Pending => {}
                    TaskStatus::Completed(v) | TaskStatus::Failed(v) => {
                        collect_strong_in_value(v, out);
                    }
                }
            }
            HeapObject::Closure(cl) => {
                for &up in &cl.upvalues {
                    out.push(up);
                }
            }
            HeapObject::FfiCallback(cb) => {
                out.push(cb.closure_obj);
            }
            HeapObject::Resource(res) => {
                res.visit_children(&mut |cid| out.push(cid));
            }
            HeapObject::Cell(v) => {
                collect_strong_in_value(v, out);
            }
            HeapObject::Enum(ev) => {
                for v in &ev.fields {
                    collect_strong_in_value(v, out);
                }
            }
            HeapObject::Dead => {}
        }
    }

    /// Separate-`trial_rc` iterative Bacon-Rajan cycle detection.
    pub fn find_garbage_cycles(&mut self) -> Vec<ObjId> {
        let candidates = std::mem::take(&mut self.possible_roots);
        if candidates.is_empty() {
            return Vec::new();
        }

        let mut gray_nodes: Vec<ObjId> = Vec::new();
        let mut worklist: Vec<ObjId> = Vec::new();
        let mut children_buf: Vec<ObjId> = Vec::new();

        for cand in candidates {
            let slot = &mut self.slots[cand.0 as usize];
            slot.buffered = false;
            if slot.state == ObjState::Alive
                && slot.color == Color::Purple
                && slot.strong_count > 0
            {
                slot.color = Color::Gray;
                slot.trial_rc = slot.strong_count;
                gray_nodes.push(cand);
                worklist.push(cand);
            } else if slot.state == ObjState::Alive && slot.color == Color::Purple {
                slot.color = Color::Black;
            }
        }

        while let Some(u) = worklist.pop() {
            children_buf.clear();
            self.collect_strong_children(u, &mut children_buf);
            for &c in &children_buf {
                let cslot = &mut self.slots[c.0 as usize];
                if cslot.state != ObjState::Alive {
                    continue;
                }
                if cslot.color != Color::Gray {
                    cslot.color = Color::Gray;
                    cslot.trial_rc = cslot.strong_count;
                    gray_nodes.push(c);
                    worklist.push(c);
                }
                cslot.trial_rc = cslot.trial_rc.saturating_sub(1);
            }
        }

        let mut black_worklist: Vec<ObjId> = Vec::new();
        for &u in &gray_nodes {
            if self.slots[u.0 as usize].trial_rc > 0 {
                black_worklist.push(u);
            }
        }

        while let Some(u) = black_worklist.pop() {
            if self.slots[u.0 as usize].color == Color::Black {
                continue;
            }
            self.slots[u.0 as usize].color = Color::Black;
            children_buf.clear();
            self.collect_strong_children(u, &mut children_buf);
            for &c in &children_buf {
                let cslot = &self.slots[c.0 as usize];
                if cslot.state == ObjState::Alive && cslot.color != Color::Black {
                    black_worklist.push(c);
                }
            }
        }

        let mut garbage = Vec::new();
        for u in gray_nodes {
            let slot = &mut self.slots[u.0 as usize];
            if slot.color == Color::Gray {
                slot.color = Color::White;
                garbage.push(u);
            }
        }
        garbage
    }
}

pub fn collect_strong_in_value(val: &Value, out: &mut Vec<ObjId>) {
    match val {
        Value::Array(id)
        | Value::List(id)
        | Value::Map(id)
        | Value::Set(id)
        | Value::Json(id)
        | Value::Channel(id)
        | Value::Task(id)
        | Value::Instance(id)
        | Value::Closure(id)
        | Value::FfiCallback(id)
        | Value::Resource(id)
        | Value::Cell(id)
        | Value::Enum(id) => out.push(*id),
        Value::Struct(sv) => {
            for f in &sv.fields {
                collect_strong_in_value(f, out);
            }
        }
        Value::SpanView(sv) => {
            if let Some(oid) = sv.obj {
                out.push(oid);
            }
        }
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
        | Value::Weak(_)
        | Value::IntEnum { .. }
        | Value::Null => {}
    }
}

pub fn collect_all_refs_from_obj(
    obj: HeapObject,
    strong_out: &mut Vec<ObjId>,
    weak_out: &mut Vec<ObjId>,
) {
    match obj {
        HeapObject::Instance(inst) => {
            for v in inst.fields {
                collect_all_refs_from_value(v, strong_out, weak_out);
            }
        }
        HeapObject::Array(elems) | HeapObject::List(elems) => {
            for v in elems {
                collect_all_refs_from_value(v, strong_out, weak_out);
            }
        }
        HeapObject::Map(m) => {
            for (k, v) in m.entries.into_iter().flatten() {
                collect_all_refs_from_value(k, strong_out, weak_out);
                collect_all_refs_from_value(v, strong_out, weak_out);
            }
        }
        HeapObject::Set(s) => {
            for v in s.entries.into_iter().flatten() {
                collect_all_refs_from_value(v, strong_out, weak_out);
            }
        }
        HeapObject::Json(jv) => match jv {
            JsonVal::Array(ids) => strong_out.extend(ids),
            JsonVal::Object(entries) => {
                for (_, cid) in entries {
                    strong_out.push(cid);
                }
            }
            JsonVal::Null | JsonVal::Bool(_) | JsonVal::Number(_) | JsonVal::String(_) => {}
        },
        HeapObject::Channel(ch) => {
            for v in ch.buffer {
                collect_all_refs_from_value(v, strong_out, weak_out);
            }
            if let Some((_, v)) = ch.handoff {
                collect_all_refs_from_value(v, strong_out, weak_out);
            }
        }
        HeapObject::Task(t) => {
            strong_out.extend(t.children);
            match t.status {
                TaskStatus::Pending => {}
                TaskStatus::Completed(v) | TaskStatus::Failed(v) => {
                    collect_all_refs_from_value(v, strong_out, weak_out);
                }
            }
        }
        HeapObject::Closure(cl) => {
            strong_out.extend(cl.upvalues);
        }
        HeapObject::FfiCallback(cb) => {
            strong_out.push(cb.closure_obj);
        }
        HeapObject::Resource(res) => {
            res.visit_children(&mut |cid| strong_out.push(cid));
        }
        HeapObject::Cell(v) => {
            collect_all_refs_from_value(v, strong_out, weak_out);
        }
        HeapObject::Enum(ev) => {
            for v in ev.fields {
                collect_all_refs_from_value(v, strong_out, weak_out);
            }
        }
        HeapObject::Dead => {}
    }
}

pub fn collect_all_refs_from_value(
    val: Value,
    strong_out: &mut Vec<ObjId>,
    weak_out: &mut Vec<ObjId>,
) {
    match val {
        Value::Array(id)
        | Value::List(id)
        | Value::Map(id)
        | Value::Set(id)
        | Value::Json(id)
        | Value::Channel(id)
        | Value::Task(id)
        | Value::Instance(id)
        | Value::Closure(id)
        | Value::FfiCallback(id)
        | Value::Resource(id)
        | Value::Cell(id)
        | Value::Enum(id) => strong_out.push(id),
        Value::Weak(Some(wid)) => weak_out.push(wid),
        Value::Struct(sv) => {
            for f in sv.fields {
                collect_all_refs_from_value(f, strong_out, weak_out);
            }
        }
        Value::SpanView(sv) => {
            if let Some(oid) = sv.obj {
                strong_out.push(oid);
            }
        }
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
        | Value::Null => {}
    }
}
