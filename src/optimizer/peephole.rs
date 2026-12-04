use std::collections::VecDeque;

use crate::bytecode::{Constant, FunctionChunk, OpCode};
use crate::types::{NumKind, NumVal};

fn jump_target(op: OpCode) -> Option<u32> {
    match op {
        OpCode::Jump(t)
        | OpCode::JumpIfFalse(t)
        | OpCode::JumpIfTrue(t)
        | OpCode::JumpIfFalseKeep(t)
        | OpCode::JumpIfTrueKeep(t)
        | OpCode::JumpIfNullKeep(t)
        | OpCode::JumpIfNotNullKeep(t)
        | OpCode::PushHandler(t)
        | OpCode::LtIntJumpIfFalse(t)
        | OpCode::LeIntJumpIfFalse(t)
        | OpCode::LeDoubleJumpIfFalse(t)
        | OpCode::LtDoubleJumpIfFalse(t)
        | OpCode::LtLocalsIntJumpIfFalse(_, _, t)
        | OpCode::LeLocalsIntJumpIfFalse(_, _, t)
        | OpCode::LeLocalIntConstJumpIfFalse(_, _, t)
        | OpCode::LtLocalIntConstIdxJumpIfFalse(_, _, t)
        | OpCode::LeLocalIntConstIdxJumpIfFalse(_, _, t)
        | OpCode::LeDoubleConstJumpIfFalse(_, t)
        | OpCode::GetLocalIndexJumpIfFalse(_, _, t) => Some(t),
        _ => None,
    }
}

fn set_jump_target(op: &mut OpCode, new_t: u32) {
    match op {
        OpCode::Jump(t)
        | OpCode::JumpIfFalse(t)
        | OpCode::JumpIfTrue(t)
        | OpCode::JumpIfFalseKeep(t)
        | OpCode::JumpIfTrueKeep(t)
        | OpCode::JumpIfNullKeep(t)
        | OpCode::JumpIfNotNullKeep(t)
        | OpCode::PushHandler(t)
        | OpCode::LtIntJumpIfFalse(t)
        | OpCode::LeIntJumpIfFalse(t)
        | OpCode::LeDoubleJumpIfFalse(t)
        | OpCode::LtDoubleJumpIfFalse(t)
        | OpCode::LtLocalsIntJumpIfFalse(_, _, t)
        | OpCode::LeLocalsIntJumpIfFalse(_, _, t)
        | OpCode::LeLocalIntConstJumpIfFalse(_, _, t)
        | OpCode::LtLocalIntConstIdxJumpIfFalse(_, _, t)
        | OpCode::LeLocalIntConstIdxJumpIfFalse(_, _, t)
        | OpCode::LeDoubleConstJumpIfFalse(_, t)
        | OpCode::GetLocalIndexJumpIfFalse(_, _, t) => *t = new_t,
        _ => {}
    }
}

fn remap_targets(code: &mut [OpCode], old_to_new: &[u32]) {
    for op in code.iter_mut() {
        if let Some(t) = jump_target(*op) {
            let idx = (t as usize).min(old_to_new.len() - 1);
            set_jump_target(op, old_to_new[idx]);
        }
    }
}

fn specialize_numeric_ops(chunk: &mut FunctionChunk, std_imports: &[String]) {
    let int_tag = NumKind::Int.to_u8();
    let dbl_tag = NumKind::Double.to_u8();
    for op in &mut chunk.code {
        *op = match *op {
            OpCode::AddNum(k) if k == int_tag => OpCode::AddInt,
            OpCode::SubNum(k) if k == int_tag => OpCode::SubInt,
            OpCode::MulNum(k) if k == int_tag => OpCode::MulInt,
            OpCode::LtNum(k) if k == int_tag => OpCode::LtInt,
            OpCode::LeNum(k) if k == int_tag => OpCode::LeInt,
            OpCode::GtNum(k) if k == int_tag => OpCode::GtInt,
            OpCode::GeNum(k) if k == int_tag => OpCode::GeInt,
            OpCode::BitAnd(k) if k == int_tag => OpCode::BitAndInt,
            OpCode::AddNum(k) if k == dbl_tag => OpCode::AddDouble,
            OpCode::SubNum(k) if k == dbl_tag => OpCode::SubDouble,
            OpCode::MulNum(k) if k == dbl_tag => OpCode::MulDouble,
            OpCode::DivNum(k) if k == dbl_tag => OpCode::DivDouble,
            OpCode::NegNum(k) if k == dbl_tag => OpCode::NegDouble,
            OpCode::LtNum(k) if k == dbl_tag => OpCode::LtDouble,
            OpCode::LeNum(k) if k == dbl_tag => OpCode::LeDouble,
            OpCode::GtNum(k) if k == dbl_tag => OpCode::GtDouble,
            OpCode::GeNum(k) if k == dbl_tag => OpCode::GeDouble,
            OpCode::CallStd(idx, 1)
                if std_imports.get(idx as usize).map(String::as_str)
                    == Some(crate::stdlib::math::SYM_MATH_SQRT) =>
            {
                OpCode::SqrtDouble
            }
            other => other,
        };
    }
}

