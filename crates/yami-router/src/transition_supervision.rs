//! Transition-only direct-module process supervision.
//!
//! This boundary accepts an executable and argument array, never a shell
//! command line. Credentials and launch payloads are delivered on the
//! protected child stdin pipe and are never included in diagnostics. Process
//! start, payload delivery, readiness, and exit observation are separate
//! operations so the next lifecycle stage can bind them to its protocol.

use std::{io, process::ExitStatus, time::Duration};

use tokio::io::AsyncWriteExt;

#[cfg(not(windows))]
use tokio::process::Command;

#[cfg(not(windows))]
use tokio::process::{Child, ChildStdin};

#[cfg(windows)]
type Child = platform::Child;
#[cfg(windows)]
type ChildStdin = platform::Stdin;

const MAX_PAYLOAD: usize = 1024 * 1024;

/// The states owned by the router's supervision boundary.  A disconnect is
/// not the same thing as controller removal or stopping the whole session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SupervisionState {
    Connected,
    Retrying,
    Exhausted,
    ControllerRemoved,
    SessionStopping,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryDecision {
    Retry { attempt: u32 },
    Exhausted,
    Rejected,
}

/// Pure coordination for the lifecycle task.  Process spawning remains in
/// `Supervisor`; this type owns only the admission/retry decision so a late
/// connection cannot revive a removed generation.
#[derive(Clone, Debug)]
pub struct RetryCoordinator {
    participant: String,
    generation: u64,
    retry_limit: u32,
    retries: u32,
    state: SupervisionState,
}

impl RetryCoordinator {
    pub fn new(participant: impl Into<String>, generation: u64, retry_limit: u32) -> Self {
        Self {
            participant: participant.into(),
            generation,
            retry_limit,
            retries: 0,
            state: SupervisionState::Connected,
        }
    }

    pub fn state(&self) -> SupervisionState { self.state }
    pub fn retries(&self) -> u32 { self.retries }
    pub fn generation(&self) -> u64 { self.generation }

    pub fn disconnect(&mut self) -> RetryDecision {
        if !matches!(self.state, SupervisionState::Connected | SupervisionState::Retrying) {
            return RetryDecision::Rejected;
        }
        if self.retries >= self.retry_limit {
            self.state = SupervisionState::Exhausted;
            return RetryDecision::Exhausted;
        }
        self.retries += 1;
        self.state = SupervisionState::Retrying;
        RetryDecision::Retry { attempt: self.retries }
    }

    pub fn admit(&self, participant: &str, generation: u64) -> bool {
        participant == self.participant
            && generation == self.generation
            && self.state == SupervisionState::Retrying
    }

    pub fn reconnect(&mut self, participant: &str, generation: u64) -> bool {
        if !self.admit(participant, generation) { return false; }
        self.state = SupervisionState::Connected;
        true
    }

    pub fn controller_remove(&mut self) { self.state = SupervisionState::ControllerRemoved; }
    pub fn stop_session(&mut self) { self.state = SupervisionState::SessionStopping; }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::io;
    use tokio::process::Command;

    pub struct Owner;
    pub type Child = tokio::process::Child;
    pub type Stdin = tokio::process::ChildStdin;

    pub fn owner() -> io::Result<Owner> {
        Ok(Owner)
    }

    pub fn configure(command: &mut Command, _owner: &Owner) -> io::Result<()> {
        let parent = std::process::id() as libc::pid_t;
        command.process_group(0);
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
        Ok(())
    }

