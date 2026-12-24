use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use audio_win::wasapi::{find_vbcable_device, probe_vbcable_capture_format};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumKeyExW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::UI::Input::{
    GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICENAME,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::PCWSTR;

use crate::pipe_client::can_connect_etw_pipe;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BTHPORT_PARAMS_KEY: &str = r"SYSTEM\CurrentControlSet\Services\BthPort\Parameters";
const RUN_KEY_PATH: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "DangbeiRemoteSuite";
pub const ETW_TASK_NAME: &str = "DangbeiRemoteSuiteETW";
pub const SHORTCUT_FILE_NAME: &str = "Dangbei Remote Suite.lnk";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VbCableDiagnostics {
    pub output_found: bool,
    pub output_device_name: String,
    pub capture_found: bool,
    pub capture_device_name: String,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub sample_rate: u32,
    pub format_ok: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticsSnapshot {
    pub is_admin: bool,
    pub etw_pipe_connected: bool,
    pub etw_helper_installed: bool,
    pub etw_full_enabled: bool,
    pub vbcable: VbCableDiagnostics,
    pub remote_paired: bool,
    pub remote_connected: bool,
    pub startup_enabled: bool,
    pub desktop_shortcut_exists: bool,
}

pub fn collect_diagnostics(etw_pipe_name: Option<&str>) -> DiagnosticsSnapshot {
    let vbcable_out = find_vbcable_device();
    let vbcable_cap = probe_vbcable_capture_format();

    let etw_pipe_connected = can_connect_etw_pipe(etw_pipe_name);
    let remote_connected = remote_hid_present();

    DiagnosticsSnapshot {
        is_admin: is_admin(),
        etw_pipe_connected,
        etw_helper_installed: etw_pipe_connected || etw_helper_installed(),
        etw_full_enabled: etw_full_enabled(),
        vbcable: VbCableDiagnostics {
            output_found: vbcable_out.is_some(),
            output_device_name: vbcable_out.map(|d| d.name).unwrap_or_default(),
            capture_found: vbcable_cap.found,
            capture_device_name: vbcable_cap.device_name,
            channels: vbcable_cap.channels,
            bits_per_sample: vbcable_cap.bits_per_sample,
            sample_rate: vbcable_cap.sample_rate,
            format_ok: vbcable_cap.format_ok,
        },
        remote_paired: remote_connected || remote_paired(),
        remote_connected,
        startup_enabled: startup_enabled(),
        desktop_shortcut_exists: desktop_shortcut_exists(),
    }
}

pub fn is_admin() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

pub fn etw_helper_installed() -> bool {
    Command::new("schtasks")
        .args(["/Query", "/TN", ETW_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn etw_full_enabled() -> bool {
    let subkey: Vec<u16> = BTHPORT_PARAMS_KEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let val_name: Vec<u16> = "EtwLogSensitiveData"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut val: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            None,
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        rc.is_ok() && val == 1
    }
}

pub fn is_dangbei_hid_device_name(device_name: &str) -> bool {
    let lower = device_name.to_ascii_lowercase();
    (lower.contains("1d5a") && lower.contains("c081")) || lower.contains("dangbei")
}

/// Checks live Windows RawInput HID interfaces to see whether the Dangbei BLE remote
/// currently has an active, present HID connection (not just a stale registry pairing entry).
pub fn remote_hid_present() -> bool {
    let item_size = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut count = 0u32;
    let first = unsafe { GetRawInputDeviceList(None, &mut count, item_size) };
    if first == u32::MAX || count == 0 {
        return false;
    }

    let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
    let got = unsafe { GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut count, item_size) };
    if got == u32::MAX {
        return false;
    }
    list.truncate(got as usize);

    for dev in list {
        let mut char_count = 0u32;
        let q = unsafe {
            GetRawInputDeviceInfoW(dev.hDevice, RIDI_DEVICENAME, None, &mut char_count)
        };
        if q == u32::MAX || char_count == 0 {
            continue;
        }
        let mut name_buf = vec![0u16; char_count as usize];
        let mut len = char_count;
        let r = unsafe {
            GetRawInputDeviceInfoW(
                dev.hDevice,
                RIDI_DEVICENAME,
                Some(name_buf.as_mut_ptr() as *mut c_void),
                &mut len,
            )
        };
        if r == u32::MAX || len == 0 {
            continue;
        }
        let end = name_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(name_buf.len());
        let name = String::from_utf16_lossy(&name_buf[..end]);
        if is_dangbei_hid_device_name(&name) {
            return true;
        }
    }
    false
}

pub fn open_bluetooth_settings() {
    let _ = Command::new("cmd")
        .args(["/C", "start", "", "ms-settings:bluetooth"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn remote_paired() -> bool {
    let needles = ["dangbei", "1d5a", "c081"];
    let roots = [
        r"SYSTEM\CurrentControlSet\Services\BTHPORT\Parameters\Devices",
        r"SYSTEM\CurrentControlSet\Enum\BTHLE",
        r"SYSTEM\CurrentControlSet\Enum\BTHLEDevice",
        r"SYSTEM\CurrentControlSet\Enum\BTHENUM",
    ];
    for root in roots {
        if scan_registry_tree_for_needles(HKEY_LOCAL_MACHINE, root, &needles, 2) {
            return true;
        }
    }
    false
}

fn scan_registry_tree_for_needles(
    hive: HKEY,
    subkey_path: &str,
    needles: &[&str],
    depth: u8,
) -> bool {
    let wide: Vec<u16> = subkey_path
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(hive, PCWSTR(wide.as_ptr()), 0, KEY_READ, &mut hkey) }.is_err() {
        return false;
    }

    for val_name in ["Name", "FriendlyName", "DeviceDesc"] {
        if let Some(s) = read_reg_string(hkey, val_name) {
            let lower = s.to_ascii_lowercase();
            if needles.iter().any(|n| lower.contains(n)) {
                unsafe {
                    let _ = RegCloseKey(hkey);
                }
                return true;
            }
        }
    }

    let mut idx = 0u32;
    let mut name_buf = [0u16; 260];
    let mut found = false;
    loop {
        let mut len = name_buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                hkey,
                idx,
                windows::core::PWSTR(name_buf.as_mut_ptr()),
                &mut len,
                None,
                windows::core::PWSTR::null(),
                None,
                None,
            )
        };
        if rc == ERROR_NO_MORE_ITEMS || rc.is_err() {
            break;
        }
        let child = String::from_utf16_lossy(&name_buf[..len as usize]);
        let lower = child.to_ascii_lowercase();
        if needles.iter().any(|n| lower.contains(n)) {
            found = true;
            break;
        }
        if depth > 0 {
            let child_path = format!("{subkey_path}\\{child}");
            if scan_registry_tree_for_needles(hive, &child_path, needles, depth - 1) {
                found = true;
                break;
            }
        }
        idx += 1;
    }

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    found
}

fn read_reg_string(hkey: HKEY, name: &str) -> Option<String> {
    let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u8; 512];
    let mut len = buf.len() as u32;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(wide_name.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    };
    if rc.is_err() || len < 2 {
        return None;
    }
    let u16_slice = unsafe {
        std::slice::from_raw_parts(buf.as_ptr() as *const u16, (len as usize) / 2)
    };
    let end = u16_slice.iter().position(|&c| c == 0).unwrap_or(u16_slice.len());
    Some(String::from_utf16_lossy(&u16_slice[..end]))
}

pub fn startup_enabled() -> bool {
    let subkey: Vec<u16> = RUN_KEY_PATH
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let exists = read_reg_string(hkey, RUN_VALUE_NAME)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let _ = RegCloseKey(hkey);
        exists
    }
}

pub fn set_startup_enabled(enabled: bool) -> Result<()> {
    let subkey: Vec<u16> = RUN_KEY_PATH
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let val_name: Vec<u16> = RUN_VALUE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    if enabled {
        let exe = std::env::current_exe().context("current_exe failed")?;
        let cmd = format!("\"{}\" --minimized", exe.display());
        let wide_val: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = unsafe {
            std::slice::from_raw_parts(
                wide_val.as_ptr() as *const u8,
                wide_val.len() * std::mem::size_of::<u16>(),
            )
        };
        let mut hkey = HKEY::default();
        unsafe {
            let rc = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            );
            if rc.is_err() {
                return Err(windows::core::Error::from_hresult(rc.to_hresult()).into());
            }
            let set_rc = RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes));
            let _ = RegCloseKey(hkey);
            if set_rc.is_err() {
                return Err(windows::core::Error::from_hresult(set_rc.to_hresult()).into());
            }
        }
    } else {
        let mut hkey = HKEY::default();
        unsafe {
            let rc = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            );
            if rc == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            if rc.is_err() {
                return Err(windows::core::Error::from_hresult(rc.to_hresult()).into());
            }
            let del_rc = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            let _ = RegCloseKey(hkey);
            if del_rc.is_err() && del_rc != ERROR_FILE_NOT_FOUND {
                return Err(windows::core::Error::from_hresult(del_rc.to_hresult()).into());
            }
        }
    }
    Ok(())
}

