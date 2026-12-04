use std::fmt::Write;
use std::sync::Arc;

use crate::bytecode::{ClassMeta, CompiledProgram, Constant, EnumMeta, FunctionChunk, OpCode};
use crate::permissions::PermissionManifest;
use crate::types::{
    ClassKind, ExternMeta, FfiCallbackSig, FfiCharSet, FfiType, NumKind, NumVal, ParamPassMode,
    StructLayoutInfo, StructLayoutKind, VariadicCallSig,
};
use crate::value::DefaultTag;

pub const CRE_MAGIC: &[u8; 4] = b"CRST";
pub const CRE_VERSION: u16 = 6;
pub const CRE_FLAG_OPTIMIZED: u16 = 0x0001;
const CRE_HEADER_LEN: usize = 48;

#[derive(Debug, Clone)]
pub struct CreModule {
    pub version: u16,
    pub optimized: bool,
    pub manifest: PermissionManifest,
    pub sha256_hex: String,
    pub payload_size: usize,
    pub program: CompiledProgram,
}

#[derive(Debug, Clone)]
pub struct CreInspectInfo {
    pub version: u16,
    pub optimized: bool,
    pub manifest: PermissionManifest,
    pub sha256_hex: String,
    pub payload_size: usize,
    pub class_count: usize,
    pub enum_count: usize,
    pub function_count: usize,
    pub has_entry_main: bool,
    pub externs: Vec<(String, String, String)>,
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(digest: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in digest {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

fn compute_integrity_hash(version: u16, flags: u16, manifest_bits: u32, payload: &[u8]) -> [u8; 32] {
    let mut material = Vec::with_capacity(12 + payload.len());
    material.extend_from_slice(&version.to_le_bytes());
    material.extend_from_slice(&flags.to_le_bytes());
    material.extend_from_slice(&manifest_bits.to_le_bytes());
    material.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    material.extend_from_slice(payload);
    sha256(&material)
}

pub fn encode_cre(program: &CompiledProgram) -> Vec<u8> {
    let manifest = PermissionManifest::extract_from_program(program);
    let mut payload = Vec::new();
    write_program(&mut payload, program);

    let flags: u16 = if program.optimized {
        CRE_FLAG_OPTIMIZED
    } else {
        0
    };
    let hash = compute_integrity_hash(CRE_VERSION, flags, manifest.bits(), &payload);

    let mut out = Vec::with_capacity(CRE_HEADER_LEN + payload.len());
    out.extend_from_slice(CRE_MAGIC);
    out.extend_from_slice(&CRE_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&manifest.bits().to_le_bytes());
    out.extend_from_slice(&hash);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

pub fn decode_cre(bytes: &[u8]) -> Result<CreModule, String> {
    if bytes.len() < CRE_HEADER_LEN {
        return Err("invalid .cre file: file too short for header".to_string());
    }
    if &bytes[0..4] != CRE_MAGIC {
        return Err("invalid .cre file: bad magic header (expected CRST)".to_string());
    }

    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != CRE_VERSION {
        return Err(format!(
            "unsupported .cre format version {} (expected {})",
            version, CRE_VERSION
        ));
    }
    let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
    if flags & !CRE_FLAG_OPTIMIZED != 0 {
        return Err(format!("unsupported .cre flags {:#x}", flags));
    }
    let optimized = (flags & CRE_FLAG_OPTIMIZED) != 0;
    let manifest_bits = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let mut expected_hash = [0u8; 32];
    expected_hash.copy_from_slice(&bytes[12..44]);
    let payload_len = u32::from_le_bytes([bytes[44], bytes[45], bytes[46], bytes[47]]) as usize;

    if CRE_HEADER_LEN.saturating_add(payload_len) != bytes.len() {
        return Err(format!(
            "invalid .cre file: header payload length {} does not match file size {}",
            payload_len,
            bytes.len().saturating_sub(CRE_HEADER_LEN)
        ));
    }

    let payload = &bytes[CRE_HEADER_LEN..];
    let actual_hash = compute_integrity_hash(version, flags, manifest_bits, payload);
    if actual_hash != expected_hash {
        return Err(
            "integrity check failed: .cre file is corrupted or tampered (SHA-256 mismatch)"
                .to_string(),
        );
    }

    let mut r = BinReader::new(payload);
    let mut program = read_program(&mut r)?;
    if !r.is_eof() {
        return Err("invalid .cre file: trailing bytes after bytecode payload".to_string());
    }

    for (idx, sym) in program.std_imports.iter().enumerate() {
        if crate::stdlib::global_registry().lookup(sym).is_none() {
            return Err(format!(
                "invalid .cre file: unknown stdlib import '{}' at index {}",
                sym, idx
            ));
        }
    }
    for chunk in program.functions.iter().chain(program.script.iter()) {
        for op in &chunk.code {
            if let OpCode::CallStd(idx, _) = *op {
                if (idx as usize) >= program.std_imports.len() {
                    return Err(format!(
                        "invalid .cre file: CallStd index {} out of bounds (std_imports len {})",
                        idx,
                        program.std_imports.len()
                    ));
                }
            }
        }
    }

    let extracted = PermissionManifest::extract_from_program(&program);
    let manifest = PermissionManifest::from_bits(manifest_bits);
    if extracted.bits() != manifest.bits() {
        return Err(
            "integrity check failed: .cre permission manifest does not match bytecode instructions"
                .to_string(),
        );
    }
    program.manifest = manifest;
    program.optimized = optimized;

    Ok(CreModule {
        version,
        optimized,
        manifest,
        sha256_hex: sha256_hex(&expected_hash),
        payload_size: payload_len,
        program,
    })
}

pub fn inspect_cre_bytes(bytes: &[u8]) -> Result<CreInspectInfo, String> {
    let module = decode_cre(bytes)?;
    let externs = module
        .program
        .externs
        .iter()
        .map(|ext| {
            let lib_display = if let Some(ref d) = ext.lib_default {
                d.clone()
            } else {
                let mut parts = Vec::new();
                if let Some(ref w) = ext.lib_windows {
                    parts.push(format!("win={}", w));
                }
                if let Some(ref l) = ext.lib_linux {
                    parts.push(format!("linux={}", l));
                }
                if let Some(ref m) = ext.lib_macos {
                    parts.push(format!("macos={}", m));
                }
                parts.join(",")
            };
            (ext.name.clone(), lib_display, ext.symbol.clone())
        })
        .collect();
    Ok(CreInspectInfo {
        version: module.version,
        optimized: module.optimized,
        manifest: module.manifest,
        sha256_hex: module.sha256_hex,
        payload_size: module.payload_size,
        class_count: module.program.classes.len(),
        enum_count: module.program.enums.len(),
        function_count: module.program.functions.len(),
        has_entry_main: module.program.entry_func.is_some(),
        externs,
    })
}

pub fn format_inspect_report(path_label: &str, info: &CreInspectInfo) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "=== Crust Executable (.cre) Denetimi ===");
    let _ = writeln!(out, "Dosya      : {}", path_label);
    let _ = writeln!(out, "Format     : CRST v{}", info.version);
    let _ = writeln!(
        out,
        "Opt        : {}",
        if info.optimized {
            "-O1 (optimize)"
        } else {
            "-O0 (kapali)"
        }
    );
    let _ = writeln!(out, "Butunluk   : DOGRULANDI (SHA-256: {})", info.sha256_hex);
    let _ = writeln!(
        out,
        "Icerik     : {} bayt, {} sinif, {} enum, {} fonksiyon{}",
        info.payload_size,
        info.class_count,
        info.enum_count,
        info.function_count,
        if info.has_entry_main { ", Main()" } else { "" }
    );
    let perms = info.manifest.list();
    if perms.is_empty() {
        let _ = writeln!(out, "Yetkiler   : Hicbir sistem yetkisi istemiyor (Saf VM Programi)");
    } else {
        let _ = writeln!(out, "Istenen Yetkiler ({}):", perms.len());
        for p in perms {
            let _ = writeln!(
                out,
                "  - {:<18} [{}] {} ({})",
                p.id(),
                p.risk(),
                p.label(),
                p.description()
            );
        }
    }
    if !info.externs.is_empty() {
        let _ = writeln!(out, "FFI Externs ({}):", info.externs.len());
        for (name, lib, sym) in &info.externs {
            let _ = writeln!(out, "  - {} -> {}!{}", name, lib, sym);
        }
    }
    out
}

fn write_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    write_u32(buf, bytes.len() as u32);
    buf.extend_from_slice(bytes);
}

fn write_u16_vec(buf: &mut Vec<u8>, v: &[u16]) {
    write_u32(buf, v.len() as u32);
    for &x in v {
        write_u16(buf, x);
    }
}

fn write_iface_tables(buf: &mut Vec<u8>, tables: &[(u16, Vec<u16>)]) {
    write_u32(buf, tables.len() as u32);
    for (iid, slots) in tables {
        write_u16(buf, *iid);
        write_u16_vec(buf, slots);
    }
}

fn write_layout_info(buf: &mut Vec<u8>, layout: Option<&StructLayoutInfo>) {
    match layout {
        None => buf.push(0),
        Some(info) => {
            buf.push(1);
            buf.push(match info.kind {
                StructLayoutKind::Auto => 0,
                StructLayoutKind::C => 1,
                StructLayoutKind::Packed => 2,
            });
            write_u32(buf, info.size);
            write_u32(buf, info.align);
            write_u32(buf, info.field_offsets.len() as u32);
            for &off in &info.field_offsets {
                write_u32(buf, off);
            }
        }
    }
}

fn write_i128(buf: &mut Vec<u8>, v: i128) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_default_tag(buf: &mut Vec<u8>, tag: DefaultTag) {
    match tag {
        DefaultTag::Num(nk) => buf.push(nk.to_u8()),
        DefaultTag::Bool => buf.push(12),
        DefaultTag::String => buf.push(13),
        DefaultTag::Null => buf.push(14),
        DefaultTag::Weak => buf.push(15),
        DefaultTag::Struct(cid) => {
            buf.push(16);
            write_u16(buf, cid);
        }
        DefaultTag::IntEnum(eid, nk) => {
            buf.push(17);
            write_u16(buf, eid);
            buf.push(nk.to_u8());
        }
        DefaultTag::EmptySpan => buf.push(18),
    }
}

fn write_program(buf: &mut Vec<u8>, program: &CompiledProgram) {
    write_u32(buf, program.classes.len() as u32);
    for cls in &program.classes {
        write_str(buf, &cls.name);
        buf.push(match cls.kind {
            ClassKind::Class => 0,
            ClassKind::Struct => 1,
            ClassKind::Record => 2,
            ClassKind::Tuple => 3,
        });
        write_layout_info(buf, cls.layout.as_ref());
        write_u32(buf, cls.field_names.len() as u32);
        for fname in &cls.field_names {
            write_str(buf, fname);
        }
        write_u32(buf, cls.field_defaults.len() as u32);
        for &dtag in &cls.field_defaults {
            write_default_tag(buf, dtag);
        }
        write_u16_vec(buf, &cls.dtor_chain);
        write_u16_vec(buf, &cls.ancestors);
        write_u16_vec(buf, &cls.vtable);
        write_iface_tables(buf, &cls.iface_tables);
    }

    write_u32(buf, program.enums.len() as u32);
    for en in &program.enums {
        write_str(buf, &en.name);
        match en.underlying {
            Some(nk) => {
                buf.push(1);
                buf.push(nk.to_u8());
            }
            None => buf.push(0),
        }
        buf.push(if en.is_flags { 1 } else { 0 });
        write_u32(buf, en.variant_values.len() as u32);
        for &v in &en.variant_values {
            write_i128(buf, v);
        }
        write_u32(buf, en.variant_names.len() as u32);
        for vname in &en.variant_names {
            write_str(buf, vname);
        }
        write_iface_tables(buf, &en.iface_tables);
    }

    write_u32(buf, program.functions.len() as u32);
    for f in &program.functions {
        write_chunk(buf, f);
    }

    write_u32(buf, program.global_count as u32);
    write_u32(buf, program.global_names.len() as u32);
    for gn in &program.global_names {
        write_str(buf, gn);
    }

    match &program.script {
        Some(sc) => {
            buf.push(1);
            write_chunk(buf, sc);
        }
        None => buf.push(0),
    }

    match program.entry_func {
        Some(ef) => {
            buf.push(1);
            write_u16(buf, ef);
        }
        None => buf.push(0),
    }

    write_u16(buf, program.exception_class_id);
    write_u16(buf, program.permission_denied_class_id);
    write_u16(buf, program.ffi_exception_class_id);

    write_u32(buf, program.externs.len() as u32);
    for ext in &program.externs {
        write_extern_meta(buf, ext);
    }

    write_u32(buf, program.variadic_sigs.len() as u32);
    for vs in &program.variadic_sigs {
        write_u16(buf, vs.extern_id);
        write_u32(buf, vs.vararg_types.len() as u32);
        for vt in &vs.vararg_types {
            write_ffi_type(buf, vt);
        }
    }

    write_u32(buf, program.callback_sigs.len() as u32);
    for cb in &program.callback_sigs {
        write_u32(buf, cb.params.len() as u32);
        for p in &cb.params {
            write_ffi_type(buf, p);
        }
        write_ffi_type(buf, &cb.return_ty);
    }

    write_u32(buf, program.std_imports.len() as u32);
    for sym in &program.std_imports {
        write_str(buf, sym);
    }
}

fn write_opt_str(buf: &mut Vec<u8>, opt: Option<&str>) {
    match opt {
        None => buf.push(0),
        Some(s) => {
            buf.push(1);
            write_str(buf, s);
        }
    }
}

fn write_ffi_type(buf: &mut Vec<u8>, ty: &FfiType) {
    match ty {
        FfiType::Void => buf.push(0),
        FfiType::Num(nk) => {
            buf.push(1);
            buf.push(nk.to_u8());
        }
        FfiType::Bool => buf.push(2),
        FfiType::CString(cs) => {
            buf.push(3);
            buf.push(cs.to_u8());
        }
        FfiType::CStringNullable(cs) => {
            buf.push(4);
            buf.push(cs.to_u8());
        }
        FfiType::Array {
            elem,
            readonly,
            nullable,
        } => {
            buf.push(5);
            write_ffi_type(buf, elem);
            buf.push(u8::from(*readonly));
            buf.push(u8::from(*nullable));
        }
        FfiType::Span { elem, readonly } => {
            buf.push(6);
            write_ffi_type(buf, elem);
            buf.push(u8::from(*readonly));
        }
        FfiType::Struct(cid) => {
            buf.push(7);
            write_u16(buf, *cid);
        }
        FfiType::ByRef { inner, mode } => {
            buf.push(8);
            write_ffi_type(buf, inner);
            buf.push(mode.to_u8());
        }
        FfiType::Callback(sig_id) => {
            buf.push(9);
            write_u16(buf, *sig_id);
        }
    }
}

fn write_extern_meta(buf: &mut Vec<u8>, ext: &ExternMeta) {
    write_str(buf, &ext.name);
    write_str(buf, &ext.symbol);
    write_opt_str(buf, ext.lib_default.as_deref());
    write_opt_str(buf, ext.lib_windows.as_deref());
    write_opt_str(buf, ext.lib_linux.as_deref());
    write_opt_str(buf, ext.lib_macos.as_deref());
    buf.push(ext.charset.to_u8());
    write_u32(buf, ext.params.len() as u32);
    for p in &ext.params {
        write_ffi_type(buf, p);
    }
    write_ffi_type(buf, &ext.return_ty);
    buf.push(u8::from(ext.is_variadic));
}

fn write_chunk(buf: &mut Vec<u8>, chunk: &FunctionChunk) {
    write_str(buf, &chunk.name);
    buf.push(chunk.arity);
    write_u16(buf, chunk.local_count);
    buf.push(if chunk.has_receiver { 1 } else { 0 });

    write_u32(buf, chunk.code.len() as u32);
    for &op in &chunk.code {
        write_op(buf, op);
    }

    write_u32(buf, chunk.lines.len() as u32);
    for &line in &chunk.lines {
        write_u32(buf, line as u32);
    }

    write_u32(buf, chunk.constants.len() as u32);
    for c in &chunk.constants {
        match c {
            Constant::Num(nv) => {
                buf.push(0);
                buf.push(nv.num_kind().to_u8());
                write_u64(buf, nv.to_bits_u64());
            }
            Constant::String(s) => {
                buf.push(1);
                write_str(buf, s);
            }
        }
    }
}

fn write_op(buf: &mut Vec<u8>, op: OpCode) {
    match op {
        OpCode::Const(a) => {
            buf.push(0);
            write_u16(buf, a);
        }
        OpCode::Null => buf.push(1),
        OpCode::True => buf.push(2),
        OpCode::False => buf.push(3),
        OpCode::Pop => buf.push(4),
        OpCode::Dup => buf.push(5),
        OpCode::GetLocal(a) => {
            buf.push(6);
            write_u16(buf, a);
        }
        OpCode::SetLocal(a) => {
            buf.push(7);
            write_u16(buf, a);
        }
        OpCode::ClearLocals(a, b) => {
            buf.push(8);
            write_u16(buf, a);
            write_u16(buf, b);
        }
        OpCode::GetGlobal(a) => {
            buf.push(9);
            write_u16(buf, a);
        }
        OpCode::SetGlobal(a) => {
            buf.push(10);
            write_u16(buf, a);
        }
        OpCode::MakeWeak => buf.push(11),
        OpCode::UpgradeWeak => buf.push(12),
        OpCode::WeakIsAlive => buf.push(13),
        OpCode::NewCell => buf.push(14),
        OpCode::LoadCell => buf.push(15),
        OpCode::StoreCell => buf.push(16),
        OpCode::MakeClosure(a, b) => {
            buf.push(17);
            write_u16(buf, a);
            write_u16(buf, b);
        }
        OpCode::GetUpvalue(a) => {
            buf.push(18);
            write_u16(buf, a);
        }
        OpCode::SetUpvalue(a) => {
            buf.push(19);
            write_u16(buf, a);
        }
        OpCode::GetUpvalueCell(a) => {
            buf.push(20);
            write_u16(buf, a);
        }
        OpCode::CallClosure(a) => {
            buf.push(21);
            buf.push(a);
        }
        OpCode::CastNum(a, b) => {
            buf.push(22);
            buf.push(a);
            buf.push(b);
        }
        OpCode::ToString => buf.push(23),
        OpCode::AddNum(nk) => {
            buf.push(24);
            buf.push(nk);
        }
        OpCode::SubNum(nk) => {
            buf.push(25);
            buf.push(nk);
        }
        OpCode::MulNum(nk) => {
            buf.push(26);
            buf.push(nk);
        }
        OpCode::DivNum(nk) => {
            buf.push(27);
            buf.push(nk);
        }
        OpCode::ModNum(nk) => {
            buf.push(28);
            buf.push(nk);
        }
        OpCode::NegNum(nk) => {
            buf.push(29);
            buf.push(nk);
        }
        OpCode::BitAnd(nk) => {
            buf.push(30);
            buf.push(nk);
        }
        OpCode::BitOr(nk) => {
            buf.push(31);
            buf.push(nk);
        }
        OpCode::BitXor(nk) => {
            buf.push(32);
            buf.push(nk);
        }
        OpCode::BitNot(nk) => {
            buf.push(33);
            buf.push(nk);
        }
        OpCode::Shl(nk) => {
            buf.push(34);
            buf.push(nk);
        }
        OpCode::Shr(nk) => {
            buf.push(35);
            buf.push(nk);
        }
        OpCode::LtNum(nk) => {
            buf.push(36);
            buf.push(nk);
        }
        OpCode::LeNum(nk) => {
            buf.push(37);
            buf.push(nk);
        }
        OpCode::GtNum(nk) => {
            buf.push(38);
            buf.push(nk);
        }
        OpCode::GeNum(nk) => {
            buf.push(39);
            buf.push(nk);
        }
        OpCode::Concat => buf.push(40),
        OpCode::StringLen => buf.push(41),
        OpCode::Eq => buf.push(42),
        OpCode::Ne => buf.push(43),
        OpCode::Not => buf.push(44),
        OpCode::Jump(a) => {
            buf.push(45);
            write_u32(buf, a);
        }
        OpCode::JumpIfFalse(a) => {
            buf.push(46);
            write_u32(buf, a);
        }
        OpCode::JumpIfFalseKeep(a) => {
            buf.push(47);
            write_u32(buf, a);
        }
        OpCode::JumpIfTrueKeep(a) => {
            buf.push(48);
            write_u32(buf, a);
        }
        OpCode::JumpIfNullKeep(a) => {
            buf.push(49);
            write_u32(buf, a);
        }
        OpCode::JumpIfNotNullKeep(a) => {
            buf.push(50);
            write_u32(buf, a);
        }
        OpCode::PushHandler(a) => {
            buf.push(51);
            write_u32(buf, a);
        }
        OpCode::PopHandler => buf.push(52),
        OpCode::Throw => buf.push(53),
        OpCode::Call(a, b) => {
            buf.push(54);
            write_u16(buf, a);
            buf.push(b);
        }
        OpCode::CallVirtual(a, b) => {
            buf.push(55);
            write_u16(buf, a);
            buf.push(b);
        }
        OpCode::CallInterface(a, b, c) => {
            buf.push(56);
            write_u16(buf, a);
            write_u16(buf, b);
            buf.push(c);
        }
        OpCode::CallStd(a, b) => {
            buf.push(57);
            write_u16(buf, a);
            buf.push(b);
        }
        OpCode::Return => buf.push(58),
        OpCode::ReturnVoid => buf.push(59),
        OpCode::NewInstance(a) => {
            buf.push(60);
            write_u16(buf, a);
        }
        OpCode::NewStruct(a) => {
            buf.push(61);
            write_u16(buf, a);
        }
        OpCode::GetField(a) => {
            buf.push(62);
            write_u16(buf, a);
        }
        OpCode::SetField(a) => {
            buf.push(63);
            write_u16(buf, a);
        }
        OpCode::SetStructFieldCopy(a) => {
            buf.push(64);
            write_u16(buf, a);
        }
        OpCode::IsClass(a) => {
            buf.push(65);
            write_u16(buf, a);
        }
        OpCode::IsEnum(a) => {
            buf.push(66);
            write_u16(buf, a);
        }
        OpCode::IsInterface(a) => {
            buf.push(67);
            write_u16(buf, a);
        }
        OpCode::IsPrimitive(a) => {
            buf.push(68);
            buf.push(a);
        }
        OpCode::MakeEnum(a, b, c) => {
            buf.push(69);
            write_u16(buf, a);
            write_u16(buf, b);
            buf.push(c);
        }
        OpCode::CheckEnumTag(a) => {
            buf.push(70);
            write_u16(buf, a);
        }
        OpCode::GetEnumField(a) => {
            buf.push(71);
            write_u16(buf, a);
        }
        OpCode::NewArray(a) => {
            buf.push(72);
            buf.push(a);
        }
        OpCode::NewStructArray(a) => {
            buf.push(73);
            write_u16(buf, a);
        }
        OpCode::MakeArray(a) => {
            buf.push(74);
            write_u16(buf, a);
        }
        OpCode::GetIndex => buf.push(75),
        OpCode::SetIndex => buf.push(76),
        OpCode::ArrayLen => buf.push(77),
        OpCode::ToBytes => buf.push(78),
        OpCode::FromBytesPrim(a) => {
            buf.push(79);
            buf.push(a);
        }
        OpCode::FromBytesStruct(a) => {
            buf.push(80);
            write_u16(buf, a);
        }
        OpCode::MakeIntEnum(a) => {
            buf.push(81);
            write_u16(buf, a);
        }
        OpCode::UnboxIntEnum => buf.push(82),
        OpCode::NewIntEnumArray(a) => {
            buf.push(83);
            write_u16(buf, a);
        }
        OpCode::CallExtern(a, b) => {
            buf.push(84);
            write_u16(buf, a);
            buf.push(b);
        }
        OpCode::CallExternVar(a, b) => {
            buf.push(85);
            write_u16(buf, a);
            buf.push(b);
        }
        OpCode::PinCallback(a) => {
            buf.push(86);
            write_u16(buf, a);
        }
        OpCode::StoreLocal(a) => {
            buf.push(87);
            write_u16(buf, a);
        }
        OpCode::StoreGlobal(a) => {
            buf.push(88);
            write_u16(buf, a);
        }
        OpCode::JumpIfTrue(a) => {
            buf.push(89);
            write_u32(buf, a);
        }
        OpCode::AddInt => buf.push(90),
        OpCode::SubInt => buf.push(91),
        OpCode::MulInt => buf.push(92),
        OpCode::LtInt => buf.push(93),
        OpCode::LeInt => buf.push(94),
        OpCode::GtInt => buf.push(95),
        OpCode::GeInt => buf.push(96),
        OpCode::AddDouble => buf.push(97),
        OpCode::SubDouble => buf.push(98),
        OpCode::MulDouble => buf.push(99),
        OpCode::IncLocalInt(a, delta) => {
            buf.push(100);
            write_u16(buf, a);
            write_u16(buf, delta as u16);
        }
        OpCode::LtIntJumpIfFalse(a) => {
            buf.push(101);
            write_u32(buf, a);
        }
        OpCode::LeIntJumpIfFalse(a) => {
            buf.push(102);
            write_u32(buf, a);
        }
        OpCode::DivDouble => buf.push(103),
        OpCode::NegDouble => buf.push(104),
        OpCode::LtDouble => buf.push(105),
        OpCode::LeDouble => buf.push(106),
        OpCode::GtDouble => buf.push(107),
        OpCode::GeDouble => buf.push(108),
        OpCode::SqrtDouble => buf.push(109),
        OpCode::BitAndInt => buf.push(110),
        OpCode::LeDoubleJumpIfFalse(t) => {
            buf.push(111);
            write_u32(buf, t);
        }
        OpCode::LtDoubleJumpIfFalse(t) => {
            buf.push(112);
            write_u32(buf, t);
        }
        OpCode::LtLocalsIntJumpIfFalse(a, b, t) => {
            buf.push(113);
            buf.push(a);
            buf.push(b);
            write_u32(buf, t);
        }
        OpCode::LeLocalsIntJumpIfFalse(a, b, t) => {
            buf.push(114);
            buf.push(a);
            buf.push(b);
            write_u32(buf, t);
        }
        OpCode::LeLocalIntConstJumpIfFalse(a, c, t) => {
            buf.push(115);
            buf.push(a);
            buf.push(c as u8);
            write_u32(buf, t);
        }
        OpCode::AddLocalIntConst(slot, k) => {
            buf.push(116);
            write_u16(buf, slot);
            write_u16(buf, k as u16);
        }
        OpCode::AddAssignLocalInt(dst, src) => {
            buf.push(117);
            write_u16(buf, dst);
            write_u16(buf, src);
        }
        OpCode::IncLocalLong(slot, k) => {
            buf.push(118);
            write_u16(buf, slot);
            write_u16(buf, k as u16);
        }
        OpCode::AddLocalsDouble(a, b) => {
            buf.push(119);
            write_u16(buf, a);
            write_u16(buf, b);
        }
        OpCode::SubLocalsDouble(a, b) => {
            buf.push(120);
            write_u16(buf, a);
            write_u16(buf, b);
        }
        OpCode::MulLocalsDouble(a, b) => {
            buf.push(121);
            write_u16(buf, a);
            write_u16(buf, b);
        }
        OpCode::AddLocalDouble(slot) => {
            buf.push(122);
            write_u16(buf, slot);
        }
        OpCode::SubLocalDouble(slot) => {
            buf.push(123);
            write_u16(buf, slot);
        }
        OpCode::MulLocalDouble(slot) => {
            buf.push(124);
            write_u16(buf, slot);
        }
        OpCode::CopyLocal(dst, src) => {
            buf.push(125);
            write_u16(buf, dst);
            write_u16(buf, src);
        }
        OpCode::ReturnLocal(slot) => {
            buf.push(126);
            write_u16(buf, slot);
        }
        OpCode::GetLocalField(obj, f) => {
            buf.push(127);
            write_u16(buf, obj);
            write_u16(buf, f);
        }
        OpCode::StoreField(f) => {
            buf.push(128);
            write_u16(buf, f);
        }
        OpCode::AddAssignLocalFieldDouble(obj, f) => {
            buf.push(129);
            write_u16(buf, obj);
            write_u16(buf, f);
        }
        OpCode::SubAssignLocalFieldDouble(obj, f) => {
            buf.push(130);
            write_u16(buf, obj);
            write_u16(buf, f);
        }
        OpCode::GetLocalIndex(arr, idx) => {
            buf.push(131);
            write_u16(buf, arr);
            write_u16(buf, idx);
        }
        OpCode::StoreIndex => buf.push(132),
        OpCode::StoreLocalIndexBool(arr, idx, val) => {
            buf.push(133);
            write_u16(buf, arr);
            write_u16(buf, idx);
            buf.push(u8::from(val));
        }
        OpCode::LtLocalIntConstIdxJumpIfFalse(a, c, t) => {
            buf.push(134);
            buf.push(a);
            buf.push(c);
            write_u32(buf, t);
        }
        OpCode::LeLocalIntConstIdxJumpIfFalse(a, c, t) => {
            buf.push(135);
            buf.push(a);
            buf.push(c);
            write_u32(buf, t);
        }
        OpCode::LeDoubleConstJumpIfFalse(c, t) => {
            buf.push(136);
            buf.push(c);
            write_u32(buf, t);
        }
        OpCode::GetLocalIndexJumpIfFalse(arr, idx, t) => {
            buf.push(137);
            buf.push(arr);
            buf.push(idx);
            write_u32(buf, t);
        }
        OpCode::AddMulLocalsDouble(a, b) => {
            buf.push(138);
            write_u16(buf, a);
            write_u16(buf, b);
        }
        OpCode::SubMulLocalsDouble(a, b) => {
            buf.push(139);
            write_u16(buf, a);
            write_u16(buf, b);
        }
        OpCode::MulConstLocalDouble(c, s) => {
            buf.push(140);
            write_u16(buf, c);
            write_u16(buf, s);
        }
        OpCode::StoreAddLocalDouble(dst, rhs) => {
            buf.push(141);
            write_u16(buf, dst);
            write_u16(buf, rhs);
        }
        OpCode::BitAndLocalIntConst(s, mask) => {
            buf.push(142);
            write_u16(buf, s);
            write_u16(buf, mask as u16);
        }
        OpCode::GetLocalIndexPop(arr) => {
            buf.push(143);
            write_u16(buf, arr);
        }
        OpCode::SubLocalFieldsDouble(a, b, f) => {
            buf.push(144);
            buf.push(a);
            buf.push(b);
            write_u16(buf, f);
        }
        OpCode::MulLocalAndFieldDouble(l, obj, f) => {
            buf.push(145);
            buf.push(l);
            buf.push(obj);
            write_u16(buf, f);
        }
    }
}

struct BinReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "invalid .cre payload: length overflow".to_string())?;
        if end > self.bytes.len() {
            return Err("invalid .cre payload: unexpected end of data".to_string());
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool, String> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid .cre payload: bad bool byte {}", other)),
        }
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let s = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let s = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        let s = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn read_str(&mut self) -> Result<String, String> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_string())
            .map_err(|_| "invalid .cre payload: non-UTF-8 string".to_string())
    }

    fn read_u16_vec(&mut self) -> Result<Vec<u16>, String> {
        let len = self.read_u32()? as usize;
        let mut out = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            out.push(self.read_u16()?);
        }
        Ok(out)
    }

    fn read_iface_tables(&mut self) -> Result<Vec<(u16, Vec<u16>)>, String> {
        let len = self.read_u32()? as usize;
        let mut out = Vec::with_capacity(len.min(256));
        for _ in 0..len {
            let iid = self.read_u16()?;
            let slots = self.read_u16_vec()?;
            out.push((iid, slots));
        }
        Ok(out)
    }
}