    pub fn spawn(mut command: Command) -> io::Result<(Child, Stdin)> {
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("child stdin unavailable"))?;
        Ok((child, stdin))
    }

    pub fn id(child: &Child) -> Option<u32> {
        child.id()
    }
    pub async fn wait(child: &mut Child) -> io::Result<std::process::ExitStatus> {
        child.wait().await
    }
    pub async fn try_wait(child: &mut Child) -> io::Result<Option<std::process::ExitStatus>> {
        child.try_wait()
    }
    pub async fn kill(child: &mut Child) -> io::Result<()> {
        let pid = child.id().ok_or_else(|| io::Error::other("child pid unavailable"))?;
        let result = unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        if result == -1 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use std::{
        ffi::{OsStr, OsString},
        io,
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            io::FromRawHandle,
        },
    };
    use tokio::fs::File;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation},
        Security::SECURITY_ATTRIBUTES,
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING, SearchPathW,
        },
        System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        System::Pipes::CreatePipe,
        System::Threading::{
            CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
            InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    };

    pub struct Child {
        process: HANDLE,
        pid: u32,
    }
    unsafe impl Send for Child {}
    unsafe impl Sync for Child {}
    pub type Stdin = File;

    pub struct Owner {
        job: windows_sys::Win32::Foundation::HANDLE,
    }

    // The router itself is deliberately not assigned to this child-only job.
    pub fn owner() -> io::Result<Owner> {
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ) == 0
            // The router itself is deliberately not assigned to this job.
            {
                let error = io::Error::last_os_error();
                CloseHandle(job);
                return Err(error);
            }
            Ok(Owner { job })
        }
    }

    pub fn spawn(
        executable: OsString,
        args: Vec<OsString>,
        env: &[(OsString, OsString)],
        owner: &Owner,
    ) -> io::Result<(Child, Stdin)> {
        let application = resolve_application(&executable)?;
        let mut command_line = quote_arg(&application);
        for arg in args {
            command_line.push(' ');
            command_line.push_str(&quote_arg(&arg));
        }
        let mut command_line: Vec<u16> = OsString::from(command_line)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut application: Vec<u16> = application
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut environment = {
            let mut values: std::collections::BTreeMap<OsString, OsString> =
                std::env::vars_os().collect();
            for (key, value) in env {
                if key.to_string_lossy().contains('=') {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid environment key"));
                }
                values.insert(key.clone(), value.clone());
            }
            let mut block = Vec::new();
            for (key, value) in values {
                block.extend(key.encode_wide());
                block.push(b'=' as u16);
                block.extend(value.encode_wide());
                block.push(0);
            }
            block.push(0);
            block
        };
        let environment_ptr: *const core::ffi::c_void = if env.is_empty() {
            std::ptr::null()
        } else {
            environment.as_ptr().cast()
        };

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: 1,
        };
        let (child_read, parent_write) = unsafe {
            let mut read = std::ptr::null_mut();
            let mut write = std::ptr::null_mut();
            if CreatePipe(&mut read, &mut write, &sa, 0) == 0 {
                return Err(io::Error::last_os_error());
            }
            (read, write)
        };
        let nul: Vec<u16> = OsStr::new("NUL")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let output = unsafe {
            CreateFileW(
                nul.as_ptr(),
                FILE_GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &sa,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if output.is_null() {
            unsafe {
                CloseHandle(child_read);
                CloseHandle(parent_write);
            }
            return Err(io::Error::last_os_error());
        }
        let error = unsafe {
            CreateFileW(
                nul.as_ptr(),
                FILE_GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                &sa,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if error.is_null() {
            unsafe {
                CloseHandle(output);
                CloseHandle(child_read);
                CloseHandle(parent_write);
            }
            return Err(io::Error::last_os_error());
        }
        unsafe {
            if SetHandleInformation(parent_write, HANDLE_FLAG_INHERIT, 0) == 0 {
                CloseHandle(child_read);
                CloseHandle(parent_write);
                CloseHandle(output);
                CloseHandle(error);
                return Err(io::Error::last_os_error());
            }
        }

        let mut attribute_size = 0usize;
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut attribute_size);
        }
        if attribute_size == 0 {
            unsafe {
                CloseHandle(child_read);
                CloseHandle(parent_write);
                CloseHandle(output);
                CloseHandle(error);
            }
            return Err(io::Error::last_os_error());
        }
        let words =
            (attribute_size + std::mem::size_of::<usize>() - 1) / std::mem::size_of::<usize>();
        let mut attribute_storage = vec![0usize; words];
        let attributes = attribute_storage.as_mut_ptr().cast();
        unsafe {
            if InitializeProcThreadAttributeList(attributes, 2, 0, &mut attribute_size) == 0 {
                CloseHandle(child_read);
                CloseHandle(parent_write);
                CloseHandle(output);
                CloseHandle(error);
                return Err(io::Error::last_os_error());
            }
            let cleanup = AttributeListGuard(attributes);
            let handles = [child_read, output, error];
            if UpdateProcThreadAttribute(
                attributes,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                std::mem::size_of_val(&handles),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) == 0
            {
                CloseHandle(child_read);
                CloseHandle(parent_write);
                CloseHandle(output);
                CloseHandle(error);
                return Err(io::Error::last_os_error());
            }
            let jobs = [owner.job];
            if UpdateProcThreadAttribute(
                attributes,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                jobs.as_ptr().cast(),
                std::mem::size_of_val(&jobs),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) == 0
            {
                CloseHandle(child_read);
                CloseHandle(parent_write);
                CloseHandle(output);
                CloseHandle(error);
                return Err(io::Error::last_os_error());
            }
            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = child_read;
            startup.StartupInfo.hStdOutput = output;
            startup.StartupInfo.hStdError = error;
            startup.lpAttributeList = attributes;
            let mut info = PROCESS_INFORMATION::default();
            let flags = CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
            if CreateProcessW(
                application.as_mut_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                flags,
                environment_ptr,
                std::ptr::null(),
                (&startup as *const STARTUPINFOEXW).cast(),
                &mut info,
            ) == 0
            {
                CloseHandle(child_read);
                CloseHandle(parent_write);
                CloseHandle(output);
                CloseHandle(error);
                return Err(io::Error::last_os_error());
            }
            CloseHandle(info.hThread);
            CloseHandle(child_read);
            CloseHandle(output);
            CloseHandle(error);
            drop(cleanup);
            let stdin = File::from_std(std::fs::File::from_raw_handle(parent_write as _));
            Ok((
                Child {
                    process: info.hProcess,
                    pid: info.dwProcessId,
                },
                stdin,
            ))
        }
    }

    pub async fn wait(child: &mut Child) -> io::Result<std::process::ExitStatus> {
        wait_ref(child).await
    }
    async fn wait_ref(child: &Child) -> io::Result<std::process::ExitStatus> {
        let process = child.process as usize;
        tokio::task::spawn_blocking(move || unsafe {
            WaitForSingleObject(process as _, INFINITE);
            let mut code = 1;
            if GetExitCodeProcess(process as _, &mut code) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(std::os::windows::process::ExitStatusExt::from_raw(code))
        })
        .await
        .map_err(|e| io::Error::other(e.to_string()))?
    }
    pub async fn try_wait(child: &mut Child) -> io::Result<Option<std::process::ExitStatus>> {
        try_wait_ref(child)
    }
    fn try_wait_ref(child: &Child) -> io::Result<Option<std::process::ExitStatus>> {
        unsafe {
            if WaitForSingleObject(child.process, 0) == 0 {
                let mut code = 1;
                if GetExitCodeProcess(child.process, &mut code) == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(std::os::windows::process::ExitStatusExt::from_raw(
                    code,
                )))
            } else {
                Ok(None)
            }
        }
    }
    pub async fn kill(child: &mut Child) -> io::Result<()> {
        if try_wait_ref(child)?.is_some() {
            return Ok(());
        }
        unsafe {
            if TerminateProcess(child.process, 1) == 0 {
                if try_wait_ref(child)?.is_none() {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }

    struct AttributeListGuard(*mut core::ffi::c_void);
    impl Drop for AttributeListGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    DeleteProcThreadAttributeList(self.0);
                }
            }
        }
    }

    pub(crate) fn quote_arg(arg: &OsStr) -> String {
        let value = arg.to_string_lossy();
        let mut out = String::from("\"");
        let mut slashes = 0;
        for ch in value.chars() {
            if ch == '\\' {
                slashes += 1;
                continue;
            }
            if ch == '"' {
                out.extend(std::iter::repeat('\\').take(slashes * 2 + 1));
                out.push(ch);
            } else {
                out.extend(std::iter::repeat('\\').take(slashes));
                out.push(ch);
            }
            slashes = 0;
        }
        out.extend(std::iter::repeat('\\').take(slashes * 2));
        out.push('"');
        out
    }

    fn resolve_application(executable: &OsStr) -> io::Result<OsString> {
        if executable.to_string_lossy().contains(['\\', '/']) {
            return Ok(executable.to_os_string());
        }
        let name = if executable.to_string_lossy().contains('.') {
            executable.to_os_string()
        } else {
            OsString::from(format!("{}.exe", executable.to_string_lossy()))
        };
        let mut input: Vec<u16> = name.encode_wide().chain(std::iter::once(0)).collect();
        let mut buffer = vec![0u16; 32768];
        let length = unsafe {
            SearchPathW(
                std::ptr::null(),
                input.as_mut_ptr(),
                std::ptr::null(),
                buffer.len() as u32,
                buffer.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if length == 0 || length >= buffer.len() as u32 {
            return Err(io::Error::last_os_error());
        }
        Ok(OsString::from_wide(&buffer[..length as usize]))
    }

    pub fn id(child: &Child) -> Option<u32> {
        Some(child.pid)
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.job);
            }
        }
    }
    impl Drop for Child {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.process);
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use std::io;
    pub struct Owner;
    pub fn owner() -> io::Result<Owner> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "transition supervision unsupported on this platform",
        ))
    }
    pub fn configure(_: &mut tokio::process::Command, _: &Owner) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn attach(_: &Owner, _: &tokio::process::Child) -> io::Result<()> {
    Ok(())
}

