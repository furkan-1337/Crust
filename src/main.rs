use std::env;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process;

use crust::cre::format_inspect_report;
use crust::permissions::{
    parse_ffi_scope, FfiScopeRule, Permission, PermissionAction, PermissionPolicy,
};
use crust::register::{
    register_cre_association, unregister_cre_association, RegisterOptions, UnregisterOptions,
};
use crust::types::ExternMeta;
use crust::{
    build_cre_file_with_opt, check_files, compile_files_with_opt, disassemble_cre_file,
    disassemble_files_with_opt, inspect_cre_file, load_cre_file, run_program_with_policy_and_jit,
    run_program_with_policy_profiled, OptLevel, ProfileFormat, ReplSession,
};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    match args.as_slice() {
        [] => run_repl(),
        [cmd] if cmd == "repl" => run_repl(),
        [flag] if flag == "--help" || flag == "-h" => print_usage(),
        [cmd, rest @ ..] if cmd == "build" && !rest.is_empty() => build_paths(rest),
        [cmd, rest @ ..] if cmd == "inspect" && !rest.is_empty() => inspect_paths(rest),
        [cmd, rest @ ..] if cmd == "run" && !rest.is_empty() => run_with_args(rest),
        [cmd, rest @ ..] if cmd == "check" && !rest.is_empty() => check_paths(rest),
        [cmd, rest @ ..] if cmd == "disasm" && !rest.is_empty() => disasm_paths(rest),
        [cmd, rest @ ..] if cmd == "register" => register_cmd(rest),
        [cmd, rest @ ..] if cmd == "unregister" => unregister_cmd(rest),
        rest if !rest.is_empty() && rest.iter().any(|a| !a.starts_with('-')) => {
            run_with_args(rest)
        }
        _ => {
            eprintln!("error: invalid arguments");
            print_usage();
            process::exit(2);
        }
    }
}

fn print_usage() {
    println!("Crust v0.10 — C#-like systems language on a Bytecode VM");
    println!();
    println!("Usage:");
    println!("  crust                           Start interactive REPL");
    println!("  crust repl                      Start interactive REPL");
    println!("  crust build [opts] <path>... [-o out]");
    println!("                                  Compile .crust source(s) to a .cre executable");
    println!("  crust inspect [--pause-on-exit] <file.cre>");
    println!("                                  Inspect .cre header, SHA-256 hash, and permissions");
    println!("  crust run [flags] <path>...     Execute .cre or .crust with permission enforcement");
    println!("  crust [flags] <path>            Shorthand for `crust run [flags] <path>`");
    println!("  crust check <path>...           Type-check .crust file(s) or directory");
    println!("  crust disasm [opts] <path>...   Print compiled bytecode disassembly (.crust or .cre)");
    println!("  crust register [--in-place] [--add-path]");
    println!("                                  Register .cre files to open with crust.exe (Windows HKCU)");
    println!("  crust unregister [--remove-bin]");
    println!("                                  Remove Windows HKCU .cre file association");
    println!("  crust --help                    Show this help message");
    println!();
    println!("Execution & UX flags:");
    println!("  -O1, --opt                          Enable HIR & bytecode optimizations (default)");
    println!("  -O0, --no-opt                       Disable compiler optimizations");
    println!("  --jit / --no-jit                    Enable or disable Cranelift native JIT");
    println!("  --pause-on-exit                     Wait for Enter before exiting (useful for double-click)");
    println!("  --profile[=text|json|folded]        Print VM execution profile to stderr");
    println!("  --profile-out=<path>                Write VM execution profile report to a file");
    println!();
    println!("Run permission flags:");
    println!("  --sandbox                           Default virtual sandbox for all permissions (non-interactive)");
    println!("  --allow-all                         Allow all requested permissions (non-interactive)");
    println!("  --deny-all                          Deny all requested permissions (throws PermissionDeniedException)");
    println!("  --allow=<perm>[:<scope>]            Allow a permission (folder scope for fs.read/fs.write;");
    println!("                                      lib[:sym|!sym] scope for ffi.load)");
    println!("  --virtual=<perm>                    Serve synthetic/in-memory virtual sandbox for a permission");
    println!("  --deny=<perm>                       Deny a permission (throws PermissionDeniedException)");
    println!("  --scope-fallback=virtual|deny       Fallback outside allowed --allow=<perm>:<scope> rules");
    println!();
    println!("Permissions: fs.read, fs.write, env.read, process.enumerate, ffi.load, ffi.memory");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PolicyPreset {
    None,
    Sandbox,
    AllowAll,
    DenyAll,
}

enum ExplicitRule {
    AllowAll,
    AllowScoped(PathBuf),
    AllowFfiScoped(FfiScopeRule),
    Virtual,
    Deny,
}

enum ScopeSpec {
    Path(PathBuf),
    Ffi(FfiScopeRule),
}

fn is_cre_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("cre"))
        .unwrap_or(false)
}

