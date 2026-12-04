use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::types::NumKind;
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_MATH_SQRT: &str = "math::Math.Sqrt";
pub const SYM_MATH_ABS_INT: &str = "math::Math.AbsInt";
pub const SYM_MATH_ABS_LONG: &str = "math::Math.AbsLong";
pub const SYM_MATH_ABS_DOUBLE: &str = "math::Math.AbsDouble";
pub const SYM_MATH_POW: &str = "math::Math.Pow";
pub const SYM_MATH_FLOOR: &str = "math::Math.Floor";
pub const SYM_MATH_CEIL: &str = "math::Math.Ceil";
pub const SYM_MATH_SIN: &str = "math::Math.Sin";
pub const SYM_MATH_COS: &str = "math::Math.Cos";
pub const SYM_MATH_TAN: &str = "math::Math.Tan";
pub const SYM_MATH_ATAN2: &str = "math::Math.Atan2";
pub const SYM_MATH_MIN_DOUBLE: &str = "math::Math.MinDouble";
pub const SYM_MATH_MAX_DOUBLE: &str = "math::Math.MaxDouble";
pub const SYM_MATH_CLAMP_DOUBLE: &str = "math::Math.ClampDouble";
pub const SYM_MATH_MIN_INT: &str = "math::Math.MinInt";
pub const SYM_MATH_MAX_INT: &str = "math::Math.MaxInt";
pub const SYM_MATH_CLAMP_INT: &str = "math::Math.ClampInt";
pub const SYM_MATH_LERP: &str = "math::Math.Lerp";

pub const SYM_MATHF_SQRT: &str = "math::MathF.Sqrt";
pub const SYM_MATHF_ABS: &str = "math::MathF.Abs";
pub const SYM_MATHF_POW: &str = "math::MathF.Pow";
pub const SYM_MATHF_FLOOR: &str = "math::MathF.Floor";
pub const SYM_MATHF_CEIL: &str = "math::MathF.Ceil";
pub const SYM_MATHF_SIN: &str = "math::MathF.Sin";
pub const SYM_MATHF_COS: &str = "math::MathF.Cos";
pub const SYM_MATHF_TAN: &str = "math::MathF.Tan";
pub const SYM_MATHF_ATAN2: &str = "math::MathF.Atan2";
pub const SYM_MATHF_MIN: &str = "math::MathF.Min";
pub const SYM_MATHF_MAX: &str = "math::MathF.Max";
pub const SYM_MATHF_CLAMP: &str = "math::MathF.Clamp";
pub const SYM_MATHF_LERP: &str = "math::MathF.Lerp";

pub const SYM_CLOCK_NOW: &str = "math::Clock.Now";

macro_rules! f64_unary {
    ($name:ident, $op:expr) => {
        fn $name(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
            let x = vm.pop_f64()?;
            vm.stack.push(Value::Double($op(x)));
            Ok(())
        }
    };
}

macro_rules! f64_binary {
    ($name:ident, $op:expr) => {
        fn $name(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
            let b = vm.pop_f64()?;
            let a = vm.pop_f64()?;
            vm.stack.push(Value::Double($op(a, b)));
            Ok(())
        }
    };
}

macro_rules! f32_unary {
    ($name:ident, $op:expr) => {
        fn $name(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
            let x = vm.pop_f32()?;
            vm.stack.push(Value::Float($op(x)));
            Ok(())
        }
    };
}

macro_rules! f32_binary {
    ($name:ident, $op:expr) => {
        fn $name(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
            let b = vm.pop_f32()?;
            let a = vm.pop_f32()?;
            vm.stack.push(Value::Float($op(a, b)));
            Ok(())
        }
    };
}

f64_unary!(math_sqrt, f64::sqrt);
f64_unary!(math_abs_double, f64::abs);
f64_unary!(math_floor, f64::floor);
f64_unary!(math_ceil, f64::ceil);
f64_unary!(math_sin, f64::sin);
f64_unary!(math_cos, f64::cos);
f64_unary!(math_tan, f64::tan);
f64_binary!(math_pow, f64::powf);
f64_binary!(math_atan2, f64::atan2);
f64_binary!(math_min_double, f64::min);
f64_binary!(math_max_double, f64::max);

