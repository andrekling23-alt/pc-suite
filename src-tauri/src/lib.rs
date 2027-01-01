use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn run_ps(script: &str) -> Result<String, String> {
    run_ps_env(script, &[])
}

fn run_ps_env(script: &str, envs: &[(&str, &str)]) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ]);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.creation_flags(CREATE_NO_WINDOW);
        let output = cmd.output().map_err(|e| format!("PowerShell error: {}", e))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr).to_string();
            return Err(if err.trim().is_empty() {
                "PowerShell command failed".to_string()
            } else {
                err.trim().to_string()
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (script, envs);
        Ok("[]".to_string())
    }
}

fn ensure_json_array(raw: &str) -> Value {
    let trimmed = raw.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return json!([]);
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Array(arr)) => Value::Array(arr),
        Ok(single) => Value::Array(vec![single]),
        Err(_) => json!([]),
    }
}

fn is_safe_app_dir(path: &Path) -> bool {
    let s = path.to_string_lossy().to_lowercase();
    let trimmed = s.trim_end_matches('\\').trim_end_matches('/');
    if trimmed.len() < 8 {
        return false;
    }
    let blocked = [
        "c:\\windows",
        "c:\\program files",
        "c:\\program files (x86)",
        "c:\\users",
        "c:\\programdata",
        "c:\\system volume information",
    ];
    for b in blocked {
        if trimmed == b {
            return false;
        }
    }
    if trimmed.starts_with("c:\\windows\\") {
        return false;
    }
    // Must be at least 3 segments deep (e.g., C:\Program Files\SomeApp or C:\Games\SomeGame)
    path.components().count() >= 4
}

#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

#[tauri::command]
async fn list_installed_apps() -> Result<Value, String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$paths = @(
  'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
  'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
  'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
)
$items = Get-ItemProperty $paths -ErrorAction SilentlyContinue |
  Where-Object { $_.DisplayName -and $_.DisplayName.Trim() -ne '' } |
  Sort-Object DisplayName -Unique |
  ForEach-Object {
    [PSCustomObject]@{
      name = [string]$_.DisplayName
      version = if ($_.DisplayVersion) { [string]$_.DisplayVersion } else { '' }
      publisher = if ($_.Publisher) { [string]$_.Publisher } else { 'Неизвестно' }
      sizeKb = if ($_.EstimatedSize) { [int64]$_.EstimatedSize } else { 0 }
      uninstall = if ($_.UninstallString) { [string]$_.UninstallString } else { '' }
      installLocation = if ($_.InstallLocation) { [string]$_.InstallLocation } else { '' }
      regPath = if ($_.PSPath) { [string]$_.PSPath } else { '' }
    }
  }
$items | ConvertTo-Json -Compress -Depth 2
"#;
    let raw = run_ps(script)?;
    Ok(ensure_json_array(&raw))
}

#[tauri::command]
async fn uninstall_app(uninstall_string: String) -> Result<Value, String> {
    #[cfg(target_os = "windows")]
    {
        let trimmed = uninstall_string.trim();
        if trimmed.is_empty() {
            return Ok(json!({
                "ok": false,
                "missing": true,
                "message": "Команда удаления не найдена в реестре."
            }));
        }

        // Check if it references a direct .exe file that no longer exists
        let lower = trimmed.to_lowercase();
        let is_msi = lower.contains("msiexec");
        if !is_msi {
            let exe_candidate = if trimmed.starts_with('"') {
                trimmed
                    .trim_start_matches('"')
                    .split('"')
                    .next()
                    .unwrap_or("")
            } else if let Some(idx) = lower.find(".exe") {
                &trimmed[..idx + 4]
            } else {
                trimmed.split_whitespace().next().unwrap_or("")
            };
            let exe_candidate = exe_candidate.trim();
            if exe_candidate.contains('\\') && !Path::new(exe_candidate).exists() {
                return Ok(json!({
                    "ok": false,
                    "missing": true,
                    "message": format!("Файл деинсталлятора не найден: {}", exe_candidate)
                }));
            }
        }

        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", "", trimmed]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        match cmd.spawn() {
            Ok(_) => Ok(json!({
                "ok": true,
                "missing": false,
                "message": "Штатный деинсталлятор запущен."
            })),
            Err(e) => Ok(json!({
                "ok": false,
                "missing": true,
                "message": format!("Не удалось запустить деинсталлятор: {}", e)
            })),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = uninstall_string;
        Err("Доступно только в Windows.".to_string())
    }
}