fn int_const_delta(constants: &[Constant], const_idx: u16, is_sub: bool) -> Option<i16> {
    match constants.get(const_idx as usize) {
        Some(Constant::Num(NumVal::Int(k))) => {
            let delta = if is_sub { -i64::from(*k) } else { i64::from(*k) };
            i16::try_from(delta).ok()
        }
        _ => None,
    }
}

fn int_const_i8(constants: &[Constant], const_idx: u16) -> Option<i8> {
    match constants.get(const_idx as usize) {
        Some(Constant::Num(NumVal::Int(k))) => i8::try_from(*k).ok(),
        _ => None,
    }
}

fn long_const_delta(constants: &[Constant], const_idx: u16) -> Option<i16> {
    match constants.get(const_idx as usize) {
        Some(Constant::Num(NumVal::Long(k))) => i16::try_from(*k).ok(),
        _ => None,
    }
}

fn is_pure_1op_rhs(op: OpCode) -> bool {
    matches!(
        op,
        OpCode::GetLocal(_)
            | OpCode::Const(_)
            | OpCode::MulLocalsDouble(_, _)
            | OpCode::AddLocalsDouble(_, _)
            | OpCode::SubLocalsDouble(_, _)
            | OpCode::GetLocalField(_, _)
            | OpCode::MulLocalAndFieldDouble(_, _, _)
            | OpCode::SubLocalFieldsDouble(_, _, _)
            | OpCode::MulConstLocalDouble(_, _)
    )
}

fn compute_jump_targets(code: &[OpCode]) -> Vec<bool> {
    let mut is_target = vec![false; code.len() + 1];
    for &op in code {
        if let Some(t) = jump_target(op) {
            let idx = (t as usize).min(code.len());
            is_target[idx] = true;
        }
    }
    is_target
}

fn thread_jumps(code: &mut [OpCode]) -> bool {
    let mut changed = false;
    let snapshot = code.to_vec();
    for (i, op) in code.iter_mut().enumerate() {
        if matches!(op, OpCode::PushHandler(_)) {
            continue;
        }
        let Some(orig) = jump_target(*op) else {
            continue;
        };
        let mut cur = orig;
        let mut steps = 0;
        while steps < 16 {
            if let Some(OpCode::Jump(next)) = snapshot.get(cur as usize) {
                if *next == cur || (*next as usize) == i {
                    break;
                }
                cur = *next;
                steps += 1;
            } else {
                break;
            }
        }
        if cur != orig {
            set_jump_target(op, cur);
            changed = true;
        }
    }
    changed
}

