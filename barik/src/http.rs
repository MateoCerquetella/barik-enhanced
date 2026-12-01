//! The one HTTPS client. `ureq` is built without its bundled TLS, so every
//! agent needs the native (Security.framework) connector; building it once
//! also keeps connections alive between polls.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Shared agent with TLS and a 15s overall timeout. Override per request
/// with `.timeout(...)`.
pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let mut b = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(15))
            .user_agent("barik-enhanced");
        match native_tls::TlsConnector::new() {
            Ok(tls) => b = b.tls_connector(Arc::new(tls)),
            Err(e) => eprintln!("barik: TLS unavailable, HTTPS requests will fail: {e}"),
        }
        b.build()
    })
}