fn parse_perm_arg(spec: &str, allow_scope: bool) -> Result<(Permission, Option<ScopeSpec>), String> {
    if let Some((perm_str, scope_str)) = spec.split_once(':') {
        let perm = Permission::from_id(perm_str.trim())
            .ok_or_else(|| format!("unknown permission '{}'", perm_str.trim()))?;
        if !allow_scope {
            return Err(format!("scoped rule not supported on this flag for '{}'", perm.id()));
        }
        let trimmed = scope_str.trim();
        if matches!(perm, Permission::FsRead | Permission::FsWrite) {
            if trimmed.is_empty() {
                return Err(format!("empty folder path in '--allow={}'", spec));
            }
            return Ok((perm, Some(ScopeSpec::Path(PathBuf::from(trimmed)))));
        }
        if perm == Permission::FfiLoad {
            let rule = parse_ffi_scope(trimmed);
            if rule.lib.is_empty() {
                return Err(format!(
                    "empty library name in '--allow={}' (expected ffi.load:<lib> or ffi.load:<lib>:<sym>)",
                    spec
                ));
            }
            return Ok((perm, Some(ScopeSpec::Ffi(rule))));
        }
        Err(format!(
            "scope is only supported for 'fs.read', 'fs.write', and 'ffi.load', not '{}'",
            perm.id()
        ))
    } else {
        let perm = Permission::from_id(spec.trim())
            .ok_or_else(|| format!("unknown permission '{}'", spec.trim()))?;
        Ok((perm, None))
    }
}

fn default_cre_output(first_input: &Path) -> PathBuf {
    if first_input.is_dir() {
        let name = first_input
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("out");
        PathBuf::from(format!("{}.cre", name))
    } else {
        first_input.with_extension("cre")
    }
}

fn build_paths(raw: &[String]) {
    let mut out_path: Option<PathBuf> = None;
    let mut opt_level = OptLevel::O1;
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut i = 0;

    while i < raw.len() {
        let arg = &raw[i];
        if arg == "-o" || arg == "--out" {
            if i + 1 >= raw.len() {
                eprintln!("error: missing output path after '{}'", arg);
                process::exit(2);
            }
            out_path = Some(PathBuf::from(&raw[i + 1]));
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--out=") {
            if val.is_empty() {
                eprintln!("error: empty output path in '--out='");
                process::exit(2);
            }
            out_path = Some(PathBuf::from(val));
            i += 1;
        } else if arg == "-O0" || arg == "--no-opt" {
            opt_level = OptLevel::O0;
            i += 1;
        } else if arg == "-O1" || arg == "--opt" {
            opt_level = OptLevel::O1;
            i += 1;
        } else if arg.starts_with('-') {
            eprintln!("error: unknown build flag '{}'", arg);
            process::exit(2);
        } else {
            inputs.push(PathBuf::from(arg));
            i += 1;
        }
    }

    if inputs.is_empty() {
        eprintln!("error: `crust build` requires at least one input .crust file or directory");
        process::exit(2);
    }

    let final_out = out_path.unwrap_or_else(|| default_cre_output(&inputs[0]));
    let input_refs: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();

    match build_cre_file_with_opt(&input_refs, &final_out, opt_level) {
        Ok(info) => {
            let label = final_out.display().to_string();
            println!("Built: {}", label);
            print!("{}", format_inspect_report(&label, &info));
        }
        Err(err) => {
            eprintln!("{}", err);
            process::exit(1);
        }
    }
}

