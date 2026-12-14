//! Wyoming protocol TTS server for sultson/voca (tiny-voca).
//!
//! The crate is split into a library (protocol framing, connection handler) and
//! a thin binary (`src/main.rs`) so the protocol and streaming logic can be
//! tested without loading the model.

pub mod handler;
pub mod protocol;

use std::net::SocketAddr;

/// Parse a listen URI.
///
/// Accepted forms: `tcp://0.0.0.0:10200`, `0.0.0.0:10200`, `10200`.
pub fn parse_uri(uri: &str) -> Result<SocketAddr, String> {
    let s = uri.trim();
    let s = s.strip_prefix("tcp://").unwrap_or(s);
    if let Ok(addr) = s.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(port) = s.parse::<u16>() {
        return Ok(SocketAddr::from(([0, 0, 0, 0], port)));
    }
    Err(format!("cannot parse uri: {uri}"))
}

#[cfg(test)]
mod tests {
    use super::parse_uri;
    use std::net::SocketAddr;

    #[test]
    fn parses_tcp_scheme() {
        assert_eq!(
            parse_uri("tcp://0.0.0.0:10200").unwrap(),
            "0.0.0.0:10200".parse::<SocketAddr>().unwrap()
        );
    }

    #[test]
    fn parses_host_port() {
        assert_eq!(
            parse_uri("127.0.0.1:10200").unwrap(),
            "127.0.0.1:10200".parse::<SocketAddr>().unwrap()
        );
    }

    #[test]
    fn parses_bare_port() {
        assert_eq!(
            parse_uri("10200").unwrap(),
            "0.0.0.0:10200".parse::<SocketAddr>().unwrap()
        );
    }

    #[test]
    fn trims_whitespace() {
        assert_eq!(
            parse_uri("  tcp://0.0.0.0:10200\n").unwrap(),
            "0.0.0.0:10200".parse::<SocketAddr>().unwrap()
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_uri("not-a-uri").is_err());
        assert!(parse_uri("tcp://").is_err());
        assert!(parse_uri("0.0.0.0:99999").is_err());
    }
}
