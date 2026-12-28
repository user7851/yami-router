//! External-owner check for the transition process ownership boundary.
//!
//! The parent process never creates the supervised child. It starts a separate
//! owner process, waits for that process to publish the child's PID, and then
//! either lets the owner dispose normally or terminates the owner abruptly.
//! This keeps the check independent of the router test process.

use std::{
    env, fs,
    io::{self, BufRead},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use yami_router::transition_supervision::Supervisor;

const POLL: Duration = Duration::from_millis(50);
const DEADLINE: Duration = Duration::from_secs(3);

#[tokio::main]
async fn main() -> io::Result<()> {
    let mut args = env::args_os();
    let _exe = args.next();
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("--owner") => {
            let pid_file = args
                .next()
                .ok_or_else(|| io::Error::other("missing pid file"))?;
            let graceful = args.next().is_some_and(|arg| arg == "--graceful");
            owner(pid_file, graceful).await
        }
        Some("--child") => {
            child(
                args.next()
                    .ok_or_else(|| io::Error::other("missing pid file"))?,
            )
            .await
        }
        Some("--check") => check(args.next().is_some_and(|arg| arg == "--graceful")),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "use --check [--graceful]",
        )),
    }
}

async fn child(pid_file: std::ffi::OsString) -> io::Result<()> {
    let mut payload = String::new();
    io::stdin().lock().read_line(&mut payload)?;
    if payload.trim() != "external-probe" {
        return Err(io::Error::other("unexpected protected payload"));
    }
    fs::write(pid_file, std::process::id().to_string())?;
    thread::sleep(Duration::from_secs(60));
    Ok(())
}

async fn owner(pid_file: std::ffi::OsString, graceful: bool) -> io::Result<()> {
    let supervisor = Supervisor::new()?;
    let exe = env::current_exe()?;
    let pid_file_arg = pid_file.to_string_lossy().into_owned();
    let mut child = supervisor
        .spawn(exe, ["--child", pid_file_arg.as_str()], b"external-probe")
        .await?;
    if graceful {
        thread::sleep(Duration::from_millis(250));
        child.dispose().await
    } else {
        // Keep the owner alive until the parent terminates this process.
        thread::sleep(Duration::from_secs(60));
        Ok(())
    }
}

fn check(graceful: bool) -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let pid_file = env::temp_dir().join(format!("yami-transition-supervision-{stamp}.pid"));
    let exe = env::current_exe()?;
    let mode = if graceful { "--graceful" } else { "--abrupt" };
    let mut owner = Command::new(exe)
        .args(["--owner", &pid_file.to_string_lossy(), mode])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()?;
    let child_pid = wait_for_pid(&pid_file)?;
    if !graceful {
        owner.kill()?;
    }
    let owner_status = owner.wait()?;
    wait_for_dead(child_pid)?;
    let _ = fs::remove_file(pid_file);
    if !graceful && owner_status.success() {
        return Err(io::Error::other(
            "abrupt owner unexpectedly exited successfully",
        ));
    }
    println!("external owner {mode}: child {child_pid} was reaped");
    Ok(())
}

fn wait_for_pid(path: &Path) -> io::Result<u32> {
    let deadline = std::time::Instant::now() + DEADLINE;
    loop {
        if let Ok(value) = fs::read_to_string(path) {
            if let Ok(pid) = value.trim().parse() {
                return Ok(pid);
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "child PID was not published",
            ));
        }
        thread::sleep(POLL);
    }
}

fn wait_for_dead(pid: u32) -> io::Result<()> {
    let deadline = std::time::Instant::now() + DEADLINE;
    while std::time::Instant::now() < deadline {
        if !is_alive(pid) {
            return Ok(());
        }
        thread::sleep(POLL);
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!("child {pid} survived owner cleanup"),
    ))
}

#[cfg(unix)]
fn is_alive(pid: u32) -> bool {
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
        if stat.split_whitespace().nth(2) == Some("Z") {
            return false;
        }
    }
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn is_alive(pid: u32) -> bool {
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
        .unwrap_or(false)
}