#[tauri::command]
async fn kill_process(pid: u32) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        let pid_str = pid.to_string();
        run_ps_env(
            "Stop-Process -Id ([int]$env:PC_PID) -Force -ErrorAction Stop",
            &[("PC_PID", &pid_str)],
        )?;
        Ok(format!("Процесс PID {} завершён.", pid))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        Err("Доступно только в Windows.".to_string())
    }
}

#[tauri::command]
async fn force_remove_app(
    name: String,
    reg_path: Option<String>,
    install_location: Option<String>,
    kill_pid: Option<u32>,
    exe_path: Option<String>,
    remove_files: bool,
) -> Result<Value, String> {
    #[cfg(target_os = "windows")]
    {
        let mut killed = false;
        let mut removed_reg = false;
        let mut removed_dir = false;
        let mut notes: Vec<String> = Vec::new();

        if let Some(pid) = kill_pid {
            if pid > 0 {
                let pid_str = pid.to_string();
                if run_ps_env(
                    "Stop-Process -Id ([int]$env:PC_PID) -Force -ErrorAction Stop",
                    &[("PC_PID", &pid_str)],
                )
                .is_ok()
                {
                    killed = true;
                    notes.push(format!("Процесс PID {} остановлен", pid));
                }
            }
        }

        if let Some(rp) = reg_path {
            let rp_trim = rp.trim();
            if !rp_trim.is_empty() {
                match run_ps_env(
                    r#"
$p = $env:PC_REG_PATH
if (Test-Path -LiteralPath $p) {
  Remove-Item -LiteralPath $p -Recurse -Force -ErrorAction Stop
  Write-Output 'REMOVED'
} else {
  Write-Output 'NOT_FOUND'
}
"#,
                    &[("PC_REG_PATH", rp_trim)],
                ) {
                    Ok(out) => {
                        if out.contains("REMOVED") {
                            removed_reg = true;
                            notes.push("Запись в реестре удалена".to_string());
                        } else {
                            notes.push("Запись в реестре уже отсутствовала".to_string());
                        }
                    }
                    Err(e) => {
                        notes.push(format!(
                            "Не удалось удалить запись реестра (возможно, нужны права администратора): {}",
                            e
                        ));
                    }
                }
            }
        }

        if remove_files {
            let mut dir_to_remove: Option<PathBuf> = None;
            if let Some(loc) = install_location {
                let loc_trim = loc.trim().trim_matches('"');
                if !loc_trim.is_empty() {
                    let pb = PathBuf::from(loc_trim);
                    if pb.exists() && pb.is_dir() && is_safe_app_dir(&pb) {
                        dir_to_remove = Some(pb);
                    }
                }
            }
            if dir_to_remove.is_none() {
                if let Some(ep) = exe_path {
                    let pb = PathBuf::from(ep.trim());
                    if let Some(parent) = pb.parent() {
                        if parent.exists() && is_safe_app_dir(parent) {
                            dir_to_remove = Some(parent.to_path_buf());
                        }
                    }
                }
            }
            if let Some(dir) = dir_to_remove {
                match fs::remove_dir_all(&dir) {
                    Ok(_) => {
                        removed_dir = true;
                        notes.push(format!("Папка удалена: {}", dir.display()));
                    }
                    Err(e) => {
                        notes.push(format!("Не удалось удалить папку {}: {}", dir.display(), e));
                    }
                }
            } else {
                notes.push("Безопасная папка программы не найдена или защищена".to_string());
            }
        }

        if notes.is_empty() {
            notes.push(format!("Для «{}» не найдено объектов для принудительного удаления.", name));
        }

        Ok(json!({
            "killed": killed,
            "removedReg": removed_reg,
            "removedDir": removed_dir,
            "message": notes.join(" • ")
        }))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (name, reg_path, install_location, kill_pid, exe_path, remove_files);
        Err("Доступно только в Windows.".to_string())
    }
}

