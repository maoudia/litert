//! The host clients use to reach the server, as offered to the user. The
//! listen address says who may connect; this says which name to hand out.

use std::net::UdpSocket;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

fn file(state_dir: &Path) -> std::path::PathBuf {
    state_dir.join("url_host")
}

fn hostname() -> Option<String> {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    NAME.get_or_init(|| {
        let out = Command::new("hostname").output().ok()?;
        let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (!name.is_empty()).then_some(name)
    })
    .clone()
}

/// A documentation address: never answers, only picks the default route.
const ROUTE: &str = "192.0.2.1:80";

/// The address of the interface that reaches `route`. Connecting a UDP socket
/// only picks a route; nothing is sent.
fn lan_ip(route: &str) -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(route).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then(|| ip.to_string())
}

/// The names that reach a server listening on `listen`, the default first.
pub fn choices(listen: &str) -> Vec<String> {
    let mut hosts: Vec<String> = match listen {
        "0.0.0.0" | "::" => ["127.0.0.1", "localhost"]
            .map(String::from)
            .into_iter()
            .chain(hostname())
            .chain(lan_ip(ROUTE))
            .collect(),
        "127.0.0.1" | "localhost" => vec![listen.into(), "127.0.0.1".into(), "localhost".into()],
        _ => vec![listen.into()],
    };
    let mut seen = std::collections::HashSet::new();
    hosts.retain(|h| seen.insert(h.clone()));
    hosts
}

/// The saved choice while it still reaches the server, else the default.
pub fn chosen(listen: &str, state_dir: &Path) -> String {
    let mut choices = choices(listen);
    let saved = std::fs::read_to_string(file(state_dir)).unwrap_or_default();
    let at = choices.iter().position(|h| h == saved.trim()).unwrap_or(0);
    choices.swap_remove(at)
}

pub fn choose(host: &str, state_dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(state_dir)
        .and_then(|()| std::fs::write(file(state_dir), host))
        .map_err(|e| format!("cannot save the address: {e}"))
}

/// `http://host:port`, with IPv6 hosts in brackets.
pub fn base_url(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("http://[{host}]:{port}")
    } else {
        format!("http://{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_computer_is_named_as_the_system_names_it() {
        let out = Command::new("hostname").output().unwrap().stdout;
        assert_eq!(hostname().unwrap(), String::from_utf8(out).unwrap().trim());
        assert_eq!(lan_ip("127.0.0.1:80").as_deref(), Some("127.0.0.1"));
        assert_eq!(lan_ip("not an address"), None);
    }

    #[test]
    fn a_wildcard_offers_this_computers_names_once() {
        let all = choices("0.0.0.0");
        assert_eq!(all[..2], ["127.0.0.1", "localhost"]);
        for name in hostname().into_iter().chain(lan_ip(ROUTE)) {
            assert!(all.contains(&name), "{name} missing from {all:?}");
        }
        assert_eq!(choices("::"), all);
        assert_eq!(choices("localhost"), ["localhost", "127.0.0.1"]);
        assert_eq!(base_url("box", 80), "http://box:80");
    }

    #[test]
    fn saving_the_address_under_a_file_fails() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let err = choose("localhost", file.path()).unwrap_err();
        assert!(err.starts_with("cannot save the address"), "{err}");
    }

    #[test]
    fn the_saved_name_holds_only_while_it_reaches_the_server() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(chosen("127.0.0.1", dir.path()), "127.0.0.1");
        choose("localhost", dir.path()).unwrap();
        assert_eq!(chosen("127.0.0.1", dir.path()), "localhost");
        assert_eq!(chosen("0.0.0.0", dir.path()), "localhost");
        assert_eq!(chosen("192.168.1.5", dir.path()), "192.168.1.5");
        assert_eq!(base_url("::1", 80), "http://[::1]:80");
    }
}
