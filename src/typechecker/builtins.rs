use super::*;
use super::fn_ctx::*;

impl<'a> FnChecker<'a> {
    pub(super) fn is_unsuffixed_int_literal(expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Int(_, IntSuffix::None) => true,
            ExprKind::Unary {
                op: UnaryOp::Neg | UnaryOp::Plus,
                expr: inner,
            } => Self::is_unsuffixed_int_literal(inner),
            _ => false,
        }
    }

    pub(super) fn fits_math_int(&self, raw: &Expr, checked: &TypedExpr) -> bool {
        if Self::is_unsuffixed_int_literal(raw) {
            self.try_check_literal_for_num(raw, NumKind::Int)
                .ok()
                .flatten()
                .is_some()
        } else {
            matches!(
                checked.ty,
                Type::SByte | Type::Byte | Type::Short | Type::UShort | Type::Int
            )
        }
    }

    pub(super) fn check_builtin_call(
        &mut self,
        ns: &str,
        method: &str,
        raw_args: &[CallArg],
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if method == "TryParse" {
            let try_spec = match ns {
                "sbyte" => Some((crate::stdlib::parse::SYM_SBYTE_TRY_PARSE, Type::SByte)),
                "byte" => Some((crate::stdlib::parse::SYM_BYTE_TRY_PARSE, Type::Byte)),
                "short" => Some((crate::stdlib::parse::SYM_SHORT_TRY_PARSE, Type::Short)),
                "ushort" => Some((crate::stdlib::parse::SYM_USHORT_TRY_PARSE, Type::UShort)),
                "int" => Some((crate::stdlib::parse::SYM_INT_TRY_PARSE, Type::Int)),
                "uint" => Some((crate::stdlib::parse::SYM_UINT_TRY_PARSE, Type::UInt)),
                "long" => Some((crate::stdlib::parse::SYM_LONG_TRY_PARSE, Type::Long)),
                "ulong" => Some((crate::stdlib::parse::SYM_ULONG_TRY_PARSE, Type::ULong)),
                "nint" => Some((crate::stdlib::parse::SYM_NINT_TRY_PARSE, Type::NInt)),
                "nuint" => Some((crate::stdlib::parse::SYM_NUINT_TRY_PARSE, Type::NUInt)),
                "float" => Some((crate::stdlib::parse::SYM_FLOAT_TRY_PARSE, Type::Float)),
                "double" => Some((crate::stdlib::parse::SYM_DOUBLE_TRY_PARSE, Type::Double)),
                "bool" => Some((crate::stdlib::parse::SYM_BOOL_TRY_PARSE, Type::Bool)),
                _ => None,
            };
            if let Some((symbol, prim_ty)) = try_spec {
                if raw_args.len() != 2 {
                    return Err(Diagnostic::new(
                        "type",
                        format!("{}.TryParse expects 2 arguments (string, out {})", ns, ns),
                        span,
                    ));
                }
                for a in raw_args {
                    if let Some(ref aname) = a.name {
                        return Err(Diagnostic::new(
                            "type",
                            format!("named argument '{}:' is not supported on this call", aname),
                            a.span,
                        ));
                    }
                }
                if raw_args[0].pass_mode != ParamPassMode::Value || raw_args[0].out_decl.is_some()
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "first argument of '{}.TryParse' cannot use 'ref', 'in', or 'out'",
                            ns
                        ),
                        raw_args[0].span,
                    ));
                }
                let str_expr = self.check_expr_expect(&raw_args[0].value, &Type::String)?;
                let (cell_expr, wb_opt) =
                    self.prepare_byref_arg(&raw_args[1], ParamPassMode::Out, &prim_ty)?;
                let mut call_args = Vec::with_capacity(2);
                let mut writebacks = Vec::new();
                if let Some(mut wb) = wb_opt {
                    let s_name = format!("$tp_s_{}", self.next_temp_id());
                    let s_decl = TypedStmt::LocalDecl {
                        name: s_name.clone(),
                        ty: Type::String,
                        is_const: true,
                        is_weak: false,
                        effectively_immutable: true,
                        init: Some(str_expr),
                    };
                    let mut new_setup = vec![s_decl];
                    new_setup.append(&mut wb.setup_stmts);
                    wb.setup_stmts = new_setup;
                    call_args.push(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: s_name,
                            is_weak: false,
                        },
                        Type::String,
                        span,
                    ));
                    call_args.push(cell_expr);
                    writebacks.push(wb);
                } else {
                    call_args.push(str_expr);
                    call_args.push(cell_expr);
                }
                let call_expr = TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol,
                        args: call_args,
                    },
                    Type::Bool,
                    span,
                );
                return Ok(self.wrap_call_with_writebacks(call_expr, writebacks));
            }
        }
        if let Some(res) = self.try_check_std_static_call(ns, method, raw_args, span)? {
            return Ok(res);
        }
        let pos_args = self.extract_positional_args(raw_args)?;
        let args = pos_args.as_slice();

        match (ns, method) {
            ("Console", "WriteLine") => {
                if args.is_empty() {
                    Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::console::SYM_WRITE_LINE_EMPTY,
                            args: Vec::new(),
                        },
                        Type::Void,
                        span,
                    ))
                } else if args.len() == 1 {
                    let val = self.check_expr(&args[0])?;
                    if val.ty == Type::Void {
                        return Err(Diagnostic::new(
                            "type",
                            "cannot pass 'void' to Console.WriteLine",
                            args[0].span,
                        ));
                    }
                    Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::console::SYM_WRITE_LINE,
                            args: vec![val],
                        },
                        Type::Void,
                        span,
                    ))
                } else {
                    Err(Diagnostic::new(
                        "type",
                        "Console.WriteLine expects 0 or 1 argument",
                        span,
                    ))
                }
            }
            ("Console", "Write") => {
                if args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "Console.Write expects 1 argument",
                        span,
                    ));
                }
                let val = self.check_expr(&args[0])?;
                if val.ty == Type::Void {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot pass 'void' to Console.Write",
                        args[0].span,
                    ));
                }
                Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::console::SYM_WRITE,
                        args: vec![val],
                    },
                    Type::Void,
                    span,
                ))
            }
            ("Math", "Abs") => {
                if args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "Math.Abs expects 1 numeric argument",
                        span,
                    ));
                }
                let val = self.check_expr(&args[0])?;
                if Self::is_unsuffixed_int_literal(&args[0]) {
                    if self.fits_math_int(&args[0], &val) {
                        let iv = self.check_expr_expect(&args[0], &Type::Int)?;
                        return Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::math::SYM_MATH_ABS_INT,
                                args: vec![iv],
                            },
                            Type::Int,
                            span,
                        ));
                    }
                    if let Ok(Some(lv)) = self.try_check_literal_for_num(&args[0], NumKind::Long) {
                        return Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::math::SYM_MATH_ABS_LONG,
                                args: vec![lv],
                            },
                            Type::Long,
                            span,
                        ));
                    }
                    let dv = self.check_expr_expect(&args[0], &Type::Double)?;
                    return Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::math::SYM_MATH_ABS_DOUBLE,
                            args: vec![dv],
                        },
                        Type::Double,
                        span,
                    ));
                }
                match val.ty {
                    Type::SByte | Type::Byte | Type::Short | Type::UShort | Type::Int => {
                        let iv = self.coerce_assignable(val, &Type::Int, args[0].span)?;
                        Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::math::SYM_MATH_ABS_INT,
                                args: vec![iv],
                            },
                            Type::Int,
                            span,
                        ))
                    }
                    Type::UInt | Type::Long => {
                        let lv = self.coerce_assignable(val, &Type::Long, args[0].span)?;
                        Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::math::SYM_MATH_ABS_LONG,
                                args: vec![lv],
                            },
                            Type::Long,
                            span,
                        ))
                    }
                    Type::NInt => {
                        let lv = TypedExpr::new(
                            TypedExprKind::CastNum {
                                expr: Box::new(val),
                                from: NumKind::NInt,
                                to: NumKind::Long,
                            },
                            Type::Long,
                            args[0].span,
                        );
                        Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::math::SYM_MATH_ABS_LONG,
                                args: vec![lv],
                            },
                            Type::Long,
                            span,
                        ))
                    }
                    Type::Float | Type::Double => {
                        let dv = self.coerce_assignable(val, &Type::Double, args[0].span)?;
                        Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::math::SYM_MATH_ABS_DOUBLE,
                                args: vec![dv],
                            },
                            Type::Double,
                            span,
                        ))
                    }
                    _ => Err(Diagnostic::new(
                        "type",
                        format!(
                            "Math.Abs does not support argument type '{}'",
                            self.fmt_ty(&val.ty)
                        ),
                        args[0].span,
                    )),
                }
            }
            ("Math", "Min" | "Max") => {
                if args.len() != 2 {
                    return Err(Diagnostic::new(
                        "type",
                        format!("Math.{} expects 2 arguments", method),
                        span,
                    ));
                }
                let ca = self.check_expr(&args[0])?;
                let cb = self.check_expr(&args[1])?;
                if self.fits_math_int(&args[0], &ca) && self.fits_math_int(&args[1], &cb) {
                    let a = self.check_expr_expect(&args[0], &Type::Int)?;
                    let b = self.check_expr_expect(&args[1], &Type::Int)?;
                    let symbol = if method == "Min" {
                        crate::stdlib::math::SYM_MATH_MIN_INT
                    } else {
                        crate::stdlib::math::SYM_MATH_MAX_INT
                    };
                    Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol,
                            args: vec![a, b],
                        },
                        Type::Int,
                        span,
                    ))
                } else {
                    let a = self.check_expr_expect(&args[0], &Type::Double)?;
                    let b = self.check_expr_expect(&args[1], &Type::Double)?;
                    let symbol = if method == "Min" {
                        crate::stdlib::math::SYM_MATH_MIN_DOUBLE
                    } else {
                        crate::stdlib::math::SYM_MATH_MAX_DOUBLE
                    };
                    Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol,
                            args: vec![a, b],
                        },
                        Type::Double,
                        span,
                    ))
                }
            }
            ("Math", "Clamp") => {
                if args.len() != 3 {
                    return Err(Diagnostic::new(
                        "type",
                        "Math.Clamp expects 3 arguments",
                        span,
                    ));
                }
                let ca = self.check_expr(&args[0])?;
                let cb = self.check_expr(&args[1])?;
                let cc = self.check_expr(&args[2])?;
                if self.fits_math_int(&args[0], &ca)
                    && self.fits_math_int(&args[1], &cb)
                    && self.fits_math_int(&args[2], &cc)
                {
                    let a = self.check_expr_expect(&args[0], &Type::Int)?;
                    let b = self.check_expr_expect(&args[1], &Type::Int)?;
                    let c = self.check_expr_expect(&args[2], &Type::Int)?;
                    Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::math::SYM_MATH_CLAMP_INT,
                            args: vec![a, b, c],
                        },
                        Type::Int,
                        span,
                    ))
                } else {
                    let a = self.check_expr_expect(&args[0], &Type::Double)?;
                    let b = self.check_expr_expect(&args[1], &Type::Double)?;
                    let c = self.check_expr_expect(&args[2], &Type::Double)?;
                    Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::math::SYM_MATH_CLAMP_DOUBLE,
                            args: vec![a, b, c],
                        },
                        Type::Double,
                        span,
                    ))
                }
            }
            ("Memory", "ToBytes") => {
                if args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "Memory.ToBytes expects 1 argument",
                        span,
                    ));
                }
                let val = self.check_expr(&args[0])?;
                if !self.is_blittable_or_primitive(&val.ty) {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "Memory.ToBytes only supports numeric primitives, 'bool', or [Layout(C)]/[Layout(Packed)] structs, found '{}'",
                            self.fmt_ty(&val.ty)
                        ),
                        args[0].span,
                    ));
                }
                Ok(TypedExpr::new(
                    TypedExprKind::MemoryToBytes(Box::new(val)),
                    Type::Array(Box::new(Type::Byte)),
                    span,
                ))
            }
            ("Random", "Seed") => {
                if args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "Random.Seed expects 1 integer argument",
                        span,
                    ));
                }
                let raw_seed = self.check_expr(&args[0])?;
                let seed_arg = if raw_seed.ty == Type::ULong {
                    raw_seed
                } else if raw_seed.ty.is_integer() {
                    let nk = raw_seed.ty.num_kind().unwrap();
                    TypedExpr::new(
                        TypedExprKind::CastNum {
                            expr: Box::new(raw_seed),
                            from: nk,
                            to: NumKind::ULong,
                        },
                        Type::ULong,
                        args[0].span,
                    )
                } else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "Random.Seed expects integer seed, found '{}'",
                            self.fmt_ty(&raw_seed.ty)
                        ),
                        args[0].span,
                    ));
                };
                Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::time_random::SYM_RANDOM_SEED,
                        args: vec![seed_arg],
                    },
                    Type::Void,
                    span,
                ))
            }
            ("Task", "Run" | "RunParallel") => {
                if args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        format!("Task.{} expects 1 zero-parameter function argument", method),
                        span,
                    ));
                }
                let checked_fn = self.check_expr(&args[0])?;
                let Type::Func { params, return_ty } = checked_fn.ty.clone() else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "Task.{} expects a function (Action or Func<T>), found '{}'",
                            method,
                            self.fmt_ty(&checked_fn.ty)
                        ),
                        args[0].span,
                    ));
                };
                if !params.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "Task.{} expects a 0-parameter function (Action or Func<T>), found '{}'",
                            method,
                            self.fmt_ty(&checked_fn.ty)
                        ),
                        args[0].span,
                    ));
                }
                let symbol = if method == "Run" {
                    crate::stdlib::concurrency::SYM_TASK_RUN
                } else {
                    crate::stdlib::concurrency::SYM_TASK_RUN_PARALLEL
                };
                Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol,
                        args: vec![checked_fn],
                    },
                    Type::Task(return_ty),
                    span,
                ))
            }
            ("Task", "WhenAll") => {
                if args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "Task.WhenAll expects at least 1 Task argument (or a Task<T>[] / List<Task<T>>)",
                        span,
                    ));
                }
                let (arr_expr, inner_ty) = if args.len() == 1 {
                    let first = self.check_expr(&args[0])?;
                    match first.ty.clone() {
                        Type::Array(elem) => match *elem {
                            Type::Task(inner) => (first, *inner),
                            _ => {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "Task.WhenAll expects Task<T>[], found '{}'",
                                        self.fmt_ty(&first.ty)
                                    ),
                                    args[0].span,
                                ));
                            }
                        },
                        Type::List(elem) => match *elem {
                            Type::Task(inner) => {
                                let arr_ty = Type::Array(Box::new(Type::Task(inner.clone())));
                                let conv = TypedExpr::new(
                                    TypedExprKind::CallStd {
                                        symbol: crate::stdlib::collections::SYM_LIST_TO_ARRAY,
                                        args: vec![first],
                                    },
                                    arr_ty,
                                    span,
                                );
                                (conv, *inner)
                            }
                            _ => {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "Task.WhenAll expects List<Task<T>>, found '{}'",
                                        self.fmt_ty(&first.ty)
                                    ),
                                    args[0].span,
                                ));
                            }
                        },
                        Type::Task(inner) => {
                            let elem_ty = Type::Task(inner.clone());
                            let arr = TypedExpr::new(
                                TypedExprKind::ArrayLit {
                                    elem_ty: elem_ty.clone(),
                                    elements: vec![first],
                                },
                                Type::Array(Box::new(elem_ty)),
                                span,
                            );
                            (arr, *inner)
                        }
                        other => {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "Task.WhenAll expects Task<T>, Task<T>[], or List<Task<T>>, found '{}'",
                                    self.fmt_ty(&other)
                                ),
                                args[0].span,
                            ));
                        }
                    }
                } else {
                    let first = self.check_expr(&args[0])?;
                    let Type::Task(inner) = first.ty.clone() else {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "Task.WhenAll expects Task<T> arguments, found '{}'",
                                self.fmt_ty(&first.ty)
                            ),
                            args[0].span,
                        ));
                    };
                    let expected_task_ty = first.ty.clone();
                    let mut checked = Vec::with_capacity(args.len());
                    checked.push(first);
                    for arg in &args[1..] {
                        checked.push(self.check_expr_expect(arg, &expected_task_ty)?);
                    }
                    let arr = TypedExpr::new(
                        TypedExprKind::ArrayLit {
                            elem_ty: expected_task_ty.clone(),
                            elements: checked,
                        },
                        Type::Array(Box::new(expected_task_ty)),
                        span,
                    );
                    (arr, *inner)
                };
                let is_void = inner_ty == Type::Void;
                let ret_ty = if is_void {
                    Type::Task(Box::new(Type::Void))
                } else {
                    Type::Task(Box::new(Type::Array(Box::new(inner_ty))))
                };
                Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::concurrency::SYM_TASK_WHEN_ALL,
                        args: vec![
                            arr_expr,
                            TypedExpr::new(TypedExprKind::Bool(is_void), Type::Bool, span),
                        ],
                    },
                    ret_ty,
                    span,
                ))
            }
            ("Task", "WhenAny") => {
                if args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "Task.WhenAny expects at least 1 Task argument (or a Task array/List)",
                        span,
                    ));
                }
                let arr_expr = if args.len() == 1 {
                    if let ExprKind::ArrayLit(elems) = &args[0].kind {
                        if elems.is_empty() {
                            return Err(Diagnostic::new(
                                "type",
                                "Task.WhenAny array literal cannot be empty",
                                args[0].span,
                            ));
                        }
                        let mut checked = Vec::with_capacity(elems.len());
                        for el in elems {
                            let c = self.check_expr(el)?;
                            if !matches!(c.ty, Type::Task(_)) {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "Task.WhenAny expects Task<T> elements, found '{}'",
                                        self.fmt_ty(&c.ty)
                                    ),
                                    el.span,
                                ));
                            }
                            checked.push(c);
                        }
                        let elem_ty = Type::Task(Box::new(Type::Void));
                        TypedExpr::new(
                            TypedExprKind::ArrayLit {
                                elem_ty: elem_ty.clone(),
                                elements: checked,
                            },
                            Type::Array(Box::new(elem_ty)),
                            span,
                        )
                    } else {
                        let first = self.check_expr(&args[0])?;
                        match first.ty.clone() {
                            Type::Array(elem) if matches!(elem.as_ref(), Type::Task(_)) => first,
                            Type::List(elem) if matches!(elem.as_ref(), Type::Task(_)) => {
                                TypedExpr::new(
                                    TypedExprKind::CallStd {
                                        symbol: crate::stdlib::collections::SYM_LIST_TO_ARRAY,
                                        args: vec![first],
                                    },
                                    Type::Array(elem),
                                    span,
                                )
                            }
                            Type::Task(_) => {
                                let elem_ty = Type::Task(Box::new(Type::Void));
                                TypedExpr::new(
                                    TypedExprKind::ArrayLit {
                                        elem_ty: elem_ty.clone(),
                                        elements: vec![first],
                                    },
                                    Type::Array(Box::new(elem_ty)),
                                    span,
                                )
                            }
                            other => {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "Task.WhenAny expects Task<T>, Task<T>[], or List<Task<T>>, found '{}'",
                                        self.fmt_ty(&other)
                                    ),
                                    args[0].span,
                                ));
                            }
                        }
                    }
                } else {
                    let mut checked = Vec::with_capacity(args.len());
                    for arg in args {
                        let c = self.check_expr(arg)?;
                        if !matches!(c.ty, Type::Task(_)) {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "Task.WhenAny expects Task<T> arguments, found '{}'",
                                    self.fmt_ty(&c.ty)
                                ),
                                arg.span,
                            ));
                        }
                        checked.push(c);
                    }
                    let elem_ty = Type::Task(Box::new(Type::Void));
                    TypedExpr::new(
                        TypedExprKind::ArrayLit {
                            elem_ty: elem_ty.clone(),
                            elements: checked,
                        },
                        Type::Array(Box::new(elem_ty)),
                        span,
                    )
                };
                Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::concurrency::SYM_TASK_WHEN_ANY,
                        args: vec![arr_expr],
                    },
                    Type::Task(Box::new(Type::Int)),
                    span,
                ))
            }
            ("Ffi", "PinCallback") => {
                if args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "Ffi.PinCallback expects 1 delegate argument (Func<...> or Action<...>)",
                        span,
                    ));
                }
                let checked = self.check_expr(&args[0])?;
                let Type::Func { params, return_ty } = &checked.ty else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "Ffi.PinCallback expects a Func or Action delegate, found '{}'",
                            self.fmt_ty(&checked.ty)
                        ),
                        args[0].span,
                    ));
                };
                let sig_id = super::ffi::intern_callback_sig(
                    self.env,
                    params,
                    return_ty,
                    FfiCharSet::Utf8,
                    span,
                )?;
                Ok(TypedExpr::new(
                    TypedExprKind::PinCallback {
                        sig_id,
                        func: Box::new(checked),
                    },
                    Type::FfiCallback,
                    span,
                ))
            }
            _ => Err(Diagnostic::new(
                "type",
                format!("unknown built-in method '{}.{}'", ns, method),
                span,
            )),
        }
    }

    fn std_type_ref_to_type(
        &self,
        r: crate::stdlib::StdTypeRef,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        use crate::stdlib::StdTypeRef;
        Ok(match r {
            StdTypeRef::Void => Type::Void,
            StdTypeRef::Bool => Type::Bool,
            StdTypeRef::String => Type::String,
            StdTypeRef::Num(nk) => Type::from_num_kind(nk),
            StdTypeRef::ByteArray => Type::Array(Box::new(Type::Byte)),
            StdTypeRef::StringArray => Type::Array(Box::new(Type::String)),
            StdTypeRef::IntArray => Type::Array(Box::new(Type::Int)),
            StdTypeRef::DoubleArray => Type::Array(Box::new(Type::Double)),
            StdTypeRef::Json => Type::Json,
            StdTypeRef::ReadOnlyByteSpan => Type::SpanView {
                elem: Box::new(Type::Byte),
                readonly: true,
            },
            StdTypeRef::NullableString => Type::nullable(Type::String),
            StdTypeRef::NullableJson => Type::nullable(Type::Json),
            StdTypeRef::VoidTask => Type::Task(Box::new(Type::Void)),
            StdTypeRef::Class(name) => {
                if let Some(&cid) = self.env.class_map.get(name) {
                    Type::Class(cid)
                } else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("unknown stdlib class '{}'", name),
                        span,
                    ));
                }
            }
            StdTypeRef::Resource(name) => {
                return Err(Diagnostic::new(
                    "type",
                    format!("unsupported stdlib resource type '{}'", name),
                    span,
                ));
            }
            StdTypeRef::Any => {
                return Err(Diagnostic::new(
                    "type",
                    "unsupported stdlib 'Any' type in static signature",
                    span,
                ));
            }
        })
    }

    fn std_default_to_typed(
        d: crate::stdlib::StdDefaultVal,
        ty: &Type,
        span: Span,
    ) -> TypedExpr {
        use crate::stdlib::StdDefaultVal;
        match d {
            StdDefaultVal::Bool(b) => TypedExpr::new(TypedExprKind::Bool(b), Type::Bool, span),
            StdDefaultVal::Int(v) => {
                TypedExpr::new(TypedExprKind::Num(NumVal::Int(v)), Type::Int, span)
            }
            StdDefaultVal::Long(v) => {
                TypedExpr::new(TypedExprKind::Num(NumVal::Long(v)), Type::Long, span)
            }
            StdDefaultVal::Float(v) => {
                TypedExpr::new(TypedExprKind::Num(NumVal::Float(v)), Type::Float, span)
            }
            StdDefaultVal::Double(v) => {
                TypedExpr::new(TypedExprKind::Num(NumVal::Double(v)), Type::Double, span)
            }
            StdDefaultVal::Str(s) => {
                TypedExpr::new(TypedExprKind::String(s.to_string()), Type::String, span)
            }
            StdDefaultVal::Null => TypedExpr::new(TypedExprKind::Null, ty.clone(), span),
        }
    }

    fn try_check_std_static_call(
        &mut self,
        ns: &str,
        method: &str,
        raw_args: &[CallArg],
        span: Span,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        let overloads = crate::stdlib::global_registry().static_overloads(ns, method);
        if overloads.is_empty() {
            return Ok(None);
        }
        let mut candidate_params: Vec<Vec<ParamInfo>> = Vec::with_capacity(overloads.len());
        let mut candidate_default_vecs: Vec<Vec<Option<TypedExpr>>> =
            Vec::with_capacity(overloads.len());
        let mut candidate_rets: Vec<Type> = Vec::with_capacity(overloads.len());

        for sig in overloads {
            let mut params = Vec::with_capacity(sig.params.len());
            let mut defaults = Vec::with_capacity(sig.params.len());
            for p in sig.params {
                let pty = self.std_type_ref_to_type(p.ty, span)?;
                let def_expr = p.default.map(|d| Self::std_default_to_typed(d, &pty, span));
                params.push(ParamInfo {
                    name: p.name.to_string(),
                    ty: pty,
                    has_default: p.default.is_some(),
                    is_params: false,
                    pass_mode: ParamPassMode::Value,
                });
                defaults.push(def_expr);
            }
            let ret_ty = self.std_type_ref_to_type(sig.ret, span)?;
            candidate_params.push(params);
            candidate_default_vecs.push(defaults);
            candidate_rets.push(ret_ty);
        }

        let def_refs: Vec<Option<&[Option<TypedExpr>]>> = candidate_default_vecs
            .iter()
            .map(|v| {
                if v.iter().any(Option::is_some) {
                    Some(v.as_slice())
                } else {
                    None
                }
            })
            .collect();
        let callee_name = format!("{}.{}", ns, method);
        let (chosen_idx, checked_args, writebacks) = self.resolve_candidate_list(
            &candidate_params,
            &def_refs,
            raw_args,
            &callee_name,
            span,
        )?;
        let call_expr = TypedExpr::new(
            TypedExprKind::CallStd {
                symbol: overloads[chosen_idx].symbol,
                args: checked_args,
            },
            candidate_rets[chosen_idx].clone(),
            span,
        );
        Ok(Some(self.wrap_call_with_writebacks(call_expr, writebacks)))
    }
}

