//! Auto-start through the existing Windows scheduled task (`蛟龙`).
//!
//! The task is the same one that launches the control center at logon with
//! highest privileges (required for the vendor ACPI-WMI interface). Enabling /
//! disabling the task and toggling the `--silent` argument is done with
//! `schtasks.exe`, which is fast and locale independent for our XML query.

use std::process::Command;

pub const AUTOSTART_TASK: &str = "蛟龙";
pub const SILENT_ARG: &str = "--silent";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutostartState {
    pub exists: bool,
    pub enabled: bool,
    pub silent: bool,
}

fn hidden_command(program: &str) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn query_xml() -> Result<Vec<u8>, String> {
    let output = hidden_command("schtasks")
        .args(["/query", "/tn", AUTOSTART_TASK, "/xml", "ONE"])
        .output()
        .map_err(|err| format!("无法运行 schtasks：{err}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err("计划任务「蛟龙」不存在或无法读取".to_string())
    }
}

fn extract_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim())
}

fn parse_state(xml: &[u8]) -> AutostartState {
    // The XML payload is single-byte encoded (tags/paths are ASCII); lossy
    // decoding keeps the tags intact even when the Chinese task URI is GBK.
    let text = String::from_utf8_lossy(xml);
    let enabled = extract_tag(&text, "Enabled")
        .map(|value| !value.eq_ignore_ascii_case("false"))
        .unwrap_or(true);
    let silent = extract_tag(&text, "Arguments")
        .map(|arguments| arguments.split_whitespace().any(|arg| arg == SILENT_ARG))
        .unwrap_or(false);
    AutostartState {
        exists: true,
        enabled,
        silent,
    }
}

/// Reads the scheduled task state. Returns `exists = false` when the task is missing.
pub fn query_autostart() -> AutostartState {
    match query_xml() {
        Ok(xml) => parse_state(&xml),
        Err(_) => AutostartState {
            exists: false,
            enabled: false,
            silent: false,
        },
    }
}

fn run_change(args: &[&str]) -> Result<(), String> {
    let output = hidden_command("schtasks")
        .args(args)
        .output()
        .map_err(|err| format!("无法运行 schtasks：{err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err("修改计划任务「蛟龙」失败（需要管理员权限）".to_string())
    }
}

/// Enables or disables the logon auto-start task and reads the state back.
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let before = query_autostart();
    if !before.exists {
        return Err("计划任务「蛟龙」不存在，无法设置开机自启".to_string());
    }
    run_change(&[
        "/change",
        "/tn",
        AUTOSTART_TASK,
        if enabled { "/enable" } else { "/disable" },
    ])?;
    let after = query_autostart();
    if !after.exists || after.enabled != enabled {
        return Err(format!(
            "计划任务「蛟龙」状态未更新（当前：{}）",
            if after.enabled {
                "已启用"
            } else {
                "已禁用"
            }
        ));
    }
    Ok(())
}

/// Adds or removes the `--silent` argument on the existing task action while
/// preserving its executable and working directory (`schtasks /change /tr`
/// would clear the working directory, so PowerShell's `Set-ScheduledTask` is
/// used for this step).
pub fn set_autostart_silent(silent: bool) -> Result<(), String> {
    let before = query_autostart();
    if !before.exists {
        return Err("计划任务「蛟龙」不存在，无法修改启动参数".to_string());
    }
    let argument = if silent { SILENT_ARG } else { "" };
    let script = format!(
        "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; \
         $ErrorActionPreference='Stop'; \
         try {{ \
           $t = Get-ScheduledTask -TaskName '{task}' -ErrorAction Stop; \
           $a = $t.Actions[0]; \
           $new = if ('{arg}' -ne '') {{ New-ScheduledTaskAction -Execute $a.Execute -Argument '{arg}' -WorkingDirectory $a.WorkingDirectory }} \
                  else {{ New-ScheduledTaskAction -Execute $a.Execute -WorkingDirectory $a.WorkingDirectory }}; \
           Set-ScheduledTask -TaskName '{task}' -Action $new | Out-Null; \
           $after = Get-ScheduledTask -TaskName '{task}'; \
           Write-Output ('ARGS=' + $after.Actions[0].Arguments); \
           Write-Output ('DIR=' + $after.Actions[0].WorkingDirectory) \
         }} catch {{ \
           Write-Output ('ERR:' + $_.Exception.Message); exit 1 \
         }}",
        task = AUTOSTART_TASK,
        arg = argument,
    );
    let mut command = hidden_command("powershell");
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ]);
    let output = command
        .output()
        .map_err(|err| format!("无法运行 PowerShell：{err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stdout = stdout.trim();
    if !output.status.success() {
        let detail = stdout.strip_prefix("ERR:").unwrap_or(stdout).trim();
        let lower = detail.to_ascii_lowercase();
        if lower.contains("denied") || detail.contains("拒绝") || detail.contains("权限") {
            return Err("修改计划任务「蛟龙」失败（需要管理员权限）".to_string());
        }
        return Err(format!("修改计划任务「蛟龙」失败：{detail}"));
    }
    let after = query_autostart();
    if after.silent != silent {
        return Err("计划任务「蛟龙」的启动参数未更新".to_string());
    }
    // Verify the working directory survived the update.
    let args_line = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("ARGS="));
    let dir_line = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("DIR="));
    let parsed_args = args_line.unwrap_or("");
    let parsed_dir = dir_line.unwrap_or("");
    if parsed_args.split_whitespace().any(|arg| arg == SILENT_ARG) != silent {
        return Err("计划任务「蛟龙」的启动参数未更新".to_string());
    }
    if parsed_dir.trim().is_empty() {
        return Err("计划任务「蛟龙」的工作目录丢失，请重新检查计划任务".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_task_xml_enabled_and_silent_flags() {
        let enabled = br#"<Task><Settings><Enabled>true</Enabled></Settings><Actions><Exec><Command>C:\app.exe</Command><Arguments>--silent</Arguments><WorkingDirectory>C:\</WorkingDirectory></Exec></Actions></Task>"#;
        let state = parse_state(enabled);
        assert!(state.exists && state.enabled && state.silent);

        let disabled = br#"<Task><Settings><Enabled>false</Enabled></Settings><Actions><Exec><Command>C:\app.exe</Command></Exec></Actions></Task>"#;
        let state = parse_state(disabled);
        assert!(state.exists && !state.enabled && !state.silent);

        let default_enabled = br#"<Task><Settings></Settings><Actions><Exec><Command>C:\app.exe</Command></Exec></Actions></Task>"#;
        let state = parse_state(default_enabled);
        assert!(state.exists && state.enabled && !state.silent);
    }
}