fn wait_for_enter_if(pause: bool) {
    if !pause {
        return;
    }
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    eprint!("\nKapatmak icin Enter'a basin...");
    let _ = io::stderr().flush();
    let mut dummy = String::new();
    let _ = io::stdin().read_line(&mut dummy);
}

fn inspect_paths(raw: &[String]) {
    let mut pause_on_exit = false;
    let mut path: Option<&str> = None;

    for arg in raw {
        match arg.as_str() {
            "--pause-on-exit" => pause_on_exit = true,
            _ if arg.starts_with('-') => {
                eprintln!("error: unknown inspect flag '{}'", arg);
                process::exit(2);
            }
            _ => {
                if path.is_some() {
                    eprintln!("error: `crust inspect` expects a single .cre path");
                    process::exit(2);
                }
                path = Some(arg.as_str());
            }
        }
    }

    let Some(target) = path else {
        eprintln!("error: `crust inspect` requires a .cre path");
        process::exit(2);
    };

    match inspect_cre_file(Path::new(target)) {
        Ok(info) => {
            print!("{}", format_inspect_report(target, &info));
            wait_for_enter_if(pause_on_exit);
        }
        Err(err) => {
            eprintln!("{}", err);
            wait_for_enter_if(pause_on_exit);
            process::exit(1);
        }
    }
}

fn register_cmd(raw: &[String]) {
    let mut opts = RegisterOptions::default();
    for arg in raw {
        match arg.as_str() {
            "--in-place" => opts.in_place = true,
            "--add-path" => opts.add_to_path = true,
            _ => {
                eprintln!("error: unknown register flag '{}'", arg);
                eprintln!("usage: crust register [--in-place] [--add-path]");
                process::exit(2);
            }
        }
    }

    match register_cre_association(opts) {
        Ok(report) => {
            println!(
                "Crust .cre dosya iliskilendirmesi kaydedildi (HKCU\\Software\\Classes\\.cre -> Crust.Executable)."
            );
            println!(
                "Yurutucu: {}{}",
                report.exe_path.display(),
                if report.copied_exe { " (kopyalandi)" } else { "" }
            );
            println!("Sag tik menusu: Calistir, Sandbox'ta Calistir, Denetle (Inspect)");
            if report.added_to_path {
                if let Some(dir) = report.exe_path.parent() {
                    println!("Kullanici PATH'ine eklendi: {}", dir.display());
                }
            }
            if let Some(warn) = report.user_choice_warning {
                eprintln!("uyari: {}", warn);
            }
        }
        Err(err) => {
            eprintln!("error: {}", err);
            process::exit(1);
        }
    }
}

fn unregister_cmd(raw: &[String]) {
    let mut opts = UnregisterOptions::default();
    for arg in raw {
        match arg.as_str() {
            "--remove-bin" => opts.remove_bin = true,
            _ => {
                eprintln!("error: unknown unregister flag '{}'", arg);
                eprintln!("usage: crust unregister [--remove-bin]");
                process::exit(2);
            }
        }
    }

    match unregister_cre_association(opts) {
        Ok(report) => {
            println!(
                "Crust .cre iliskilendirmesi temizlendi (ext={}, prog_id={}, bin={}).",
                report.removed_ext_key, report.removed_prog_id, report.removed_bin
            );
        }
        Err(err) => {
            eprintln!("error: {}", err);
            process::exit(1);
        }
    }
}

