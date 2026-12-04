use super::*;

pub(crate) fn cast_num_val(val: NumVal, to: NumKind) -> NumVal {
    if val.num_kind() == to {
        return val;
    }
    match val {
        NumVal::SByte(v) => signed_cast(v as i64, to),
        NumVal::Short(v) => signed_cast(v as i64, to),
        NumVal::Int(v) => signed_cast(v as i64, to),
        NumVal::Long(v) | NumVal::NInt(v) => signed_cast(v, to),
        NumVal::Byte(v) => unsigned_cast(v as u64, to),
        NumVal::UShort(v) => unsigned_cast(v as u64, to),
        NumVal::UInt(v) => unsigned_cast(v as u64, to),
        NumVal::ULong(v) | NumVal::NUInt(v) => unsigned_cast(v, to),
        NumVal::Float(v) => float_cast(v as f64, to),
        NumVal::Double(v) => float_cast(v, to),
    }
}

pub(super) fn signed_cast(v: i64, to: NumKind) -> NumVal {
    match to {
        NumKind::Float => NumVal::Float(v as f32),
        NumKind::Double => NumVal::Double(v as f64),
        other => NumVal::from_i128(other, v as i128),
    }
}

pub(super) fn unsigned_cast(v: u64, to: NumKind) -> NumVal {
    match to {
        NumKind::Float => NumVal::Float(v as f32),
        NumKind::Double => NumVal::Double(v as f64),
        other => NumVal::from_bits_u64(other, v),
    }
}

pub(super) fn float_cast(f: f64, to: NumKind) -> NumVal {
    match to {
        NumKind::Float => NumVal::Float(f as f32),
        NumKind::Double => NumVal::Double(f),
        NumKind::ULong | NumKind::NUInt => NumVal::from_bits_u64(to, (f as i128) as u64),
        other => NumVal::from_i128(other, f as i64 as i128),
    }
}

pub(crate) fn num_add(a: NumVal, b: NumVal) -> NumVal {
    match (a, b) {
        (NumVal::SByte(x), NumVal::SByte(y)) => NumVal::SByte(x.wrapping_add(y)),
        (NumVal::Byte(x), NumVal::Byte(y)) => NumVal::Byte(x.wrapping_add(y)),
        (NumVal::Short(x), NumVal::Short(y)) => NumVal::Short(x.wrapping_add(y)),
        (NumVal::UShort(x), NumVal::UShort(y)) => NumVal::UShort(x.wrapping_add(y)),
        (NumVal::Int(x), NumVal::Int(y)) => NumVal::Int(x.wrapping_add(y)),
        (NumVal::UInt(x), NumVal::UInt(y)) => NumVal::UInt(x.wrapping_add(y)),
        (NumVal::Long(x), NumVal::Long(y)) => NumVal::Long(x.wrapping_add(y)),
        (NumVal::ULong(x), NumVal::ULong(y)) => NumVal::ULong(x.wrapping_add(y)),
        (NumVal::NInt(x), NumVal::NInt(y)) => NumVal::NInt(x.wrapping_add(y)),
        (NumVal::NUInt(x), NumVal::NUInt(y)) => NumVal::NUInt(x.wrapping_add(y)),
        (NumVal::Float(x), NumVal::Float(y)) => NumVal::Float(x + y),
        (NumVal::Double(x), NumVal::Double(y)) => NumVal::Double(x + y),
        _ => unreachable!("mismatched NumVal in num_add"),
    }
}

