use std::time::{Duration, Instant};

use crate::concurrency::{export_value, ChannelVal, FiberStatus, TaskStatus, TaskVal};
use crate::heap::HeapObject;
use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::types::NumKind;
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_TASK_RUN: &str = "concurrency::Task.Run";
pub const SYM_TASK_RUN_PARALLEL: &str = "concurrency::Task.RunParallel";
pub const SYM_TASK_DELAY: &str = "concurrency::Task.Delay";
pub const SYM_TASK_YIELD: &str = "concurrency::Task.Yield";
pub const SYM_TASK_AWAIT: &str = "concurrency::Task.Wait";
pub const SYM_TASK_IS_COMPLETED: &str = "concurrency::Task.IsCompleted";
pub const SYM_TASK_IS_FAULTED: &str = "concurrency::Task.IsFaulted";
pub const SYM_TASK_WHEN_ALL: &str = "concurrency::Task.WhenAll";
pub const SYM_TASK_WHEN_ANY: &str = "concurrency::Task.WhenAny";
pub const SYM_TASK_CURRENT_ID: &str = "concurrency::Task.CurrentId";
pub const SYM_TASK_ACTIVE_COUNT: &str = "concurrency::Task.ActiveCount";
pub const SYM_TASK_CPU_COUNT: &str = "concurrency::Task.CpuCount";

pub const SYM_CHAN_NEW: &str = "concurrency::Channel.New";
pub const SYM_CHAN_WRITE: &str = "concurrency::Channel.Write";
pub const SYM_CHAN_TRY_WRITE: &str = "concurrency::Channel.TryWrite";
pub const SYM_CHAN_READ: &str = "concurrency::Channel.Read";
pub const SYM_CHAN_TRY_READ: &str = "concurrency::Channel.TryRead";
pub const SYM_CHAN_READ_TIMEOUT: &str = "concurrency::Channel.ReadTimeout";
pub const SYM_CHAN_COMPLETE: &str = "concurrency::Channel.Complete";
pub const SYM_CHAN_COUNT: &str = "concurrency::Channel.Count";
pub const SYM_CHAN_CAPACITY: &str = "concurrency::Channel.Capacity";
pub const SYM_CHAN_IS_COMPLETED: &str = "concurrency::Channel.IsCompleted";
pub const SYM_CHAN_WAIT_NEXT: &str = "concurrency::Channel.WaitNext";
pub const SYM_CHAN_TAKE_READY: &str = "concurrency::Channel.TakeReady";

fn task_run(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let Value::Closure(cl_id) = val else {
        let _ = vm.release_value(val);
        return Err(vm.runtime_error("expected closure in Task.Run"));
    };
    let func_id = vm.heap.get_closure(cl_id).func_id;
    let task_id = vm.spawn_task_fiber(func_id, cl_id);
    vm.stack.push(Value::Task(task_id));
    Ok(())
}

fn task_run_parallel(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let Value::Closure(cl_id) = val else {
        let _ = vm.release_value(val);
        return Err(vm.runtime_error("expected closure in Task.RunParallel"));
    };
    let (func_id, upvalue_ids) = {
        let cl = vm.heap.get_closure(cl_id);
        (cl.func_id, cl.upvalues.clone())
    };
    let mut exported_upvalues = Vec::with_capacity(upvalue_ids.len());
    for uid in upvalue_ids {
        let inner = vm.heap.get_cell(uid);
        match export_value(inner, &vm.heap) {
            Ok(tv) => exported_upvalues.push(tv),
            Err(msg) => {
                vm.release_obj(cl_id)?;
                return vm.throw_exception(msg, stop_depth);
            }
        }
    }
    vm.release_obj(cl_id)?;
    let task_id = vm.spawn_parallel_worker(func_id, exported_upvalues);
    vm.stack.push(Value::Task(task_id));
    Ok(())
}