fn run_with_args(raw: &[String]) {
    let mut preset = PolicyPreset::None;
    let mut opt_level = OptLevel::O1;
    let mut jit_enabled = cfg!(feature = "jit");
    let mut pause_on_exit = false;
    let mut profile_fmt: Option<ProfileFormat> = None;
    let mut profile_out: Option<PathBuf> = None;
    let mut scope_fallback = PermissionAction::Virtual;
    let mut rules: Vec<(Permission, ExplicitRule)> = Vec::new();
    let mut inputs: Vec<PathBuf> = Vec::new();

    for arg in raw {
        match arg.as_str() {
            "-O0" | "--no-opt" => opt_level = OptLevel::O0,
            "-O1" | "--opt" => opt_level = OptLevel::O1,
            "--jit" => jit_enabled = true,
            "--no-jit" => jit_enabled = false,
            "--pause-on-exit" => pause_on_exit = true,
            "--profile" | "--profile=text" => profile_fmt = Some(ProfileFormat::Text),
            "--profile=json" => profile_fmt = Some(ProfileFormat::Json),
            "--profile=folded" | "--profile=flamegraph" => {
                profile_fmt = Some(ProfileFormat::Folded);
            }
            _ if arg.starts_with("--profile=") => {
                eprintln!(
                    "error: invalid --profile format '{}', expected 'text', 'json', or 'folded'",
                    arg
                );
                process::exit(2);
            }
            _ if arg.starts_with("--profile-out=") => {
                let p = &arg["--profile-out=".len()..];
                if p.is_empty() {
                    eprintln!("error: empty path in '--profile-out='");
                    process::exit(2);
                }
                profile_out = Some(PathBuf::from(p));
            }
            "--sandbox" => preset = PolicyPreset::Sandbox,
            "--allow-all" => preset = PolicyPreset::AllowAll,
            "--deny-all" => preset = PolicyPreset::DenyAll,
            "--scope-fallback=virtual" => scope_fallback = PermissionAction::Virtual,
            "--scope-fallback=deny" => scope_fallback = PermissionAction::Deny,
            _ if arg.starts_with("--scope-fallback=") => {
                eprintln!(
                    "error: invalid --scope-fallback value '{}', expected 'virtual' or 'deny'",
                    arg
                );
                process::exit(2);
            }
            _ if arg.starts_with("--allow=") => {
                let spec = &arg["--allow=".len()..];
                match parse_perm_arg(spec, true) {
                    Ok((perm, Some(ScopeSpec::Path(dir)))) => {
                        rules.push((perm, ExplicitRule::AllowScoped(dir)))
                    }
                    Ok((perm, Some(ScopeSpec::Ffi(rule)))) => {
                        rules.push((perm, ExplicitRule::AllowFfiScoped(rule)))
                    }
                    Ok((perm, None)) => rules.push((perm, ExplicitRule::AllowAll)),
                    Err(msg) => {
                        eprintln!("error: {}", msg);
                        process::exit(2);
                    }
                }
            }
            _ if arg.starts_with("--virtual=") => {
                let spec = &arg["--virtual=".len()..];
                match parse_perm_arg(spec, false) {
                    Ok((perm, _)) => rules.push((perm, ExplicitRule::Virtual)),
                    Err(msg) => {
                        eprintln!("error: {}", msg);
                        process::exit(2);
                    }
                }
            }
            _ if arg.starts_with("--deny=") => {
                let spec = &arg["--deny=".len()..];
                match parse_perm_arg(spec, false) {
                    Ok((perm, _)) => rules.push((perm, ExplicitRule::Deny)),
                    Err(msg) => {
                        eprintln!("error: {}", msg);
                        process::exit(2);
                    }
                }
            }
            _ if arg.starts_with('-') => {
                eprintln!("error: unknown run flag '{}'", arg);
                process::exit(2);
            }
            _ => inputs.push(PathBuf::from(arg)),
        }
    }

    if inputs.is_empty() {
        eprintln!("error: `crust run` requires at least one .crust or .cre path");
        process::exit(2);
    }

    let cre_count = inputs.iter().filter(|p| is_cre_path(p)).count();
    let program = if cre_count > 0 {
        if inputs.len() > 1 {
            eprintln!("error: cannot execute multiple inputs when loading a .cre executable");
            wait_for_enter_if(pause_on_exit);
            process::exit(2);
        }
        match load_cre_file(&inputs[0]) {
            Ok(module) => module.program,
            Err(err) => {
                eprintln!("{}", err);
                wait_for_enter_if(pause_on_exit);
                process::exit(1);
            }
        }
    } else {
        let input_refs: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();
        match compile_files_with_opt(&input_refs, opt_level) {
            Ok(program) => program,
            Err(err) => {
                eprintln!("{}", err);
                wait_for_enter_if(pause_on_exit);
                process::exit(1);
            }
        }
    };

    let mut policy = match preset {
        PolicyPreset::None | PolicyPreset::Sandbox => PermissionPolicy::sandbox_all(),
        PolicyPreset::AllowAll => PermissionPolicy::allow_all(),
        PolicyPreset::DenyAll => PermissionPolicy::deny_all(),
    };

    for (perm, rule) in rules {
        match rule {
            ExplicitRule::AllowAll => policy.set(perm, PermissionAction::AllowAll),
            ExplicitRule::AllowScoped(dir) => {
                policy.allow_scoped_path(perm, dir, scope_fallback.clone())
            }
            ExplicitRule::AllowFfiScoped(ffi_rule) => {
                policy.allow_ffi_scoped(ffi_rule, scope_fallback.clone())
            }
            ExplicitRule::Virtual => policy.set(perm, PermissionAction::Virtual),
            ExplicitRule::Deny => policy.set(perm, PermissionAction::Deny),
        }
    }

    if preset == PolicyPreset::None && !program.manifest.is_empty() {
        let unconfigured: Vec<Permission> = program
            .manifest
            .list()
            .into_iter()
            .filter(|perm| !policy.has_explicit_rule(*perm))
            .collect();

        if !unconfigured.is_empty() {
            prompt_permission_gate(
                &mut policy,
                &program.manifest.list(),
                &unconfigured,
                &program.externs,
                scope_fallback,
            );
        }
    }

    if profile_fmt.is_none() {
        if let Some(ref p) = profile_out {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());
            profile_fmt = Some(match ext.as_deref() {
                Some("json") => ProfileFormat::Json,
                Some("folded") | Some("txt") => ProfileFormat::Folded,
                _ => ProfileFormat::Text,
            });
        }
    }

    if let Some(fmt) = profile_fmt {
        match run_program_with_policy_profiled(program, policy) {
            Ok((_val, report)) => {
                let rendered = match fmt {
                    ProfileFormat::Text => report.format_text(),
                    ProfileFormat::Json => report.to_json(),
                    ProfileFormat::Folded => report.to_folded_stacks(),
                };
                if let Some(out_path) = profile_out {
                    if let Some(parent) = out_path.parent() {
                        if !parent.as_os_str().is_empty() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                    }
                    if let Err(err) = std::fs::write(&out_path, &rendered) {
                        eprintln!(
                            "error writing profile output '{}': {}",
                            out_path.display(),
                            err
                        );
                        wait_for_enter_if(pause_on_exit);
                        process::exit(1);
                    }
                } else {
                    eprint!("{}", rendered);
                }
            }
            Err(err) => {
                eprintln!("{}", err);
                wait_for_enter_if(pause_on_exit);
                process::exit(1);
            }
        }
    } else if let Err(err) = run_program_with_policy_and_jit(program, policy, jit_enabled) {
        eprintln!("{}", err);
        wait_for_enter_if(pause_on_exit);
        process::exit(1);
    }

    wait_for_enter_if(pause_on_exit);
}