pub(super) fn extract_path_and_type_args(expr: &Expr) -> Option<(Vec<String>, &[TypeExpr])> {
    match &expr.kind {
        ExprKind::Ident(s) => Some((vec![s.clone()], &[])),
        ExprKind::Member { object, name } => {
            let (mut path, targs) = extract_path_and_type_args(object)?;
            if !targs.is_empty() {
                return None;
            }
            path.push(name.clone());
            Some((path, &[]))
        }
        ExprKind::TypeApply { target, type_args } => {
            let (path, inner_targs) = extract_path_and_type_args(target)?;
            if !inner_targs.is_empty() {
                return None;
            }
            Some((path, type_args.as_slice()))
        }
        _ => None,
    }
}

pub(super) fn coerce_block_returns(stmts: &mut [TypedStmt], target: &Type) {
    let Some(target_nk) = target.num_kind() else {
        return;
    };
    for s in stmts {
        match s {
            TypedStmt::Return(Some(ref mut e)) => {
                if let Some(from_nk) = e.ty.num_kind() {
                    if from_nk != target_nk && from_nk.can_implicitly_widen_to(target_nk) {
                        let sp = e.span;
                        let inner = std::mem::replace(
                            e,
                            TypedExpr::new(TypedExprKind::Null, target.clone(), sp),
                        );
                        *e = TypedExpr::new(
                            TypedExprKind::CastNum {
                                expr: Box::new(inner),
                                from: from_nk,
                                to: target_nk,
                            },
                            target.clone(),
                            sp,
                        );
                    }
                }
            }
            TypedStmt::Block(inner) => coerce_block_returns(inner, target),
            TypedStmt::If {
                then_branch,
                else_branch,
                ..
            } => {
                let mut tb = std::slice::from_mut(&mut **then_branch);
                coerce_block_returns(&mut tb, target);
                if let Some(eb) = else_branch {
                    let mut ebs = std::slice::from_mut(&mut **eb);
                    coerce_block_returns(&mut ebs, target);
                }
            }
            TypedStmt::While { body, .. } | TypedStmt::For { body, .. } => {
                let mut bs = std::slice::from_mut(&mut **body);
                coerce_block_returns(&mut bs, target);
            }
            TypedStmt::Try {
                try_block,
                catch_block,
                finally_block,
                ..
            } => {
                coerce_block_returns(try_block, target);
                if let Some(cb) = catch_block {
                    coerce_block_returns(cb, target);
                }
                if let Some(fb) = finally_block {
                    coerce_block_returns(fb, target);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn is_reserved_namespace(name: &str) -> bool {
    crate::stdlib::global_registry().is_reserved_namespace(name)
        || matches!(name, "Weak" | "Func" | "Action")
}

pub(super) fn stmts_diverge(stmts: &[TypedStmt]) -> bool {
    stmts.iter().any(stmt_diverges)
}

pub(super) fn stmt_diverges(stmt: &TypedStmt) -> bool {
    match stmt {
        TypedStmt::Return(_) | TypedStmt::Throw(_) => true,
        TypedStmt::Block(inner) => stmts_diverge(inner),
        TypedStmt::If {
            then_branch,
            else_branch: Some(eb),
            ..
        } => stmt_diverges(then_branch) && stmt_diverges(eb),
        TypedStmt::Try {
            try_block,
            catch_block: Some(cb),
            finally_block,
            ..
        } => {
            (stmts_diverge(try_block) && stmts_diverge(cb))
                || finally_block.as_ref().is_some_and(|fb| stmts_diverge(fb))
        }
        TypedStmt::Try {
            try_block,
            catch_block: None,
            finally_block: Some(fb),
            ..
        } => stmts_diverge(try_block) || stmts_diverge(fb),
        TypedStmt::ExprStmt(e) => e.ty == Type::Never,
        _ => false,
    }
}

pub(super) fn assigned_this_fields_in_stmts(
    stmts: &[TypedStmt],
    setter_to_bf: &HashMap<u16, u16>,
) -> HashSet<u16> {
    let mut set = HashSet::new();
    for s in stmts {
        match s {
            TypedStmt::ExprStmt(e) => {
                collect_assigned_this_fields_in_expr(e, setter_to_bf, &mut set)
            }
            TypedStmt::Block(inner) => {
                set.extend(assigned_this_fields_in_stmts(inner, setter_to_bf));
            }
            TypedStmt::If {
                then_branch,
                else_branch: Some(eb),
                ..
            } => {
                let a = assigned_this_fields_in_stmts(&[*then_branch.clone()], setter_to_bf);
                let b = assigned_this_fields_in_stmts(&[*eb.clone()], setter_to_bf);
                for id in a.intersection(&b) {
                    set.insert(*id);
                }
            }
            _ => {}
        }
    }
    set
}

pub(super) fn collect_assigned_this_fields_in_expr(
    expr: &TypedExpr,
    setter_to_bf: &HashMap<u16, u16>,
    out: &mut HashSet<u16>,
) {
    match &expr.kind {
        TypedExprKind::Assign {
            target,
            op: AssignOp::Assign,
            value,
            ..
        } => {
            match target {
                TypedTarget::Field { object, field_idx }
                    if matches!(object.kind, TypedExprKind::This) =>
                {
                    out.insert(*field_idx);
                }
                TypedTarget::StructField { owner, field_idx }
                    if matches!(&**owner, TypedTarget::Local(n) if n == "this") =>
                {
                    out.insert(*field_idx);
                }
                _ => {}
            }
            collect_assigned_this_fields_in_expr(value, setter_to_bf, out);
        }
        TypedExprKind::PropertySet {
            dispatch:
                TypedPropertyDispatch::Direct { set_func_id, .. }
                | TypedPropertyDispatch::Virtual { set_func_id, .. },
            receiver: Some(recv),
            value,
            compound_op: None,
        } if matches!(recv.kind, TypedExprKind::This) => {
            if let Some(&bf_idx) = setter_to_bf.get(set_func_id) {
                out.insert(bf_idx);
            }
            collect_assigned_this_fields_in_expr(value, setter_to_bf, out);
        }
        TypedExprKind::StructPropertySet {
            owner,
            set_func_id,
            compound_op: None,
            value,
            ..
        } if matches!(&**owner, TypedTarget::Local(n) if n == "this") => {
            if let Some(&bf_idx) = setter_to_bf.get(set_func_id) {
                out.insert(bf_idx);
            }
            collect_assigned_this_fields_in_expr(value, setter_to_bf, out);
        }
        _ => {}
    }
}
