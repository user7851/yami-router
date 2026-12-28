use std::{ffi::OsStr, io, time::Duration};

use tokio::{
    process::{Child, Command},
    signal::unix::{SignalKind, signal},
};

fn arm_parent(expected: libc::pid_t) -> io::Result<()> {
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) } == -1 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::getppid() } != expected {
        return Err(io::Error::from_raw_os_error(libc::ECHILD));
    }
    Ok(())
}

pub fn prepare() -> Result<(), Box<dyn std::error::Error>> {
    let expected = std::env::args()
        .filter(|arg| arg != "--transition-dev")
        .nth(1)
        .ok_or("expected parent PID required")?
        .parse()?;
    if expected <= 1 {
        return Err("invalid parent PID".into());
    }
    arm_parent(expected)?;
    Ok(())
}

pub fn shutdown_requested() -> io::Result<impl Future<Output = ()>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {},
            _ = interrupt.recv() => {},
        }
    })
}

pub fn configure_child(command: &mut Command, endpoint: &OsStr) {
    let parent = std::process::id() as libc::pid_t;
    command
        .process_group(0)
        .env("YAMI_SOCKET", endpoint)
        .env_remove("YAMI_ADDRESS");
    // The closure runs between fork and exec: only use async-signal-safe calls.
    unsafe {
        command.pre_exec(move || arm_parent(parent));
    }
}

pub async fn stop_child(child: &mut Child, pid: u32) {
    let group = -(pid as libc::pid_t);
    unsafe {
        libc::kill(group, libc::SIGTERM);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    unsafe {
        libc::kill(group, libc::SIGKILL);
    }
    let _ = child.wait().await;
}