fn format_extern_lib_display(ext: &ExternMeta) -> String {
    if let Some(ref d) = ext.lib_default {
        return d.clone();
    }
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
}

fn prompt_permission_gate(
    policy: &mut PermissionPolicy,
    all_requested: &[Permission],
    unconfigured: &[Permission],
    externs: &[ExternMeta],
    scope_fallback: PermissionAction,
) {
    eprintln!("[Crust Security Gate] Program su yetkileri talep ediyor:");
    for perm in all_requested {
        eprintln!("  - {} [{}]: {}", perm.id(), perm.risk(), perm.description());
    }
    if all_requested.contains(&Permission::FfiLoad) && !externs.is_empty() {
        eprintln!("  Bildirilen harici C/sistem fonksiyonlari (FFI):");
        for ext in externs {
            eprintln!(
                "    * {} -> {}!{}",
                ext.name,
                format_extern_lib_display(ext),
                ext.symbol
            );
        }
    }
    if all_requested.contains(&Permission::FfiLoad) || all_requested.contains(&Permission::FfiMemory) {
        eprintln!("  Not: Native FFI/bellek yetkilerinde [V]irtual secenegi cagrilari reddeder.");
    }

    let stdin = io::stdin();
    let mut stdin_lock = stdin.lock();
    let mut stderr = io::stderr();

    for &perm in unconfigured {
        let supports_fs_scope = matches!(perm, Permission::FsRead | Permission::FsWrite);
        let supports_ffi_scope = perm == Permission::FfiLoad;
        loop {
            if supports_fs_scope {
                eprint!(
                    "  [{}] ({}) -> [A]llow / [V]irtual (varsayilan) / [D]eny / A:<klasor>: ",
                    perm.id(),
                    perm.label()
                );
            } else if supports_ffi_scope {
                eprint!(
                    "  [{}] ({}) -> [A]llow / [V]irtual (reddeder) / [D]eny / A:<lib>[:<sym>|!<sym>]: ",
                    perm.id(),
                    perm.label()
                );
            } else {
                eprint!(
                    "  [{}] ({}) -> [A]llow / [V]irtual (varsayilan) / [D]eny: ",
                    perm.id(),
                    perm.label()
                );
            }
            let _ = stderr.flush();

            let mut line = String::new();
            match stdin_lock.read_line(&mut line) {
                Ok(0) => {
                    policy.set(perm, PermissionAction::Virtual);
                    break;
                }
                Ok(_) => {
                    let trimmed = line.trim();
                    let lower = trimmed.to_ascii_lowercase();
                    if lower.is_empty() || lower == "v" || lower == "virtual" {
                        policy.set(perm, PermissionAction::Virtual);
                        break;
                    } else if lower == "a" || lower == "allow" {
                        policy.set(perm, PermissionAction::AllowAll);
                        break;
                    } else if lower == "d" || lower == "deny" {
                        policy.set(perm, PermissionAction::Deny);
                        break;
                    } else if supports_fs_scope
                        && (lower.starts_with("a:") || lower.starts_with("allow:"))
                    {
                        let (_, dir_part) = trimmed.split_once(':').unwrap_or(("", ""));
                        let dir_trimmed = dir_part.trim();
                        if dir_trimmed.is_empty() {
                            eprintln!("    Gecersiz klasor yolu, ornek: a:./data");
                            continue;
                        }
                        policy.allow_scoped_path(
                            perm,
                            PathBuf::from(dir_trimmed),
                            scope_fallback.clone(),
                        );
                        break;
                    } else if supports_ffi_scope
                        && (lower.starts_with("a:") || lower.starts_with("allow:"))
                    {
                        let (_, spec_part) = trimmed.split_once(':').unwrap_or(("", ""));
                        let rule = parse_ffi_scope(spec_part);
                        if rule.lib.is_empty() {
                            eprintln!("    Gecersiz FFI kapsami, ornek: a:kernel32.dll:GetTickCount64");
                            continue;
                        }
                        policy.allow_ffi_scoped(rule, scope_fallback.clone());
                        break;
                    } else {
                        let extra = if supports_fs_scope {
                            " veya A:<klasor>"
                        } else if supports_ffi_scope {
                            " veya A:<lib>[:<sym>|!<sym>]"
                        } else {
                            ""
                        };
                        eprintln!("    Gecersiz secim. A, V, D{} girin.", extra);
                    }
                }
                Err(_) => {
                    policy.set(perm, PermissionAction::Virtual);
                    break;
                }
            }
        }
    }
}

