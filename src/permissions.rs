use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::bytecode::{CompiledProgram, OpCode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Permission {
    FsRead,
    FsWrite,
    EnvRead,
    ProcessEnumerate,
    FfiLoad,
    FfiMemory,
}

impl Permission {
    pub fn all() -> &'static [Permission] {
        &[
            Permission::FsRead,
            Permission::FsWrite,
            Permission::EnvRead,
            Permission::ProcessEnumerate,
            Permission::FfiLoad,
            Permission::FfiMemory,
        ]
    }

    pub fn bit(self) -> u32 {
        match self {
            Permission::FsRead => 1 << 0,
            Permission::FsWrite => 1 << 1,
            Permission::EnvRead => 1 << 2,
            Permission::ProcessEnumerate => 1 << 3,
            Permission::FfiLoad => 1 << 4,
            Permission::FfiMemory => 1 << 5,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Permission::FsRead => "fs.read",
            Permission::FsWrite => "fs.write",
            Permission::EnvRead => "env.read",
            Permission::ProcessEnumerate => "process.enumerate",
            Permission::FfiLoad => "ffi.load",
            Permission::FfiMemory => "ffi.memory",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim() {
            "fs.read" => Some(Permission::FsRead),
            "fs.write" => Some(Permission::FsWrite),
            "env.read" => Some(Permission::EnvRead),
            "process.enumerate" => Some(Permission::ProcessEnumerate),
            "ffi.load" => Some(Permission::FfiLoad),
            "ffi.memory" => Some(Permission::FfiMemory),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Permission::FsRead => "Dosya Sistemi Okuma",
            Permission::FsWrite => "Dosya Sistemi Yazma",
            Permission::EnvRead => "Ortam Degiskenleri",
            Permission::ProcessEnumerate => "Surec Listeleme",
            Permission::FfiLoad => "Native Kutuphane Yukleme (FFI)",
            Permission::FfiMemory => "Ham Bellek Erisimi (FFI)",
        }
    }

    pub fn risk(self) -> &'static str {
        match self {
            Permission::FsRead => "YUKSEK",
            Permission::FsWrite => "YUKSEK",
            Permission::EnvRead => "ORTA",
            Permission::ProcessEnumerate => "YUKSEK",
            Permission::FfiLoad => "KRITIK",
            Permission::FfiMemory => "KRITIK",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Permission::FsRead => "Diskteki dosyalari ve klasor iceriklerini okuma",
            Permission::FsWrite => "Diskte dosya olusturma, degistirme ve silme",
            Permission::EnvRead => "Ortam degiskenlerini ve calisma dizinini okuma",
            Permission::ProcessEnumerate => "Bilgisayarda calisan aktif surecleri listeleme",
            Permission::FfiLoad => "Harici C/sistem kutuphanelerini (.dll/.so/.dylib) yukleme ve cagirma",
            Permission::FfiMemory => "Native pointer uzerinden bellek ayirma, okuma, yazma ve kalici callback olusturma",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PermissionManifest {
    bits: u32,
}

impl PermissionManifest {
    pub fn empty() -> Self {
        Self { bits: 0 }
    }

    pub fn from_bits(bits: u32) -> Self {
        Self { bits }
    }

    pub fn bits(self) -> u32 {
        self.bits
    }

    pub fn insert(&mut self, perm: Permission) {
        self.bits |= perm.bit();
    }

    pub fn contains(self, perm: Permission) -> bool {
        (self.bits & perm.bit()) != 0
    }

    pub fn is_empty(self) -> bool {
        self.bits == 0
    }

    pub fn list(self) -> Vec<Permission> {
        Permission::all()
            .iter()
            .copied()
            .filter(|p| self.contains(*p))
            .collect()
    }

    pub fn extract_from_program(program: &CompiledProgram) -> Self {
        let mut manifest = Self::empty();
        for chunk in program.functions.iter().chain(program.script.iter()) {
            for op in &chunk.code {
                match op {
                    OpCode::CallStd(idx, _) => {
                        if let Some(perm) = program
                            .std_imports
                            .get(*idx as usize)
                            .and_then(|sym| crate::stdlib::global_registry().required_permission(sym))
                        {
                            manifest.insert(perm);
                        }
                    }
                    OpCode::CallExtern(_, _) | OpCode::CallExternVar(_, _) => {
                        manifest.insert(Permission::FfiLoad);
                    }
                    OpCode::PinCallback(_) => {
                        manifest.insert(Permission::FfiMemory);
                    }
                    _ => {}
                }
            }
        }
        manifest
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiScopeRule {
    pub lib: String,
    pub symbol: Option<String>,
}

pub fn parse_ffi_scope(spec: &str) -> FfiScopeRule {
    let trimmed = spec.trim();
    if let Some(bang_pos) = trimmed.find('!') {
        let lib = trimmed[..bang_pos].trim().to_string();
        let sym = trimmed[bang_pos + 1..].trim();
        return FfiScopeRule {
            lib,
            symbol: if sym.is_empty() { None } else { Some(sym.to_string()) },
        };
    }
    // Preserve Windows drive colon `C:\...` by only splitting on `:` after byte index 1 (rfind avoids splitting drive prefix).
    if let Some(colon_pos) = trimmed.rfind(':') {
        if colon_pos > 1 {
            let lib = trimmed[..colon_pos].trim().to_string();
            let sym = trimmed[colon_pos + 1..].trim();
            return FfiScopeRule {
                lib,
                symbol: if sym.is_empty() { None } else { Some(sym.to_string()) },
            };
        }
    }
    FfiScopeRule {
        lib: trimmed.to_string(),
        symbol: None,
    }
}

impl FfiScopeRule {
    pub fn matches(&self, target_lib: &str, target_sym: &str) -> bool {
        let lib_ok = lib_name_matches(&self.lib, target_lib);
        if !lib_ok {
            return false;
        }
        match &self.symbol {
            Some(s) => s == target_sym,
            None => true,
        }
    }
}

fn lib_name_matches(rule_lib: &str, target_lib: &str) -> bool {
    let rule_has_sep = rule_lib.contains('/') || rule_lib.contains('\\');
    let target_name = if !rule_has_sep {
        Path::new(target_lib)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(target_lib)
    } else {
        target_lib
    };
    #[cfg(target_os = "windows")]
    {
        rule_lib.eq_ignore_ascii_case(target_lib) || (!rule_has_sep && rule_lib.eq_ignore_ascii_case(target_name))
    }
    #[cfg(not(target_os = "windows"))]
    {
        rule_lib == target_lib || (!rule_has_sep && rule_lib == target_name)
    }
}

#[derive(Debug, Clone)]
pub enum PermissionAction {
    AllowAll,
    AllowScoped {
        roots: Vec<PathBuf>,
        fallback: Box<PermissionAction>,
    },
    AllowFfiScoped {
        rules: Vec<FfiScopeRule>,
        fallback: Box<PermissionAction>,
    },
    Virtual,
    Deny,
}

#[derive(Debug, Clone)]
pub enum ResolvedFsAction {
    Real(PathBuf),
    Virtual,
    Deny,
}

#[derive(Debug, Clone)]
pub struct PermissionPolicy {
    rules: HashMap<Permission, PermissionAction>,
    default_action: PermissionAction,
}

impl Default for PermissionPolicy {
    fn default() -> Self {
        Self::sandbox_all()
    }
}

impl PermissionPolicy {
    pub fn sandbox_all() -> Self {
        Self {
            rules: HashMap::new(),
            default_action: PermissionAction::Virtual,
        }
    }

    pub fn allow_all() -> Self {
        Self {
            rules: HashMap::new(),
            default_action: PermissionAction::AllowAll,
        }
    }

    pub fn deny_all() -> Self {
        Self {
            rules: HashMap::new(),
            default_action: PermissionAction::Deny,
        }
    }

    pub fn set(&mut self, perm: Permission, action: PermissionAction) {
        self.rules.insert(perm, action);
    }

    pub fn allow_scoped_path(
        &mut self,
        perm: Permission,
        root: PathBuf,
        fallback: PermissionAction,
    ) {
        match self.rules.get_mut(&perm) {
            Some(PermissionAction::AllowScoped { roots, fallback: fb }) => {
                roots.push(root);
                *fb = Box::new(fallback);
            }
            _ => {
                self.rules.insert(
                    perm,
                    PermissionAction::AllowScoped {
                        roots: vec![root],
                        fallback: Box::new(fallback),
                    },
                );
            }
        }
    }

    pub fn allow_ffi_scoped(
        &mut self,
        rule: FfiScopeRule,
        fallback: PermissionAction,
    ) {
        match self.rules.get_mut(&Permission::FfiLoad) {
            Some(PermissionAction::AllowFfiScoped { rules, fallback: fb }) => {
                rules.push(rule);
                *fb = Box::new(fallback);
            }
            _ => {
                self.rules.insert(
                    Permission::FfiLoad,
                    PermissionAction::AllowFfiScoped {
                        rules: vec![rule],
                        fallback: Box::new(fallback),
                    },
                );
            }
        }
    }

    pub fn check_ffi_load(&self, lib: &str, sym: &str) -> Result<(), String> {
        self.check_ffi_load_with_action(self.action_for(Permission::FfiLoad), lib, sym)
    }

    fn check_ffi_load_with_action(
        &self,
        action: &PermissionAction,
        lib: &str,
        sym: &str,
    ) -> Result<(), String> {
        match action {
            PermissionAction::AllowAll => Ok(()),
            PermissionAction::AllowFfiScoped { rules, fallback } => {
                if rules.iter().any(|r| r.matches(lib, sym)) {
                    Ok(())
                } else {
                    self.check_ffi_load_with_action(fallback, lib, sym)
                }
            }
            PermissionAction::Virtual => Err(format!(
                "FFI library/symbol '{}!{}' cannot be invoked in virtual sandbox mode",
                lib, sym
            )),
            PermissionAction::Deny | PermissionAction::AllowScoped { .. } => Err(format!(
                "permission denied for FFI library/symbol '{}!{}'",
                lib, sym
            )),
        }
    }

    pub fn check_ffi_memory(&self, op: &str) -> Result<(), String> {
        match self.action_for(Permission::FfiMemory) {
            PermissionAction::AllowAll => Ok(()),
            PermissionAction::Virtual => Err(format!(
                "'{}' cannot be invoked in virtual sandbox mode",
                op
            )),
            _ => Err(format!("permission denied for '{}'", op)),
        }
    }

    pub fn has_explicit_rule(&self, perm: Permission) -> bool {
        self.rules.contains_key(&perm)
    }

    pub fn action_for(&self, perm: Permission) -> &PermissionAction {
        self.rules.get(&perm).unwrap_or(&self.default_action)
    }

    pub fn resolve_fs_action(&self, perm: Permission, raw_path: &str) -> ResolvedFsAction {
        self.resolve_fs_with_action(self.action_for(perm), raw_path)
    }

    fn resolve_fs_with_action(
        &self,
        action: &PermissionAction,
        raw_path: &str,
    ) -> ResolvedFsAction {
        match action {
            PermissionAction::AllowAll => ResolvedFsAction::Real(PathBuf::from(raw_path)),
            PermissionAction::Virtual => ResolvedFsAction::Virtual,
            PermissionAction::Deny => ResolvedFsAction::Deny,
            PermissionAction::AllowScoped { roots, fallback } => {
                let candidate = normalize_host_path(Path::new(raw_path));
                let in_scope = roots.iter().any(|root| {
                    let norm_root = normalize_host_path(root);
                    path_within_root(&candidate, &norm_root)
                });
                if in_scope {
                    ResolvedFsAction::Real(candidate)
                } else {
                    self.resolve_fs_with_action(fallback, raw_path)
                }
            }
            PermissionAction::AllowFfiScoped { .. } => ResolvedFsAction::Deny,
        }
    }
}

pub fn normalize_host_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };

    let lexical = lexical_normalize(&abs);

    // Resolve symlinks/junctions along the deepest existing ancestor, while preserving
    // non-existent child segments (so writes to new files inside allowed folders work cleanly).
    let mut existing = lexical.as_path();
    let mut tail: Vec<String> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        tail.push(name.to_string_lossy().into_owned());
        match existing.parent() {
            Some(p) => existing = p,
            None => break,
        }
    }

    let mut base = if existing.exists() {
        match std::fs::canonicalize(existing) {
            Ok(canon) => strip_win_verbatim_prefix(&canon),
            Err(_) => lexical.clone(),
        }
    } else {
        lexical
    };

    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    base
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    out.pop();
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

fn strip_win_verbatim_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

fn path_within_root(candidate: &Path, root: &Path) -> bool {
    let cand_parts = comparable_components(candidate);
    let root_parts = comparable_components(root);
    if cand_parts.len() < root_parts.len() {
        return false;
    }
    cand_parts[..root_parts.len()] == root_parts[..]
}

fn comparable_components(path: &Path) -> Vec<String> {
    path.components()
        .map(|c| {
            let s = c.as_os_str().to_string_lossy();
            if cfg!(windows) {
                s.to_ascii_lowercase()
            } else {
                s.into_owned()
            }
        })
        .collect()
}

#[derive(Debug, Default, Clone)]
pub struct VirtualFs {
    files: BTreeMap<String, String>,
}

impl VirtualFs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn normalize_virtual_path(raw: &str) -> String {
        let unified = raw.trim().replace('\\', "/");
        let is_drive = unified.len() >= 2
            && unified.as_bytes()[0].is_ascii_alphabetic()
            && unified.as_bytes()[1] == b':';

        let seeded = if unified.starts_with('/') {
            unified
        } else if is_drive {
            format!("/{}", unified)
        } else if unified.is_empty() || unified == "." {
            "/sandbox".to_string()
        } else {
            format!("/sandbox/{}", unified)
        };

        let mut segs: Vec<String> = Vec::new();
        for (idx, part) in seeded.split('/').enumerate() {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                segs.pop();
                continue;
            }
            if idx == 1 && is_drive && cfg!(windows) {
                segs.push(part.to_ascii_lowercase());
            } else {
                segs.push(part.to_string());
            }
        }

        if segs.is_empty() {
            "/".to_string()
        } else {
            format!("/{}", segs.join("/"))
        }
    }

    pub fn read_text(&self, path: &str) -> String {
        let key = Self::normalize_virtual_path(path);
        self.files.get(&key).cloned().unwrap_or_default()
    }

    pub fn exists(&self, path: &str) -> bool {
        let key = Self::normalize_virtual_path(path);
        if self.files.contains_key(&key) {
            return true;
        }
        let dir_prefix = if key == "/" {
            "/".to_string()
        } else {
            format!("{}/", key)
        };
        self.files.keys().any(|k| k.starts_with(&dir_prefix))
    }

    pub fn write_text(&mut self, path: &str, content: String) {
        let key = Self::normalize_virtual_path(path);
        self.files.insert(key, content);
    }

    pub fn append_text(&mut self, path: &str, content: &str) {
        let key = Self::normalize_virtual_path(path);
        self.files.entry(key).or_default().push_str(content);
    }

    pub fn delete(&mut self, path: &str) -> bool {
        let key = Self::normalize_virtual_path(path);
        self.files.remove(&key).is_some()
    }

    pub fn list_dir(&self, path: &str) -> Vec<String> {
        let dir = Self::normalize_virtual_path(path);
        let prefix = if dir == "/" {
            "/".to_string()
        } else {
            format!("{}/", dir)
        };
        let mut entries = BTreeSet::new();
        for k in self.files.keys() {
            if let Some(rest) = k.strip_prefix(&prefix) {
                if let Some(child) = rest.split('/').next() {
                    if !child.is_empty() {
                        entries.insert(child.to_string());
                    }
                }
            }
        }
        entries.into_iter().collect()
    }
}

pub fn enumerate_host_processes() -> Vec<String> {
    #[cfg(windows)]
    {
        if let Ok(out) = Command::new("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut list = Vec::new();
                for line in text.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let mut fields = parse_csv_row(trimmed);
                    if fields.len() >= 2 {
                        let pid = fields.swap_remove(1);
                        let name = fields.swap_remove(0);
                        list.push(format!("{} (pid={})", name, pid));
                    }
                }
                if !list.is_empty() {
                    return list;
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Ok(out) = Command::new("ps").args(["-e", "-o", "comm=,pid="]).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut list = Vec::new();
                for line in text.lines() {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 2 {
                        let pid = parts[parts.len() - 1];
                        let name = parts[..parts.len() - 1].join(" ");
                        list.push(format!("{} (pid={})", name, pid));
                    }
                }
                if !list.is_empty() {
                    return list;
                }
            }
        }
    }

    vec![format!("crust (pid={})", std::process::id())]
}

#[cfg(windows)]
fn parse_csv_row(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                chars.next();
                cur.push('"');
            } else {
                in_quotes = !in_quotes;
            }
        } else if c == ',' && !in_quotes {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}
