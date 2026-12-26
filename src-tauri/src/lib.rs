use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn run_ps(script: &str) -> Result<String, String> {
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
        cmd.creation_flags(CREATE_NO_WINDOW);
        let output = cmd.output().map_err(|e| format!("PowerShell error: {}", e))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr).to_string();
            return Err(if err.trim().is_empty() {
                "PowerShell command failed".to_string()
            } else {
                err
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = script;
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
    }
  }
$items | ConvertTo-Json -Compress -Depth 2
"#;
    let raw = run_ps(script)?;
    Ok(ensure_json_array(&raw))
}

#[tauri::command]
async fn uninstall_app(uninstall_string: String) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        let trimmed = uninstall_string.trim();
        if trimmed.is_empty() {
            return Err("Команда удаления для этой программы не найдена.".to_string());
        }
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", "", trimmed]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.spawn()
            .map_err(|e| format!("Не удалось запустить деинсталлятор: {}", e))?;
        Ok("Деинсталлятор запущен.".to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = uninstall_string;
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
$procs = Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 30 | ForEach-Object {
  [PSCustomObject]@{
    name = [string]$_.ProcessName
    pid = [int]$_.Id
    memMb = [math]::Round($_.WorkingSet64 / 1MB, 1)
    cpuSec = if ($_.CPU) { [math]::Round($_.CPU, 1) } else { 0 }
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
        }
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
            get_processes,
            list_startup_items,
            get_network_connections,
            get_windows_logs,
            run_security_check,
            get_drives,
            scan_disk_usage
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