fn check_paths(raw: &[String]) {
    let paths: Vec<&Path> = raw.iter().map(Path::new).collect();
    match check_files(&paths) {
        Ok(_) => println!("OK: '{}' type-checked with no errors.", raw.join(", ")),
        Err(err) => {
            eprintln!("{}", err);
            process::exit(1);
        }
    }
}

fn disasm_paths(raw: &[String]) {
    let mut opt_level = OptLevel::O1;
    let mut input_args: Vec<PathBuf> = Vec::new();
    for arg in raw {
        match arg.as_str() {
            "-O0" | "--no-opt" => opt_level = OptLevel::O0,
            "-O1" | "--opt" => opt_level = OptLevel::O1,
            _ if arg.starts_with('-') => {
                eprintln!("error: unknown disasm flag '{}'", arg);
                process::exit(2);
            }
            _ => input_args.push(PathBuf::from(arg)),
        }
    }
    if input_args.is_empty() {
        eprintln!("error: `crust disasm` requires at least one .crust or .cre path");
        process::exit(2);
    }
    let paths: Vec<&Path> = input_args.iter().map(PathBuf::as_path).collect();
    let has_cre = paths.iter().any(|p| is_cre_path(p));
    let result = if has_cre {
        if paths.len() > 1 {
            eprintln!("error: cannot disassemble multiple inputs when specifying a .cre executable");
            process::exit(2);
        }
        disassemble_cre_file(paths[0])
    } else {
        disassemble_files_with_opt(&paths, opt_level)
    };

    match result {
        Ok(asm) => print!("{}", asm),
        Err(err) => {
            eprintln!("{}", err);
            process::exit(1);
        }
    }
}

