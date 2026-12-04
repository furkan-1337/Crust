use std::path::{Path, PathBuf};

pub const CRE_EXTENSION: &str = ".cre";
pub const CRE_PROG_ID: &str = "Crust.Executable";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCommands {
    pub default_icon: String,
    pub open_cmd: String,
    pub sandbox_cmd: String,
    pub inspect_cmd: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RegisterOptions {
    pub in_place: bool,
    pub add_to_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterReport {
    pub exe_path: PathBuf,
    pub copied_exe: bool,
    pub added_to_path: bool,
    pub user_choice_warning: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UnregisterOptions {
    pub remove_bin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnregisterReport {
    pub removed_ext_key: bool,
    pub removed_prog_id: bool,
    pub removed_bin: bool,
}

/// Strips the Windows verbatim `\\?\` prefix returned by `fs::canonicalize()`.
pub fn clean_windows_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{}", unc))
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

pub fn build_shell_commands(exe_path: &Path) -> ShellCommands {
    let exe = clean_windows_path(exe_path);
    let exe_str = exe.display();
    ShellCommands {
        default_icon: format!("\"{}\",0", exe_str),
        open_cmd: format!("\"{}\" run --pause-on-exit \"%1\"", exe_str),
        sandbox_cmd: format!("\"{}\" run --sandbox --pause-on-exit \"%1\"", exe_str),
        inspect_cmd: format!("\"{}\" inspect --pause-on-exit \"%1\"", exe_str),
    }
}

/// Appends `dir` to a `;`-separated PATH string unless already present (case-insensitive).
pub fn append_path_entry(existing: &str, dir: &str) -> Option<String> {
    let target_norm = dir.trim().trim_end_matches(['\\', '/']);
    if target_norm.is_empty() {
        return None;
    }
    let already_present = existing
        .split(';')
        .map(|entry| entry.trim().trim_end_matches(['\\', '/']))
        .any(|entry| !entry.is_empty() && entry.eq_ignore_ascii_case(target_norm));
    if already_present {
        return None;
    }
    let trimmed = existing.trim();
    if trimmed.is_empty() {
        Some(dir.trim().to_string())
    } else if trimmed.ends_with(';') {
        Some(format!("{}{}", trimmed, dir.trim()))
    } else {
        Some(format!("{};{}", trimmed, dir.trim()))
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use std::fs;
    use std::ptr;

    type HKEY = *mut c_void;

    const HKEY_CURRENT_USER: HKEY = (-2147483647i32 as isize) as HKEY;
    const HWND_BROADCAST: *mut c_void = 0xFFFFusize as *mut c_void;

    const REG_OPTION_NON_VOLATILE: u32 = 0;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;

    const KEY_READ: u32 = 0x0002_0019;
    const KEY_WRITE: u32 = 0x0002_0006;

    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0x0000;

    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hkey: HKEY,
            lp_sub_key: *const u16,
            reserved: u32,
            lp_class: *mut u16,
            dw_options: u32,
            sam_desired: u32,
            lp_security_attributes: *const c_void,
            phk_result: *mut HKEY,
            lpdw_disposition: *mut u32,
        ) -> i32;

        fn RegOpenKeyExW(
            hkey: HKEY,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut HKEY,
        ) -> i32;

        fn RegQueryValueExW(
            hkey: HKEY,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;

        fn RegSetValueExW(
            hkey: HKEY,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;

        fn RegDeleteTreeW(hkey: HKEY, lp_sub_key: *const u16) -> i32;

        fn RegCloseKey(hkey: HKEY) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(
            w_event_id: i32,
            u_flags: u32,
            dw_item1: *const c_void,
            dw_item2: *const c_void,
        );
    }

    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hwnd: *mut c_void,
            msg: u32,
            wparam: usize,
            lparam: isize,
            fu_flags: u32,
            u_timeout: u32,
            lpdw_result: *mut usize,
        ) -> isize;
    }

    struct OwnedKey(HKEY);

    impl Drop for OwnedKey {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn create_hkcu_key(subkey: &str) -> Result<OwnedKey, String> {
        let wsub = to_wide(subkey);
        let mut hkey: HKEY = ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wsub.as_ptr(),
                0,
                ptr::null_mut(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!(
                "Windows Registry anahtari olusturulamadi (HKCU\\{}): Win32 kod {}",
                subkey, rc
            ));
        }
        Ok(OwnedKey(hkey))
    }

    fn set_str_value(key: &OwnedKey, name: Option<&str>, value: &str, reg_type: u32) -> Result<(), String> {
        let wname = name.map(to_wide);
        let name_ptr = wname.as_ref().map_or(ptr::null(), |v| v.as_ptr());
        let wval = to_wide(value);
        let byte_len = u32::try_from(wval.len() * 2)
            .map_err(|_| "registry value exceeds u32 byte length".to_string())?;
        let rc = unsafe {
            RegSetValueExW(
                key.0,
                name_ptr,
                0,
                reg_type,
                wval.as_ptr() as *const u8,
                byte_len,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("Registry degeri yazilamadi: Win32 kod {}", rc));
        }
        Ok(())
    }

    fn write_hkcu_default(subkey: &str, value: &str) -> Result<(), String> {
        let key = create_hkcu_key(subkey)?;
        set_str_value(&key, None, value, REG_SZ)
    }

    fn read_hkcu_string(subkey: &str, name: Option<&str>) -> Result<Option<(String, u32)>, String> {
        let wsub = to_wide(subkey);
        let mut hkey: HKEY = ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, wsub.as_ptr(), 0, KEY_READ, &mut hkey)
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != ERROR_SUCCESS {
            return Err(format!(
                "Registry anahtari acilamadi (HKCU\\{}): Win32 kod {}",
                subkey, rc
            ));
        }
        let owned = OwnedKey(hkey);
        let wname = name.map(to_wide);
        let name_ptr = wname.as_ref().map_or(ptr::null(), |v| v.as_ptr());

        let mut val_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let rc_size = unsafe {
            RegQueryValueExW(
                owned.0,
                name_ptr,
                ptr::null_mut(),
                &mut val_type,
                ptr::null_mut(),
                &mut byte_len,
            )
        };
        if rc_size == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc_size != ERROR_SUCCESS {
            return Err(format!(
                "Registry degeri okunamadi (HKCU\\{}): Win32 kod {}",
                subkey, rc_size
            ));
        }
        if val_type != REG_SZ && val_type != REG_EXPAND_SZ {
            return Ok(None);
        }
        if byte_len == 0 {
            return Ok(Some((String::new(), val_type)));
        }

        let u16_len = (byte_len as usize).div_ceil(2);
        let mut buf = vec![0u16; u16_len];
        let mut read_bytes = u32::try_from(buf.len() * 2).unwrap_or(byte_len);
        let rc_data = unsafe {
            RegQueryValueExW(
                owned.0,
                name_ptr,
                ptr::null_mut(),
                &mut val_type,
                buf.as_mut_ptr() as *mut u8,
                &mut read_bytes,
            )
        };
        if rc_data != ERROR_SUCCESS {
            return Err(format!(
                "Registry degeri okunamadi (HKCU\\{}): Win32 kod {}",
                subkey, rc_data
            ));
        }
        let actual_u16 = (read_bytes as usize / 2).min(buf.len());
        let trimmed = match buf[..actual_u16].iter().position(|&c| c == 0) {
            Some(nul) => &buf[..nul],
            None => &buf[..actual_u16],
        };
        Ok(Some((String::from_utf16_lossy(trimmed), val_type)))
    }

    fn delete_hkcu_tree(subkey: &str) -> Result<bool, String> {
        let wsub = to_wide(subkey);
        let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wsub.as_ptr()) };
        if rc == ERROR_FILE_NOT_FOUND {
            Ok(false)
        } else if rc == ERROR_SUCCESS {
            Ok(true)
        } else {
            Err(format!(
                "Registry anahtari silinemedi (HKCU\\{}): Win32 kod {}",
                subkey, rc
            ))
        }
    }

    fn install_bin_dir() -> Result<PathBuf, String> {
        let local_app_data = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
            "LOCALAPPDATA ortam degiskeni bulunamadi; `--in-place` bayragiyla deneyin.".to_string()
        })?;
        Ok(PathBuf::from(local_app_data).join("Crust").join("bin"))
    }

    fn notify_assoc_changed() {
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, ptr::null(), ptr::null());
        }
    }

    fn broadcast_env_changed() {
        let w_env = to_wide("Environment");
        let mut result: usize = 0;
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                w_env.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                2000,
                &mut result,
            );
        }
    }

    pub fn register_cre_association(opts: RegisterOptions) -> Result<RegisterReport, String> {
        let current_exe = std::env::current_exe()
            .map_err(|e| format!("calisan crust.exe yolu alinamadi: {}", e))?;
        let current_canon = fs::canonicalize(&current_exe)
            .map(|p| clean_windows_path(&p))
            .unwrap_or_else(|_| clean_windows_path(&current_exe));

        let (exe_path, copied_exe) = if opts.in_place {
            (current_canon, false)
        } else {
            let bin_dir = install_bin_dir()?;
            fs::create_dir_all(&bin_dir).map_err(|e| {
                format!(
                    "kurulum klasoru olusturulamadi '{}': {}",
                    bin_dir.display(),
                    e
                )
            })?;
            let dst = bin_dir.join("crust.exe");
            let dst_canon = fs::canonicalize(&dst)
                .map(|p| clean_windows_path(&p))
                .unwrap_or_else(|_| clean_windows_path(&dst));
            if dst_canon == current_canon && dst.exists() {
                (dst_canon, false)
            } else {
                fs::copy(&current_canon, &dst).map_err(|e| {
                    format!(
                        "'{}' -> '{}' kopyalanamadi: {}",
                        current_canon.display(),
                        dst.display(),
                        e
                    )
                })?;
                (clean_windows_path(&dst), true)
            }
        };

        let cmds = build_shell_commands(&exe_path);

        let ext_key_path = format!(r"Software\Classes\{}", CRE_EXTENSION);
        let ext_key = create_hkcu_key(&ext_key_path)?;
        set_str_value(&ext_key, None, CRE_PROG_ID, REG_SZ)?;
        set_str_value(
            &ext_key,
            Some("Content Type"),
            "application/x-crust-executable",
            REG_SZ,
        )?;

        let prog_root = format!(r"Software\Classes\{}", CRE_PROG_ID);
        write_hkcu_default(&prog_root, "Crust Executable")?;
        write_hkcu_default(&format!(r"{}\DefaultIcon", prog_root), &cmds.default_icon)?;
        write_hkcu_default(&format!(r"{}\shell", prog_root), "open")?;
        write_hkcu_default(&format!(r"{}\shell\open", prog_root), "Crust ile Calistir")?;
        write_hkcu_default(
            &format!(r"{}\shell\open\command", prog_root),
            &cmds.open_cmd,
        )?;
        write_hkcu_default(
            &format!(r"{}\shell\sandbox", prog_root),
            "Crust Sandbox'ta Calistir",
        )?;
        write_hkcu_default(
            &format!(r"{}\shell\sandbox\command", prog_root),
            &cmds.sandbox_cmd,
        )?;
        write_hkcu_default(
            &format!(r"{}\shell\inspect", prog_root),
            "Crust ile Denetle (Inspect)",
        )?;
        write_hkcu_default(
            &format!(r"{}\shell\inspect\command", prog_root),
            &cmds.inspect_cmd,
        )?;

        let user_choice_path = format!(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{}\UserChoice",
            CRE_EXTENSION
        );
        let user_choice_warning = match read_hkcu_string(&user_choice_path, Some("ProgId"))? {
            Some((prog_id, _)) if !prog_id.is_empty() && !prog_id.eq_ignore_ascii_case(CRE_PROG_ID) => {
                Some(format!(
                    "Windows'ta .cre uzantisi daha once '{}' uygulamasina elle sabitlenmis (UserChoice). \
                     Varsayilan olarak degistirmek icin herhangi bir .cre dosyasina sag tiklayip \
                     'Birlikte Ac -> Baska bir uygulama sec -> Her zaman bu uygulamayi kullan' adimindan '{}' secin.",
                    prog_id,
                    exe_path.display()
                ))
            }
            _ => None,
        };

        let mut added_to_path = false;
        if opts.add_to_path {
            if let Some(dir) = exe_path.parent() {
                let dir_str = dir.display().to_string();
                let current_path = read_hkcu_string("Environment", Some("Path"))?
                    .map(|(v, _)| v)
                    .unwrap_or_default();
                if let Some(updated) = append_path_entry(&current_path, &dir_str) {
                    let env_key = create_hkcu_key("Environment")?;
                    set_str_value(&env_key, Some("Path"), &updated, REG_EXPAND_SZ)?;
                    broadcast_env_changed();
                    added_to_path = true;
                }
            }
        }

        notify_assoc_changed();

        Ok(RegisterReport {
            exe_path,
            copied_exe,
            added_to_path,
            user_choice_warning,
        })
    }

    pub fn unregister_cre_association(opts: UnregisterOptions) -> Result<UnregisterReport, String> {
        let ext_key_path = format!(r"Software\Classes\{}", CRE_EXTENSION);
        let mut removed_ext_key = false;
        if let Some((default_val, _)) = read_hkcu_string(&ext_key_path, None)? {
            if default_val.eq_ignore_ascii_case(CRE_PROG_ID) {
                removed_ext_key = delete_hkcu_tree(&ext_key_path)?;
            }
        }

        let prog_root = format!(r"Software\Classes\{}", CRE_PROG_ID);
        let removed_prog_id = delete_hkcu_tree(&prog_root)?;

        let mut removed_bin = false;
        if opts.remove_bin {
            if let Ok(bin_dir) = install_bin_dir() {
                let bin_exe = bin_dir.join("crust.exe");
                if bin_exe.exists() {
                    let current_exe = std::env::current_exe().ok();
                    let same_exe = current_exe.as_ref().is_some_and(|cur| {
                        let cur_c = fs::canonicalize(cur)
                            .map(|p| clean_windows_path(&p))
                            .unwrap_or_else(|_| clean_windows_path(cur));
                        let bin_c = fs::canonicalize(&bin_exe)
                            .map(|p| clean_windows_path(&p))
                            .unwrap_or_else(|_| clean_windows_path(&bin_exe));
                        cur_c == bin_c
                    });
                    if !same_exe {
                        fs::remove_file(&bin_exe).map_err(|e| {
                            format!("'{}' silinemedi: {}", bin_exe.display(), e)
                        })?;
                        removed_bin = true;
                    }
                }
            }
        }

        notify_assoc_changed();

        Ok(UnregisterReport {
            removed_ext_key,
            removed_prog_id,
            removed_bin,
        })
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;

    pub fn register_cre_association(_opts: RegisterOptions) -> Result<RegisterReport, String> {
        Err("`crust register` yalnizca Windows sistemlerde HKCU dosya iliskilendirmesi yazar.".to_string())
    }

    pub fn unregister_cre_association(_opts: UnregisterOptions) -> Result<UnregisterReport, String> {
        Err("`crust unregister` yalnizca Windows sistemlerde desteklenir.".to_string())
    }
}