f32_unary!(mathf_sqrt, f32::sqrt);
f32_unary!(mathf_abs, f32::abs);
f32_unary!(mathf_floor, f32::floor);
f32_unary!(mathf_ceil, f32::ceil);
f32_unary!(mathf_sin, f32::sin);
f32_unary!(mathf_cos, f32::cos);
f32_unary!(mathf_tan, f32::tan);
f32_binary!(mathf_pow, f32::powf);
f32_binary!(mathf_atan2, f32::atan2);
f32_binary!(mathf_min, f32::min);
f32_binary!(mathf_max, f32::max);

fn math_abs_int(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let x = vm.pop_i32()?;
    vm.stack.push(Value::Int(x.wrapping_abs()));
    Ok(())
}

fn math_abs_long(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let x = vm.pop_i64()?;
    vm.stack.push(Value::Long(x.wrapping_abs()));
    Ok(())
}

fn math_min_int(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let b = vm.pop_i32()?;
    let a = vm.pop_i32()?;
    vm.stack.push(Value::Int(a.min(b)));
    Ok(())
}

fn math_max_int(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let b = vm.pop_i32()?;
    let a = vm.pop_i32()?;
    vm.stack.push(Value::Int(a.max(b)));
    Ok(())
}

fn math_clamp_double(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let hi = vm.pop_f64()?;
    let lo = vm.pop_f64()?;
    let x = vm.pop_f64()?;
    if lo > hi {
        return vm.throw_exception("Math.Clamp: min > max", stop_depth);
    }
    let res = if x.is_nan() { x } else { x.clamp(lo, hi) };
    vm.stack.push(Value::Double(res));
    Ok(())
}

fn math_clamp_int(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let hi = vm.pop_i32()?;
    let lo = vm.pop_i32()?;
    let x = vm.pop_i32()?;
    if lo > hi {
        return vm.throw_exception("Math.Clamp: min > max", stop_depth);
    }
    vm.stack.push(Value::Int(x.clamp(lo, hi)));
    Ok(())
}

fn math_lerp(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let t = vm.pop_f64()?;
    let b = vm.pop_f64()?;
    let a = vm.pop_f64()?;
    vm.stack.push(Value::Double(a + (b - a) * t));
    Ok(())
}

fn mathf_clamp(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let hi = vm.pop_f32()?;
    let lo = vm.pop_f32()?;
    let x = vm.pop_f32()?;
    if lo > hi {
        return vm.throw_exception("MathF.Clamp: min > max", stop_depth);
    }
    let res = if x.is_nan() { x } else { x.clamp(lo, hi) };
    vm.stack.push(Value::Float(res));
    Ok(())
}

fn mathf_lerp(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let t = vm.pop_f32()?;
    let b = vm.pop_f32()?;
    let a = vm.pop_f32()?;
    vm.stack.push(Value::Float(a + (b - a) * t));
    Ok(())
}