fn run_repl() {
    println!("Crust v0.10 REPL (type :help for commands, :quit to exit)");
    let mut session = ReplSession::new();
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut buffer = String::new();

    loop {
        let prompt = if buffer.is_empty() {
            "crust> "
        } else {
            "  ...> "
        };
        print!("{}", prompt);
        let _ = io::stdout().flush();

        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => {
                println!();
                break;
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("I/O error: {}", err);
                break;
            }
        }

        let trimmed = line.trim();
        if buffer.is_empty() && trimmed.is_empty() {
            continue;
        }

        if buffer.is_empty() && trimmed.starts_with(':') {
            match trimmed {
                ":quit" | ":exit" | ":q" => break,
                ":help" | ":h" => {
                    println!("REPL commands:");
                    println!("  :help      Show this help");
                    println!("  :bytecode  Toggle compiled bytecode display");
                    println!("  :reset     Reset VM and type environment");
                    println!("  :quit      Exit REPL");
                    println!();
                    println!("Built-ins: Console.WriteLine, Console.Write, Console.ReadLine,");
                    println!("           List<T>, Dictionary<K, V>, HashSet<T>, Json/JsonValue, foreach,");
                    println!("           Task<T>, Task.* (Run, RunParallel, Delay, Yield, WhenAll, WhenAny),");
                    println!("           await, Channel<T> (Write, Read, TryRead, ReadTimeout, Complete),");
                    println!("           string.*, Bytes.*, Time.*, Random.*, Math.Lerp, MathF.Lerp,");
                    println!("           Math.* (double/int), MathF.* (float), Clock.Now,");
                    println!("           <num>.Parse (sbyte..double), bool.Parse, Exception,");
                    println!("           PermissionDeniedException, Weak<T>, Memory.CollectCycles,");
                    println!("           Memory.LiveObjects, Memory.CyclesCollected, Memory.ToBytes,");
                    println!("           Memory.FromBytes<T>, sizeof/alignof/offsetof, File.*, Env.*, Process.*");
                }
                ":bytecode" => {
                    session.show_bytecode = !session.show_bytecode;
                    println!(
                        "Bytecode display: {}",
                        if session.show_bytecode { "ON" } else { "OFF" }
                    );
                }
                ":reset" => {
                    session.reset();
                    println!("REPL state reset.");
                }
                other => {
                    println!("Unknown command '{}'. Type :help for help.", other);
                }
            }
            continue;
        }

        buffer.push_str(&line);
        if needs_more_input(&buffer) {
            continue;
        }

        match session.eval(&buffer) {
            Ok(res) => {
                if let Some(bc) = res.bytecode {
                    println!("{}", bc.trim_end());
                }
                if let Some(val) = res.value {
                    println!("=> {}", val);
                }
            }
            Err(err) => {
                eprintln!("{}", err);
            }
        }
        buffer.clear();
    }
}

fn needs_more_input(src: &str) -> bool {
    let mut brace_depth = 0i32;
    let mut paren_depth = 0i32;
    let mut bracket_depth = 0i32;
    let mut chars = src.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '"' {
            while let Some(sc) = chars.next() {
                if sc == '\\' {
                    chars.next();
                } else if sc == '"' {
                    break;
                }
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'/') {
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
            continue;
        }
        match ch {
            '{' => brace_depth += 1,
            '}' => brace_depth -= 1,
            '(' => paren_depth += 1,
            ')' => paren_depth -= 1,
            '[' => bracket_depth += 1,
            ']' => bracket_depth -= 1,
            _ => {}
        }
    }

    brace_depth > 0 || paren_depth > 0 || bracket_depth > 0
}
