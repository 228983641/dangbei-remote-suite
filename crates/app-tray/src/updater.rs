use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use core_proto::config::APP_VERSION;
use serde::{Deserialize, Serialize};
use ureq::{Agent, ResponseExt};
use zip::ZipArchive;

use crate::diagnostics::{ETW_TASK_NAME, is_admin, run_elevated_and_wait};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub download_url: String,
    pub release_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub stage_dir: PathBuf,
    pub suite_exe: PathBuf,
    pub etw_exe: PathBuf,
}

pub fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let clean = tag.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next().unwrap_or(clean);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn extract_tag_from_release_url(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let marker = "/releases/tag/";
    let idx = trimmed.find(marker)?;
    let tag = &trimmed[idx + marker.len()..];
    let tag = tag.split(['?', '#']).next().unwrap_or(tag).trim();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_owned())
    }
}

pub fn asset_filename_for_tag(tag: &str) -> String {
    let ver = tag.trim().trim_start_matches(['v', 'V']);
    format!("dangbei-remote-suite-v{ver}-win-x64.zip")
}

pub fn build_download_url(repo: &str, tag: &str) -> String {
    let clean_repo = repo.trim().trim_matches('/');
    let asset = asset_filename_for_tag(tag);
    format!("https://github.com/{clean_repo}/releases/download/{tag}/{asset}")
}

/// Checks `https://github.com/{repo}/releases/latest` redirect without hitting the rate-limited API.
pub fn check_latest_release(repo: &str) -> Result<UpdateCheckResult> {
    let clean_repo = repo.trim().trim_matches('/');
    if clean_repo.is_empty() || !clean_repo.contains('/') {
        bail!("invalid GitHub repository slug: {repo}");
    }
    let latest_url = format!("https://github.com/{clean_repo}/releases/latest");
    let agent: Agent = Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(Duration::from_secs(15)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();

    let resp = agent
        .get(&latest_url)
        .header("User-Agent", "DangbeiRemoteSuite/0.1")
        .call()
        .context("GitHub release check request failed")?;

    let status = resp.status().as_u16();
    let release_url = if (300..400).contains(&status) {
        resp.headers()
            .get("Location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| anyhow::anyhow!("GitHub /releases/latest redirect missing Location"))?
            .to_owned()
    } else {
        resp.get_uri().to_string()
    };

    let tag = extract_tag_from_release_url(&release_url).ok_or_else(|| {
        anyhow::anyhow!("could not extract release tag from URL: {release_url} (HTTP {status})")
    })?;
    let latest_version = tag.trim_start_matches(['v', 'V']).to_owned();
    let has_update = is_newer_version(&latest_version, APP_VERSION);
    let download_url = build_download_url(clean_repo, &tag);

    Ok(UpdateCheckResult {
        current_version: APP_VERSION.to_owned(),
        latest_version,
        has_update,
        download_url,
        release_url,
    })
}

pub fn verify_zip_magic(bytes: &[u8]) -> Result<()> {
    if bytes.len() < 4 || bytes[0..2] != *b"PK" {
        bail!("downloaded update archive lacks PK zip magic");
    }
    Ok(())
}

pub fn verify_pe_mz_header(path: &Path) -> Result<()> {
    let mut f = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hdr = [0u8; 2];
    f.read_exact(&mut hdr)
        .with_context(|| format!("read PE header of {}", path.display()))?;
    if hdr != *b"MZ" {
        bail!("{} does not start with MZ PE header", path.display());
    }
    Ok(())
}

pub fn extract_update_zip<R: Read + Seek>(reader: R, stage_dir: &Path) -> Result<StagedUpdate> {
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(stage_dir);
    }
    fs::create_dir_all(stage_dir)?;

    let mut archive = ZipArchive::new(reader).context("open update zip archive")?;
    let mut suite_out: Option<PathBuf> = None;
    let mut etw_out: Option<PathBuf> = None;

    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.replace('\\', "/");
        let file_name = name.rsplit('/').next().unwrap_or(&name);
        if file_name.eq_ignore_ascii_case("dangbei-suite.exe") {
            let dest = stage_dir.join("dangbei-suite.exe");
            let mut f = File::create(&dest)?;
            std::io::copy(&mut entry, &mut f)?;
            f.flush()?;
            suite_out = Some(dest);
        } else if file_name.eq_ignore_ascii_case("dangbei-etw.exe") {
            let dest = stage_dir.join("dangbei-etw.exe");
            let mut f = File::create(&dest)?;
            std::io::copy(&mut entry, &mut f)?;
            f.flush()?;
            etw_out = Some(dest);
        }
    }

    let suite_exe =
        suite_out.ok_or_else(|| anyhow::anyhow!("update zip missing dangbei-suite.exe"))?;
    let etw_exe = etw_out.ok_or_else(|| anyhow::anyhow!("update zip missing dangbei-etw.exe"))?;

    verify_pe_mz_header(&suite_exe)?;
    verify_pe_mz_header(&etw_exe)?;

    Ok(StagedUpdate {
        stage_dir: stage_dir.to_path_buf(),
        suite_exe,
        etw_exe,
    })
}

