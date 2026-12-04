use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::types::{NumKind, NumVal};
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_SBYTE_PARSE: &str = "parse::sbyte.Parse";
pub const SYM_BYTE_PARSE: &str = "parse::byte.Parse";
pub const SYM_SHORT_PARSE: &str = "parse::short.Parse";
pub const SYM_USHORT_PARSE: &str = "parse::ushort.Parse";
pub const SYM_INT_PARSE: &str = "parse::int.Parse";
pub const SYM_UINT_PARSE: &str = "parse::uint.Parse";
pub const SYM_LONG_PARSE: &str = "parse::long.Parse";
pub const SYM_ULONG_PARSE: &str = "parse::ulong.Parse";
pub const SYM_NINT_PARSE: &str = "parse::nint.Parse";
pub const SYM_NUINT_PARSE: &str = "parse::nuint.Parse";
pub const SYM_FLOAT_PARSE: &str = "parse::float.Parse";
pub const SYM_DOUBLE_PARSE: &str = "parse::double.Parse";
pub const SYM_BOOL_PARSE: &str = "parse::bool.Parse";

pub const SYM_SBYTE_TRY_PARSE: &str = "parse::sbyte.TryParse";
pub const SYM_BYTE_TRY_PARSE: &str = "parse::byte.TryParse";
pub const SYM_SHORT_TRY_PARSE: &str = "parse::short.TryParse";
pub const SYM_USHORT_TRY_PARSE: &str = "parse::ushort.TryParse";
pub const SYM_INT_TRY_PARSE: &str = "parse::int.TryParse";
pub const SYM_UINT_TRY_PARSE: &str = "parse::uint.TryParse";
pub const SYM_LONG_TRY_PARSE: &str = "parse::long.TryParse";
pub const SYM_ULONG_TRY_PARSE: &str = "parse::ulong.TryParse";
pub const SYM_NINT_TRY_PARSE: &str = "parse::nint.TryParse";
pub const SYM_NUINT_TRY_PARSE: &str = "parse::nuint.TryParse";
pub const SYM_FLOAT_TRY_PARSE: &str = "parse::float.TryParse";
pub const SYM_DOUBLE_TRY_PARSE: &str = "parse::double.TryParse";
pub const SYM_BOOL_TRY_PARSE: &str = "parse::bool.TryParse";

fn parse_num_str(kind: NumKind, raw: &str) -> Option<NumVal> {
    let t = raw.trim();
    match kind {
        NumKind::SByte => t.parse::<i8>().ok().map(NumVal::SByte),
        NumKind::Byte => t.parse::<u8>().ok().map(NumVal::Byte),
        NumKind::Short => t.parse::<i16>().ok().map(NumVal::Short),
        NumKind::UShort => t.parse::<u16>().ok().map(NumVal::UShort),
        NumKind::Int => t.parse::<i32>().ok().map(NumVal::Int),
        NumKind::UInt => t.parse::<u32>().ok().map(NumVal::UInt),
        NumKind::Long => t.parse::<i64>().ok().map(NumVal::Long),
        NumKind::ULong => t.parse::<u64>().ok().map(NumVal::ULong),
        NumKind::NInt => t.parse::<i64>().ok().map(NumVal::NInt),
        NumKind::NUInt => t.parse::<u64>().ok().map(NumVal::NUInt),
        NumKind::Float => t.parse::<f32>().ok().filter(|v| v.is_finite()).map(NumVal::Float),
        NumKind::Double => t.parse::<f64>().ok().filter(|v| v.is_finite()).map(NumVal::Double),
    }
}

fn parse_num_builtin(vm: &mut Vm, kind: NumKind, stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string(&format!("{}.Parse", kind.name()))?;
    match parse_num_str(kind, &s) {
        Some(nv) => {
            vm.stack.push(Value::from_num_val(nv));
            Ok(())
        }
        None => {
            let label = if kind == NumKind::Int {
                "integer"
            } else {
                kind.name()
            };
            vm.throw_exception(format!("invalid {} '{}'", label, s), stop_depth)
        }
    }
}

fn try_parse_num_builtin(vm: &mut Vm, kind: NumKind) -> Result<(), RuntimeError> {
    let ctx = format!("{}.TryParse", kind.name());
    let cid = vm.pop_cell(&ctx)?;
    let val = match vm.pop() {
        Ok(v) => v,
        Err(e) => {
            let _ = vm.release_obj(cid);
            return Err(e);
        }
    };
    let parsed: Option<NumVal> = match val {
        Value::String(ref s) => parse_num_str(kind, s),
        Value::Null => None,
        other => {
            vm.release_value(other)?;
            let _ = vm.release_obj(cid);
            return Err(vm.runtime_error(format!("expected string in {}", ctx)));
        }
    };
    let (ok, out_val) = match parsed {
        Some(nv) => (true, Value::from_num_val(nv)),
        None => (false, Value::from_num_val(NumVal::from_i128(kind, 0))),
    };
    let old = vm.heap.cell_replace(cid, out_val);
    vm.release_value(old)?;
    vm.release_obj(cid)?;
    vm.stack.push(Value::Bool(ok));
    Ok(())
}