fn read_layout_info(r: &mut BinReader<'_>) -> Result<Option<StructLayoutInfo>, String> {
    match r.read_u8()? {
        0 => Ok(None),
        1 => {
            let kind = match r.read_u8()? {
                0 => StructLayoutKind::Auto,
                1 => StructLayoutKind::C,
                2 => StructLayoutKind::Packed,
                other => return Err(format!("invalid .cre payload: bad layout kind {}", other)),
            };
            let size = r.read_u32()?;
            let align = r.read_u32()?;
            let count = r.read_u32()? as usize;
            let mut field_offsets = Vec::with_capacity(count.min(4096));
            for _ in 0..count {
                field_offsets.push(r.read_u32()?);
            }
            Ok(Some(StructLayoutInfo {
                kind,
                size,
                align,
                field_offsets,
            }))
        }
        other => Err(format!("invalid .cre payload: bad layout flag {}", other)),
    }
}

fn read_i128(r: &mut BinReader<'_>) -> Result<i128, String> {
    let s = r.read_bytes(16)?;
    let arr: [u8; 16] = s.try_into().unwrap();
    Ok(i128::from_le_bytes(arr))
}

fn read_default_tag(r: &mut BinReader<'_>) -> Result<DefaultTag, String> {
    let tag = r.read_u8()?;
    if let Some(nk) = NumKind::from_u8(tag) {
        return Ok(DefaultTag::Num(nk));
    }
    match tag {
        12 => Ok(DefaultTag::Bool),
        13 => Ok(DefaultTag::String),
        14 => Ok(DefaultTag::Null),
        15 => Ok(DefaultTag::Weak),
        16 => Ok(DefaultTag::Struct(r.read_u16()?)),
        17 => {
            let eid = r.read_u16()?;
            let nk_byte = r.read_u8()?;
            let nk = NumKind::from_u8(nk_byte).ok_or_else(|| {
                format!("invalid .cre payload: bad IntEnum NumKind {}", nk_byte)
            })?;
            Ok(DefaultTag::IntEnum(eid, nk))
        }
        18 => Ok(DefaultTag::EmptySpan),
        other => Err(format!("invalid .cre payload: unknown default tag {}", other)),
    }
}

