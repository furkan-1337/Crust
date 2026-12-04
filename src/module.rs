use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{TopLevel, UsingKind};
use crate::lexer::lex_with_file_id;
use crate::parser::parse;

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: String,
    pub source: String,
}

pub fn load_paths(paths: &[&Path]) -> Result<Vec<SourceFile>, String> {
    if paths.is_empty() {
        return Err("error: no input files specified".to_string());
    }

    let mut initial_files = Vec::new();
    for &p in paths {
        if p.is_dir() {
            let mut dir_files = Vec::new();
            collect_crust_files_in_dir(p, &mut dir_files)?;
            dir_files.sort();
            if dir_files.is_empty() {
                return Err(format!(
                    "error: no '.crust' files found in directory '{}'",
                    p.display()
                ));
            }
            initial_files.extend(dir_files);
        } else {
            initial_files.push(p.to_path_buf());
        }
    }

    let mut visited = HashSet::new();
    let mut out = Vec::new();
    for file_path in initial_files {
        load_file_recursive(&file_path, &mut visited, &mut out)?;
    }
    Ok(out)
}

fn collect_crust_files_in_dir(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("error: cannot read directory '{}': {}", dir.display(), e))?;
    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| {
            format!(
                "error: failed to read directory entry in '{}': {}",
                dir.display(),
                e
            )
        })?;
        children.push(entry.path());
    }
    children.sort();
    for path in children {
        if path.is_dir() {
            collect_crust_files_in_dir(&path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("crust") {
            out.push(path);
        }
    }
    Ok(())
}

fn load_file_recursive(
    path: &Path,
    visited: &mut HashSet<PathBuf>,
    out: &mut Vec<SourceFile>,
) -> Result<(), String> {
    let canon = fs::canonicalize(path)
        .map_err(|e| format!("error: cannot read '{}': {}", path.display(), e))?;
    if !visited.insert(canon.clone()) {
        return Ok(());
    }

    let source = fs::read_to_string(&canon)
        .map_err(|e| format!("error: cannot read '{}': {}", path.display(), e))?;
    let display_path = clean_display_path(path);
    let file_id = out.len() as u16;

    // Inspect AST for `using "relative.crust";` file imports before appending so
    // dependencies can also be tracked cleanly without cycles.
    let tokens = lex_with_file_id(&source, file_id).map_err(|d| {
        let files = vec![(display_path.clone(), source.clone())];
        d.with_file_id_zero_fallback(&files)
    });

    if let Ok(toks) = tokens {
        if let Ok(prog) = parse(&toks) {
            let parent = canon.parent().unwrap_or_else(|| Path::new("."));
            let mut file_imports = Vec::new();
            collect_file_usings(&prog.items, &mut file_imports);
            for rel in file_imports {
                let target = parent.join(&rel);
                load_file_recursive(&target, visited, out)?;
            }
        }
    }

    out.push(SourceFile {
        path: display_path,
        source,
    });
    Ok(())
}

fn collect_file_usings(items: &[TopLevel], out: &mut Vec<String>) {
    for item in items {
        match item {
            TopLevel::Using(u) => {
                if let UsingKind::File(rel) = &u.kind {
                    out.push(rel.clone());
                }
            }
            TopLevel::Namespace(n) => collect_file_usings(&n.items, out),
            _ => {}
        }
    }
}

fn clean_display_path(p: &Path) -> String {
    let s = p.display().to_string();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        s
    }
}

trait DiagHelper {
    fn with_file_id_zero_fallback(&self, files: &[(String, String)]) -> String;
}

impl DiagHelper for crate::span::Diagnostic {
    fn with_file_id_zero_fallback(&self, files: &[(String, String)]) -> String {
        if let Some((_, src)) = files.first() {
            let path = &files[0].0;
            let mut d = self.clone();
            d.span.file_id = 0;
            d.format_in_files(&[(path.clone(), src.clone())])
        } else {
            self.to_string()
        }
    }
}