fn clock_now(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let secs = vm.start_time.elapsed().as_secs_f64();
    vm.stack.push(Value::Double(secs));
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_MATH_SQRT, display_name: "Math.Sqrt", arity: 1, permission: None, handler: math_sqrt },
    StdFnSpec { symbol: SYM_MATH_ABS_INT, display_name: "Math.Abs(int)", arity: 1, permission: None, handler: math_abs_int },
    StdFnSpec { symbol: SYM_MATH_ABS_LONG, display_name: "Math.Abs(long)", arity: 1, permission: None, handler: math_abs_long },
    StdFnSpec { symbol: SYM_MATH_ABS_DOUBLE, display_name: "Math.Abs(double)", arity: 1, permission: None, handler: math_abs_double },
    StdFnSpec { symbol: SYM_MATH_POW, display_name: "Math.Pow", arity: 2, permission: None, handler: math_pow },
    StdFnSpec { symbol: SYM_MATH_FLOOR, display_name: "Math.Floor", arity: 1, permission: None, handler: math_floor },
    StdFnSpec { symbol: SYM_MATH_CEIL, display_name: "Math.Ceil", arity: 1, permission: None, handler: math_ceil },
    StdFnSpec { symbol: SYM_MATH_SIN, display_name: "Math.Sin", arity: 1, permission: None, handler: math_sin },
    StdFnSpec { symbol: SYM_MATH_COS, display_name: "Math.Cos", arity: 1, permission: None, handler: math_cos },
    StdFnSpec { symbol: SYM_MATH_TAN, display_name: "Math.Tan", arity: 1, permission: None, handler: math_tan },
    StdFnSpec { symbol: SYM_MATH_ATAN2, display_name: "Math.Atan2", arity: 2, permission: None, handler: math_atan2 },
    StdFnSpec { symbol: SYM_MATH_MIN_DOUBLE, display_name: "Math.Min(double)", arity: 2, permission: None, handler: math_min_double },
    StdFnSpec { symbol: SYM_MATH_MAX_DOUBLE, display_name: "Math.Max(double)", arity: 2, permission: None, handler: math_max_double },
    StdFnSpec { symbol: SYM_MATH_CLAMP_DOUBLE, display_name: "Math.Clamp(double)", arity: 3, permission: None, handler: math_clamp_double },
    StdFnSpec { symbol: SYM_MATH_MIN_INT, display_name: "Math.Min(int)", arity: 2, permission: None, handler: math_min_int },
    StdFnSpec { symbol: SYM_MATH_MAX_INT, display_name: "Math.Max(int)", arity: 2, permission: None, handler: math_max_int },
    StdFnSpec { symbol: SYM_MATH_CLAMP_INT, display_name: "Math.Clamp(int)", arity: 3, permission: None, handler: math_clamp_int },
    StdFnSpec { symbol: SYM_MATH_LERP, display_name: "Math.Lerp", arity: 3, permission: None, handler: math_lerp },
    StdFnSpec { symbol: SYM_MATHF_SQRT, display_name: "MathF.Sqrt", arity: 1, permission: None, handler: mathf_sqrt },
    StdFnSpec { symbol: SYM_MATHF_ABS, display_name: "MathF.Abs", arity: 1, permission: None, handler: mathf_abs },
    StdFnSpec { symbol: SYM_MATHF_POW, display_name: "MathF.Pow", arity: 2, permission: None, handler: mathf_pow },
    StdFnSpec { symbol: SYM_MATHF_FLOOR, display_name: "MathF.Floor", arity: 1, permission: None, handler: mathf_floor },
    StdFnSpec { symbol: SYM_MATHF_CEIL, display_name: "MathF.Ceil", arity: 1, permission: None, handler: mathf_ceil },
    StdFnSpec { symbol: SYM_MATHF_SIN, display_name: "MathF.Sin", arity: 1, permission: None, handler: mathf_sin },
    StdFnSpec { symbol: SYM_MATHF_COS, display_name: "MathF.Cos", arity: 1, permission: None, handler: mathf_cos },
    StdFnSpec { symbol: SYM_MATHF_TAN, display_name: "MathF.Tan", arity: 1, permission: None, handler: mathf_tan },
    StdFnSpec { symbol: SYM_MATHF_ATAN2, display_name: "MathF.Atan2", arity: 2, permission: None, handler: mathf_atan2 },
    StdFnSpec { symbol: SYM_MATHF_MIN, display_name: "MathF.Min", arity: 2, permission: None, handler: mathf_min },
    StdFnSpec { symbol: SYM_MATHF_MAX, display_name: "MathF.Max", arity: 2, permission: None, handler: mathf_max },
    StdFnSpec { symbol: SYM_MATHF_CLAMP, display_name: "MathF.Clamp", arity: 3, permission: None, handler: mathf_clamp },
    StdFnSpec { symbol: SYM_MATHF_LERP, display_name: "MathF.Lerp", arity: 3, permission: None, handler: mathf_lerp },
    StdFnSpec { symbol: SYM_CLOCK_NOW, display_name: "Clock.Now", arity: 0, permission: None, handler: clock_now },
];

const D: StdTypeRef = StdTypeRef::Num(NumKind::Double);
const F: StdTypeRef = StdTypeRef::Num(NumKind::Float);