fn read_program(r: &mut BinReader<'_>) -> Result<CompiledProgram, String> {
    let class_count = r.read_u32()? as usize;
    let mut classes = Vec::with_capacity(class_count.min(1024));
    for _ in 0..class_count {
        let name = r.read_str()?;
        let kind = match r.read_u8()? {
            0 => ClassKind::Class,
            1 => ClassKind::Struct,
            2 => ClassKind::Record,
            3 => ClassKind::Tuple,
            other => return Err(format!("invalid .cre payload: bad ClassKind {}", other)),
        };
        let layout = read_layout_info(r)?;
        let fcount = r.read_u32()? as usize;
        let mut field_names = Vec::with_capacity(fcount.min(1024));
        for _ in 0..fcount {
            field_names.push(r.read_str()?);
        }
        let dcount = r.read_u32()? as usize;
        let mut field_defaults = Vec::with_capacity(dcount.min(1024));
        for _ in 0..dcount {
            field_defaults.push(read_default_tag(r)?);
        }
        let dtor_chain = r.read_u16_vec()?;
        let ancestors = r.read_u16_vec()?;
        let vtable = r.read_u16_vec()?;
        let iface_tables = r.read_iface_tables()?;
        classes.push(ClassMeta {
            name,
            kind,
            layout,
            field_names,
            field_defaults,
            dtor_chain,
            ancestors,
            vtable,
            iface_tables,
        });
    }

    let enum_count = r.read_u32()? as usize;
    let mut enums = Vec::with_capacity(enum_count.min(1024));
    for _ in 0..enum_count {
        let name = r.read_str()?;
        let underlying = match r.read_u8()? {
            0 => None,
            1 => {
                let kb = r.read_u8()?;
                Some(NumKind::from_u8(kb).ok_or_else(|| {
                    format!("invalid .cre payload: bad enum underlying NumKind {}", kb)
                })?)
            }
            other => return Err(format!("invalid .cre payload: bad enum underlying flag {}", other)),
        };
        let is_flags = r.read_bool()?;
        let val_count = r.read_u32()? as usize;
        let mut variant_values = Vec::with_capacity(val_count.min(1024));
        for _ in 0..val_count {
            variant_values.push(read_i128(r)?);
        }
        let vcount = r.read_u32()? as usize;
        let mut variant_names = Vec::with_capacity(vcount.min(1024));
        for _ in 0..vcount {
            variant_names.push(r.read_str()?);
        }
        let iface_tables = r.read_iface_tables()?;
        enums.push(EnumMeta {
            name,
            underlying,
            is_flags,
            variant_values,
            variant_names,
            iface_tables,
        });
    }

    let fn_count = r.read_u32()? as usize;
    let mut functions = Vec::with_capacity(fn_count.min(4096));
    for _ in 0..fn_count {
        functions.push(read_chunk(r)?);
    }

    let global_count = r.read_u32()? as usize;
    let gn_count = r.read_u32()? as usize;
    let mut global_names = Vec::with_capacity(gn_count.min(4096));
    for _ in 0..gn_count {
        global_names.push(r.read_str()?);
    }

    let script = if r.read_bool()? {
        Some(read_chunk(r)?)
    } else {
        None
    };

    let entry_func = if r.read_bool()? {
        Some(r.read_u16()?)
    } else {
        None
    };

    let exception_class_id = r.read_u16()?;
    let permission_denied_class_id = r.read_u16()?;
    let ffi_exception_class_id = r.read_u16()?;

    let ext_count = r.read_u32()? as usize;
    let mut externs = Vec::with_capacity(ext_count.min(1024));
    for _ in 0..ext_count {
        externs.push(read_extern_meta(r)?);
    }

    let var_count = r.read_u32()? as usize;
    let mut variadic_sigs = Vec::with_capacity(var_count.min(1024));
    for _ in 0..var_count {
        let extern_id = r.read_u16()?;
        let vlen = r.read_u32()? as usize;
        let mut vararg_types = Vec::with_capacity(vlen.min(64));
        for _ in 0..vlen {
            vararg_types.push(read_ffi_type(r, 0)?);
        }
        variadic_sigs.push(VariadicCallSig {
            extern_id,
            vararg_types,
        });
    }

    let cb_count = r.read_u32()? as usize;
    let mut callback_sigs = Vec::with_capacity(cb_count.min(1024));
    for _ in 0..cb_count {
        let plen = r.read_u32()? as usize;
        let mut params = Vec::with_capacity(plen.min(64));
        for _ in 0..plen {
            params.push(read_ffi_type(r, 0)?);
        }
        let return_ty = read_ffi_type(r, 0)?;
        callback_sigs.push(FfiCallbackSig { params, return_ty });
    }

    let std_count = r.read_u32()? as usize;
    let mut std_imports = Vec::with_capacity(std_count.min(4096));
    for _ in 0..std_count {
        std_imports.push(r.read_str()?);
    }

    Ok(CompiledProgram {
        classes,
        enums,
        functions,
        global_count,
        global_names,
        script,
        entry_func,
        exception_class_id,
        permission_denied_class_id,
        ffi_exception_class_id,
        externs,
        variadic_sigs,
        callback_sigs,
        std_imports,
        manifest: PermissionManifest::empty(),
        optimized: false,
    })
}

