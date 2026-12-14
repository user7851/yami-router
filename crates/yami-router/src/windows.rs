use std::{
    ffi::OsStr,
    io::{self, Read},
};

use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{CREATE_NO_WINDOW, GetCurrentProcess},
    },
};

pub fn prepare() -> io::Result<()> {
    // The unnamed job handle is not inheritable. Children join the job when
    // created; Windows closes the handle and kills survivors on router exit.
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
            || AssignProcessToJobObject(job, GetCurrentProcess()) == 0
        {
            let error = io::Error::last_os_error();
            CloseHandle(job);
            return Err(error);
        }
    }
    Ok(())
}

pub fn shutdown_requested() -> io::Result<impl Future<Output = ()>> {
    let (closed, wait) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("yami-owner-pipe".into())
        .spawn(move || {
            // Any extra byte is a protocol violation; EOF also ends the instance.
            let _ = io::stdin().read(&mut [0]);
            let _ = closed.send(());
        })?;
    Ok(async move {
        let _ = wait.await;
    })
}

pub fn configure_child(command: &mut Command, endpoint: &OsStr) {
    command
        .creation_flags(CREATE_NO_WINDOW)
        .env("YAMI_ADDRESS", endpoint)
        .env_remove("YAMI_SOCKET");
}

pub async fn stop_child(child: &mut Child, _pid: u32) {
    let _ = child.kill().await;
}
