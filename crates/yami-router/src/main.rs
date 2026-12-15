#[cfg(any(target_os = "linux", windows))]
mod listener;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(any(target_os = "linux", windows))]
mod service;

#[cfg(any(target_os = "linux", windows))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    service::run()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn main() {
    eprintln!("yami-router requires Linux or Windows");
    std::process::exit(1);
}