const P_D1: &[StdParamSpec] = &[StdParamSpec::new("x", D)];
const P_D2: &[StdParamSpec] = &[StdParamSpec::new("a", D), StdParamSpec::new("b", D)];
const P_D3_LERP: &[StdParamSpec] = &[
    StdParamSpec::new("a", D),
    StdParamSpec::new("b", D),
    StdParamSpec::new("t", D),
];

const P_F1: &[StdParamSpec] = &[StdParamSpec::new("x", F)];
const P_F2: &[StdParamSpec] = &[StdParamSpec::new("a", F), StdParamSpec::new("b", F)];
const P_F3_CLAMP: &[StdParamSpec] = &[
    StdParamSpec::new("value", F),
    StdParamSpec::new("min", F),
    StdParamSpec::new("max", F),
];
const P_F3_LERP: &[StdParamSpec] = &[
    StdParamSpec::new("a", F),
    StdParamSpec::new("b", F),
    StdParamSpec::new("t", F),
];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "Math", method: "Sqrt", params: P_D1, ret: D, symbol: SYM_MATH_SQRT },
    StdMethodSig { namespace: "Math", method: "Floor", params: P_D1, ret: D, symbol: SYM_MATH_FLOOR },
    StdMethodSig { namespace: "Math", method: "Ceil", params: P_D1, ret: D, symbol: SYM_MATH_CEIL },
    StdMethodSig { namespace: "Math", method: "Sin", params: P_D1, ret: D, symbol: SYM_MATH_SIN },
    StdMethodSig { namespace: "Math", method: "Cos", params: P_D1, ret: D, symbol: SYM_MATH_COS },
    StdMethodSig { namespace: "Math", method: "Tan", params: P_D1, ret: D, symbol: SYM_MATH_TAN },
    StdMethodSig { namespace: "Math", method: "Pow", params: P_D2, ret: D, symbol: SYM_MATH_POW },
    StdMethodSig { namespace: "Math", method: "Atan2", params: P_D2, ret: D, symbol: SYM_MATH_ATAN2 },
    StdMethodSig { namespace: "Math", method: "Lerp", params: P_D3_LERP, ret: D, symbol: SYM_MATH_LERP },
    StdMethodSig { namespace: "MathF", method: "Sqrt", params: P_F1, ret: F, symbol: SYM_MATHF_SQRT },
    StdMethodSig { namespace: "MathF", method: "Abs", params: P_F1, ret: F, symbol: SYM_MATHF_ABS },
    StdMethodSig { namespace: "MathF", method: "Floor", params: P_F1, ret: F, symbol: SYM_MATHF_FLOOR },
    StdMethodSig { namespace: "MathF", method: "Ceil", params: P_F1, ret: F, symbol: SYM_MATHF_CEIL },
    StdMethodSig { namespace: "MathF", method: "Sin", params: P_F1, ret: F, symbol: SYM_MATHF_SIN },
    StdMethodSig { namespace: "MathF", method: "Cos", params: P_F1, ret: F, symbol: SYM_MATHF_COS },
    StdMethodSig { namespace: "MathF", method: "Tan", params: P_F1, ret: F, symbol: SYM_MATHF_TAN },
    StdMethodSig { namespace: "MathF", method: "Pow", params: P_F2, ret: F, symbol: SYM_MATHF_POW },
    StdMethodSig { namespace: "MathF", method: "Atan2", params: P_F2, ret: F, symbol: SYM_MATHF_ATAN2 },
    StdMethodSig { namespace: "MathF", method: "Min", params: P_F2, ret: F, symbol: SYM_MATHF_MIN },
    StdMethodSig { namespace: "MathF", method: "Max", params: P_F2, ret: F, symbol: SYM_MATHF_MAX },
    StdMethodSig { namespace: "MathF", method: "Clamp", params: P_F3_CLAMP, ret: F, symbol: SYM_MATHF_CLAMP },
    StdMethodSig { namespace: "MathF", method: "Lerp", params: P_F3_LERP, ret: F, symbol: SYM_MATHF_LERP },
    StdMethodSig { namespace: "Clock", method: "Now", params: &[], ret: D, symbol: SYM_CLOCK_NOW },
];

pub struct MathModule;
pub static MODULE: MathModule = MathModule;

impl StdModule for MathModule {
    fn name(&self) -> &'static str {
        "math"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Math", "MathF", "Clock"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