/// Owner boundary. Construct one for the router lifetime, before launching a
/// direct module. On Windows construction failure is fatal: no unowned child
/// may be started. The value must stay alive in the long-lived router task;
/// dropping it closes the ownership handle and is the intentional final kill
/// boundary for all attached modules.
pub struct Supervisor {
    owner: platform::Owner,
}

// Windows process and job handles are kernel-owned values. They may be moved
// between Tokio worker threads; the platform module never exposes concurrent
// mutation of the handles themselves. The child task remains the sole owner of
// each process handle.
#[cfg(windows)]
unsafe impl Send for Supervisor {}
#[cfg(windows)]
unsafe impl Sync for Supervisor {}

impl Supervisor {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            owner: platform::owner()?,
        })
    }

    /// Start a direct executable with an argv array and deliver its launch
    /// payload before returning. The payload is not put in argv or environment.
    pub async fn spawn<I, S>(
        &self,
        executable: S,
        args: I,
        payload: &[u8],
    ) -> io::Result<SupervisedChild>
    where
        I: IntoIterator,
        I::Item: AsRef<std::ffi::OsStr>,
        S: Into<std::ffi::OsString>,
    {
        if payload.len() > MAX_PAYLOAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "launch payload too large",
            ));
        }
        self.spawn_with_env(executable, args, std::iter::empty::<(std::ffi::OsString, std::ffi::OsString)>(), payload).await
    }

    pub async fn spawn_with_env<I, S, E, K, V>(
        &self,
        executable: S,
        args: I,
        env: E,
        payload: &[u8],
    ) -> io::Result<SupervisedChild>
    where
        I: IntoIterator,
        I::Item: AsRef<std::ffi::OsStr>,
        S: Into<std::ffi::OsString>,
        E: IntoIterator<Item = (K, V)>,
        K: AsRef<std::ffi::OsStr>,
        V: AsRef<std::ffi::OsStr>,
    {
        if payload.len() > MAX_PAYLOAD {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "launch payload too large"));
        }
        let executable = executable.into();
        let args: Vec<_> = args
            .into_iter()
            .map(|arg| arg.as_ref().to_os_string())
            .collect();
        let env: Vec<_> = env.into_iter().map(|(k, v)| (k.as_ref().to_os_string(), v.as_ref().to_os_string())).collect();
        #[cfg(windows)]
        let (child, stdin) = platform::spawn(executable, args, &env, &self.owner)?;
        #[cfg(not(windows))]
        let (child, stdin) = {
            let mut command = Command::new(executable);
            command.args(args);
            command.envs(env.iter().map(|(key, value)| (key, value)));
            command.stdin(std::process::Stdio::piped());
            platform::configure(&mut command, &self.owner)?;
            platform::spawn(command)?
        };
        let mut result = SupervisedChild {
            child,
            stdin: Some(stdin),
            payload_delivered: false,
        };
        if let Err(error) = result.deliver_payload(payload).await {
            let _ = result.dispose().await;
            return Err(error);
        }
        Ok(result)
    }
}

