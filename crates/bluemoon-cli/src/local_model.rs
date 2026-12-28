//! The small model that Blue Moon runs on this PC to understand a sentence.
//! It starts with the voice loop and stops with it. When it is not there, the
//! planner answers instead.

use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use bluemoon_core::config::BlueMoonConfig;

/// The server program that this run started.
pub struct LocalModel(Child);

impl Drop for LocalModel {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The port of an address of this PC. An address of another computer has none,
/// so no server starts for it.
fn port_of(base_url: &str) -> Option<u16> {
    let rest = base_url
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| base_url.strip_prefix("http://localhost:"))?;
    rest.split('/').next()?.parse().ok()
}

/// Start `llama-server` for `model.intent_file`, unless one already answers.
pub fn start(cfg: &BlueMoonConfig) -> Option<LocalModel> {
    let file = cfg.model.intent_file.trim();
    let (provider, _) = cfg.model.intent.trim().split_once(':')?;
    let port = port_of(&cfg.provider(provider).base_url)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    if file.is_empty() || TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
        return None;
    }
    if !Path::new(file).is_file() {
        eprintln!("The local model file is not there: {file}");
        return None;
    }
    let mut server = Command::new("llama-server");
    server
        .args(["-m", file, "--host", "127.0.0.1", "--port"])
        .arg(port.to_string())
        .args(["-ngl", "99", "-c", "4096", "--parallel", "1"])
        .args(["--reasoning", "off"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        server.creation_flags(NO_WINDOW);
    }
    match server.spawn() {
        Ok(child) => Some(LocalModel(child)),
        Err(e) => {
            eprintln!("The local model did not start (llama-server): {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_address_of_this_pc_starts_a_server() {
        assert_eq!(port_of("http://127.0.0.1:8791/v1"), Some(8791));
        assert_eq!(port_of("http://localhost:1234/v1"), Some(1234));
        assert_eq!(port_of("https://example.com:8791/v1"), None);
        assert_eq!(port_of("http://127.0.0.1.example.com:80/v1"), None);
        assert!(start(&BlueMoonConfig::default()).is_none());
    }
}
