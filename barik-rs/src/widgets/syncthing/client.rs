use super::model::*;
use serde::Deserialize;
use std::collections::HashMap;
use std::time::SystemTime;

/// Per-request timeout, as in the Swift client.
pub const REQUEST_TIMEOUT_SECS: u64 = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ApiError {
    Unreachable,
    InvalidData,
    TimedOut,
    Http(u16),
}

/// GETs a full URL with the API key header and returns the body.
pub trait Transport {
    fn get(&self, url: &str, api_key: &str) -> Result<String, ApiError>;
}

#[derive(Deserialize)]
struct SystemStatus {
    #[serde(default)]
    alloc: i64,
    #[serde(default)]
    sys: i64,
    #[serde(rename = "myID")]
    my_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FolderStatus {
    state: String,
    global_bytes: i64,
    need_bytes: i64,
    need_files: i64,
    need_directories: i64,
    need_deletes: i64,
}

#[derive(Deserialize)]
struct Device {
    #[serde(rename = "deviceID")]
    device_id: String,
    name: String,
}

#[derive(Deserialize)]
struct FolderConfiguration {
    paused: bool,
    devices: Vec<FolderDevice>,
}

#[derive(Deserialize)]
struct FolderDevice {
    #[serde(rename = "deviceID")]
    device_id: String,
}

#[derive(Deserialize)]
struct Connections {
    connections: HashMap<String, Connection>,
}

#[derive(Deserialize)]
struct Connection {
    connected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Completion {
    completion: f64,
    #[serde(default)]
    need_bytes: i64,
    #[serde(default)]
    need_items: i64,
    remote_state: Option<String>,
}

/// RFC 3986 unreserved characters pass through; everything else is %-encoded.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `base` + `/path/components` + `?query`, like `appendPathComponent` + `URLComponents`.
pub fn endpoint(base: &str, path: &[&str], query: &[(&str, &str)]) -> String {
    let (base, base_query) = base.split_once('?').map_or((base, None), |(b, q)| (b, Some(q)));
    let mut url = base.trim_end_matches('/').to_owned();
    for p in path {
        url.push('/');
        url.push_str(&percent_encode(p));
    }
    if !query.is_empty() {
        url.push('?');
        let q: Vec<String> =
            query.iter().map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v))).collect();
        url.push_str(&q.join("&"));
    } else if let Some(q) = base_query {
        url.push('?');
        url.push_str(q);
    }
    url
}

struct Api<'a, T: Transport> {
    transport: &'a T,
    settings: &'a Settings,
}

impl<T: Transport> Api<'_, T> {
    fn get<R: for<'de> Deserialize<'de>>(&self, path: &[&str], query: &[(&str, &str)]) -> Result<R, ApiError> {
        let url = endpoint(&self.settings.api_url, path, query);
        let body = self.transport.get(&url, &self.settings.api_key)?;
        serde_json::from_str(&body).map_err(|_| ApiError::InvalidData)
    }
}

pub fn fetch(transport: &impl Transport, settings: &Settings, now: SystemTime) -> Snapshot {
    if !settings.is_configured() {
        return Snapshot::failure("Add the Syncthing API key to the widget configuration.", now);
    }
    fetch_configured(&Api { transport, settings }, now)
        .unwrap_or_else(|e| Snapshot::failure(user_facing_message(&e), now))
}