macro_rules! num_parse_fns {
    ($pfn:ident, $tfn:ident, $kind:expr) => {
        fn $pfn(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
            parse_num_builtin(vm, $kind, stop_depth)
        }
        fn $tfn(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
            try_parse_num_builtin(vm, $kind)
        }
    };
}

num_parse_fns!(sbyte_parse, sbyte_try_parse, NumKind::SByte);
num_parse_fns!(byte_parse, byte_try_parse, NumKind::Byte);
num_parse_fns!(short_parse, short_try_parse, NumKind::Short);
num_parse_fns!(ushort_parse, ushort_try_parse, NumKind::UShort);
num_parse_fns!(int_parse, int_try_parse, NumKind::Int);
num_parse_fns!(uint_parse, uint_try_parse, NumKind::UInt);
num_parse_fns!(long_parse, long_try_parse, NumKind::Long);
num_parse_fns!(ulong_parse, ulong_try_parse, NumKind::ULong);
num_parse_fns!(nint_parse, nint_try_parse, NumKind::NInt);
num_parse_fns!(nuint_parse, nuint_try_parse, NumKind::NUInt);
num_parse_fns!(float_parse, float_try_parse, NumKind::Float);
num_parse_fns!(double_parse, double_try_parse, NumKind::Double);

fn bool_parse(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let Value::String(s) = val else {
        vm.release_value(val)?;
        return Err(vm.runtime_error("expected string in bool.Parse"));
    };
    let trimmed = s.trim();
    if trimmed.eq_ignore_ascii_case("true") {
        vm.stack.push(Value::Bool(true));
        Ok(())
    } else if trimmed.eq_ignore_ascii_case("false") {
        vm.stack.push(Value::Bool(false));
        Ok(())
    } else {
        vm.throw_exception(format!("invalid bool '{}'", s), stop_depth)
    }
}