#[tauri::command]
async fn get_processes() -> Result<Value, String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$os = Get-CimInstance Win32_OperatingSystem
$totalMem = [math]::Round($os.TotalVisibleMemorySize / 1MB, 1)
$freeMem  = [math]::Round($os.FreePhysicalMemory / 1MB, 1)
$usedMem  = [math]::Round($totalMem - $freeMem, 1)
$cpuLoad  = (Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average
$procs = Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 35 | ForEach-Object {
  $ep = ''
  try { if ($_.Path) { $ep = [string]$_.Path } } catch {}
  [PSCustomObject]@{
    name = [string]$_.ProcessName
    pid = [int]$_.Id
    memMb = [math]::Round($_.WorkingSet64 / 1MB, 1)
    cpuSec = if ($_.CPU) { [math]::Round($_.CPU, 1) } else { 0 }
    path = $ep
  }
}
[PSCustomObject]@{
  cpuPercent = if ($null -ne $cpuLoad) { [math]::Round([double]$cpuLoad, 0) } else { 0 }
  ramUsedGb = $usedMem
  ramTotalGb = $totalMem
  ramPercent = if ($totalMem -gt 0) { [math]::Round(($usedMem / $totalMem) * 100, 0) } else { 0 }
  processes = @($procs)
} | ConvertTo-Json -Compress -Depth 3
"#;
    let raw = run_ps(script)?;
    let trimmed = raw.trim().trim_start_matches('\u{feff}');
    serde_json::from_str::<Value>(trimmed).map_err(|e| format!("JSON parse error: {}", e))
}

#[tauri::command]
async fn list_startup_items() -> Result<Value, String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$res = @()
$keys = @(
  @{ path = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run'; label = 'Текущий пользователь' },
  @{ path = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run'; label = 'Система (64-bit)' },
  @{ path = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run'; label = 'Система (32-bit)' }
)
foreach ($k in $keys) {
  $obj = Get-ItemProperty -Path $k.path -ErrorAction SilentlyContinue
  if ($obj) {
    foreach ($p in $obj.PSObject.Properties) {
      if ($p.Name -notlike 'PS*') {
        $res += [PSCustomObject]@{
          name = [string]$p.Name
          command = [string]$p.Value
          location = $k.label
          itemType = 'registry'
          regPath = $k.path
          filePath = ''
        }
      }
    }
  }
}
$folders = @(
  @{ path = [Environment]::GetFolderPath('Startup'); label = 'Папка автозагрузки' },
  @{ path = [Environment]::GetFolderPath('CommonStartup'); label = 'Общая папка автозагрузки' }
)
foreach ($f in $folders) {
  if ($f.path -and (Test-Path -LiteralPath $f.path)) {
    Get-ChildItem -LiteralPath $f.path -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -ne 'desktop.ini' } | ForEach-Object {
      $res += [PSCustomObject]@{
        name = [string]$_.BaseName
        command = [string]$_.FullName
        location = $f.label
        itemType = 'folder'
        regPath = ''
        filePath = [string]$_.FullName
      }
    }
  }
}
$res | Sort-Object name | ConvertTo-Json -Compress -Depth 2
"#;
    let raw = run_ps(script)?;
    Ok(ensure_json_array(&raw))
}

#[tauri::command]
async fn remove_startup_item(
    name: String,
    item_type: String,
    reg_path: Option<String>,
    file_path: Option<String>,
) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        if item_type == "folder" {
            let fp = file_path.unwrap_or_default();
            let pb = PathBuf::from(fp.trim());
            if !pb.exists() {
                return Err("Файл автозагрузки уже удалён.".to_string());
            }
            fs::remove_file(&pb).map_err(|e| {
                format!("Не удалось удалить файл автозагрузки (возможны ограничения прав): {}", e)
            })?;
            return Ok(format!("«{}» удалено из папки автозагрузки.", name));
        }

        let rp = reg_path.unwrap_or_default();
        if rp.trim().is_empty() {
            return Err("Не указан путь в реестре.".to_string());
        }
        run_ps_env(
            "Remove-ItemProperty -LiteralPath $env:PC_REG_PATH -Name $env:PC_REG_NAME -ErrorAction Stop",
            &[("PC_REG_PATH", rp.trim()), ("PC_REG_NAME", name.trim())],
        )
        .map_err(|e| {
            format!(
                "Не удалось убрать «{}» из автозагрузки (для системных записей HKLM запустите PC Suite от администратора): {}",
                name, e
            )
        })?;
        Ok(format!("«{}» убрано из автозагрузки.", name))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (name, item_type, reg_path, file_path);
        Err("Доступно только в Windows.".to_string())
    }
}

