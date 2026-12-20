//! Container health check: asks the running server for `/health`.
//!
//! Uses a plain TCP connection so the runtime image needs no HTTP client.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(3);

/// Why the health check failed.
#[derive(Debug, thiserror::Error)]
pub enum HealthcheckError {
    /// The server could not be reached.
    #[error("cannot reach the server: {0}")]
    Unreachable(#[from] std::io::Error),
    /// The server answered with something other than `200 OK`.
    #[error("unhealthy response: {0}")]
    Unhealthy(String),
}

/// Checks that the server listening on `bind_addr` reports itself healthy.
///
/// A wildcard bind address (`0.0.0.0`, `::`) is reached through loopback.
///
/// # Errors
///
/// Returns [`HealthcheckError`] if the server is unreachable or unhealthy.
pub fn check(bind_addr: SocketAddr) -> Result<(), HealthcheckError> {
    let target = if bind_addr.ip().is_unspecified() {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), bind_addr.port())
    } else {
        bind_addr
    };

    let mut stream = TcpStream::connect_timeout(&target, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;

    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    let status_line = response.lines().next().unwrap_or_default();
    if status_line.split_whitespace().nth(1) == Some("200") {
        Ok(())
    } else {
        Err(HealthcheckError::Unhealthy(status_line.to_owned()))
    }
}