pub fn download_and_stage_update(download_url: &str) -> Result<StagedUpdate> {
    let temp = std::env::temp_dir();
    let zip_path = temp.join("dangbei_remote_suite_update.zip");
    let stage_dir = temp.join("dangbei_update_stage");

    let agent: Agent = Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into();

    let mut resp = agent
        .get(download_url)
        .header("User-Agent", "DangbeiRemoteSuite/0.1")
        .call()
        .with_context(|| format!("download {download_url}"))?;

    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        bail!("HTTP {status} downloading update from {download_url}");
    }

    let bytes = resp
        .body_mut()
        .read_to_vec()
        .context("read update zip body")?;
    verify_zip_magic(&bytes)?;
    fs::write(&zip_path, &bytes)?;

    let file = File::open(&zip_path)?;
    extract_update_zip(file, &stage_dir)
}

fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".dangbei_write_probe_{}.tmp", std::process::id()));
    match File::create(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn files_identical(a: &Path, b: &Path) -> bool {
    let Ok(ma) = fs::metadata(a) else {
        return false;
    };
    let Ok(mb) = fs::metadata(b) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    match (fs::read(a), fs::read(b)) {
        (Ok(ba), Ok(bb)) => ba == bb,
        _ => false,
    }
}

/// Applies a staged update using split-privilege strategy:
/// - If `target_dir` is writable and `dangbei-etw.exe` is unchanged, swaps `dangbei-suite.exe`
///   via a detached `.cmd` script with zero UAC prompt.
/// - Otherwise invokes UAC once on `staged.suite_exe --apply-update <stage_dir> <target_dir>`.
pub fn launch_apply_update(staged: &StagedUpdate, target_dir: Option<&Path>) -> Result<()> {
    let exe = std::env::current_exe().context("current_exe failed")?;
    let target_dir = target_dir
        .map(Path::to_path_buf)
        .or_else(|| exe.parent().map(Path::to_path_buf))
        .ok_or_else(|| anyhow::anyhow!("cannot determine target install directory"))?;

    let target_etw = target_dir.join("dangbei-etw.exe");
    let etw_unchanged = files_identical(&staged.etw_exe, &target_etw);

    if dir_is_writable(&target_dir) && etw_unchanged {
        let target_suite = target_dir.join("dangbei-suite.exe");
        let cmd_path = std::env::temp_dir().join("dangbei_apply_user_update.cmd");
        let script = format!(
            "@echo off\r\n\
             timeout /t 1 /nobreak >nul\r\n\
             taskkill /F /IM dangbei-suite.exe >nul 2>&1\r\n\
             timeout /t 1 /nobreak >nul\r\n\
             copy /Y \"{}\" \"{}\" >nul\r\n\
             start \"\" \"{}\"\r\n\
             del \"%~f0\"\r\n",
            staged.suite_exe.display(),
            target_suite.display(),
            target_suite.display(),
        );
        fs::write(&cmd_path, script)?;
        Command::new("cmd")
            .args(["/C", &cmd_path.display().to_string()])
            .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("spawn detached update script")?;
        return Ok(());
    }

    let args = format!(
        "--apply-update \"{}\" \"{}\"",
        staged.stage_dir.display(),
        target_dir.display()
    );
    if is_admin() {
        apply_update_elevated(&staged.stage_dir, &target_dir)
    } else {
        run_elevated_and_wait(&staged.suite_exe, &args)
    }
}

/// Runs inside `staged_suite.exe --apply-update <stage_dir> <target_dir>`.
pub fn apply_update_elevated(stage_dir: &Path, target_dir: &Path) -> Result<()> {
    let staged_suite = stage_dir.join("dangbei-suite.exe");
    let staged_etw = stage_dir.join("dangbei-etw.exe");
    verify_pe_mz_header(&staged_suite)?;
    verify_pe_mz_header(&staged_etw)?;

    let _ = Command::new("schtasks")
        .args(["/End", "/TN", ETW_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    // Stop running processes (excluding our own PID).
    let my_pid = std::process::id();
    let ps_stop = format!(
        "Get-Process -Name 'dangbei-suite','dangbei-etw' -ErrorAction SilentlyContinue | \
         Where-Object {{ $_.Id -ne {my_pid} }} | Stop-Process -Force -ErrorAction SilentlyContinue"
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_stop])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    std::thread::sleep(Duration::from_millis(600));

    fs::create_dir_all(target_dir)?;
    let target_suite = target_dir.join("dangbei-suite.exe");
    let target_etw = target_dir.join("dangbei-etw.exe");

    copy_with_retry(&staged_suite, &target_suite)?;
    copy_with_retry(&staged_etw, &target_etw)?;

    let _ = Command::new("schtasks")
        .args(["/Run", "/TN", ETW_TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    // Relaunch unprivileged via Explorer shell.
    let _ = Command::new("explorer.exe")
        .arg(&target_suite)
        .creation_flags(DETACHED_PROCESS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    Ok(())
}

fn copy_with_retry(src: &Path, dst: &Path) -> Result<()> {
    let mut last_err = None;
    for _ in 0..10 {
        match fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    Err(last_err.unwrap()).with_context(|| format!("copy {} -> {}", src.display(), dst.display()))
}