#[tauri::command]
async fn get_network_connections() -> Result<Value, String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$procs = @{}
Get-Process | ForEach-Object { $procs[$_.Id] = $_.ProcessName }
$conns = Get-NetTCPConnection -State Established -ErrorAction SilentlyContinue |
  Select-Object -First 40 |
  ForEach-Object {
    $pname = if ($procs.ContainsKey($_.OwningProcess)) { $procs[$_.OwningProcess] } else { "PID $($_.OwningProcess)" }
    [PSCustomObject]@{
      process = [string]$pname
      pid = [int]$_.OwningProcess
      local = "$($_.LocalAddress):$($_.LocalPort)"
      remote = "$($_.RemoteAddress):$($_.RemotePort)"
      state = [string]$_.State
    }
  }
$conns | ConvertTo-Json -Compress -Depth 2
"#;
    let raw = run_ps(script)?;
    Ok(ensure_json_array(&raw))
}

#[tauri::command]
async fn get_windows_logs() -> Result<Value, String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$events = Get-WinEvent -FilterHashtable @{ LogName = 'Application','System'; Level = 2,3 } -MaxEvents 40 -ErrorAction SilentlyContinue |
  ForEach-Object {
    $msg = if ($_.Message) { ($_.Message -replace '\s+', ' ').Trim() } else { 'Нет описания' }
    if ($msg.Length -gt 220) { $msg = $msg.Substring(0, 220) + '...' }
    [PSCustomObject]@{
      level = [string]$_.LevelDisplayName
      levelNum = [int]$_.Level
      source = [string]$_.ProviderName
      id = [int]$_.Id
      time = $_.TimeCreated.ToString('dd.MM HH:mm')
      message = $msg
    }
  }
$events | ConvertTo-Json -Compress -Depth 2
"#;
    let raw = run_ps(script)?;
    Ok(ensure_json_array(&raw))
}

#[tauri::command]
async fn run_security_check() -> Result<Value, String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$flagged = @()
$checked = 0
Get-Process | Where-Object { $_.Path } | Select-Object -Unique Path, ProcessName, Id | ForEach-Object {
  $checked++
  $p = $_.Path
  if ($p -match '\\Temp\\' -or $p -match '\\AppData\\Local\\Temp\\') {
    $sig = Get-AuthenticodeSignature -FilePath $p -ErrorAction SilentlyContinue
    if ($sig -and $sig.Status -ne 'Valid') {
      $flagged += [PSCustomObject]@{
        name = [string]$_.ProcessName
        pid = [int]$_.Id
        path = [string]$p
        status = [string]$sig.Status
      }
    }
  }
}
[PSCustomObject]@{
  checked = $checked
  flagged = @($flagged)
} | ConvertTo-Json -Compress -Depth 3
"#;
    let raw = run_ps(script)?;
    let trimmed = raw.trim().trim_start_matches('\u{feff}');
    serde_json::from_str::<Value>(trimmed).map_err(|e| format!("JSON parse error: {}", e))
}