pub use win::{register_cre_association, unregister_cre_association};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_windows_path_strips_verbatim_prefixes() {
        assert_eq!(
            clean_windows_path(Path::new(r"\\?\C:\Users\Test\crust.exe")),
            PathBuf::from(r"C:\Users\Test\crust.exe")
        );
        assert_eq!(
            clean_windows_path(Path::new(r"\\?\UNC\server\share\crust.exe")),
            PathBuf::from(r"\\server\share\crust.exe")
        );
        assert_eq!(
            clean_windows_path(Path::new(r"C:\Crust\bin\crust.exe")),
            PathBuf::from(r"C:\Crust\bin\crust.exe")
        );
    }

    #[test]
    fn build_shell_commands_quotes_paths_and_adds_pause_flag() {
        let cmds = build_shell_commands(Path::new(r"\\?\C:\Program Files\Crust\crust.exe"));
        assert_eq!(cmds.default_icon, r#""C:\Program Files\Crust\crust.exe",0"#);
        assert_eq!(
            cmds.open_cmd,
            r#""C:\Program Files\Crust\crust.exe" run --pause-on-exit "%1""#
        );
        assert_eq!(
            cmds.sandbox_cmd,
            r#""C:\Program Files\Crust\crust.exe" run --sandbox --pause-on-exit "%1""#
        );
        assert_eq!(
            cmds.inspect_cmd,
            r#""C:\Program Files\Crust\crust.exe" inspect --pause-on-exit "%1""#
        );
    }

    #[test]
    fn append_path_entry_deduplicates_case_insensitively() {
        let dir = r"C:\Users\Test\AppData\Local\Crust\bin";
        assert_eq!(
            append_path_entry("", dir),
            Some(dir.to_string())
        );
        assert_eq!(
            append_path_entry(r"C:\Windows\System32;D:\Tools", dir),
            Some(r"C:\Windows\System32;D:\Tools;C:\Users\Test\AppData\Local\Crust\bin".to_string())
        );
        assert_eq!(
            append_path_entry(r"C:\Windows;C:\Users\Test\AppData\Local\Crust\bin\", dir),
            None
        );
        assert_eq!(
            append_path_entry(r"c:\users\test\appdata\local\crust\bin", dir),
            None
        );
    }
}