fn read_opt_str(r: &mut BinReader<'_>) -> Result<Option<String>, String> {
    if r.read_bool()? {
        Ok(Some(r.read_str()?))
    } else {
        Ok(None)
    }
}

fn read_ffi_type(r: &mut BinReader<'_>, depth: usize) -> Result<FfiType, String> {
    if depth > 32 {
        return Err("invalid .cre payload: nested FfiType depth exceeded".to_string());
    }
    match r.read_u8()? {
        0 => Ok(FfiType::Void),
        1 => {
            let b = r.read_u8()?;
            let nk = NumKind::from_u8(b)
                .ok_or_else(|| format!("invalid .cre payload: bad FfiType NumKind {}", b))?;
            Ok(FfiType::Num(nk))
        }
        2 => Ok(FfiType::Bool),
        3 => {
            let b = r.read_u8()?;
            let cs = FfiCharSet::from_u8(b)
                .ok_or_else(|| format!("invalid .cre payload: bad FfiCharSet {}", b))?;
            Ok(FfiType::CString(cs))
        }
        4 => {
            let b = r.read_u8()?;
            let cs = FfiCharSet::from_u8(b)
                .ok_or_else(|| format!("invalid .cre payload: bad FfiCharSet {}", b))?;
            Ok(FfiType::CStringNullable(cs))
        }
        5 => {
            let elem = Box::new(read_ffi_type(r, depth + 1)?);
            let readonly = r.read_bool()?;
            let nullable = r.read_bool()?;
            Ok(FfiType::Array {
                elem,
                readonly,
                nullable,
            })
        }
        6 => {
            let elem = Box::new(read_ffi_type(r, depth + 1)?);
            let readonly = r.read_bool()?;
            Ok(FfiType::Span { elem, readonly })
        }
        7 => Ok(FfiType::Struct(r.read_u16()?)),
        8 => {
            let inner = Box::new(read_ffi_type(r, depth + 1)?);
            let b = r.read_u8()?;
            let mode = ParamPassMode::from_u8(b)
                .ok_or_else(|| format!("invalid .cre payload: bad ParamPassMode {}", b))?;
            Ok(FfiType::ByRef { inner, mode })
        }
        9 => Ok(FfiType::Callback(r.read_u16()?)),
        other => Err(format!("invalid .cre payload: bad FfiType tag {}", other)),
    }
}