#[tauri::command]
async fn get_drives() -> Result<Value, String> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Get-PSDrive -PSProvider FileSystem | Where-Object { $_.Used -ne $null -or $_.Free -ne $null } | ForEach-Object {
  $used = if ($_.Used) { [int64]$_.Used } else { 0 }
  $free = if ($_.Free) { [int64]$_.Free } else { 0 }
  [PSCustomObject]@{
    name = "$($_.Name):\"
    used = $used
    free = $free
    total = ($used + $free)
  }
} | ConvertTo-Json -Compress -Depth 2
"#;
    let raw = run_ps(script)?;
    Ok(ensure_json_array(&raw))
}

fn dir_size_limited(path: &Path, depth_left: u8, visited_files: &mut u32, max_files: u32) -> (u64, u32) {
    if *visited_files >= max_files {
        return (0, 0);
    }
    let mut total: u64 = 0;
    let mut count: u32 = 0;
    let entries = match fs::read_dir(path) {
        Ok(e) => e,
        Err(_) => return (0, 0),
    };
    for entry in entries.flatten() {
        if *visited_files >= max_files {
            break;
        }
        let meta = match fs::symlink_metadata(entry.path()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            total = total.saturating_add(meta.len());
            count = count.saturating_add(1);
            *visited_files = visited_files.saturating_add(1);
        } else if meta.is_dir() && depth_left > 0 {
            let (sub_size, sub_count) =
                dir_size_limited(&entry.path(), depth_left - 1, visited_files, max_files);
            total = total.saturating_add(sub_size);
            count = count.saturating_add(sub_count);
        }
    }
    (total, count)
}

#[tauri::command]
async fn scan_disk_usage(path: String) -> Result<Value, String> {
    let target = PathBuf::from(&path);
    if !target.exists() {
        return Err(format!("Путь не найден: {}", path));
    }

    let entries = fs::read_dir(&target).map_err(|e| format!("Нет доступа к папке: {}", e))?;
    let mut items: Vec<(String, String, u64, bool, String, u32)> = Vec::new();
    let mut total_size: u64 = 0;
    let mut visited_files: u32 = 0;
    let max_files: u32 = 120_000;

    for entry in entries.flatten() {
        let entry_path = entry.path();
        let meta = match fs::symlink_metadata(entry.path()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let full = entry_path.to_string_lossy().to_string();

        if meta.is_dir() {
            let (sz, cnt) = dir_size_limited(&entry_path, 4, &mut visited_files, max_files);
            total_size = total_size.saturating_add(sz);
            items.push((name, full, sz, true, "dir".to_string(), cnt));
        } else if meta.is_file() {
            let sz = meta.len();
            let ext = entry_path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_else(|| "file".to_string());
            total_size = total_size.saturating_add(sz);
            items.push((name, full, sz, false, ext, 1));
        }
    }

    items.sort_by(|a, b| b.2.cmp(&a.2));
    items.truncate(40);

    let json_items: Vec<Value> = items
        .into_iter()
        .map(|(name, full, size, is_dir, ext, files)| {
            json!({
                "name": name,
                "path": full,
                "size": size,
                "isDir": is_dir,
                "ext": ext,
                "files": files
            })
        })
        .collect();

    let parent = target.parent().map(|p| p.to_string_lossy().to_string());

    Ok(json!({
        "path": path,
        "parent": parent,
        "totalSize": total_size,
        "truncated": visited_files >= max_files,
        "items": json_items
    }))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            greet,
            list_installed_apps,
            uninstall_app,
            kill_process,
            force_remove_app,
            get_processes,
            list_startup_items,
            remove_startup_item,
            get_network_connections,
            get_windows_logs,
            run_security_check,
            get_drives,
            scan_disk_usage
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
