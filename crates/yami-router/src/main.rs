#[cfg(any(target_os = "linux", windows))]
mod listener;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(all(any(target_os = "linux", windows), not(feature = "release-transition")))]
mod service;
#[cfg(any(target_os = "linux", windows))]
mod transition_dev;

#[cfg(any(target_os = "linux", windows))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "release-transition")]
    {
        return transition_dev::run();
    }
    #[cfg(not(feature = "release-transition"))]
    if std::env::args().any(|arg| arg == "--transition-dev") {
        return transition_dev::run();
    }
    #[cfg(not(feature = "release-transition"))]
    service::run()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn main() {
    eprintln!("yami-router requires Linux or Windows");
    std::process::exit(1);
}