fn task_delay(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let ms = vm.pop_i32()?;
    if ms < 0 {
        return vm.throw_exception(
            format!("Task.Delay expects non-negative milliseconds, got {}", ms),
            stop_depth,
        );
    }
    if ms == 0 {
        let mut tv = TaskVal::pending();
        tv.status = TaskStatus::Completed(Value::Null);
        let tid = vm.heap.alloc(HeapObject::Task(tv));
        vm.stack.push(Value::Task(tid));
    } else {
        let deadline = Instant::now() + Duration::from_millis(ms as u64);
        let tid = vm.heap.alloc(HeapObject::Task(TaskVal::timer(deadline)));
        vm.heap.retain_strong(tid);
        vm.timer_tasks.push(tid);
        vm.stack.push(Value::Task(tid));
    }
    Ok(())
}

fn task_yield(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    if vm.finalizer_depth > 0 || stop_depth > 0 {
        return vm.throw_exception("cannot suspend task inside a destructor", stop_depth);
    }
    vm.stack.push(Value::Null);
    vm.poll_scheduler_events()?;
    if !vm.ready_queue.is_empty() {
        let cur = vm.current_fiber;
        vm.fibers[cur].status = FiberStatus::Ready;
        vm.ready_queue.push_back(cur);
        return vm.schedule_next(stop_depth);
    }
    Ok(())
}

fn task_await(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let tid = vm.pop_task("Task.Wait")?;
    let status = vm.heap.get_task(tid).status.clone();
    match status {
        TaskStatus::Completed(ret) => {
            vm.retain_value(&ret);
            vm.release_obj(tid)?;
            vm.stack.push(ret);
            Ok(())
        }
        TaskStatus::Failed(exc) => {
            vm.retain_value(&exc);
            vm.release_obj(tid)?;
            vm.throw_value(exc, stop_depth)
        }
        TaskStatus::Pending => {
            if vm.finalizer_depth > 0 || stop_depth > 0 {
                vm.release_obj(tid)?;
                return vm.throw_exception("cannot suspend task inside a destructor", stop_depth);
            }
            let cur = vm.current_fiber;
            {
                let t = vm.heap.get_task_mut(tid);
                if !t.join_waiters.contains(&cur) {
                    t.join_waiters.push(cur);
                }
            }
            vm.stack.push(Value::Task(tid));
            vm.rewind_current_ip();
            vm.fibers[cur].status = FiberStatus::Waiting;
            vm.schedule_next(stop_depth)
        }
    }
}

fn task_is_completed(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let tid = vm.pop_task("Task.IsCompleted")?;
    let done = vm.heap.get_task(tid).is_completed();
    vm.release_obj(tid)?;
    vm.stack.push(Value::Bool(done));
    Ok(())
}

fn task_is_faulted(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let tid = vm.pop_task("Task.IsFaulted")?;
    let faulted = vm.heap.get_task(tid).is_faulted();
    vm.release_obj(tid)?;
    vm.stack.push(Value::Bool(faulted));
    Ok(())
}

fn task_when_all(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let is_void = vm.pop_bool()?;
    let arr_val = vm.pop()?;
    let Value::Array(arr_id) = arr_val else {
        let _ = vm.release_value(arr_val);
        return Err(vm.runtime_error("expected array in Task.WhenAll"));
    };
    let children = vm.collect_task_ids_from_array(arr_id, "Task.WhenAll")?;
    if children.is_empty() {
        let mut tv = TaskVal::when_all(Vec::new(), is_void);
        tv.status = if is_void {
            TaskStatus::Completed(Value::Null)
        } else {
            let empty = vm.heap.alloc(HeapObject::Array(Vec::new()));
            TaskStatus::Completed(Value::Array(empty))
        };
        let tid = vm.heap.alloc(HeapObject::Task(tv));
        vm.stack.push(Value::Task(tid));
        return Ok(());
    }
    let tid = vm
        .heap
        .alloc(HeapObject::Task(TaskVal::when_all(children, is_void)));
    if let Some(status) = vm.try_resolve_composite_status(tid) {
        vm.heap.get_task_mut(tid).status = status;
    } else {
        vm.heap.retain_strong(tid);
        vm.composite_tasks.push(tid);
    }
    vm.stack.push(Value::Task(tid));
    Ok(())
}

