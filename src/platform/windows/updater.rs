use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use std::os::windows::process::CommandExt;

use crate::core::updater::updates_root_dir;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const APPLY_UPDATE_SCRIPT: &str = r#"param($PidToWait, $SourceExe, $TargetExe, $WorkDir)

$ErrorActionPreference = 'Stop'
$deadline = (Get-Date).AddSeconds(15)
while ($true) {
    $proc = Get-Process -Id $PidToWait -ErrorAction SilentlyContinue
    if (-not $proc) { break }
    if ((Get-Date) -ge $deadline) { exit 1 }
    Start-Sleep -Milliseconds 200
}

$backup = "${TargetExe}.bak"
if (Test-Path -LiteralPath $backup) {
    Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
}
$applied = $false
for ($attempt = 1; $attempt -le 5; $attempt++) {
    try {
        if ((Test-Path -LiteralPath $TargetExe) -and -not (Test-Path -LiteralPath $backup)) {
            Move-Item -LiteralPath $TargetExe -Destination $backup -Force
        }
        Copy-Item -LiteralPath $SourceExe -Destination $TargetExe -Force
        $applied = $true
        break
    } catch {
        Remove-Item -LiteralPath $TargetExe -Force -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $backup) {
            Move-Item -LiteralPath $backup -Destination $TargetExe -Force -ErrorAction SilentlyContinue
        }
        if ($attempt -lt 5) {
            Start-Sleep -Milliseconds 300
        }
    }
}
if (-not $applied) {
    if (Test-Path -LiteralPath $backup) {
        Remove-Item -LiteralPath $TargetExe -Force -ErrorAction SilentlyContinue
        Move-Item -LiteralPath $backup -Destination $TargetExe -Force -ErrorAction SilentlyContinue
    }
    exit 1
}

Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $SourceExe -Force -ErrorAction SilentlyContinue
Start-Process -FilePath $TargetExe -WorkingDirectory $WorkDir
"#;

fn current_executable() -> Result<std::path::PathBuf, String> {
    std::env::current_exe().map_err(|_| "无法定位当前程序路径。".to_string())
}

fn probe_directory_writable(directory: &Path) -> Result<(), String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let probe_path = directory.join(format!(
        ".peek-panel-write-probe-{}-{nanos}",
        std::process::id()
    ));
    fs::write(&probe_path, b"probe")
        .map_err(|_| "当前程序目录不可写，请检查文件权限。".to_string())?;
    if fs::remove_file(&probe_path).is_err() {
        let _ = fs::remove_file(&probe_path);
        return Err("无法清理更新可写性探针文件。".to_string());
    }
    Ok(())
}

/// 探测当前可执行文件所在目录是否可写
pub fn check_self_update_writable() -> Result<(), String> {
    let exe = current_executable()?;
    let directory = exe
        .parent()
        .ok_or_else(|| "无法定位当前程序所在目录。".to_string())?;
    probe_directory_writable(directory)
}

/// 写入并拉起独立无窗 PowerShell 替换助手
pub fn launch_staged_update_installer(staged_path: &Path) -> Result<(), String> {
    if !staged_path.is_file() {
        return Err("暂存的更新可执行文件不存在。".to_string());
    }
    let target_exe = current_executable()?;
    let work_dir = target_exe
        .parent()
        .ok_or_else(|| "无法定位当前程序所在目录。".to_string())?;

    let updates_dir = updates_root_dir();
    fs::create_dir_all(&updates_dir)
        .map_err(|_| "无法创建更新助手目录。".to_string())?;
    let script_path = updates_dir.join("apply-update.ps1");
    fs::write(&script_path, APPLY_UPDATE_SCRIPT)
        .map_err(|_| "无法写入更新替换脚本。".to_string())?;

    let pid = std::process::id().to_string();
    let source_arg = staged_path.to_string_lossy().to_string();
    let target_arg = target_exe.to_string_lossy().to_string();
    let work_dir_arg = work_dir.to_string_lossy().to_string();
    let script_arg = script_path.to_string_lossy().to_string();

    let mut command = Command::new("powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
            &script_arg,
            "-PidToWait",
            &pid,
            "-SourceExe",
            &source_arg,
            "-TargetExe",
            &target_arg,
            "-WorkDir",
            &work_dir_arg,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    command
        .spawn()
        .map(|_| ())
        .map_err(|_| "启动更新替换助手失败。".to_string())
}
