use std::io;

#[cfg(unix)]
pub(crate) struct SocketFile(std::path::PathBuf);

#[cfg(unix)]
impl Drop for SocketFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(unix)]
pub(crate) fn bind(
    path: &std::path::Path,
) -> io::Result<(tokio_stream::wrappers::UnixListenerStream, SocketFile)> {
    use std::os::unix::fs::PermissionsExt;

    let listener = tokio::net::UnixListener::bind(path)?;
    let socket = SocketFile(path.to_owned());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok((
        tokio_stream::wrappers::UnixListenerStream::new(listener),
        socket,
    ))
}

#[cfg(windows)]
pub(crate) async fn bind() -> io::Result<(
    tokio_stream::wrappers::TcpListenerStream,
    std::net::SocketAddr,
)> {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let address = listener.local_addr()?;
    Ok((
        tokio_stream::wrappers::TcpListenerStream::new(listener),
        address,
    ))
}