fn task_when_any(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let arr_val = vm.pop()?;
    let Value::Array(arr_id) = arr_val else {
        let _ = vm.release_value(arr_val);
        return Err(vm.runtime_error("expected array in Task.WhenAny"));
    };
    let children = vm.collect_task_ids_from_array(arr_id, "Task.WhenAny")?;
    if children.is_empty() {
        return vm.throw_exception(
            "Task.WhenAny requires a non-empty list or array of tasks",
            stop_depth,
        );
    }
    let tid = vm.heap.alloc(HeapObject::Task(TaskVal::when_any(children)));
    if let Some(status) = vm.try_resolve_composite_status(tid) {
        vm.heap.get_task_mut(tid).status = status;
    } else {
        vm.heap.retain_strong(tid);
        vm.composite_tasks.push(tid);
    }
    vm.stack.push(Value::Task(tid));
    Ok(())
}

fn task_current_id(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    vm.stack.push(Value::Int(vm.current_fiber as i32));
    Ok(())
}

fn task_active_count(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    vm.stack.push(Value::Int(vm.active_fiber_count() as i32));
    Ok(())
}

fn task_cpu_count(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1) as i32;
    vm.stack.push(Value::Int(cpus));
    Ok(())
}

fn channel_new(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let cap = vm.pop_i32()?;
    if cap < 0 {
        return vm.throw_exception(
            format!("Channel capacity must be non-negative, got {}", cap),
            stop_depth,
        );
    }
    let id = vm
        .heap
        .alloc(HeapObject::Channel(ChannelVal::new(cap as usize)));
    vm.stack.push(Value::Channel(id));
    Ok(())
}

fn channel_count(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let ch_id = vm.pop_channel("Channel.Count")?;
    let count = vm.heap.get_channel(ch_id).visible_count() as i32;
    vm.release_obj(ch_id)?;
    vm.stack.push(Value::Int(count));
    Ok(())
}

fn channel_capacity(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let ch_id = vm.pop_channel("Channel.Capacity")?;
    let cap = vm.heap.get_channel(ch_id).capacity as i32;
    vm.release_obj(ch_id)?;
    vm.stack.push(Value::Int(cap));
    Ok(())
}

fn channel_is_completed(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let ch_id = vm.pop_channel("Channel.IsCompleted")?;
    let closed = vm.heap.get_channel(ch_id).closed;
    vm.release_obj(ch_id)?;
    vm.stack.push(Value::Bool(closed));
    Ok(())
}

fn channel_complete(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let ch_id = vm.pop_channel("Channel.Complete")?;
    let (mut rw, mut sw) = {
        let ch = vm.heap.get_channel_mut(ch_id);
        ch.closed = true;
        (
            std::mem::take(&mut ch.recv_waiters),
            std::mem::take(&mut ch.send_waiters),
        )
    };
    while let Some(fid) = rw.pop_front() {
        vm.wake_fiber(fid)?;
    }
    while let Some(fid) = sw.pop_front() {
        vm.wake_fiber(fid)?;
    }
    vm.release_obj(ch_id)?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn channel_write(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let ch_id = vm.pop_channel("Channel.Write")?;
    let (capacity, closed, buf_len, handoff_empty) = {
        let ch = vm.heap.get_channel(ch_id);
        (ch.capacity, ch.closed, ch.buffer.len(), ch.handoff.is_none())
    };
    if closed {
        vm.release_value(val)?;
        vm.release_obj(ch_id)?;
        return vm.throw_exception("cannot write to a completed Channel", stop_depth);
    }
    if capacity == 0 {
        if vm.finalizer_depth > 0 || stop_depth > 0 {
            vm.release_value(val)?;
            vm.release_obj(ch_id)?;
            return vm.throw_exception("cannot suspend task inside a destructor", stop_depth);
        }
        let cur = vm.current_fiber;
        if handoff_empty {
            vm.heap.get_channel_mut(ch_id).handoff = Some((Some(cur), val));
            vm.wake_next_channel_waiter(ch_id, true)?;
            vm.stack.push(Value::Null);
            vm.fibers[cur].status = FiberStatus::WaitingHandoff(ch_id);
            return vm.schedule_next(stop_depth);
        } else {
            vm.heap.get_channel_mut(ch_id).send_waiters.push_back(cur);
            vm.stack.push(Value::Channel(ch_id));
            vm.stack.push(val);
            vm.rewind_current_ip();
            vm.fibers[cur].status = FiberStatus::Waiting;
            return vm.schedule_next(stop_depth);
        }
    } else if buf_len < capacity {
        vm.heap.get_channel_mut(ch_id).buffer.push_back(val);
        vm.wake_next_channel_waiter(ch_id, true)?;
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Null);
        Ok(())
    } else {
        if vm.finalizer_depth > 0 || stop_depth > 0 {
            vm.release_value(val)?;
            vm.release_obj(ch_id)?;
            return vm.throw_exception("cannot suspend task inside a destructor", stop_depth);
        }
        let cur = vm.current_fiber;
        vm.heap.get_channel_mut(ch_id).send_waiters.push_back(cur);
        vm.stack.push(Value::Channel(ch_id));
        vm.stack.push(val);
        vm.rewind_current_ip();
        vm.fibers[cur].status = FiberStatus::Waiting;
        vm.schedule_next(stop_depth)
    }
}