/// A started child whose launch payload has not necessarily been delivered.
pub struct SupervisedChild {
    child: Child,
    stdin: Option<ChildStdin>,
    payload_delivered: bool,
}

#[cfg(windows)]
unsafe impl Send for SupervisedChild {}

impl SupervisedChild {
    /// Deliver one newline-terminated launch payload and close stdin so the
    /// child can use EOF as the end-of-credential marker on every platform.
    pub async fn deliver_payload(&mut self, payload: &[u8]) -> io::Result<()> {
        if payload.len() > MAX_PAYLOAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "launch payload too large",
            ));
        }
        if self.payload_delivered {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "launch payload already delivered",
            ));
        }
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "launch payload already delivered",
            )
        })?;
        stdin.write_all(payload).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        self.payload_delivered = true;
        let _ = stdin.shutdown().await;
        self.stdin = None;
        Ok(())
    }

    pub fn id(&self) -> Option<u32> {
        platform::id(&self.child)
    }
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        platform::wait(&mut self.child).await
    }
    pub async fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        platform::try_wait(&mut self.child).await
    }

    /// Stop and reap within the bounded disposal window.
    pub async fn dispose(&mut self) -> io::Result<()> {
        platform::kill(&mut self.child).await?;
        match tokio::time::timeout(Duration::from_secs(2), platform::wait(&mut self.child)).await {
            Ok(result) => {
                result?;
                Ok(())
            }
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "child disposal timed out",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_exhaustion_and_generation_admission_are_distinct() {
        let mut c = RetryCoordinator::new("worker", 7, 1);
        assert_eq!(c.disconnect(), RetryDecision::Retry { attempt: 1 });
        assert!(!c.admit("worker", 8));
        assert!(c.reconnect("worker", 7));
        assert_eq!(c.disconnect(), RetryDecision::Exhausted);
        assert!(!c.reconnect("worker", 7));
    }


    #[test]
    fn removal_and_session_stop_reject_late_work() {
        let mut c = RetryCoordinator::new("worker", 3, 2);
        c.controller_remove();
        assert_eq!(c.disconnect(), RetryDecision::Rejected);
        c.stop_session();
        assert!(!c.admit("worker", 3));
    }

    #[tokio::test]
    async fn delivers_stdin_and_observes_exit() {
        let supervisor = Supervisor::new().unwrap();
        #[cfg(windows)]
        let (exe, args) = ("cmd.exe", vec!["/C exit 0"]);
        #[cfg(not(windows))]
        let (exe, args) = ("sh", vec!["-c", "read x; test \"$x\" = probe"]);
        let mut child = supervisor.spawn(exe, args, b"probe").await.unwrap();
        let status = child.wait().await.unwrap();
        assert!(status.success(), "child status: {status:?}");
    }

    #[tokio::test]
    async fn failed_payload_can_be_disposed() {
        let supervisor = Supervisor::new().unwrap();
        #[cfg(windows)]
        let (exe, args) = ("cmd.exe", vec!["/C", "ping -n 30 127.0.0.1 >NUL"]);
        #[cfg(not(windows))]
        let (exe, args) = ("sh", vec!["-c", "sleep 30"]);
        let mut child = supervisor.spawn(exe, args, b"x").await.unwrap();
        child.dispose().await.unwrap();
        assert!(child.try_wait().await.unwrap().is_some());
    }

    #[cfg(windows)]
    #[test]
    fn windows_command_line_quotes_backslashes_and_quotes() {
        assert_eq!(
            platform::quote_arg(std::ffi::OsStr::new(r#"a\\b\"c"#)),
            r#""a\\b\\\"c""#
        );
    }
}