fn fetch_configured<T: Transport>(api: &Api<T>, now: SystemTime) -> Result<Snapshot, ApiError> {
    let settings = api.settings;
    let folder_id = settings.folder_id.as_str();
    let status: SystemStatus = api.get(&["rest", "system", "status"], &[])?;
    let folder_config: FolderConfiguration = api.get(&["rest", "config", "folders", folder_id], &[])?;
    if folder_config.paused {
        return Ok(Snapshot {
            state: SyncState::Paused,
            folder_state: Some("paused".into()),
            process_memory_bytes: status.sys,
            heap_memory_bytes: status.alloc,
            error_message: Some(format!(
                "The {} folder is paused on {}. Resume it in Syncthing to continue syncing.",
                settings.folder_id, settings.local_name
            )),
            checked_at: Some(now),
            ..Snapshot::initial()
        });
    }
    let folder: FolderStatus = api.get(&["rest", "db", "status"], &[("folder", folder_id)])?;
    let devices: Vec<Device> = api.get(&["rest", "config", "devices"], &[])?;
    let connections: Connections = api.get(&["rest", "system", "connections"], &[])?;

    let devices_by_id: HashMap<&str, &Device> = devices.iter().map(|d| (d.device_id.as_str(), d)).collect();
    let local_completion = local_completion(folder.global_bytes, folder.need_bytes);
    let mut peers = vec![Peer {
        id: "local".into(),
        name: settings.local_name.clone(),
        connected: true,
        state: resolved_state(&folder.state, true, local_completion),
        completion: local_completion,
        need_bytes: folder.need_bytes,
        need_items: folder.need_files + folder.need_directories + folder.need_deletes,
    }];
    let configured_peers = folder_config
        .devices
        .iter()
        .filter(|d| d.device_id != status.my_id)
        .filter_map(|d| devices_by_id.get(d.device_id.as_str()));
    for device in configured_peers {
        let connected = connections.connections.get(&device.device_id).is_some_and(|c| c.connected);
        let completion: Result<Completion, _> =
            api.get(&["rest", "db", "completion"], &[("folder", folder_id), ("device", &device.device_id)]);
        peers.push(match completion {
            Ok(c) => {
                let pct = c.completion.clamp(0.0, 100.0);
                Peer {
                    id: device.device_id.clone(),
                    name: device.name.clone(),
                    connected,
                    state: resolved_peer_state(&folder.state, c.remote_state.as_deref(), connected, pct),
                    completion: pct,
                    need_bytes: c.need_bytes,
                    need_items: c.need_items,
                }
            }
            Err(_) => Peer {
                id: device.device_id.clone(),
                name: device.name.clone(),
                connected,
                state: SyncState::Unavailable,
                completion: 0.0,
                need_bytes: 0,
                need_items: 0,
            },
        });
    }
    let worst = least_synced_peer(&peers).expect("local peer is always present").clone();
    Ok(Snapshot {
        state: worst.state,
        folder_state: Some(folder.state),
        peer_connected: peers[1..].iter().all(|p| p.connected),
        completion: worst.completion,
        global_bytes: folder.global_bytes,
        need_bytes: peers.iter().map(|p| p.need_bytes).max().unwrap_or(0),
        need_items: peers.iter().map(|p| p.need_items).max().unwrap_or(0),
        process_memory_bytes: status.sys,
        heap_memory_bytes: status.alloc,
        peer_device_id: Some(worst.id),
        error_message: None,
        checked_at: Some(now),
        peers,
    })
}

fn user_facing_message(e: &ApiError) -> &'static str {
    match e {
        ApiError::Http(401) | ApiError::Http(403) => "Syncthing rejected the API key.",
        ApiError::Http(404) => "The folder or Syncthing API endpoint was not found.",
        ApiError::TimedOut => "The Syncthing API request timed out.",
        ApiError::InvalidData => "Syncthing returned an unsupported response.",
        _ => "Could not reach the Syncthing API.",
    }
}

/// Requests go through the shared HTTPS agent (`crate::http::agent`).
#[derive(Default)]
pub struct HttpTransport;

impl HttpTransport {
    pub fn new() -> HttpTransport {
        HttpTransport
    }
}

#[cfg(target_os = "macos")]
fn is_timeout(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur = Some(e);
    while let Some(err) = cur {
        if err.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::TimedOut) {
            return true;
        }
        cur = err.source();
    }
    false
}

#[cfg(target_os = "macos")]
impl Transport for HttpTransport {
    fn get(&self, url: &str, api_key: &str) -> Result<String, ApiError> {
        let resp = crate::http::agent()
            .get(url)
            .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .set("X-API-Key", api_key)
            .set("Accept", "application/json")
            .call();
        match resp {
            Ok(r) => r.into_string().map_err(|e| {
                if e.kind() == std::io::ErrorKind::TimedOut {
                    ApiError::TimedOut
                } else {
                    ApiError::InvalidData
                }
            }),
            Err(ureq::Error::Status(code, _)) => Err(ApiError::Http(code)),
            Err(ureq::Error::Transport(t)) => {
                Err(if is_timeout(&t) { ApiError::TimedOut } else { ApiError::Unreachable })
            }
        }
    }
}