fn channel_try_write(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let ch_id = vm.pop_channel("Channel.TryWrite")?;
    let (capacity, closed, buf_len, handoff_empty) = {
        let ch = vm.heap.get_channel(ch_id);
        (ch.capacity, ch.closed, ch.buffer.len(), ch.handoff.is_none())
    };
    if closed {
        vm.release_value(val)?;
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Bool(false));
        return Ok(());
    }
    if capacity == 0 {
        if handoff_empty {
            let recv_fid = Vm::pop_live_waiter(
                &vm.fibers,
                &mut vm.heap.get_channel_mut(ch_id).recv_waiters,
            );
            if let Some(rfid) = recv_fid {
                vm.heap.get_channel_mut(ch_id).handoff = Some((None, val));
                vm.wake_fiber(rfid)?;
                vm.release_obj(ch_id)?;
                vm.stack.push(Value::Bool(true));
            } else {
                vm.release_value(val)?;
                vm.release_obj(ch_id)?;
                vm.stack.push(Value::Bool(false));
            }
        } else {
            vm.release_value(val)?;
            vm.release_obj(ch_id)?;
            vm.stack.push(Value::Bool(false));
        }
    } else if buf_len < capacity {
        vm.heap.get_channel_mut(ch_id).buffer.push_back(val);
        vm.wake_next_channel_waiter(ch_id, true)?;
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Bool(true));
    } else {
        vm.release_value(val)?;
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Bool(false));
    }
    Ok(())
}

fn channel_try_read(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let ch_id = vm.pop_channel("Channel.TryRead")?;
    let out = vm.channel_try_pop_ready(ch_id)?.unwrap_or(Value::Null);
    vm.release_obj(ch_id)?;
    vm.stack.push(out);
    Ok(())
}

fn channel_read(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let ch_id = vm.pop_channel("Channel.Read")?;
    if let Some(v) = vm.channel_try_pop_ready(ch_id)? {
        vm.release_obj(ch_id)?;
        vm.stack.push(v);
        Ok(())
    } else if vm.heap.get_channel(ch_id).closed {
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Null);
        Ok(())
    } else {
        if vm.finalizer_depth > 0 || stop_depth > 0 {
            vm.release_obj(ch_id)?;
            return vm.throw_exception("cannot suspend task inside a destructor", stop_depth);
        }
        let cur = vm.current_fiber;
        vm.heap.get_channel_mut(ch_id).recv_waiters.push_back(cur);
        vm.stack.push(Value::Channel(ch_id));
        vm.rewind_current_ip();
        vm.fibers[cur].status = FiberStatus::Waiting;
        vm.schedule_next(stop_depth)
    }
}