fn bool_try_parse(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let cid = vm.pop_cell("bool.TryParse")?;
    let val = match vm.pop() {
        Ok(v) => v,
        Err(e) => {
            let _ = vm.release_obj(cid);
            return Err(e);
        }
    };
    let (ok, out_b) = match val {
        Value::String(ref s) => {
            let t = s.trim();
            if t.eq_ignore_ascii_case("true") {
                (true, true)
            } else if t.eq_ignore_ascii_case("false") {
                (true, false)
            } else {
                (false, false)
            }
        }
        Value::Null => (false, false),
        other => {
            vm.release_value(other)?;
            let _ = vm.release_obj(cid);
            return Err(vm.runtime_error("expected string in bool.TryParse"));
        }
    };
    let old = vm.heap.cell_replace(cid, Value::Bool(out_b));
    vm.release_value(old)?;
    vm.release_obj(cid)?;
    vm.stack.push(Value::Bool(ok));
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_SBYTE_PARSE, display_name: "sbyte.Parse", arity: 1, permission: None, handler: sbyte_parse },
    StdFnSpec { symbol: SYM_BYTE_PARSE, display_name: "byte.Parse", arity: 1, permission: None, handler: byte_parse },
    StdFnSpec { symbol: SYM_SHORT_PARSE, display_name: "short.Parse", arity: 1, permission: None, handler: short_parse },
    StdFnSpec { symbol: SYM_USHORT_PARSE, display_name: "ushort.Parse", arity: 1, permission: None, handler: ushort_parse },
    StdFnSpec { symbol: SYM_INT_PARSE, display_name: "int.Parse", arity: 1, permission: None, handler: int_parse },
    StdFnSpec { symbol: SYM_UINT_PARSE, display_name: "uint.Parse", arity: 1, permission: None, handler: uint_parse },
    StdFnSpec { symbol: SYM_LONG_PARSE, display_name: "long.Parse", arity: 1, permission: None, handler: long_parse },
    StdFnSpec { symbol: SYM_ULONG_PARSE, display_name: "ulong.Parse", arity: 1, permission: None, handler: ulong_parse },
    StdFnSpec { symbol: SYM_NINT_PARSE, display_name: "nint.Parse", arity: 1, permission: None, handler: nint_parse },
    StdFnSpec { symbol: SYM_NUINT_PARSE, display_name: "nuint.Parse", arity: 1, permission: None, handler: nuint_parse },
    StdFnSpec { symbol: SYM_FLOAT_PARSE, display_name: "float.Parse", arity: 1, permission: None, handler: float_parse },
    StdFnSpec { symbol: SYM_DOUBLE_PARSE, display_name: "double.Parse", arity: 1, permission: None, handler: double_parse },
    StdFnSpec { symbol: SYM_BOOL_PARSE, display_name: "bool.Parse", arity: 1, permission: None, handler: bool_parse },
    StdFnSpec { symbol: SYM_SBYTE_TRY_PARSE, display_name: "sbyte.TryParse", arity: 2, permission: None, handler: sbyte_try_parse },
    StdFnSpec { symbol: SYM_BYTE_TRY_PARSE, display_name: "byte.TryParse", arity: 2, permission: None, handler: byte_try_parse },
    StdFnSpec { symbol: SYM_SHORT_TRY_PARSE, display_name: "short.TryParse", arity: 2, permission: None, handler: short_try_parse },
    StdFnSpec { symbol: SYM_USHORT_TRY_PARSE, display_name: "ushort.TryParse", arity: 2, permission: None, handler: ushort_try_parse },
    StdFnSpec { symbol: SYM_INT_TRY_PARSE, display_name: "int.TryParse", arity: 2, permission: None, handler: int_try_parse },
    StdFnSpec { symbol: SYM_UINT_TRY_PARSE, display_name: "uint.TryParse", arity: 2, permission: None, handler: uint_try_parse },
    StdFnSpec { symbol: SYM_LONG_TRY_PARSE, display_name: "long.TryParse", arity: 2, permission: None, handler: long_try_parse },
    StdFnSpec { symbol: SYM_ULONG_TRY_PARSE, display_name: "ulong.TryParse", arity: 2, permission: None, handler: ulong_try_parse },
    StdFnSpec { symbol: SYM_NINT_TRY_PARSE, display_name: "nint.TryParse", arity: 2, permission: None, handler: nint_try_parse },
    StdFnSpec { symbol: SYM_NUINT_TRY_PARSE, display_name: "nuint.TryParse", arity: 2, permission: None, handler: nuint_try_parse },
    StdFnSpec { symbol: SYM_FLOAT_TRY_PARSE, display_name: "float.TryParse", arity: 2, permission: None, handler: float_try_parse },
    StdFnSpec { symbol: SYM_DOUBLE_TRY_PARSE, display_name: "double.TryParse", arity: 2, permission: None, handler: double_try_parse },
    StdFnSpec { symbol: SYM_BOOL_TRY_PARSE, display_name: "bool.TryParse", arity: 2, permission: None, handler: bool_try_parse },
];

const P_STR: &[StdParamSpec] = &[StdParamSpec::new("s", StdTypeRef::String)];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "sbyte", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::SByte), symbol: SYM_SBYTE_PARSE },
    StdMethodSig { namespace: "byte", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::Byte), symbol: SYM_BYTE_PARSE },
    StdMethodSig { namespace: "short", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::Short), symbol: SYM_SHORT_PARSE },
    StdMethodSig { namespace: "ushort", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::UShort), symbol: SYM_USHORT_PARSE },
    StdMethodSig { namespace: "int", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::Int), symbol: SYM_INT_PARSE },
    StdMethodSig { namespace: "uint", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::UInt), symbol: SYM_UINT_PARSE },
    StdMethodSig { namespace: "long", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::Long), symbol: SYM_LONG_PARSE },
    StdMethodSig { namespace: "ulong", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::ULong), symbol: SYM_ULONG_PARSE },
    StdMethodSig { namespace: "nint", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::NInt), symbol: SYM_NINT_PARSE },
    StdMethodSig { namespace: "nuint", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::NUInt), symbol: SYM_NUINT_PARSE },
    StdMethodSig { namespace: "float", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::Float), symbol: SYM_FLOAT_PARSE },
    StdMethodSig { namespace: "double", method: "Parse", params: P_STR, ret: StdTypeRef::Num(NumKind::Double), symbol: SYM_DOUBLE_PARSE },
    StdMethodSig { namespace: "bool", method: "Parse", params: P_STR, ret: StdTypeRef::Bool, symbol: SYM_BOOL_PARSE },
];

pub struct ParseModule;
pub static MODULE: ParseModule = ParseModule;

impl StdModule for ParseModule {
    fn name(&self) -> &'static str {
        "parse"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &[
            "sbyte", "byte", "short", "ushort", "int", "uint", "long", "ulong", "nint", "nuint",
            "float", "double", "bool",
        ]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