fn read_extern_meta(r: &mut BinReader<'_>) -> Result<ExternMeta, String> {
    let name = r.read_str()?;
    let symbol = r.read_str()?;
    let lib_default = read_opt_str(r)?;
    let lib_windows = read_opt_str(r)?;
    let lib_linux = read_opt_str(r)?;
    let lib_macos = read_opt_str(r)?;
    let cs_byte = r.read_u8()?;
    let charset = FfiCharSet::from_u8(cs_byte)
        .ok_or_else(|| format!("invalid .cre payload: bad extern CharSet {}", cs_byte))?;
    let plen = r.read_u32()? as usize;
    let mut params = Vec::with_capacity(plen.min(64));
    for _ in 0..plen {
        params.push(read_ffi_type(r, 0)?);
    }
    let return_ty = read_ffi_type(r, 0)?;
    let is_variadic = r.read_bool()?;
    Ok(ExternMeta {
        name,
        symbol,
        lib_default,
        lib_windows,
        lib_linux,
        lib_macos,
        charset,
        params,
        return_ty,
        is_variadic,
    })
}

fn read_chunk(r: &mut BinReader<'_>) -> Result<FunctionChunk, String> {
    let name = r.read_str()?;
    let arity = r.read_u8()?;
    let local_count = r.read_u16()?;
    let has_receiver = r.read_bool()?;

    let code_len = r.read_u32()? as usize;
    let mut code = Vec::with_capacity(code_len.min(16384));
    for _ in 0..code_len {
        code.push(read_op(r)?);
    }

    let lines_len = r.read_u32()? as usize;
    let mut lines = Vec::with_capacity(lines_len.min(16384));
    for _ in 0..lines_len {
        lines.push(r.read_u32()? as usize);
    }

    let const_len = r.read_u32()? as usize;
    let mut constants = Vec::with_capacity(const_len.min(4096));
    for _ in 0..const_len {
        match r.read_u8()? {
            0 => {
                let kind_byte = r.read_u8()?;
                let nk = NumKind::from_u8(kind_byte).ok_or_else(|| {
                    format!("invalid .cre payload: bad numeric constant kind {}", kind_byte)
                })?;
                let bits = r.read_u64()?;
                constants.push(Constant::Num(NumVal::from_bits_u64(nk, bits)));
            }
            1 => constants.push(Constant::String(Arc::new(r.read_str()?))),
            other => return Err(format!("invalid .cre payload: bad constant tag {}", other)),
        }
    }

    Ok(FunctionChunk {
        name,
        arity,
        local_count,
        has_receiver,
        code,
        lines,
        constants,
    })
}