/// No HTTP stack off macOS; the widget reports the API as unreachable.
#[cfg(not(target_os = "macos"))]
impl Transport for HttpTransport {
    fn get(&self, _url: &str, _api_key: &str) -> Result<String, ApiError> {
        Err(ApiError::Unreachable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Port of the Swift `SyncthingTestURLProtocol`.
    #[derive(Default)]
    struct Fake {
        folder_paused: bool,
        remote_paused: bool,
        requested: RefCell<Vec<String>>,
    }

    impl Transport for Fake {
        fn get(&self, url: &str, api_key: &str) -> Result<String, ApiError> {
            assert_eq!(api_key, "test");
            self.requested.borrow_mut().push(url.to_owned());
            let path = url.strip_prefix("http://127.0.0.1:8384").unwrap();
            let path = path.split('?').next().unwrap();
            if self.folder_paused {
                assert!(
                    path == "/rest/system/status" || path == "/rest/config/folders/developer",
                    "paused folders must not query progress: {path}"
                );
            }
            Ok(match path {
                "/rest/system/status" => r#"{"myID":"LOCAL","alloc":8500000,"sys":26400000}"#.into(),
                "/rest/db/status" => r#"{"state":"idle","globalBytes":100,"needBytes":0,"needFiles":0,"needDirectories":0,"needDeletes":0}"#.into(),
                "/rest/config/devices" => r#"[{"deviceID":"LOCAL","name":"saturn"},{"deviceID":"REMOTE","name":"jupiter"}]"#.into(),
                "/rest/config/folders/developer" => format!(
                    r#"{{"paused":{},"devices":[{{"deviceID":"LOCAL"}},{{"deviceID":"REMOTE"}}]}}"#,
                    self.folder_paused
                ),
                "/rest/system/connections" => r#"{"connections":{"REMOTE":{"connected":true}}}"#.into(),
                "/rest/db/completion" if self.remote_paused => r#"{"completion":97.76,"needBytes":1050866299,"needItems":39562,"remoteState":"paused"}"#.into(),
                "/rest/db/completion" => r#"{"completion":100,"needBytes":0,"needItems":0,"remoteState":"valid"}"#.into(),
                _ => return Err(ApiError::Unreachable),
            })
        }
    }

    fn settings() -> Settings {
        let mut s = Settings::from_config(&toml::Table::new());
        s.api_key = "test".into();
        s
    }

    #[test]
    fn folder_device_list_does_not_duplicate_local_device() {
        let snap = fetch(&Fake::default(), &settings(), SystemTime::UNIX_EPOCH);
        assert_eq!(snap.error_message, None);
        let names: Vec<&str> = snap.peers.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Saturn", "jupiter"]);
        assert!(snap.peer_connected);
        assert_eq!(snap.state, SyncState::Synced);
        assert_eq!(snap.process_memory_bytes, 26_400_000);
        assert_eq!(snap.heap_memory_bytes, 8_500_000);
        assert_eq!(snap.peer_device_id.as_deref(), Some("local"));
    }

    #[test]
    fn paused_peer_does_not_report_syncing() {
        let fake = Fake { remote_paused: true, ..Default::default() };
        let snap = fetch(&fake, &settings(), SystemTime::UNIX_EPOCH);
        let remote = snap.peers.iter().find(|p| p.id == "REMOTE").unwrap();
        assert_eq!(remote.state, SyncState::Paused);
        assert_eq!(remote.completion, 97.76);
        assert_eq!(snap.state, SyncState::Paused);
        assert_eq!(snap.need_bytes, 1_050_866_299);
        assert_eq!(snap.need_items, 39_562);
        assert_eq!(snap.peers.iter().find(|p| p.id == "local").unwrap().state, SyncState::Synced);
    }

    #[test]
    fn paused_folder_does_not_query_peer_completion() {
        let fake = Fake { folder_paused: true, ..Default::default() };
        let snap = fetch(&fake, &settings(), SystemTime::UNIX_EPOCH);
        assert_eq!(snap.state, SyncState::Paused);
        assert_eq!(snap.folder_state.as_deref(), Some("paused"));
        assert!(snap.error_message.as_deref().unwrap().contains("Resume it"));
        assert!(snap.peers.is_empty());
        assert_eq!(fake.requested.borrow().len(), 2);
    }

    #[test]
    fn unconfigured_key_skips_network() {
        let fake = Fake::default();
        let mut s = settings();
        s.api_key.clear();
        let snap = fetch(&fake, &s, SystemTime::UNIX_EPOCH);
        assert_eq!(snap.state, SyncState::Unavailable);
        assert_eq!(snap.error_message.as_deref(), Some("Add the Syncthing API key to the widget configuration."));
        assert!(fake.requested.borrow().is_empty());
    }

    struct Failing(ApiError);
    impl Transport for Failing {
        fn get(&self, _: &str, _: &str) -> Result<String, ApiError> {
            Err(self.0)
        }
    }

    #[test]
    fn errors_map_to_user_facing_messages() {
        let msg = |e| fetch(&Failing(e), &settings(), SystemTime::UNIX_EPOCH).error_message.unwrap();
        assert_eq!(msg(ApiError::Http(403)), "Syncthing rejected the API key.");
        assert_eq!(msg(ApiError::Http(404)), "The folder or Syncthing API endpoint was not found.");
        assert_eq!(msg(ApiError::TimedOut), "The Syncthing API request timed out.");
        assert_eq!(msg(ApiError::InvalidData), "Syncthing returned an unsupported response.");
        assert_eq!(msg(ApiError::Http(500)), "Could not reach the Syncthing API.");
    }

    #[test]
    fn endpoint_encodes_path_and_query() {
        assert_eq!(
            endpoint("http://h:8384/", &["rest", "config", "folders", "a b/c"], &[]),
            "http://h:8384/rest/config/folders/a%20b%2Fc"
        );
        assert_eq!(
            endpoint("https://h/base", &["rest", "db", "completion"], &[("folder", "dev&x"), ("device", "AB-CD")]),
            "https://h/base/rest/db/completion?folder=dev%26x&device=AB-CD"
        );
    }

    #[test]
    fn missing_required_field_is_invalid_data() {
        struct NoId;
        impl Transport for NoId {
            fn get(&self, _: &str, _: &str) -> Result<String, ApiError> {
                Ok(r#"{"alloc":1,"sys":2}"#.into())
            }
        }
        let snap = fetch(&NoId, &settings(), SystemTime::UNIX_EPOCH);
        assert_eq!(snap.error_message.as_deref(), Some("Syncthing returned an unsupported response."));
    }
}
