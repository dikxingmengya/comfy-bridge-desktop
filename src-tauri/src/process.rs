use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
#[cfg(windows)]
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// cmd.exe 的命令行参数：再包一层双引号。
///
/// `/S /C` 会剥掉最外层引号，因此最终命令行必须是
/// `cmd.exe /D /V:OFF /S /C ""C:\dir with spaces\run.bat""`；
/// 这样空格、`&`、`(`、`)`、`^` 等仍然位于引号内，不会被当成命令分隔符。
/// `%` 会被 cmd 展开环境变量，无法用引号保护，启动前直接拒绝。
fn cmd_script_argument(script: &str) -> String {
    format!("\"\"{script}\"\"")
}

#[cfg(windows)]
fn validate_script_argument(script: &str) -> Result<(), String> {
    if script.chars().any(|ch| ch.is_control()) {
        return Err("ComfyUI 启动脚本路径包含控制字符。".to_string());
    }
    if script.contains('"') {
        return Err("ComfyUI 启动脚本路径不能包含双引号。".to_string());
    }
    if script.contains('%') {
        return Err(
            "ComfyUI 启动脚本路径不能包含 %（cmd.exe 会展开环境变量）。".to_string(),
        );
    }
    Ok(())
}

#[cfg(not(windows))]
fn validate_script_argument(script: &str) -> Result<(), String> {
    if script.chars().any(|ch| ch.is_control()) {
        return Err("ComfyUI 启动脚本路径包含控制字符。".to_string());
    }
    Ok(())
}

/// 只封装由本程序启动的 ComfyUI 进程树；外部已有实例永远不会进入这里。
pub struct OwnedComfy {
    child: Child,
    #[cfg(windows)]
    job: Option<JobHandle>,
}

#[cfg(windows)]
struct JobHandle(HANDLE);

#[cfg(windows)]
unsafe impl Send for JobHandle {}

#[cfg(windows)]
impl Drop for JobHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
fn create_kill_on_close_job() -> Result<JobHandle, String> {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job == 0 as HANDLE {
            return Err(format!(
                "创建 Windows Job Object 失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            let error = std::io::Error::last_os_error();
            CloseHandle(job);
            return Err(format!("设置 Job Object 失败：{error}"));
        }
        Ok(JobHandle(job))
    }
}

impl OwnedComfy {
    /// 启动脚本只作为 cmd.exe 的参数传入；不读取、不解析、不修改其内容。
    pub fn launch(script: &str) -> Result<Self, String> {
        validate_script_argument(script)?;
        let path = PathBuf::from(script);
        if !path.is_file() {
            return Err(format!("ComfyUI 启动脚本不存在：{script}"));
        }
        let working_dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        let mut command = Command::new("cmd.exe");
        command
            .arg("/D")
            .arg("/V:OFF")
            .arg("/S")
            .arg("/C")
            .current_dir(working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            command.raw_arg(cmd_script_argument(script));
            command.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(not(windows))]
        {
            command.arg(script);
        }

        let child = command
            .spawn()
            .map_err(|error| format!("启动 ComfyUI 脚本失败：{error}"))?;

        #[cfg(windows)]
        {
            let job = match create_kill_on_close_job() {
                Ok(job) => {
                    let assigned = unsafe {
                        AssignProcessToJobObject(
                            job.0,
                            child.as_raw_handle() as HANDLE,
                        )
                    };
                    if assigned != 0 {
                        Some(job)
                    } else {
                        // 极少数受限环境不允许加入 Job；退化为结束直接子进程 + taskkill 兜底。
                        None
                    }
                }
                Err(_) => None,
            };
            Ok(Self { child, job })
        }

        #[cfg(not(windows))]
        {
            Ok(Self { child })
        }
    }

    /// 结束本程序创建的整棵进程树；不会触碰外部已有 ComfyUI。
    pub fn terminate(&mut self) {
        #[cfg(windows)]
        {
            if let Some(job) = self.job.take() {
                unsafe {
                    TerminateJobObject(job.0, 1);
                }
                // JobHandle 的 Drop 关闭句柄；KILL_ON_JOB_CLOSE 再兜底一次。
            } else {
                let pid = self.child.id().to_string();
                let _ = Command::new("taskkill.exe")
                    .args(["/PID", &pid, "/T", "/F"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .status();
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn has_exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_script_is_rejected_without_reading_it() {
        let result = OwnedComfy::launch("Z:\\does-not-exist\\comfy.bat");
        assert!(result.is_err());
    }

    #[test]
    fn cmd_script_argument_uses_double_outer_quotes() {
        assert_eq!(
            cmd_script_argument(r"D:\Software\ComfyUI\run me & (x) ^ !.bat"),
            "\"\"D:\\Software\\ComfyUI\\run me & (x) ^ !.bat\"\""
        );
    }

    #[test]
    fn percent_in_script_path_is_rejected_explicitly() {
        let error = OwnedComfy::launch("Z:\\does-not-exist\\100%.bat")
            .err()
            .expect("percent path must be rejected");
        assert!(error.contains('%'), "unexpected error: {error}");
    }

    #[cfg(windows)]
    #[test]
    fn launches_batch_file_from_path_with_spaces_and_cmd_special_characters() {
        use std::time::{Duration, Instant};

        let root = std::env::temp_dir().join(format!(
            "comfy bridge launch {} & (x) ^ !",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let script = root.join("run me & (x) ^ !.bat");
        let marker = root.join("launched.txt");
        std::fs::write(
            &script,
            "@echo off\r\n> \"%~dp0launched.txt\" echo launched\r\nexit /b 0\r\n",
        )
        .unwrap();

        let mut process = OwnedComfy::launch(script.to_str().unwrap())
            .unwrap_or_else(|error| panic!("launch failed: {error}"));

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !marker.is_file() {
            std::thread::sleep(Duration::from_millis(50));
            if process.has_exited() {
                break;
            }
        }
        process.terminate();
        let launched = std::fs::read_to_string(&marker).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            launched.contains("launched"),
            "batch file was not launched through cmd.exe; script={}",
            script.display()
        );
    }
}