fn channel_read_timeout(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let ms = vm.pop_i32()?;
    let ch_id = vm.pop_channel("Channel.ReadTimeout")?;
    if ms < 0 {
        vm.release_obj(ch_id)?;
        return vm.throw_exception(
            format!("Channel.ReadTimeout expects non-negative milliseconds, got {}", ms),
            stop_depth,
        );
    }
    let cur = vm.current_fiber;
    if let Some(v) = vm.channel_try_pop_ready(ch_id)? {
        vm.fibers[cur].timeout_deadline = None;
        vm.release_obj(ch_id)?;
        vm.stack.push(v);
        Ok(())
    } else if vm.heap.get_channel(ch_id).closed || ms == 0 {
        vm.fibers[cur].timeout_deadline = None;
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Null);
        Ok(())
    } else if vm.fibers[cur]
        .timeout_deadline
        .is_some_and(|dl| Instant::now() >= dl)
    {
        vm.fibers[cur].timeout_deadline = None;
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Null);
        Ok(())
    } else {
        if vm.finalizer_depth > 0 || stop_depth > 0 {
            vm.release_obj(ch_id)?;
            return vm.throw_exception("cannot suspend task inside a destructor", stop_depth);
        }
        let dl = vm.fibers[cur]
            .timeout_deadline
            .unwrap_or_else(|| Instant::now() + Duration::from_millis(ms as u64));
        vm.fibers[cur].timeout_deadline = Some(dl);
        vm.heap.get_channel_mut(ch_id).recv_waiters.push_back(cur);
        vm.stack.push(Value::Channel(ch_id));
        vm.stack.push(Value::Int(ms));
        vm.rewind_current_ip();
        vm.fibers[cur].status = FiberStatus::WaitingTimeout(dl);
        vm.schedule_next(stop_depth)
    }
}

fn channel_wait_next(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let ch_id = vm.pop_channel("Channel.WaitNext")?;
    if let Some(v) = vm.channel_try_pop_ready(ch_id)? {
        let cur = vm.current_fiber;
        let old = vm.fibers[cur].foreach_chan_item.replace(v);
        if let Some(stale) = old {
            vm.release_value(stale)?;
        }
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Bool(true));
        Ok(())
    } else if vm.heap.get_channel(ch_id).closed {
        vm.release_obj(ch_id)?;
        vm.stack.push(Value::Bool(false));
        Ok(())
    } else {
        if vm.finalizer_depth > 0 || stop_depth > 0 {
            vm.release_obj(ch_id)?;
            return vm.throw_exception("cannot suspend task inside a destructor", stop_depth);
        }
        let cur = vm.current_fiber;
        vm.heap.get_channel_mut(ch_id).recv_waiters.push_back(cur);
        vm.stack.push(Value::Channel(ch_id));
        vm.rewind_current_ip();
        vm.fibers[cur].status = FiberStatus::Waiting;
        vm.schedule_next(stop_depth)
    }
}

