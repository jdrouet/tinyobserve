use std::net::{Ipv4Addr, SocketAddr};

use serde::Deserialize;
use tinyobserve_telemetry::TokenError;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    pub tokens: Vec<String>,
    #[serde(default = "default_read_timeout_secs")]
    pub read_timeout_secs: u64,
    #[serde(default = "default_max_in_flight")]
    pub max_in_flight: usize,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            listen,
            tokens,
            read_timeout_secs,
            max_in_flight,
        } = self;
        f.debug_struct("Config")
            .field("listen", listen)
            .field("tokens", &tinyobserve_telemetry::Redacted(tokens))
            .field("read_timeout_secs", read_timeout_secs)
            .field("max_in_flight", max_in_flight)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("ingest.tokens must list at least one token")]
    NoTokens,
    #[error("ingest.tokens must not contain an empty token")]
    EmptyToken,
    #[error("ingest.read_timeout_secs must be at least 1")]
    ZeroReadTimeout,
    #[error("ingest.max_in_flight must be at least 1")]
    ZeroMaxInFlight,
}

fn default_listen() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 4318))
}

fn default_read_timeout_secs() -> u64 {
    10
}

fn default_max_in_flight() -> usize {
    4
}

impl Config {
    pub fn validate(&self) -> Result<(), ConfigError> {
        tinyobserve_telemetry::validate_tokens(&self.tokens).map_err(|err| match err {
            TokenError::NoTokens => ConfigError::NoTokens,
            TokenError::EmptyToken => ConfigError::EmptyToken,
        })?;
        if self.read_timeout_secs == 0 {
            return Err(ConfigError::ZeroReadTimeout);
        }
        if self.max_in_flight == 0 {
            return Err(ConfigError::ZeroMaxInFlight);
        }
        Ok(())
    }

    /// Checks an `Authorization` header value against every token without an early exit.
    #[must_use]
    pub fn accepts(&self, authorization: Option<&[u8]>) -> bool {
        tinyobserve_telemetry::accepts_bearer(&self.tokens, authorization)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(tokens: &[&str]) -> Config {
        Config {
            listen: default_listen(),
            tokens: tokens.iter().map(|token| (*token).to_owned()).collect(),
            read_timeout_secs: default_read_timeout_secs(),
            max_in_flight: default_max_in_flight(),
        }
    }

    #[test]
    fn accepts_every_configured_token() {
        let config = config(&["first", "second"]);
        assert!(config.accepts(Some(b"Bearer first")));
        assert!(config.accepts(Some(b"bEaReR second")));
    }

    #[test]
    fn refuses_everything_else() {
        let config = config(&["secret"]);
        assert!(!config.accepts(Some(b"Bearer wrong")));
        assert!(!config.accepts(None));
        assert!(!config.accepts(Some(b"Basic secret")));
        assert!(!config.accepts(Some(b"Bearer secre")));
        assert!(!config.accepts(Some(b"secret")));
    }

    #[test]
    fn debug_hides_tokens() {
        let config = config(&["otlp-token-7f3a9c", "second"]);
        for shown in [format!("{config:?}"), format!("{config:#?}")] {
            assert!(!shown.contains("otlp-token-7f3a9c"));
            assert!(!shown.contains("second"));
            assert!(shown.contains("[2 redacted]"));
            assert!(shown.contains("listen"));
            assert!(shown.contains("read_timeout_secs"));
        }
    }
}