pub fn desktop_shortcut_path() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(|u| PathBuf::from(u).join("Desktop").join(SHORTCUT_FILE_NAME))
}

pub fn desktop_shortcut_exists() -> bool {
    let user_has = desktop_shortcut_path().map(|p| p.exists()).unwrap_or(false);
    let public_has = std::env::var_os("PUBLIC")
        .map(|p| PathBuf::from(p).join("Desktop").join(SHORTCUT_FILE_NAME).exists())
        .unwrap_or(false);
    user_has || public_has
}

pub fn create_desktop_shortcut() -> Result<PathBuf> {
    let shortcut = desktop_shortcut_path()
        .ok_or_else(|| anyhow::anyhow!("USERPROFILE is not set"))?;
    if let Some(parent) = shortcut.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let exe = std::env::current_exe().context("current_exe failed")?;
    let work_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let icon_path = work_dir.join("assets").join("app.ico");
    let icon_arg = if icon_path.exists() {
        icon_path.display().to_string()
    } else {
        format!("{},0", exe.display())
    };

    let ps_script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $s = $ws.CreateShortcut('{}'); \
         $s.TargetPath = '{}'; \
         $s.Arguments = '--ui'; \
         $s.WorkingDirectory = '{}'; \
         $s.IconLocation = '{}'; \
         $s.Save()",
        escape_ps_single(&shortcut.display().to_string()),
        escape_ps_single(&exe.display().to_string()),
        escape_ps_single(&work_dir.display().to_string()),
        escape_ps_single(&icon_arg),
    );

    let out = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .context("failed to invoke powershell to create shortcut")?;

    if !out.status.success() {
        bail!(
            "shortcut creation failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(shortcut)
}

fn escape_ps_single(s: &str) -> String {
    s.replace('\'', "''")
}

pub fn is_valid_setup_action(action: &str) -> bool {
    matches!(
        action,
        "enable_etw" | "disable_etw" | "register_etw_task" | "unregister_etw_task"
    )
}

/// Triggers a single UAC prompt via `ShellExecuteExW(..., "runas", ...)` to perform
/// `enable_etw`, `disable_etw`, `register_etw_task`, or `unregister_etw_task`.
pub fn run_setup_action_elevated(action: &str) -> Result<()> {
    if !is_valid_setup_action(action) {
        bail!("unsupported setup action: {action}");
    }
    if is_admin() {
        return execute_setup_elevated(action);
    }

    let exe = std::env::current_exe().context("current_exe failed")?;
    let params = format!("--setup-elevated {action}");
    run_elevated_and_wait(&exe, &params)
}

pub fn run_elevated_and_wait(exe: &Path, args: &str) -> Result<()> {
    let verb_w: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    let file_w: Vec<u16> = exe
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let params_w: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
    let dir_w: Vec<u16> = exe
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        lpDirectory: PCWSTR(dir_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    unsafe {
        ShellExecuteExW(&mut sei).context("UAC elevation canceled or failed")?;
    }

    if !sei.hProcess.is_invalid() && !sei.hProcess.0.is_null() {
        let wait_res = unsafe { WaitForSingleObject(sei.hProcess, 60_000) };
        if wait_res == WAIT_TIMEOUT {
            unsafe {
                let _ = CloseHandle(sei.hProcess);
            }
            bail!("elevated helper timed out after 60s");
        }
        if wait_res != WAIT_OBJECT_0 {
            unsafe {
                let _ = CloseHandle(sei.hProcess);
            }
            bail!("WaitForSingleObject failed with status {}", wait_res.0);
        }
        let mut exit_code: u32 = 0;
        let got_exit = unsafe { GetExitCodeProcess(sei.hProcess, &mut exit_code) };
        unsafe {
            let _ = CloseHandle(sei.hProcess);
        }
        got_exit.context("GetExitCodeProcess failed")?;
        if exit_code != 0 {
            bail!("elevated helper exited with code {exit_code}");
        }
    }
    Ok(())
}

/// Runs inside the elevated `--setup-elevated <action>` process.
pub fn execute_setup_elevated(action: &str) -> Result<()> {
    match action {
        "enable_etw" => set_etw_log_sensitive_data(true),
        "disable_etw" => set_etw_log_sensitive_data(false),
        "register_etw_task" => {
            set_etw_log_sensitive_data(true)?;
            register_and_start_etw_task()
        }
        "unregister_etw_task" => unregister_etw_task(),
        other => bail!("unknown elevated setup action: {other}"),
    }
}

fn set_etw_log_sensitive_data(enabled: bool) -> Result<()> {
    let subkey: Vec<u16> = BTHPORT_PARAMS_KEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let val_name: Vec<u16> = "EtwLogSensitiveData"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey = HKEY::default();
    unsafe {
        let rc = RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        );
        if rc.is_err() {
            return Err(windows::core::Error::from_hresult(rc.to_hresult()))
                .context("open HKLM BthPort\\Parameters (admin required)");
        }
        let val: u32 = u32::from(enabled);
        let bytes = std::slice::from_raw_parts(
            &val as *const u32 as *const u8,
            std::mem::size_of::<u32>(),
        );
        let set_rc = RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_DWORD, Some(bytes));
        let _ = RegCloseKey(hkey);
        if set_rc.is_err() {
            return Err(windows::core::Error::from_hresult(set_rc.to_hresult()))
                .context("write EtwLogSensitiveData");
        }
    }
    Ok(())
}

