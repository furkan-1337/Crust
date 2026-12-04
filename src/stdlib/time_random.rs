use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::concurrency::FiberStatus;
use crate::std_ext::Rng64;
use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::types::{NumKind, NumVal};
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_TIME_UNIX_MILLIS: &str = "time_random::Time.UnixMillis";
pub const SYM_TIME_UNIX_SECONDS: &str = "time_random::Time.UnixSeconds";
pub const SYM_TIME_SLEEP_MS: &str = "time_random::Time.SleepMs";
pub const SYM_RANDOM_SEED: &str = "time_random::Random.Seed";
pub const SYM_RANDOM_NEXT_INT: &str = "time_random::Random.NextInt";
pub const SYM_RANDOM_NEXT_DOUBLE: &str = "time_random::Random.NextDouble";

fn time_unix_millis(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    vm.stack.push(Value::Long(ms));
    Ok(())
}

fn time_unix_seconds(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    vm.stack.push(Value::Double(secs));
    Ok(())
}

fn time_sleep_ms(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let ms = vm.pop_i32()?;
    if ms < 0 {
        return vm.throw_exception(
            format!("Time.SleepMs expects non-negative milliseconds, got {}", ms),
            stop_depth,
        );
    }
    if ms > 0
        && vm.finalizer_depth == 0
        && stop_depth == 0
        && (vm.active_fiber_count() > 1
            || !vm.pending_workers.is_empty()
            || !vm.timer_tasks.is_empty())
    {
        let cur = vm.current_fiber;
        vm.stack.push(Value::Null);
        vm.fibers[cur].status =
            FiberStatus::Sleeping(Instant::now() + Duration::from_millis(ms as u64));
        return vm.schedule_next(stop_depth);
    }
    if ms > 0 {
        std::thread::sleep(Duration::from_millis(ms as u64));
    }
    vm.stack.push(Value::Null);
    Ok(())
}

fn random_seed(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let seed_nv = vm.pop_num(NumKind::ULong)?;
    let NumVal::ULong(seed) = seed_nv else {
        unreachable!();
    };
    vm.rng = Rng64::new_seeded(seed);
    vm.stack.push(Value::Null);
    Ok(())
}

fn random_next_int(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let max = vm.pop_i32()?;
    let min = vm.pop_i32()?;
    match vm.rng.next_i32_range(min, max) {
        Ok(v) => {
            vm.stack.push(Value::Int(v));
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn random_next_double(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let v = vm.rng.next_f64();
    vm.stack.push(Value::Double(v));
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_TIME_UNIX_MILLIS, display_name: "Time.UnixMillis", arity: 0, permission: None, handler: time_unix_millis },
    StdFnSpec { symbol: SYM_TIME_UNIX_SECONDS, display_name: "Time.UnixSeconds", arity: 0, permission: None, handler: time_unix_seconds },
    StdFnSpec { symbol: SYM_TIME_SLEEP_MS, display_name: "Time.SleepMs", arity: 1, permission: None, handler: time_sleep_ms },
    StdFnSpec { symbol: SYM_RANDOM_SEED, display_name: "Random.Seed", arity: 1, permission: None, handler: random_seed },
    StdFnSpec { symbol: SYM_RANDOM_NEXT_INT, display_name: "Random.NextInt", arity: 2, permission: None, handler: random_next_int },
    StdFnSpec { symbol: SYM_RANDOM_NEXT_DOUBLE, display_name: "Random.NextDouble", arity: 0, permission: None, handler: random_next_double },
];

const P_MS: &[StdParamSpec] = &[StdParamSpec::new("ms", StdTypeRef::Num(NumKind::Int))];
const P_MIN_MAX: &[StdParamSpec] = &[
    StdParamSpec::new("min", StdTypeRef::Num(NumKind::Int)),
    StdParamSpec::new("max", StdTypeRef::Num(NumKind::Int)),
];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "Time", method: "UnixMillis", params: &[], ret: StdTypeRef::Num(NumKind::Long), symbol: SYM_TIME_UNIX_MILLIS },
    StdMethodSig { namespace: "Time", method: "UnixSeconds", params: &[], ret: StdTypeRef::Num(NumKind::Double), symbol: SYM_TIME_UNIX_SECONDS },
    StdMethodSig { namespace: "Time", method: "SleepMs", params: P_MS, ret: StdTypeRef::Void, symbol: SYM_TIME_SLEEP_MS },
    StdMethodSig { namespace: "Random", method: "NextInt", params: P_MIN_MAX, ret: StdTypeRef::Num(NumKind::Int), symbol: SYM_RANDOM_NEXT_INT },
    StdMethodSig { namespace: "Random", method: "NextDouble", params: &[], ret: StdTypeRef::Num(NumKind::Double), symbol: SYM_RANDOM_NEXT_DOUBLE },
];

pub struct TimeRandomModule;
pub static MODULE: TimeRandomModule = TimeRandomModule;

impl StdModule for TimeRandomModule {
    fn name(&self) -> &'static str {
        "time_random"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Time", "Random"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