fn read_op(r: &mut BinReader<'_>) -> Result<OpCode, String> {
    match r.read_u8()? {
        0 => Ok(OpCode::Const(r.read_u16()?)),
        1 => Ok(OpCode::Null),
        2 => Ok(OpCode::True),
        3 => Ok(OpCode::False),
        4 => Ok(OpCode::Pop),
        5 => Ok(OpCode::Dup),
        6 => Ok(OpCode::GetLocal(r.read_u16()?)),
        7 => Ok(OpCode::SetLocal(r.read_u16()?)),
        8 => Ok(OpCode::ClearLocals(r.read_u16()?, r.read_u16()?)),
        9 => Ok(OpCode::GetGlobal(r.read_u16()?)),
        10 => Ok(OpCode::SetGlobal(r.read_u16()?)),
        11 => Ok(OpCode::MakeWeak),
        12 => Ok(OpCode::UpgradeWeak),
        13 => Ok(OpCode::WeakIsAlive),
        14 => Ok(OpCode::NewCell),
        15 => Ok(OpCode::LoadCell),
        16 => Ok(OpCode::StoreCell),
        17 => Ok(OpCode::MakeClosure(r.read_u16()?, r.read_u16()?)),
        18 => Ok(OpCode::GetUpvalue(r.read_u16()?)),
        19 => Ok(OpCode::SetUpvalue(r.read_u16()?)),
        20 => Ok(OpCode::GetUpvalueCell(r.read_u16()?)),
        21 => Ok(OpCode::CallClosure(r.read_u8()?)),
        22 => Ok(OpCode::CastNum(r.read_u8()?, r.read_u8()?)),
        23 => Ok(OpCode::ToString),
        24 => Ok(OpCode::AddNum(r.read_u8()?)),
        25 => Ok(OpCode::SubNum(r.read_u8()?)),
        26 => Ok(OpCode::MulNum(r.read_u8()?)),
        27 => Ok(OpCode::DivNum(r.read_u8()?)),
        28 => Ok(OpCode::ModNum(r.read_u8()?)),
        29 => Ok(OpCode::NegNum(r.read_u8()?)),
        30 => Ok(OpCode::BitAnd(r.read_u8()?)),
        31 => Ok(OpCode::BitOr(r.read_u8()?)),
        32 => Ok(OpCode::BitXor(r.read_u8()?)),
        33 => Ok(OpCode::BitNot(r.read_u8()?)),
        34 => Ok(OpCode::Shl(r.read_u8()?)),
        35 => Ok(OpCode::Shr(r.read_u8()?)),
        36 => Ok(OpCode::LtNum(r.read_u8()?)),
        37 => Ok(OpCode::LeNum(r.read_u8()?)),
        38 => Ok(OpCode::GtNum(r.read_u8()?)),
        39 => Ok(OpCode::GeNum(r.read_u8()?)),
        40 => Ok(OpCode::Concat),
        41 => Ok(OpCode::StringLen),
        42 => Ok(OpCode::Eq),
        43 => Ok(OpCode::Ne),
        44 => Ok(OpCode::Not),
        45 => Ok(OpCode::Jump(r.read_u32()?)),
        46 => Ok(OpCode::JumpIfFalse(r.read_u32()?)),
        47 => Ok(OpCode::JumpIfFalseKeep(r.read_u32()?)),
        48 => Ok(OpCode::JumpIfTrueKeep(r.read_u32()?)),
        49 => Ok(OpCode::JumpIfNullKeep(r.read_u32()?)),
        50 => Ok(OpCode::JumpIfNotNullKeep(r.read_u32()?)),
        51 => Ok(OpCode::PushHandler(r.read_u32()?)),
        52 => Ok(OpCode::PopHandler),
        53 => Ok(OpCode::Throw),
        54 => Ok(OpCode::Call(r.read_u16()?, r.read_u8()?)),
        55 => Ok(OpCode::CallVirtual(r.read_u16()?, r.read_u8()?)),
        56 => Ok(OpCode::CallInterface(
            r.read_u16()?,
            r.read_u16()?,
            r.read_u8()?,
        )),
        57 => Ok(OpCode::CallStd(r.read_u16()?, r.read_u8()?)),
        58 => Ok(OpCode::Return),
        59 => Ok(OpCode::ReturnVoid),
        60 => Ok(OpCode::NewInstance(r.read_u16()?)),
        61 => Ok(OpCode::NewStruct(r.read_u16()?)),
        62 => Ok(OpCode::GetField(r.read_u16()?)),
        63 => Ok(OpCode::SetField(r.read_u16()?)),
        64 => Ok(OpCode::SetStructFieldCopy(r.read_u16()?)),
        65 => Ok(OpCode::IsClass(r.read_u16()?)),
        66 => Ok(OpCode::IsEnum(r.read_u16()?)),
        67 => Ok(OpCode::IsInterface(r.read_u16()?)),
        68 => Ok(OpCode::IsPrimitive(r.read_u8()?)),
        69 => Ok(OpCode::MakeEnum(r.read_u16()?, r.read_u16()?, r.read_u8()?)),
        70 => Ok(OpCode::CheckEnumTag(r.read_u16()?)),
        71 => Ok(OpCode::GetEnumField(r.read_u16()?)),
        72 => Ok(OpCode::NewArray(r.read_u8()?)),
        73 => Ok(OpCode::NewStructArray(r.read_u16()?)),
        74 => Ok(OpCode::MakeArray(r.read_u16()?)),
        75 => Ok(OpCode::GetIndex),
        76 => Ok(OpCode::SetIndex),
        77 => Ok(OpCode::ArrayLen),
        78 => Ok(OpCode::ToBytes),
        79 => Ok(OpCode::FromBytesPrim(r.read_u8()?)),
        80 => Ok(OpCode::FromBytesStruct(r.read_u16()?)),
        81 => Ok(OpCode::MakeIntEnum(r.read_u16()?)),
        82 => Ok(OpCode::UnboxIntEnum),
        83 => Ok(OpCode::NewIntEnumArray(r.read_u16()?)),
        84 => Ok(OpCode::CallExtern(r.read_u16()?, r.read_u8()?)),
        85 => Ok(OpCode::CallExternVar(r.read_u16()?, r.read_u8()?)),
        86 => Ok(OpCode::PinCallback(r.read_u16()?)),
        87 => Ok(OpCode::StoreLocal(r.read_u16()?)),
        88 => Ok(OpCode::StoreGlobal(r.read_u16()?)),
        89 => Ok(OpCode::JumpIfTrue(r.read_u32()?)),
        90 => Ok(OpCode::AddInt),
        91 => Ok(OpCode::SubInt),
        92 => Ok(OpCode::MulInt),
        93 => Ok(OpCode::LtInt),
        94 => Ok(OpCode::LeInt),
        95 => Ok(OpCode::GtInt),
        96 => Ok(OpCode::GeInt),
        97 => Ok(OpCode::AddDouble),
        98 => Ok(OpCode::SubDouble),
        99 => Ok(OpCode::MulDouble),
        100 => Ok(OpCode::IncLocalInt(r.read_u16()?, r.read_u16()? as i16)),
        101 => Ok(OpCode::LtIntJumpIfFalse(r.read_u32()?)),
        102 => Ok(OpCode::LeIntJumpIfFalse(r.read_u32()?)),
        103 => Ok(OpCode::DivDouble),
        104 => Ok(OpCode::NegDouble),
        105 => Ok(OpCode::LtDouble),
        106 => Ok(OpCode::LeDouble),
        107 => Ok(OpCode::GtDouble),
        108 => Ok(OpCode::GeDouble),
        109 => Ok(OpCode::SqrtDouble),
        110 => Ok(OpCode::BitAndInt),
        111 => Ok(OpCode::LeDoubleJumpIfFalse(r.read_u32()?)),
        112 => Ok(OpCode::LtDoubleJumpIfFalse(r.read_u32()?)),
        113 => Ok(OpCode::LtLocalsIntJumpIfFalse(
            r.read_u8()?,
            r.read_u8()?,
            r.read_u32()?,
        )),
        114 => Ok(OpCode::LeLocalsIntJumpIfFalse(
            r.read_u8()?,
            r.read_u8()?,
            r.read_u32()?,
        )),
        115 => Ok(OpCode::LeLocalIntConstJumpIfFalse(
            r.read_u8()?,
            r.read_u8()? as i8,
            r.read_u32()?,
        )),
        116 => Ok(OpCode::AddLocalIntConst(r.read_u16()?, r.read_u16()? as i16)),
        117 => Ok(OpCode::AddAssignLocalInt(r.read_u16()?, r.read_u16()?)),
        118 => Ok(OpCode::IncLocalLong(r.read_u16()?, r.read_u16()? as i16)),
        119 => Ok(OpCode::AddLocalsDouble(r.read_u16()?, r.read_u16()?)),
        120 => Ok(OpCode::SubLocalsDouble(r.read_u16()?, r.read_u16()?)),
        121 => Ok(OpCode::MulLocalsDouble(r.read_u16()?, r.read_u16()?)),
        122 => Ok(OpCode::AddLocalDouble(r.read_u16()?)),
        123 => Ok(OpCode::SubLocalDouble(r.read_u16()?)),
        124 => Ok(OpCode::MulLocalDouble(r.read_u16()?)),
        125 => Ok(OpCode::CopyLocal(r.read_u16()?, r.read_u16()?)),
        126 => Ok(OpCode::ReturnLocal(r.read_u16()?)),
        127 => Ok(OpCode::GetLocalField(r.read_u16()?, r.read_u16()?)),
        128 => Ok(OpCode::StoreField(r.read_u16()?)),
        129 => Ok(OpCode::AddAssignLocalFieldDouble(r.read_u16()?, r.read_u16()?)),
        130 => Ok(OpCode::SubAssignLocalFieldDouble(r.read_u16()?, r.read_u16()?)),
        131 => Ok(OpCode::GetLocalIndex(r.read_u16()?, r.read_u16()?)),
        132 => Ok(OpCode::StoreIndex),
        133 => Ok(OpCode::StoreLocalIndexBool(
            r.read_u16()?,
            r.read_u16()?,
            r.read_bool()?,
        )),
        134 => Ok(OpCode::LtLocalIntConstIdxJumpIfFalse(
            r.read_u8()?,
            r.read_u8()?,
            r.read_u32()?,
        )),
        135 => Ok(OpCode::LeLocalIntConstIdxJumpIfFalse(
            r.read_u8()?,
            r.read_u8()?,
            r.read_u32()?,
        )),
        136 => Ok(OpCode::LeDoubleConstJumpIfFalse(
            r.read_u8()?,
            r.read_u32()?,
        )),
        137 => Ok(OpCode::GetLocalIndexJumpIfFalse(
            r.read_u8()?,
            r.read_u8()?,
            r.read_u32()?,
        )),
        138 => Ok(OpCode::AddMulLocalsDouble(r.read_u16()?, r.read_u16()?)),
        139 => Ok(OpCode::SubMulLocalsDouble(r.read_u16()?, r.read_u16()?)),
        140 => Ok(OpCode::MulConstLocalDouble(r.read_u16()?, r.read_u16()?)),
        141 => Ok(OpCode::StoreAddLocalDouble(r.read_u16()?, r.read_u16()?)),
        142 => Ok(OpCode::BitAndLocalIntConst(
            r.read_u16()?,
            r.read_u16()? as i16,
        )),
        143 => Ok(OpCode::GetLocalIndexPop(r.read_u16()?)),
        144 => Ok(OpCode::SubLocalFieldsDouble(
            r.read_u8()?,
            r.read_u8()?,
            r.read_u16()?,
        )),
        145 => Ok(OpCode::MulLocalAndFieldDouble(
            r.read_u8()?,
            r.read_u8()?,
            r.read_u16()?,
        )),
        other => Err(format!("invalid .cre payload: unknown opcode tag {}", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_fips_vectors() {
        assert_eq!(
            sha256_hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
