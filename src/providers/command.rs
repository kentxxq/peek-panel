use std::time::Duration;

pub(crate) struct CommandOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

#[derive(Debug)]
pub(crate) enum CommandError {
    Spawn(String),
    Timeout,
}

/// 无窗口执行外部命令；Windows 下通过无头 ConPTY + Job Object 隔离整棵进程树。
pub(crate) async fn run_silent_command(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<CommandOutput, CommandError> {
    #[cfg(target_os = "windows")]
    {
        windows_impl::run(program, args, timeout).await
    }
    #[cfg(not(target_os = "windows"))]
    {
        unix_impl::run(program, args, timeout).await
    }
}

#[cfg(not(target_os = "windows"))]
mod unix_impl {
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::process::Command;

    use super::{CommandError, CommandOutput};

    pub(super) async fn run(
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<CommandOutput, CommandError> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        match tokio::time::timeout(timeout, cmd.output()).await {
            Ok(Ok(output)) => Ok(CommandOutput {
                exit_code: output.status.code(),
                stdout: output.stdout,
                stderr: output.stderr,
            }),
            Ok(Err(err)) => Err(CommandError::Spawn(
                crate::providers::format_error_chain(&err),
            )),
            Err(_) => Err(CommandError::Timeout),
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use std::ffi::{OsStr, c_void};
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use tokio::process::Command;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::Storage::FileSystem::ReadFile;
    use windows::Win32::System::Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::Win32::System::Pipes::CreatePipe;
    use windows::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
        LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
        STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{CommandError, CommandOutput};

    /// 外层异步析构守卫：scheduler 热重载 abort() 时立即通知阻塞等待线程退出并清理资源。
    struct CancelGuard {
        flag: Arc<AtomicBool>,
    }

    impl Drop for CancelGuard {
        fn drop(&mut self) {
            self.flag.store(true, Ordering::SeqCst);
        }
    }

    /// 封装的 Win32 HANDLE，离开作用域时自动关闭。
    struct OwnedHandle(Option<HANDLE>);

    // Win32 句柄值可安全在线程间传递（读线程接管所有权并负责关闭）。
    unsafe impl Send for OwnedHandle {}

    impl OwnedHandle {
        fn new(handle: HANDLE) -> Self {
            Self(Some(handle))
        }

        fn raw(&self) -> HANDLE {
            match self.0 {
                Some(handle) => handle,
                None => HANDLE(std::ptr::null_mut()),
            }
        }

        fn close(&mut self) {
            if let Some(handle) = self.0.take() {
                unsafe {
                    let _ = CloseHandle(handle);
                }
            }
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            self.close();
        }
    }

    /// 封装的 ConPTY 伪控制台句柄。
    struct OwnedPseudoConsole(Option<HPCON>);

    impl OwnedPseudoConsole {
        fn new(handle: HPCON) -> Self {
            Self(Some(handle))
        }

        fn raw(&self) -> HPCON {
            match self.0 {
                Some(handle) => handle,
                None => HPCON(0),
            }
        }

        fn close(&mut self) {
            if let Some(handle) = self.0.take() {
                unsafe {
                    ClosePseudoConsole(handle);
                }
            }
        }
    }

    impl Drop for OwnedPseudoConsole {
        fn drop(&mut self) {
            self.close();
        }
    }

    /// 管理 ConPTY 伪控制台、输入管道写端与排空输出读取线程，
    /// 确保正常退出与异常提前返回都按序关闭并 join，避免 ClosePseudoConsole 死锁。
    struct PseudoConsoleSession {
        pseudo_console: OwnedPseudoConsole,
        pty_in_w: OwnedHandle,
        pty_thread: Option<std::thread::JoinHandle<()>>,
    }

    impl PseudoConsoleSession {
        fn new(
            pseudo_console: OwnedPseudoConsole,
            pty_in_w: OwnedHandle,
            pty_out_r: OwnedHandle,
        ) -> Self {
            // 立即启动后台线程持续读取并丢弃 ConPTY 输出管道直至 EOF。
            let pty_thread = std::thread::spawn(move || {
                let _ = read_pipe_to_end(pty_out_r, false);
            });
            Self {
                pseudo_console,
                pty_in_w,
                pty_thread: Some(pty_thread),
            }
        }

        fn raw(&self) -> HPCON {
            self.pseudo_console.raw()
        }

        fn close(&mut self) {
            self.pseudo_console.close();
            self.pty_in_w.close();
            if let Some(thread) = self.pty_thread.take() {
                let _ = thread.join();
            }
        }
    }

    impl Drop for PseudoConsoleSession {
        fn drop(&mut self) {
            self.close();
        }
    }

    /// 封装的 PROC_THREAD_ATTRIBUTE_LIST 缓冲区与生命周期。
    struct ProcThreadAttributeList {
        _buffer: Vec<usize>,
        ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
        initialized: bool,
    }

    impl ProcThreadAttributeList {
        fn new(attribute_count: u32) -> Result<Self, String> {
            let mut size: usize = 0;
            // 第一次调用返回所需字节数，预期返回失败并填写 size。
            unsafe {
                let _ = InitializeProcThreadAttributeList(None, attribute_count, None, &mut size);
            }
            if size == 0 {
                return Err(crate::tr!("provider.command.proc_attr_size_failed").into_owned());
            }
            let word_size = std::mem::size_of::<usize>();
            let words = size.div_ceil(word_size);
            let mut buffer = vec![0usize; words];
            let ptr = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr() as *mut c_void);
            match unsafe {
                InitializeProcThreadAttributeList(Some(ptr), attribute_count, None, &mut size)
            } {
                Ok(()) => Ok(Self {
                    _buffer: buffer,
                    ptr,
                    initialized: true,
                }),
                Err(err) => Err(crate::tr!("provider.command.proc_attr_failed", error = err.to_string()).into_owned()),
            }
        }

        fn raw(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.ptr
        }
    }

    impl Drop for ProcThreadAttributeList {
        fn drop(&mut self) {
            if self.initialized {
                unsafe {
                    DeleteProcThreadAttributeList(self.ptr);
                }
            }
        }
    }

    struct Pipe {
        read: OwnedHandle,
        write: OwnedHandle,
    }

    enum RunError {
        Spawn(String),
        Timeout,
        PseudoConsoleUnavailable,
    }

    enum ConptyAttempt {
        Completed(Result<CommandOutput, CommandError>),
        PseudoConsoleUnavailable,
    }

    struct Invocation {
        application: Vec<u16>,
        command_line: Vec<u16>,
    }

    pub(super) async fn run(
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<CommandOutput, CommandError> {
        let program_owned = program.to_string();
        let args_owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let _cancel_guard = CancelGuard {
            flag: Arc::clone(&cancel),
        };

        let blocking_program = program_owned.clone();
        let blocking_args = args_owned.clone();
        let blocking_cancel = Arc::clone(&cancel);
        let attempt = tokio::task::spawn_blocking(move || {
            run_conpty_attempt(&blocking_program, &blocking_args, timeout, blocking_cancel)
        })
        .await;

        match attempt {
            Ok(ConptyAttempt::Completed(result)) => result,
            // 仅 CreatePseudoConsole 本身失败时降级到传统 CREATE_NO_WINDOW 模式。
            Ok(ConptyAttempt::PseudoConsoleUnavailable) => {
                run_fallback(&program_owned, &args_owned, timeout).await
            }
            Err(err) => Err(CommandError::Spawn(
                crate::tr!("provider.command.thread_failed", error = err.to_string())
                    .into_owned(),
            )),
        }
    }

    async fn run_fallback(
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<CommandOutput, CommandError> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .creation_flags(CREATE_NO_WINDOW.0);

        match tokio::time::timeout(timeout, cmd.output()).await {
            Ok(Ok(output)) => Ok(CommandOutput {
                exit_code: output.status.code(),
                stdout: output.stdout,
                stderr: output.stderr,
            }),
            Ok(Err(err)) => Err(CommandError::Spawn(
                crate::providers::format_error_chain(&err),
            )),
            Err(_) => Err(CommandError::Timeout),
        }
    }

    fn run_conpty_attempt(
        program: &str,
        args: &[String],
        timeout: Duration,
        cancel: Arc<AtomicBool>,
    ) -> ConptyAttempt {
        let invocation = match build_invocation(program, args) {
            Ok(invocation) => invocation,
            Err(err) => return ConptyAttempt::Completed(Err(err)),
        };

        match run_conpty_inner(invocation, timeout, cancel) {
            Ok(output) => ConptyAttempt::Completed(Ok(output)),
            Err(RunError::Timeout) => ConptyAttempt::Completed(Err(CommandError::Timeout)),
            Err(RunError::Spawn(err)) => {
                ConptyAttempt::Completed(Err(CommandError::Spawn(err)))
            }
            Err(RunError::PseudoConsoleUnavailable) => ConptyAttempt::PseudoConsoleUnavailable,
        }
    }

    fn run_conpty_inner(
        invocation: Invocation,
        timeout: Duration,
        cancel: Arc<AtomicBool>,
    ) -> Result<CommandOutput, RunError> {
        // 1. 创建 stdin / stdout / stderr 三组独立匿名管道，仅子进程端可继承。
        let stdin_pipe = create_pipe().map_err(RunError::Spawn)?;
        let stdout_pipe = create_pipe().map_err(RunError::Spawn)?;
        let stderr_pipe = create_pipe().map_err(RunError::Spawn)?;
        let Pipe {
            read: stdin_r,
            write: stdin_w,
        } = stdin_pipe;
        let Pipe {
            read: stdout_r,
            write: stdout_w,
        } = stdout_pipe;
        let Pipe {
            read: stderr_r,
            write: stderr_w,
        } = stderr_pipe;
        set_handle_inheritable(stdin_r.raw()).map_err(RunError::Spawn)?;
        set_handle_inheritable(stdout_w.raw()).map_err(RunError::Spawn)?;
        set_handle_inheritable(stderr_w.raw()).map_err(RunError::Spawn)?;
        // 父进程立即关闭 stdin 写端，子进程读取标准输入时直接得到 EOF。
        drop(stdin_w);

        // 2. 创建 ConPTY 专用非继承管道并初始化伪控制台（80x24）。
        let pty_in = create_pipe().map_err(RunError::Spawn)?;
        let pty_out = create_pipe().map_err(RunError::Spawn)?;
        let Pipe {
            read: pty_in_r,
            write: pty_in_w,
        } = pty_in;
        let Pipe {
            read: pty_out_r,
            write: pty_out_w,
        } = pty_out;
        let pseudo_console = match unsafe {
            CreatePseudoConsole(
                COORD { X: 80, Y: 24 },
                pty_in_r.raw(),
                pty_out_w.raw(),
                0,
            )
        } {
            Ok(handle) => OwnedPseudoConsole::new(handle),
            Err(_) => return Err(RunError::PseudoConsoleUnavailable),
        };
        // CreatePseudoConsole 已持有内部引用，关闭 ConPTY 侧不再使用的两个端点。
        drop(pty_in_r);
        drop(pty_out_w);
        // 立即启动排空线程并由 RAII 会话接管，保证后续任何 early return 均安全释放。
        let mut pty_session = PseudoConsoleSession::new(pseudo_console, pty_in_w, pty_out_r);

        // 3. 创建 KILL_ON_JOB_CLOSE 的 Job Object，确保整棵子孙进程树可被原子终结。
        //    声明顺序位于 pty_session 之后，使 early return 逆序析构时先关闭 job 再关闭伪控制台。
        let mut job = create_job_object().map_err(RunError::Spawn)?;

        // 4. 初始化扩展属性列表，同时设置伪控制台与精确的句柄继承白名单。
        let attr_list = ProcThreadAttributeList::new(2).map_err(RunError::Spawn)?;
        let pty_handle = pty_session.raw();
        unsafe {
            UpdateProcThreadAttribute(
                attr_list.raw(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                // 微软要求 lpValue 直接传入 HPCON 句柄值本身，而非指向 HPCON 的指针。
                Some(pty_handle.0 as *const c_void),
                std::mem::size_of::<HPCON>(),
                None,
                None,
            )
        }
        .map_err(|err| {
            RunError::Spawn(
                crate::tr!("provider.command.pty_attr_failed", error = err.to_string())
                    .into_owned(),
            )
        })?;

        let inherited_handles = [stdin_r.raw(), stdout_w.raw(), stderr_w.raw()];
        unsafe {
            UpdateProcThreadAttribute(
                attr_list.raw(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(inherited_handles.as_ptr() as *const c_void),
                std::mem::size_of_val(&inherited_handles),
                None,
                None,
            )
        }
        .map_err(|err| {
            RunError::Spawn(
                crate::tr!("provider.command.handle_list_failed", error = err.to_string())
                    .into_owned(),
            )
        })?;

        // 5. 构造 STARTUPINFOEXW，指定三组标准流重定向句柄。
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = stdin_r.raw();
        startup.StartupInfo.hStdOutput = stdout_w.raw();
        startup.StartupInfo.hStdError = stderr_w.raw();
        startup.lpAttributeList = attr_list.raw();

        // 6. 以挂起方式创建进程；不可同时传 CREATE_NO_WINDOW 或 DETACHED_PROCESS。
        let application = invocation.application;
        let mut command_line = invocation.command_line;
        let mut process_info = PROCESS_INFORMATION::default();
        let create_result = unsafe {
            CreateProcessW(
                PCWSTR(application.as_ptr()),
                Some(PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                true,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED,
                None,
                PCWSTR::null(),
                &startup.StartupInfo,
                &mut process_info,
            )
        };
        if let Err(err) = create_result {
            return Err(RunError::Spawn(
                crate::tr!(
                    "provider.command.create_process_failed",
                    error = err.to_string()
                )
                .into_owned(),
            ));
        }
        let process = OwnedHandle::new(process_info.hProcess);
        let thread = OwnedHandle::new(process_info.hThread);

        // 7. 立即加入 Job Object，成功后才恢复线程执行。
        if let Err(err) = unsafe { AssignProcessToJobObject(job.raw(), process.raw()) } {
            unsafe {
                let _ = TerminateProcess(process.raw(), 1);
            }
            return Err(RunError::Spawn(
                crate::tr!(
                    "provider.command.assign_job_failed",
                    error = err.to_string()
                )
                .into_owned(),
            ));
        }
        if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
            unsafe {
                let _ = TerminateProcess(process.raw(), 1);
            }
            return Err(RunError::Spawn(
                crate::tr!("provider.command.resume_failed").into_owned(),
            ));
        }
        drop(thread);

        // 子进程已继承句柄，父进程关闭子进程端并启动并发读取线程。
        drop(stdin_r);
        drop(stdout_w);
        drop(stderr_w);
        let stdout_thread = std::thread::spawn(move || read_pipe_to_end(stdout_r, true));
        let stderr_thread = std::thread::spawn(move || read_pipe_to_end(stderr_r, true));

        // 8. 50ms 步长轮询等待退出、超时与取消标志。
        let outcome = wait_for_process(&process, timeout, &cancel);

        // 9. 严格清理顺序：先关闭 Job Object 终结整棵进程树（避免孙进程持有写端导致
        //    读线程卡死），再经 PseudoConsoleSession 关闭 HPCON、pty_in_w 并 join
        //    ConPTY 排空线程，最后 join stdout/stderr 读取线程。
        job.close();
        pty_session.close();
        let stdout = stdout_thread.join().unwrap_or_default();
        let stderr = stderr_thread.join().unwrap_or_default();

        if let Some(err) = outcome.error {
            return Err(RunError::Spawn(err));
        }
        if outcome.timed_out {
            return Err(RunError::Timeout);
        }
        Ok(CommandOutput {
            exit_code: outcome.exit_code,
            stdout,
            stderr,
        })
    }

    fn build_invocation(program: &str, args: &[String]) -> Result<Invocation, CommandError> {
        if program.is_empty() {
            return Err(CommandError::Spawn(
                crate::tr!("provider.command.empty_program").into_owned(),
            ));
        }
        if program.contains('\0') {
            return Err(CommandError::Spawn(
                crate::tr!("provider.command.program_nul").into_owned(),
            ));
        }
        if args.iter().any(|arg| arg.contains('\0')) {
            return Err(CommandError::Spawn(
                crate::tr!("provider.command.args_nul").into_owned(),
            ));
        }

        let resolved = resolve_executable(program)
            .ok_or_else(|| {
                CommandError::Spawn(
                    crate::tr!("provider.command.program_not_found", program = program)
                        .into_owned(),
                )
            })?;
        let extension = resolved
            .extension()
            .and_then(OsStr::to_str)
            .map(|ext| ext.to_ascii_lowercase())
            .unwrap_or_default();

        if extension == "cmd" || extension == "bat" {
            let comspec = resolve_comspec();
            let comspec_text = comspec.to_string_lossy().into_owned();
            let script_text = resolved.to_string_lossy().into_owned();
            let mut inner = quote_windows_arg(&script_text);
            for arg in args {
                inner.push(' ');
                inner.push_str(&quote_windows_arg(arg));
            }
            let command_line = format!(
                "{} /d /s /c \"{}\"",
                quote_windows_arg(&comspec_text),
                inner
            );
            Ok(Invocation {
                application: wide_nul(comspec.as_os_str()),
                command_line: wide_nul_str(&command_line),
            })
        } else {
            let app_text = resolved.to_string_lossy().into_owned();
            let mut command_line = quote_windows_arg(&app_text);
            for arg in args {
                command_line.push(' ');
                command_line.push_str(&quote_windows_arg(arg));
            }
            Ok(Invocation {
                application: wide_nul(resolved.as_os_str()),
                command_line: wide_nul_str(&command_line),
            })
        }
    }

    fn resolve_executable(program: &str) -> Option<PathBuf> {
        let path = Path::new(program);
        let has_separator = program.contains('\\') || program.contains('/') || program.contains(':');
        let path_exts = path_extensions();

        if has_separator {
            if path.is_file() {
                return Some(path.to_path_buf());
            }
            // 无论文件名是否含点号，未命中原路径时均按 PATHEXT 追加后缀继续查找。
            for ext in &path_exts {
                let mut candidate = path.as_os_str().to_os_string();
                candidate.push(ext);
                let candidate = PathBuf::from(candidate);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            return None;
        }

        let path_var = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&path_var) {
            if let Some(candidate) = find_in_dir(&dir, program, &path_exts) {
                return Some(candidate);
            }
        }
        None
    }

    fn find_in_dir(dir: &Path, program: &str, path_exts: &[String]) -> Option<PathBuf> {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
        // 含点号但未带可执行后缀的命令名（如 my.tool -> my.tool.exe）仍需遍历 PATHEXT。
        for ext in path_exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    fn path_extensions() -> Vec<String> {
        let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        let exts: Vec<String> = raw
            .split(';')
            .map(str::trim)
            .filter(|ext| !ext.is_empty())
            .map(|ext| {
                if ext.starts_with('.') {
                    ext.to_string()
                } else {
                    format!(".{ext}")
                }
            })
            .collect();
        if exts.is_empty() {
            vec![
                ".COM".to_string(),
                ".EXE".to_string(),
                ".BAT".to_string(),
                ".CMD".to_string(),
            ]
        } else {
            exts
        }
    }

    fn resolve_comspec() -> PathBuf {
        let candidate = std::env::var_os("COMSPEC")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("cmd.exe"));
        if candidate.is_file() {
            return candidate;
        }
        let text = candidate.to_string_lossy().into_owned();
        resolve_executable(&text).unwrap_or(candidate)
    }

    /// 按 Windows CommandLineToArgvW 规则转义单个参数。
    fn quote_windows_arg(arg: &str) -> String {
        if !arg.is_empty() && !arg.chars().any(|ch| ch == ' ' || ch == '\t' || ch == '"') {
            return arg.to_string();
        }
        let mut out = String::with_capacity(arg.len() + 2);
        out.push('"');
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    for _ in 0..(backslashes * 2 + 1) {
                        out.push('\\');
                    }
                    out.push('"');
                    backslashes = 0;
                }
                other => {
                    for _ in 0..backslashes {
                        out.push('\\');
                    }
                    backslashes = 0;
                    out.push(other);
                }
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
        out
    }

    fn wide_nul(value: &OsStr) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn wide_nul_str(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn create_job_object() -> Result<OwnedHandle, String> {
        let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .map_err(|err| {
                crate::tr!("provider.command.create_job_failed", error = err.to_string())
                    .into_owned()
            })?;
        let job = OwnedHandle::new(handle);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .map_err(|err| {
            crate::tr!("provider.command.config_job_failed", error = err.to_string())
                .into_owned()
        })?;
        Ok(job)
    }

    fn create_pipe() -> Result<Pipe, String> {
        let mut read = HANDLE(std::ptr::null_mut());
        let mut write = HANDLE(std::ptr::null_mut());
        unsafe { CreatePipe(&mut read, &mut write, None, 0) }
            .map_err(|err| {
                crate::tr!("provider.command.create_pipe_failed", error = err.to_string())
                    .into_owned()
            })?;
        Ok(Pipe {
            read: OwnedHandle::new(read),
            write: OwnedHandle::new(write),
        })
    }

    fn set_handle_inheritable(handle: HANDLE) -> Result<(), String> {
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
            .map_err(|err| {
                crate::tr!("provider.command.set_handle_failed", error = err.to_string())
                    .into_owned()
            })
    }

    fn read_pipe_to_end(handle: OwnedHandle, collect: bool) -> Vec<u8> {
        let mut output = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let mut read = 0u32;
            match unsafe {
                ReadFile(handle.raw(), Some(&mut buffer), Some(&mut read), None)
            } {
                Ok(()) if read > 0 => {
                    if collect {
                        output.extend_from_slice(&buffer[..read as usize]);
                    }
                }
                Ok(()) | Err(_) => break,
            }
        }
        output
    }

    fn wait_for_process(
        process: &OwnedHandle,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> WaitOutcome {
        let start = Instant::now();
        loop {
            if cancel.load(Ordering::Relaxed) || start.elapsed() >= timeout {
                return WaitOutcome {
                    exit_code: None,
                    timed_out: true,
                    error: None,
                };
            }
            let wait = unsafe { WaitForSingleObject(process.raw(), 50) };
            if wait == WAIT_OBJECT_0 {
                let mut code = 0u32;
                let exit_code = unsafe { GetExitCodeProcess(process.raw(), &mut code) }
                    .ok()
                    .map(|_| code as i32);
                return WaitOutcome {
                    exit_code,
                    timed_out: false,
                    error: None,
                };
            }
            if wait == WAIT_TIMEOUT {
                continue;
            }
            return WaitOutcome {
                exit_code: None,
                timed_out: false,
                error: Some(crate::tr!("provider.command.wait_failed").into_owned()),
            };
        }
    }

    struct WaitOutcome {
        exit_code: Option<i32>,
        timed_out: bool,
        error: Option<String>,
    }
}