fn peephole_pass(chunk: &mut FunctionChunk) -> bool {
    let old_len = chunk.code.len();
    if old_len == 0 {
        return false;
    }

    let is_target = compute_jump_targets(&chunk.code);
    let mut new_code = Vec::with_capacity(old_len);
    let mut new_lines = Vec::with_capacity(old_len);
    let mut old_to_new = vec![0u32; old_len + 1];
    let mut changed = false;

    let mut i = 0;
    while i < old_len {
        let new_pc = new_code.len() as u32;
        old_to_new[i] = new_pc;

        // Helper closure-like check: interior indices [i+1 .. i+len) must NOT be jump targets.
        let no_interior_target = |len: usize| -> bool {
            i + len <= old_len && (1..len).all(|off| !is_target[i + off])
        };

        // 6-op postfix `i++` / `i--` / `i += k` discarded:
        // GetLocal(s), Dup, Const(ci), AddInt|SubInt, StoreLocal(s), Pop -> IncLocalInt(s, delta)
        if no_interior_target(6) {
            if let (
                OpCode::GetLocal(s1),
                OpCode::Dup,
                OpCode::Const(ci),
                OpCode::AddInt | OpCode::SubInt,
                OpCode::StoreLocal(s2),
                OpCode::Pop,
            ) = (
                chunk.code[i],
                chunk.code[i + 1],
                chunk.code[i + 2],
                chunk.code[i + 3],
                chunk.code[i + 4],
                chunk.code[i + 5],
            ) {
                if s1 == s2 {
                    let is_sub = matches!(chunk.code[i + 3], OpCode::SubInt);
                    if let Some(delta) = int_const_delta(&chunk.constants, ci, is_sub) {
                        new_code.push(OpCode::IncLocalInt(s1, delta));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..6 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 6;
                        changed = true;
                        continue;
                    }
                }
            }

            // 6-op compound local double field assign:
            // GetLocal(obj), Dup, GetField(f), <rhs>, AddDouble|SubDouble, StoreField(f)
            // -> <rhs>, AddAssignLocalFieldDouble(obj, f) | SubAssignLocalFieldDouble(obj, f)
            if let (
                OpCode::GetLocal(obj),
                OpCode::Dup,
                OpCode::GetField(f1),
                rhs,
                OpCode::AddDouble | OpCode::SubDouble,
                OpCode::StoreField(f2),
            ) = (
                chunk.code[i],
                chunk.code[i + 1],
                chunk.code[i + 2],
                chunk.code[i + 3],
                chunk.code[i + 4],
                chunk.code[i + 5],
            ) {
                if f1 == f2 && is_pure_1op_rhs(rhs) {
                    let assign_op = if matches!(chunk.code[i + 4], OpCode::AddDouble) {
                        OpCode::AddAssignLocalFieldDouble(obj, f1)
                    } else {
                        OpCode::SubAssignLocalFieldDouble(obj, f1)
                    };
                    new_code.push(rhs);
                    new_lines.push(chunk.lines[i + 3]);
                    new_code.push(assign_op);
                    new_lines.push(chunk.lines[i]);
                    for off in 1..6 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 6;
                    changed = true;
                    continue;
                }
            }
        }

        // 5-op array bool store:
        // GetLocal(arr), GetLocal(idx), True|False, SetIndex, Pop -> StoreLocalIndexBool(arr, idx, val)
        if no_interior_target(5) {
            if let (
                OpCode::GetLocal(arr),
                OpCode::GetLocal(idx),
                OpCode::True | OpCode::False,
                OpCode::SetIndex,
                OpCode::Pop,
            ) = (
                chunk.code[i],
                chunk.code[i + 1],
                chunk.code[i + 2],
                chunk.code[i + 3],
                chunk.code[i + 4],
            ) {
                let bval = matches!(chunk.code[i + 2], OpCode::True);
                new_code.push(OpCode::StoreLocalIndexBool(arr, idx, bval));
                new_lines.push(chunk.lines[i]);
                for off in 1..5 {
                    old_to_new[i + off] = new_pc;
                }
                i += 5;
                changed = true;
                continue;
            }
        }

        // 4-op fusions
        if no_interior_target(4) {
            // 4-op `++i` / `i += k` statement
            if let (
                OpCode::GetLocal(s1),
                OpCode::Const(ci),
                OpCode::AddInt | OpCode::SubInt,
                OpCode::StoreLocal(s2),
            ) = (
                chunk.code[i],
                chunk.code[i + 1],
                chunk.code[i + 2],
                chunk.code[i + 3],
            ) {
                if s1 == s2 {
                    let is_sub = matches!(chunk.code[i + 2], OpCode::SubInt);
                    if let Some(delta) = int_const_delta(&chunk.constants, ci, is_sub) {
                        new_code.push(OpCode::IncLocalInt(s1, delta));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..4 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 4;
                        changed = true;
                        continue;
                    }
                }
            }

            // 4-op `long += kL`
            if let (
                OpCode::GetLocal(s1),
                OpCode::Const(ci),
                OpCode::AddNum(nk),
                OpCode::StoreLocal(s2),
            ) = (
                chunk.code[i],
                chunk.code[i + 1],
                chunk.code[i + 2],
                chunk.code[i + 3],
            ) {
                if s1 == s2 && nk == NumKind::Long.to_u8() {
                    if let Some(delta) = long_const_delta(&chunk.constants, ci) {
                        new_code.push(OpCode::IncLocalLong(s1, delta));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..4 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 4;
                        changed = true;
                        continue;
                    }
                }
            }

            // 4-op `dst += src` (int)
            if let (
                OpCode::GetLocal(dst1),
                OpCode::GetLocal(src),
                OpCode::AddInt,
                OpCode::StoreLocal(dst2),
            ) = (
                chunk.code[i],
                chunk.code[i + 1],
                chunk.code[i + 2],
                chunk.code[i + 3],
            ) {
                if dst1 == dst2 {
                    new_code.push(OpCode::AddAssignLocalInt(dst1, src));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..4 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 4;
                    changed = true;
                    continue;
                }
            }

            // 4-op local int compare + branch
            match (
                chunk.code[i],
                chunk.code[i + 1],
                chunk.code[i + 2],
                chunk.code[i + 3],
            ) {
                (OpCode::GetLocal(a), OpCode::GetLocal(b), OpCode::LtInt, OpCode::JumpIfFalse(t))
                    if a <= 255 && b <= 255 =>
                {
                    new_code.push(OpCode::LtLocalsIntJumpIfFalse(a as u8, b as u8, t));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..4 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 4;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(a), OpCode::GetLocal(b), OpCode::LeInt, OpCode::JumpIfFalse(t))
                    if a <= 255 && b <= 255 =>
                {
                    new_code.push(OpCode::LeLocalsIntJumpIfFalse(a as u8, b as u8, t));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..4 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 4;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(a), OpCode::Const(ci), OpCode::LtInt, OpCode::JumpIfFalse(t))
                    if a <= 255
                        && ci <= 255
                        && matches!(
                            chunk.constants.get(ci as usize),
                            Some(Constant::Num(NumVal::Int(_)))
                        ) =>
                {
                    new_code.push(OpCode::LtLocalIntConstIdxJumpIfFalse(a as u8, ci as u8, t));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..4 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 4;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(a), OpCode::Const(ci), OpCode::LeInt, OpCode::JumpIfFalse(t))
                    if a <= 255 =>
                {
                    if let Some(c) = int_const_i8(&chunk.constants, ci) {
                        new_code.push(OpCode::LeLocalIntConstJumpIfFalse(a as u8, c, t));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..4 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 4;
                        changed = true;
                        continue;
                    } else if ci <= 255
                        && matches!(
                            chunk.constants.get(ci as usize),
                            Some(Constant::Num(NumVal::Int(_)))
                        )
                    {
                        new_code.push(OpCode::LeLocalIntConstIdxJumpIfFalse(
                            a as u8,
                            ci as u8,
                            t,
                        ));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..4 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 4;
                        changed = true;
                        continue;
                    }
                }
                _ => {}
            }
        }

        // 3-op fusions
        if no_interior_target(3) {
            match (chunk.code[i], chunk.code[i + 1], chunk.code[i + 2]) {
                (OpCode::GetLocal(a), OpCode::GetLocal(b), OpCode::LtIntJumpIfFalse(t))
                    if a <= 255 && b <= 255 =>
                {
                    new_code.push(OpCode::LtLocalsIntJumpIfFalse(a as u8, b as u8, t));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(a), OpCode::GetLocal(b), OpCode::LeIntJumpIfFalse(t))
                    if a <= 255 && b <= 255 =>
                {
                    new_code.push(OpCode::LeLocalsIntJumpIfFalse(a as u8, b as u8, t));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(a), OpCode::Const(ci), OpCode::LtIntJumpIfFalse(t))
                    if a <= 255
                        && ci <= 255
                        && matches!(
                            chunk.constants.get(ci as usize),
                            Some(Constant::Num(NumVal::Int(_)))
                        ) =>
                {
                    new_code.push(OpCode::LtLocalIntConstIdxJumpIfFalse(a as u8, ci as u8, t));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(a), OpCode::Const(ci), OpCode::LeIntJumpIfFalse(t))
                    if a <= 255 =>
                {
                    if let Some(c) = int_const_i8(&chunk.constants, ci) {
                        new_code.push(OpCode::LeLocalIntConstJumpIfFalse(a as u8, c, t));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..3 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 3;
                        changed = true;
                        continue;
                    } else if ci <= 255
                        && matches!(
                            chunk.constants.get(ci as usize),
                            Some(Constant::Num(NumVal::Int(_)))
                        )
                    {
                        new_code.push(OpCode::LeLocalIntConstIdxJumpIfFalse(
                            a as u8,
                            ci as u8,
                            t,
                        ));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..3 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 3;
                        changed = true;
                        continue;
                    }
                }
                (OpCode::GetLocal(s), OpCode::Const(ci), OpCode::BitAndInt) => {
                    if let Some(mask) = int_const_delta(&chunk.constants, ci, false) {
                        new_code.push(OpCode::BitAndLocalIntConst(s, mask));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..3 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 3;
                        changed = true;
                        continue;
                    }
                }
                (
                    OpCode::GetLocalField(a, f1),
                    OpCode::GetLocalField(b, f2),
                    OpCode::SubDouble,
                ) if a <= 255 && b <= 255 && f1 == f2 => {
                    new_code.push(OpCode::SubLocalFieldsDouble(a as u8, b as u8, f1));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(l), OpCode::GetLocalField(obj, f), OpCode::MulDouble)
                    if l <= 255 && obj <= 255 =>
                {
                    new_code.push(OpCode::MulLocalAndFieldDouble(l as u8, obj as u8, f));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(s), OpCode::Const(ci), OpCode::AddInt | OpCode::SubInt) => {
                    let is_sub = matches!(chunk.code[i + 2], OpCode::SubInt);
                    if let Some(delta) = int_const_delta(&chunk.constants, ci, is_sub) {
                        new_code.push(OpCode::AddLocalIntConst(s, delta));
                        new_lines.push(chunk.lines[i]);
                        for off in 1..3 {
                            old_to_new[i + off] = new_pc;
                        }
                        i += 3;
                        changed = true;
                        continue;
                    }
                }
                (OpCode::GetLocal(a), OpCode::GetLocal(b), OpCode::AddDouble) => {
                    new_code.push(OpCode::AddLocalsDouble(a, b));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(a), OpCode::GetLocal(b), OpCode::SubDouble) => {
                    new_code.push(OpCode::SubLocalsDouble(a, b));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(a), OpCode::GetLocal(b), OpCode::MulDouble) => {
                    new_code.push(OpCode::MulLocalsDouble(a, b));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(arr), OpCode::GetLocal(idx), OpCode::GetIndex) => {
                    new_code.push(OpCode::GetLocalIndex(arr, idx));
                    new_lines.push(chunk.lines[i]);
                    for off in 1..3 {
                        old_to_new[i + off] = new_pc;
                    }
                    i += 3;
                    changed = true;
                    continue;
                }
                (
                    OpCode::GetLocal(arr),
                    idx_op @ (OpCode::BitAndLocalIntConst(_, _)
                    | OpCode::AddLocalIntConst(_, _)
                    | OpCode::Const(_)),
                    OpCode::GetIndex,
                ) => {
                    new_code.push(idx_op);
                    new_lines.push(chunk.lines[i + 1]);
                    new_code.push(OpCode::GetLocalIndexPop(arr));
                    new_lines.push(chunk.lines[i + 2]);
                    old_to_new[i + 1] = new_pc;
                    old_to_new[i + 2] = new_pc + 1;
                    i += 3;
                    changed = true;
                    continue;
                }
                _ => {}
            }
        }

        // 2-op window fusions
        if no_interior_target(2) {
            match (chunk.code[i], chunk.code[i + 1]) {
                (OpCode::JumpIfFalseKeep(t), OpCode::Pop)
                    if (t as usize) < old_len
                        && matches!(chunk.code[t as usize], OpCode::JumpIfFalse(_)) =>
                {
                    let OpCode::JumpIfFalse(exit_t) = chunk.code[t as usize] else {
                        unreachable!();
                    };
                    new_code.push(OpCode::JumpIfFalse(exit_t));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::SetLocal(s), OpCode::Pop) => {
                    new_code.push(OpCode::StoreLocal(s));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::SetGlobal(s), OpCode::Pop) => {
                    new_code.push(OpCode::StoreGlobal(s));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::SetField(f), OpCode::Pop) => {
                    new_code.push(OpCode::StoreField(f));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::SetIndex, OpCode::Pop) => {
                    new_code.push(OpCode::StoreIndex);
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::Not, OpCode::JumpIfFalse(t)) => {
                    new_code.push(OpCode::JumpIfTrue(t));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::LtInt, OpCode::JumpIfFalse(t)) => {
                    new_code.push(OpCode::LtIntJumpIfFalse(t));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::LeInt, OpCode::JumpIfFalse(t)) => {
                    new_code.push(OpCode::LeIntJumpIfFalse(t));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::LeDouble, OpCode::JumpIfFalse(t)) => {
                    new_code.push(OpCode::LeDoubleJumpIfFalse(t));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::LtDouble, OpCode::JumpIfFalse(t)) => {
                    new_code.push(OpCode::LtDoubleJumpIfFalse(t));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(src), OpCode::StoreLocal(dst)) => {
                    new_code.push(OpCode::CopyLocal(dst, src));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::AddLocalIntConst(s1, d), OpCode::StoreLocal(s2)) if s1 == s2 => {
                    new_code.push(OpCode::IncLocalInt(s1, d));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(s), OpCode::Return) => {
                    new_code.push(OpCode::ReturnLocal(s));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(obj), OpCode::GetField(f)) => {
                    new_code.push(OpCode::GetLocalField(obj, f));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(s), OpCode::AddDouble) => {
                    new_code.push(OpCode::AddLocalDouble(s));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(s), OpCode::SubDouble) => {
                    new_code.push(OpCode::SubLocalDouble(s));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocal(s), OpCode::MulDouble) => {
                    new_code.push(OpCode::MulLocalDouble(s));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::Const(ci), OpCode::LeDoubleJumpIfFalse(t))
                    if ci <= 255
                        && matches!(
                            chunk.constants.get(ci as usize),
                            Some(Constant::Num(NumVal::Double(_)))
                        ) =>
                {
                    new_code.push(OpCode::LeDoubleConstJumpIfFalse(ci as u8, t));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::GetLocalIndex(arr, idx), OpCode::JumpIfFalse(t))
                    if arr <= 255 && idx <= 255 =>
                {
                    new_code.push(OpCode::GetLocalIndexJumpIfFalse(arr as u8, idx as u8, t));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::MulLocalsDouble(a, b), OpCode::AddDouble) => {
                    new_code.push(OpCode::AddMulLocalsDouble(a, b));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::MulLocalsDouble(a, b), OpCode::SubDouble) => {
                    new_code.push(OpCode::SubMulLocalsDouble(a, b));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::Const(ci), OpCode::MulLocalDouble(s))
                    if matches!(
                        chunk.constants.get(ci as usize),
                        Some(Constant::Num(NumVal::Double(_)))
                    ) =>
                {
                    new_code.push(OpCode::MulConstLocalDouble(ci, s));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::AddLocalDouble(rhs), OpCode::StoreLocal(dst)) => {
                    new_code.push(OpCode::StoreAddLocalDouble(dst, rhs));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (
                    OpCode::Const(_)
                    | OpCode::Null
                    | OpCode::True
                    | OpCode::False
                    | OpCode::GetLocal(_)
                    | OpCode::GetGlobal(_),
                    OpCode::Pop,
                ) => {
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                (OpCode::ClearLocals(s1, e1), OpCode::ClearLocals(s2, e2))
                    if s1 <= e1 && s2 <= e2 && e2 == s1 =>
                {
                    new_code.push(OpCode::ClearLocals(s2, e1));
                    new_lines.push(chunk.lines[i]);
                    old_to_new[i + 1] = new_pc;
                    i += 2;
                    changed = true;
                    continue;
                }
                _ => {}
            }
        }

        // 1-op eliminations
        match chunk.code[i] {
            OpCode::Jump(t) if t as usize == i + 1 => {
                i += 1;
                changed = true;
                continue;
            }
            OpCode::ClearLocals(a, b) if a >= b => {
                i += 1;
                changed = true;
                continue;
            }
            op => {
                new_code.push(op);
                new_lines.push(chunk.lines[i]);
                i += 1;
            }
        }
    }

    old_to_new[old_len] = new_code.len() as u32;
    remap_targets(&mut new_code, &old_to_new);
    chunk.code = new_code;
    chunk.lines = new_lines;
    changed
}

fn eliminate_unreachable(chunk: &mut FunctionChunk) -> bool {
    let old_len = chunk.code.len();
    if old_len == 0 {
        return false;
    }

    let mut reachable = vec![false; old_len];
    let mut queue = VecDeque::new();
    reachable[0] = true;
    queue.push_back(0usize);

    while let Some(pc) = queue.pop_front() {
        let op = chunk.code[pc];
        if let Some(t) = jump_target(op) {
            let ti = t as usize;
            if ti < old_len && !reachable[ti] {
                reachable[ti] = true;
                queue.push_back(ti);
            }
        }
        let falls_through = !matches!(
            op,
            OpCode::Return
                | OpCode::ReturnLocal(_)
                | OpCode::ReturnVoid
                | OpCode::Throw
                | OpCode::Jump(_)
        );
        if falls_through && pc + 1 < old_len && !reachable[pc + 1] {
            reachable[pc + 1] = true;
            queue.push_back(pc + 1);
        }
    }

    if reachable.iter().all(|&r| r) {
        return false;
    }

    let mut new_code = Vec::with_capacity(old_len);
    let mut new_lines = Vec::with_capacity(old_len);
    let mut old_to_new = vec![0u32; old_len + 1];

    for i in 0..old_len {
        old_to_new[i] = new_code.len() as u32;
        if reachable[i] {
            new_code.push(chunk.code[i]);
            new_lines.push(chunk.lines[i]);
        }
    }
    old_to_new[old_len] = new_code.len() as u32;
    remap_targets(&mut new_code, &old_to_new);

    chunk.code = new_code;
    chunk.lines = new_lines;
    true
}

fn compact_constants(chunk: &mut FunctionChunk) {
    if chunk.constants.is_empty() {
        return;
    }
    let mut used = vec![false; chunk.constants.len()];
    for &op in &chunk.code {
        let cidx = match op {
            OpCode::Const(idx) | OpCode::MulConstLocalDouble(idx, _) => Some(idx as usize),
            OpCode::LtLocalIntConstIdxJumpIfFalse(_, idx, _)
            | OpCode::LeLocalIntConstIdxJumpIfFalse(_, idx, _)
            | OpCode::LeDoubleConstJumpIfFalse(idx, _) => Some(idx as usize),
            _ => None,
        };
        if let Some(idx) = cidx {
            if let Some(slot) = used.get_mut(idx) {
                *slot = true;
            }
        }
    }
    if used.iter().all(|&u| u) {
        return;
    }

    let mut remap = vec![0u16; chunk.constants.len()];
    let mut new_constants = Vec::with_capacity(chunk.constants.len());
    let old_constants = std::mem::take(&mut chunk.constants);
    for (old_idx, c) in old_constants.into_iter().enumerate() {
        if used[old_idx] {
            remap[old_idx] = new_constants.len() as u16;
            new_constants.push(c);
        }
    }
    for op in &mut chunk.code {
        match op {
            OpCode::Const(idx) | OpCode::MulConstLocalDouble(idx, _) => {
                *idx = remap[*idx as usize];
            }
            OpCode::LtLocalIntConstIdxJumpIfFalse(_, idx, _)
            | OpCode::LeLocalIntConstIdxJumpIfFalse(_, idx, _)
            | OpCode::LeDoubleConstJumpIfFalse(idx, _) => {
                *idx = remap[*idx as usize] as u8;
            }
            _ => {}
        }
    }
    chunk.constants = new_constants;
}

pub fn optimize_chunk(chunk: &mut FunctionChunk, std_imports: &[String]) {
    if chunk.code.is_empty() {
        return;
    }
    specialize_numeric_ops(chunk, std_imports);
    for _ in 0..8 {
        let mut changed = false;
        if thread_jumps(&mut chunk.code) {
            changed = true;
        }
        if peephole_pass(chunk) {
            changed = true;
        }
        if eliminate_unreachable(chunk) {
            changed = true;
        }
        if !changed {
            break;
        }
    }
    compact_constants(chunk);
}