fn register_and_start_etw_task() -> Result<()> {
    let exe = std::env::current_exe().context("current_exe failed")?;
    let etw_exe = exe
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("dangbei-etw.exe");
    if !etw_exe.exists() {
        bail!("dangbei-etw.exe not found at {}", etw_exe.display());
    }

    let tr = format!("\"{}\"", etw_exe.display());
    let create_out = Command::new("schtasks")
        .args([
            "/Create",
            "/F",
            "/TN",
            ETW_TASK_NAME,
            "/TR",
            &tr,
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/RU",
            "SYSTEM",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("failed to run schtasks /Create")?;
    if !create_out.status.success() {
        bail!(
            "schtasks /Create failed: {}",
            String::from_utf8_lossy(&create_out.stderr)
        );
    }

    let _ = Command::new("schtasks")
        .args(["/Run", "/TN", ETW_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    Ok(())
}

fn unregister_etw_task() -> Result<()> {
    let _ = Command::new("schtasks")
        .args(["/End", "/TN", ETW_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let del_out = Command::new("schtasks")
        .args(["/Delete", "/F", "/TN", ETW_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("failed to run schtasks /Delete")?;
    if !del_out.status.success() {
        let stderr = String::from_utf8_lossy(&del_out.stderr);
        if !stderr.contains("cannot find") && !stderr.contains("找不到") {
            bail!("schtasks /Delete failed: {stderr}");
        }
    }
    Ok(())
}