pub(crate) fn num_sub(a: NumVal, b: NumVal) -> NumVal {
    match (a, b) {
        (NumVal::SByte(x), NumVal::SByte(y)) => NumVal::SByte(x.wrapping_sub(y)),
        (NumVal::Byte(x), NumVal::Byte(y)) => NumVal::Byte(x.wrapping_sub(y)),
        (NumVal::Short(x), NumVal::Short(y)) => NumVal::Short(x.wrapping_sub(y)),
        (NumVal::UShort(x), NumVal::UShort(y)) => NumVal::UShort(x.wrapping_sub(y)),
        (NumVal::Int(x), NumVal::Int(y)) => NumVal::Int(x.wrapping_sub(y)),
        (NumVal::UInt(x), NumVal::UInt(y)) => NumVal::UInt(x.wrapping_sub(y)),
        (NumVal::Long(x), NumVal::Long(y)) => NumVal::Long(x.wrapping_sub(y)),
        (NumVal::ULong(x), NumVal::ULong(y)) => NumVal::ULong(x.wrapping_sub(y)),
        (NumVal::NInt(x), NumVal::NInt(y)) => NumVal::NInt(x.wrapping_sub(y)),
        (NumVal::NUInt(x), NumVal::NUInt(y)) => NumVal::NUInt(x.wrapping_sub(y)),
        (NumVal::Float(x), NumVal::Float(y)) => NumVal::Float(x - y),
        (NumVal::Double(x), NumVal::Double(y)) => NumVal::Double(x - y),
        _ => unreachable!("mismatched NumVal in num_sub"),
    }
}

pub(crate) fn num_mul(a: NumVal, b: NumVal) -> NumVal {
    match (a, b) {
        (NumVal::SByte(x), NumVal::SByte(y)) => NumVal::SByte(x.wrapping_mul(y)),
        (NumVal::Byte(x), NumVal::Byte(y)) => NumVal::Byte(x.wrapping_mul(y)),
        (NumVal::Short(x), NumVal::Short(y)) => NumVal::Short(x.wrapping_mul(y)),
        (NumVal::UShort(x), NumVal::UShort(y)) => NumVal::UShort(x.wrapping_mul(y)),
        (NumVal::Int(x), NumVal::Int(y)) => NumVal::Int(x.wrapping_mul(y)),
        (NumVal::UInt(x), NumVal::UInt(y)) => NumVal::UInt(x.wrapping_mul(y)),
        (NumVal::Long(x), NumVal::Long(y)) => NumVal::Long(x.wrapping_mul(y)),
        (NumVal::ULong(x), NumVal::ULong(y)) => NumVal::ULong(x.wrapping_mul(y)),
        (NumVal::NInt(x), NumVal::NInt(y)) => NumVal::NInt(x.wrapping_mul(y)),
        (NumVal::NUInt(x), NumVal::NUInt(y)) => NumVal::NUInt(x.wrapping_mul(y)),
        (NumVal::Float(x), NumVal::Float(y)) => NumVal::Float(x * y),
        (NumVal::Double(x), NumVal::Double(y)) => NumVal::Double(x * y),
        _ => unreachable!("mismatched NumVal in num_mul"),
    }
}