fn channel_take_ready(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let ch_id = vm.pop_channel("Channel.TakeReady")?;
    vm.release_obj(ch_id)?;
    let cur = vm.current_fiber;
    let item = vm.fibers[cur]
        .foreach_chan_item
        .take()
        .unwrap_or(Value::Null);
    vm.stack.push(item);
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_TASK_RUN, display_name: "Task.Run", arity: 1, permission: None, handler: task_run },
    StdFnSpec { symbol: SYM_TASK_RUN_PARALLEL, display_name: "Task.RunParallel", arity: 1, permission: None, handler: task_run_parallel },
    StdFnSpec { symbol: SYM_TASK_DELAY, display_name: "Task.Delay", arity: 1, permission: None, handler: task_delay },
    StdFnSpec { symbol: SYM_TASK_YIELD, display_name: "Task.Yield", arity: 0, permission: None, handler: task_yield },
    StdFnSpec { symbol: SYM_TASK_AWAIT, display_name: "Task.Wait", arity: 1, permission: None, handler: task_await },
    StdFnSpec { symbol: SYM_TASK_IS_COMPLETED, display_name: "Task.IsCompleted", arity: 1, permission: None, handler: task_is_completed },
    StdFnSpec { symbol: SYM_TASK_IS_FAULTED, display_name: "Task.IsFaulted", arity: 1, permission: None, handler: task_is_faulted },
    StdFnSpec { symbol: SYM_TASK_WHEN_ALL, display_name: "Task.WhenAll", arity: 2, permission: None, handler: task_when_all },
    StdFnSpec { symbol: SYM_TASK_WHEN_ANY, display_name: "Task.WhenAny", arity: 1, permission: None, handler: task_when_any },
    StdFnSpec { symbol: SYM_TASK_CURRENT_ID, display_name: "Task.CurrentId", arity: 0, permission: None, handler: task_current_id },
    StdFnSpec { symbol: SYM_TASK_ACTIVE_COUNT, display_name: "Task.ActiveCount", arity: 0, permission: None, handler: task_active_count },
    StdFnSpec { symbol: SYM_TASK_CPU_COUNT, display_name: "Task.CpuCount", arity: 0, permission: None, handler: task_cpu_count },
    StdFnSpec { symbol: SYM_CHAN_NEW, display_name: "Channel.New", arity: 1, permission: None, handler: channel_new },
    StdFnSpec { symbol: SYM_CHAN_WRITE, display_name: "Channel.Write", arity: 2, permission: None, handler: channel_write },
    StdFnSpec { symbol: SYM_CHAN_TRY_WRITE, display_name: "Channel.TryWrite", arity: 2, permission: None, handler: channel_try_write },
    StdFnSpec { symbol: SYM_CHAN_READ, display_name: "Channel.Read", arity: 1, permission: None, handler: channel_read },
    StdFnSpec { symbol: SYM_CHAN_TRY_READ, display_name: "Channel.TryRead", arity: 1, permission: None, handler: channel_try_read },
    StdFnSpec { symbol: SYM_CHAN_READ_TIMEOUT, display_name: "Channel.ReadTimeout", arity: 2, permission: None, handler: channel_read_timeout },
    StdFnSpec { symbol: SYM_CHAN_COMPLETE, display_name: "Channel.Complete", arity: 1, permission: None, handler: channel_complete },
    StdFnSpec { symbol: SYM_CHAN_COUNT, display_name: "Channel.Count", arity: 1, permission: None, handler: channel_count },
    StdFnSpec { symbol: SYM_CHAN_CAPACITY, display_name: "Channel.Capacity", arity: 1, permission: None, handler: channel_capacity },
    StdFnSpec { symbol: SYM_CHAN_IS_COMPLETED, display_name: "Channel.IsCompleted", arity: 1, permission: None, handler: channel_is_completed },
    StdFnSpec { symbol: SYM_CHAN_WAIT_NEXT, display_name: "Channel.WaitNext", arity: 1, permission: None, handler: channel_wait_next },
    StdFnSpec { symbol: SYM_CHAN_TAKE_READY, display_name: "Channel.TakeReady", arity: 1, permission: None, handler: channel_take_ready },
];

const P_MS: &[StdParamSpec] = &[StdParamSpec::new("ms", StdTypeRef::Num(NumKind::Int))];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "Task", method: "Delay", params: P_MS, ret: StdTypeRef::VoidTask, symbol: SYM_TASK_DELAY },
    StdMethodSig { namespace: "Task", method: "Yield", params: &[], ret: StdTypeRef::Void, symbol: SYM_TASK_YIELD },
    StdMethodSig { namespace: "Task", method: "CurrentId", params: &[], ret: StdTypeRef::Num(NumKind::Int), symbol: SYM_TASK_CURRENT_ID },
    StdMethodSig { namespace: "Task", method: "ActiveCount", params: &[], ret: StdTypeRef::Num(NumKind::Int), symbol: SYM_TASK_ACTIVE_COUNT },
    StdMethodSig { namespace: "Task", method: "CpuCount", params: &[], ret: StdTypeRef::Num(NumKind::Int), symbol: SYM_TASK_CPU_COUNT },
];

pub struct ConcurrencyModule;
pub static MODULE: ConcurrencyModule = ConcurrencyModule;

impl StdModule for ConcurrencyModule {
    fn name(&self) -> &'static str {
        "concurrency"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Task"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