pub(crate) fn num_div(a: NumVal, b: NumVal) -> Result<NumVal, &'static str> {
    Ok(match (a, b) {
        (NumVal::SByte(x), NumVal::SByte(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::SByte(x.wrapping_div(y))
        }
        (NumVal::Byte(x), NumVal::Byte(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::Byte(x.wrapping_div(y))
        }
        (NumVal::Short(x), NumVal::Short(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::Short(x.wrapping_div(y))
        }
        (NumVal::UShort(x), NumVal::UShort(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::UShort(x.wrapping_div(y))
        }
        (NumVal::Int(x), NumVal::Int(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::Int(x.wrapping_div(y))
        }
        (NumVal::UInt(x), NumVal::UInt(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::UInt(x.wrapping_div(y))
        }
        (NumVal::Long(x), NumVal::Long(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::Long(x.wrapping_div(y))
        }
        (NumVal::ULong(x), NumVal::ULong(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::ULong(x.wrapping_div(y))
        }
        (NumVal::NInt(x), NumVal::NInt(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::NInt(x.wrapping_div(y))
        }
        (NumVal::NUInt(x), NumVal::NUInt(y)) => {
            if y == 0 {
                return Err("division by zero");
            }
            NumVal::NUInt(x.wrapping_div(y))
        }
        (NumVal::Float(x), NumVal::Float(y)) => NumVal::Float(x / y),
        (NumVal::Double(x), NumVal::Double(y)) => NumVal::Double(x / y),
        _ => unreachable!("mismatched NumVal in num_div"),
    })
}

pub(crate) fn num_rem(a: NumVal, b: NumVal) -> Result<NumVal, &'static str> {
    Ok(match (a, b) {
        (NumVal::SByte(x), NumVal::SByte(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::SByte(x.wrapping_rem(y))
        }
        (NumVal::Byte(x), NumVal::Byte(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::Byte(x.wrapping_rem(y))
        }
        (NumVal::Short(x), NumVal::Short(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::Short(x.wrapping_rem(y))
        }
        (NumVal::UShort(x), NumVal::UShort(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::UShort(x.wrapping_rem(y))
        }
        (NumVal::Int(x), NumVal::Int(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::Int(x.wrapping_rem(y))
        }
        (NumVal::UInt(x), NumVal::UInt(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::UInt(x.wrapping_rem(y))
        }
        (NumVal::Long(x), NumVal::Long(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::Long(x.wrapping_rem(y))
        }
        (NumVal::ULong(x), NumVal::ULong(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::ULong(x.wrapping_rem(y))
        }
        (NumVal::NInt(x), NumVal::NInt(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::NInt(x.wrapping_rem(y))
        }
        (NumVal::NUInt(x), NumVal::NUInt(y)) => {
            if y == 0 {
                return Err("modulo by zero");
            }
            NumVal::NUInt(x.wrapping_rem(y))
        }
        (NumVal::Float(x), NumVal::Float(y)) => NumVal::Float(x % y),
        (NumVal::Double(x), NumVal::Double(y)) => NumVal::Double(x % y),
        _ => unreachable!("mismatched NumVal in num_rem"),
    })
}

pub(crate) fn num_neg(a: NumVal) -> NumVal {
    match a {
        NumVal::SByte(x) => NumVal::SByte(x.wrapping_neg()),
        NumVal::Byte(x) => NumVal::Byte(x.wrapping_neg()),
        NumVal::Short(x) => NumVal::Short(x.wrapping_neg()),
        NumVal::UShort(x) => NumVal::UShort(x.wrapping_neg()),
        NumVal::Int(x) => NumVal::Int(x.wrapping_neg()),
        NumVal::UInt(x) => NumVal::UInt(x.wrapping_neg()),
        NumVal::Long(x) => NumVal::Long(x.wrapping_neg()),
        NumVal::ULong(x) => NumVal::ULong(x.wrapping_neg()),
        NumVal::NInt(x) => NumVal::NInt(x.wrapping_neg()),
        NumVal::NUInt(x) => NumVal::NUInt(x.wrapping_neg()),
        NumVal::Float(x) => NumVal::Float(-x),
        NumVal::Double(x) => NumVal::Double(-x),
    }
}

pub(crate) fn num_bitand(a: NumVal, b: NumVal) -> NumVal {
    NumVal::from_bits_u64(a.num_kind(), a.to_bits_u64() & b.to_bits_u64())
}

pub(crate) fn num_bitor(a: NumVal, b: NumVal) -> NumVal {
    NumVal::from_bits_u64(a.num_kind(), a.to_bits_u64() | b.to_bits_u64())
}

pub(crate) fn num_bitxor(a: NumVal, b: NumVal) -> NumVal {
    NumVal::from_bits_u64(a.num_kind(), a.to_bits_u64() ^ b.to_bits_u64())
}

pub(crate) fn num_bitnot(a: NumVal) -> NumVal {
    NumVal::from_bits_u64(a.num_kind(), !a.to_bits_u64())
}

pub(crate) fn num_shl(a: NumVal, cnt: i32) -> NumVal {
    let s = cnt as u32;
    match a {
        NumVal::SByte(x) => NumVal::SByte(x.wrapping_shl(s)),
        NumVal::Byte(x) => NumVal::Byte(x.wrapping_shl(s)),
        NumVal::Short(x) => NumVal::Short(x.wrapping_shl(s)),
        NumVal::UShort(x) => NumVal::UShort(x.wrapping_shl(s)),
        NumVal::Int(x) => NumVal::Int(x.wrapping_shl(s)),
        NumVal::UInt(x) => NumVal::UInt(x.wrapping_shl(s)),
        NumVal::Long(x) => NumVal::Long(x.wrapping_shl(s)),
        NumVal::ULong(x) => NumVal::ULong(x.wrapping_shl(s)),
        NumVal::NInt(x) => NumVal::NInt(x.wrapping_shl(s)),
        NumVal::NUInt(x) => NumVal::NUInt(x.wrapping_shl(s)),
        NumVal::Float(_) | NumVal::Double(_) => unreachable!("shift on float"),
    }
}

pub(crate) fn num_shr(a: NumVal, cnt: i32) -> NumVal {
    let s = cnt as u32;
    match a {
        NumVal::SByte(x) => NumVal::SByte(x.wrapping_shr(s)),
        NumVal::Byte(x) => NumVal::Byte(x.wrapping_shr(s)),
        NumVal::Short(x) => NumVal::Short(x.wrapping_shr(s)),
        NumVal::UShort(x) => NumVal::UShort(x.wrapping_shr(s)),
        NumVal::Int(x) => NumVal::Int(x.wrapping_shr(s)),
        NumVal::UInt(x) => NumVal::UInt(x.wrapping_shr(s)),
        NumVal::Long(x) => NumVal::Long(x.wrapping_shr(s)),
        NumVal::ULong(x) => NumVal::ULong(x.wrapping_shr(s)),
        NumVal::NInt(x) => NumVal::NInt(x.wrapping_shr(s)),
        NumVal::NUInt(x) => NumVal::NUInt(x.wrapping_shr(s)),
        NumVal::Float(_) | NumVal::Double(_) => unreachable!("shift on float"),
    }
}

pub(crate) fn num_cmp_lt(a: NumVal, b: NumVal) -> bool {
    match (a, b) {
        (NumVal::SByte(x), NumVal::SByte(y)) => x < y,
        (NumVal::Byte(x), NumVal::Byte(y)) => x < y,
        (NumVal::Short(x), NumVal::Short(y)) => x < y,
        (NumVal::UShort(x), NumVal::UShort(y)) => x < y,
        (NumVal::Int(x), NumVal::Int(y)) => x < y,
        (NumVal::UInt(x), NumVal::UInt(y)) => x < y,
        (NumVal::Long(x), NumVal::Long(y)) => x < y,
        (NumVal::ULong(x), NumVal::ULong(y)) => x < y,
        (NumVal::NInt(x), NumVal::NInt(y)) => x < y,
        (NumVal::NUInt(x), NumVal::NUInt(y)) => x < y,
        (NumVal::Float(x), NumVal::Float(y)) => x < y,
        (NumVal::Double(x), NumVal::Double(y)) => x < y,
        _ => unreachable!("mismatched NumVal in cmp_lt"),
    }
}

pub(crate) fn num_cmp_le(a: NumVal, b: NumVal) -> bool {
    match (a, b) {
        (NumVal::SByte(x), NumVal::SByte(y)) => x <= y,
        (NumVal::Byte(x), NumVal::Byte(y)) => x <= y,
        (NumVal::Short(x), NumVal::Short(y)) => x <= y,
        (NumVal::UShort(x), NumVal::UShort(y)) => x <= y,
        (NumVal::Int(x), NumVal::Int(y)) => x <= y,
        (NumVal::UInt(x), NumVal::UInt(y)) => x <= y,
        (NumVal::Long(x), NumVal::Long(y)) => x <= y,
        (NumVal::ULong(x), NumVal::ULong(y)) => x <= y,
        (NumVal::NInt(x), NumVal::NInt(y)) => x <= y,
        (NumVal::NUInt(x), NumVal::NUInt(y)) => x <= y,
        (NumVal::Float(x), NumVal::Float(y)) => x <= y,
        (NumVal::Double(x), NumVal::Double(y)) => x <= y,
        _ => unreachable!("mismatched NumVal in cmp_le"),
    }
}

pub(crate) fn num_cmp_gt(a: NumVal, b: NumVal) -> bool {
    num_cmp_lt(b, a)
}

pub(crate) fn num_cmp_ge(a: NumVal, b: NumVal) -> bool {
    num_cmp_le(b, a)
}

pub(crate) fn val_byte_size(val: &Value, classes: &[ClassMeta]) -> Result<usize, &'static str> {
    if let Some(nv) = val.to_num_val() {
        return Ok(nv.num_kind().byte_size() as usize);
    }
    match val {
        Value::Bool(_) => Ok(1),
        Value::IntEnum { kind, .. } => Ok(kind.byte_size() as usize),
        Value::Struct(sv) => classes[sv.class_id as usize]
            .layout
            .as_ref()
            .map(|l| l.size as usize)
            .ok_or("missing layout on ToBytes struct"),
        _ => Err("unsupported value in ToBytes"),
    }
}

pub(crate) fn write_val_to_bytes(
    val: &Value,
    buf: &mut [u8],
    base_offset: usize,
    classes: &[ClassMeta],
) -> Result<(), &'static str> {
    match val {
        Value::SByte(v) => buf[base_offset] = *v as u8,
        Value::Byte(v) => buf[base_offset] = *v,
        Value::Short(v) => buf[base_offset..base_offset + 2].copy_from_slice(&v.to_le_bytes()),
        Value::UShort(v) => buf[base_offset..base_offset + 2].copy_from_slice(&v.to_le_bytes()),
        Value::Int(v) => buf[base_offset..base_offset + 4].copy_from_slice(&v.to_le_bytes()),
        Value::UInt(v) => buf[base_offset..base_offset + 4].copy_from_slice(&v.to_le_bytes()),
        Value::Long(v) => buf[base_offset..base_offset + 8].copy_from_slice(&v.to_le_bytes()),
        Value::ULong(v) => buf[base_offset..base_offset + 8].copy_from_slice(&v.to_le_bytes()),
        Value::NInt(v) => buf[base_offset..base_offset + 8].copy_from_slice(&v.to_le_bytes()),
        Value::NUInt(v) => buf[base_offset..base_offset + 8].copy_from_slice(&v.to_le_bytes()),
        Value::Float(v) => buf[base_offset..base_offset + 4].copy_from_slice(&v.to_le_bytes()),
        Value::Double(v) => buf[base_offset..base_offset + 8].copy_from_slice(&v.to_le_bytes()),
        Value::Bool(b) => buf[base_offset] = u8::from(*b),
        Value::IntEnum { kind, bits, .. } => {
            write_val_to_bytes(
                &Value::from_num_val(NumVal::from_bits_u64(*kind, *bits)),
                buf,
                base_offset,
                classes,
            )?;
        }
        Value::Struct(sv) => {
            let layout = classes[sv.class_id as usize]
                .layout
                .as_ref()
                .ok_or("missing layout on ToBytes struct")?;
            for (fval, foff) in sv.fields.iter().zip(layout.field_offsets.iter()) {
                write_val_to_bytes(fval, buf, base_offset + *foff as usize, classes)?;
            }
        }
        _ => return Err("unsupported value in ToBytes"),
    }
    Ok(())
}

pub(crate) fn read_prim_from_bytes(tag: u8, bytes: &[u8], off: usize) -> Result<Value, &'static str> {
    if tag == 12 {
        return Ok(Value::Bool(bytes[off] != 0));
    }
    let Some(nk) = NumKind::from_u8(tag) else {
        return Err("invalid primitive tag in FromBytes");
    };
    let val = match nk {
        NumKind::SByte => Value::SByte(bytes[off] as i8),
        NumKind::Byte => Value::Byte(bytes[off]),
        NumKind::Short => Value::Short(i16::from_le_bytes([bytes[off], bytes[off + 1]])),
        NumKind::UShort => Value::UShort(u16::from_le_bytes([bytes[off], bytes[off + 1]])),
        NumKind::Int => Value::Int(i32::from_le_bytes(
            bytes[off..off + 4].try_into().unwrap(),
        )),
        NumKind::UInt => Value::UInt(u32::from_le_bytes(
            bytes[off..off + 4].try_into().unwrap(),
        )),
        NumKind::Long => Value::Long(i64::from_le_bytes(
            bytes[off..off + 8].try_into().unwrap(),
        )),
        NumKind::ULong => Value::ULong(u64::from_le_bytes(
            bytes[off..off + 8].try_into().unwrap(),
        )),
        NumKind::NInt => Value::NInt(
            i64::from_le_bytes(bytes[off..off + 8].try_into().unwrap()) as isize,
        ),
        NumKind::NUInt => Value::NUInt(
            u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap()) as usize,
        ),
        NumKind::Float => Value::Float(f32::from_le_bytes(
            bytes[off..off + 4].try_into().unwrap(),
        )),
        NumKind::Double => Value::Double(f64::from_le_bytes(
            bytes[off..off + 8].try_into().unwrap(),
        )),
    };
    Ok(val)
}

pub(crate) fn read_struct_from_bytes(
    cid: u16,
    bytes: &[u8],
    base_offset: usize,
    classes: &[ClassMeta],
) -> Result<Value, &'static str> {
    let meta = &classes[cid as usize];
    let layout = meta
        .layout
        .as_ref()
        .ok_or("missing layout on FromBytes struct")?;
    let mut fields = Vec::with_capacity(meta.field_defaults.len());
    for (dtag, foff) in meta.field_defaults.iter().zip(layout.field_offsets.iter()) {
        let off = base_offset + *foff as usize;
        let fval = match dtag {
            DefaultTag::Num(nk) => read_prim_from_bytes(nk.to_u8(), bytes, off)?,
            DefaultTag::Bool => read_prim_from_bytes(12, bytes, off)?,
            DefaultTag::IntEnum(eid, nk) => {
                let raw = read_prim_from_bytes(nk.to_u8(), bytes, off)?;
                let nv = raw
                    .to_num_val()
                    .ok_or("invalid IntEnum primitive in FromBytesStruct")?;
                Value::int_enum(*eid, nv)
            }
            DefaultTag::Struct(nested_cid) => {
                read_struct_from_bytes(*nested_cid, bytes, off, classes)?
            }
            _ => return Err("non-blittable field in FromBytesStruct"),
        };
        fields.push(fval);
    }
    Ok(Value::Struct(Box::new(StructVal {
        class_id: cid,
        fields,
    })))
}

pub(crate) fn compare_sortable_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        (Value::SByte(x), Value::SByte(y)) => x.cmp(y),
        (Value::Byte(x), Value::Byte(y)) => x.cmp(y),
        (Value::Short(x), Value::Short(y)) => x.cmp(y),
        (Value::UShort(x), Value::UShort(y)) => x.cmp(y),
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::UInt(x), Value::UInt(y)) => x.cmp(y),
        (Value::Long(x), Value::Long(y)) => x.cmp(y),
        (Value::ULong(x), Value::ULong(y)) => x.cmp(y),
        (Value::NInt(x), Value::NInt(y)) => x.cmp(y),
        (Value::NUInt(x), Value::NUInt(y)) => x.cmp(y),
        (Value::Float(x), Value::Float(y)) => x.total_cmp(y),
        (Value::Double(x), Value::Double(y)) => x.total_cmp(y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (
            Value::IntEnum {
                enum_id: ea,
                kind: ka,
                bits: ba,
            },
            Value::IntEnum {
                enum_id: eb,
                kind: kb,
                bits: bb,
            },
        ) if ea == eb => {
            NumVal::from_bits_u64(*ka, *ba)
                .to_i128()
                .cmp(&NumVal::from_bits_u64(*kb, *bb).to_i128())
        }
        _ => Ordering::Equal,
    }
}
