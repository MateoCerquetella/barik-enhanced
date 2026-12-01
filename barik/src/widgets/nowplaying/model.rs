//! Portable Now Playing logic: AppleScript sources, output parsing,
//! formatting and the popup variant selection.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    Spotify,
    Music,
}

impl App {
    /// Query order of `MusicApp.allCases`.
    pub const ALL: [App; 2] = [App::Spotify, App::Music];

    pub fn name(self) -> &'static str {
        match self {
            App::Spotify => "Spotify",
            App::Music => "Music",
        }
    }

    pub fn bundle_id(self) -> &'static str {
        match self {
            App::Spotify => "com.spotify.client",
            App::Music => "com.apple.Music",
        }
    }

    pub fn now_playing_script(self) -> String {
        match self {
            App::Music => MUSIC_SCRIPT.to_owned(),
            App::Spotify => SPOTIFY_SCRIPT.replace("{app}", self.name()),
        }
    }

    pub fn command_script(self, cmd: Command) -> String {
        let verb = match cmd {
            Command::Previous => "previous track",
            Command::PlayPause => "playpause",
            Command::Next => "next track",
        };
        format!("tell application \"{}\" to {verb}", self.name())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Previous,
    PlayPause,
    Next,
}

const MUSIC_SCRIPT: &str = r#"if application "Music" is running then
    tell application "Music"
        if player state is playing or player state is paused then
            set currentTrack to current track
            try
                set artworkURL to (get URL of artwork 1 of currentTrack) as text
            on error
                set artworkURL to ""
            end try
            set stateText to ""
            if player state is playing then
                set stateText to "playing"
            else if player state is paused then
                set stateText to "paused"
            end if
            return stateText & "|" & (name of currentTrack) & "|" & (artist of currentTrack) & "|" & artworkURL & "|" & (player position as text) & "|" & ((duration of currentTrack) as text)
        else
            return "stopped"
        end if
    end tell
else
    return "stopped"
end if"#;

const SPOTIFY_SCRIPT: &str = r#"if application "{app}" is running then
    tell application "{app}"
        if player state is playing then
            set currentTrack to current track
            return "playing|" & (name of currentTrack) & "|" & (artist of currentTrack) & "|" & (artwork url of currentTrack) & "|" & player position & "|" & (duration of currentTrack)
        else if player state is paused then
            set currentTrack to current track
            return "paused|" & (name of currentTrack) & "|" & (artist of currentTrack) & "|" & (artwork url of currentTrack) & "|" & player position & "|" & (duration of currentTrack)
        else
            return "stopped"
        end if
    end tell
else
    return "stopped"
end if"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    pub app: App,
    pub state: Playback,
    pub title: String,
    pub artist: String,
    /// Empty when the app reported no artwork.
    pub art_url: String,
    pub position: f64,
    /// Seconds.
    pub duration: f64,
}

/// Parses `state|title|artist|artURL|position|duration` (`NowPlayingSong.init`).
/// `"stopped"` and anything malformed yield `None`.
pub fn parse_song(app: App, output: &str) -> Option<Song> {
    let output = output.trim();
    let parts: Vec<&str> = output.split('|').collect();
    if parts.len() != 6 {
        return None;
    }
    let state = match parts[0] {
        "playing" => Playback::Playing,
        "paused" => Playback::Paused,
        "stopped" => Playback::Stopped,
        _ => return None,
    };
    // AppleScript formats reals with the locale's decimal separator.
    let number = |s: &str| s.replace(',', ".").parse::<f64>().ok();
    let position = number(parts[4])?;
    let duration = number(parts[5])?;
    Some(Song {
        app,
        state,
        title: parts[1].to_owned(),
        artist: parts[2].to_owned(),
        art_url: parts[3].to_owned(),
        position,
        duration: if app == App::Spotify { duration / 1000.0 } else { duration },
    })
}

/// `m:ss`, truncating like Swift `Int(seconds)`. Negative (a position
/// reported past the end) reads as `0:00`.
pub fn time_string(seconds: f64) -> String {
    let s = seconds.max(0.0) as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Remembers the last failure so a persistent one is logged once.
#[derive(Debug, Default)]
pub struct FailureLog(Option<String>);

impl FailureLog {
    /// Records a run's outcome (`None` = success); `true` when `error` is new
    /// and should be logged.
    pub fn record(&mut self, error: Option<&str>) -> bool {
        if self.0.as_deref() == error {
            return false;
        }
        self.0 = error.map(str::to_owned);
        error.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Vertical,
    Horizontal,
}

impl Variant {
    pub fn key(self) -> &'static str {
        match self {
            Variant::Vertical => "vertical",
            Variant::Horizontal => "horizontal",
        }
    }

    /// Popup switcher buttons, `(key, SF Symbol)`.
    pub const SWITCHER: [(&'static str, &'static str); 2] =
        [("vertical", "rectangle.portrait.inset.filled"), ("horizontal", "rectangle.inset.filled")];

    /// Swift falls back to `box`, which Now Playing does not provide and
    /// which rendered an empty popup; horizontal is its initial `@State`.
    pub fn from_config(value: Option<&str>) -> Variant {
        match value {
            Some("vertical") => Variant::Vertical,
            _ => Variant::Horizontal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spotify_output_and_converts_ms() {
        let s = parse_song(App::Spotify, "playing|Song|Artist|https://i.scdn.co/image/abc|12.5|215000\n").unwrap();
        assert_eq!(s.state, Playback::Playing);
        assert_eq!(s.title, "Song");
        assert_eq!(s.artist, "Artist");
        assert_eq!(s.art_url, "https://i.scdn.co/image/abc");
        assert_eq!(s.position, 12.5);
        assert_eq!(s.duration, 215.0);
    }

    #[test]
    fn parses_music_output_with_comma_decimals() {
        let s = parse_song(App::Music, "paused|Title|Band||61,75|240,5").unwrap();
        assert_eq!(s.state, Playback::Paused);
        assert_eq!(s.art_url, "");
        assert_eq!(s.position, 61.75);
        assert_eq!(s.duration, 240.5);
    }

    #[test]
    fn rejects_stopped_and_malformed_output() {
        assert_eq!(parse_song(App::Music, "stopped"), None);
        assert_eq!(parse_song(App::Music, "playing|A|B|url|1"), None);
        assert_eq!(parse_song(App::Music, "playing|A|B|C|url|1|2"), None);
        assert_eq!(parse_song(App::Music, "buffering|A|B|url|1|2"), None);
        assert_eq!(parse_song(App::Music, "playing|A|B|url|x|2"), None);
        assert_eq!(parse_song(App::Music, "playing|A|B|url|1|"), None);
    }

    #[test]
    fn time_string_matches_swift_format() {
        assert_eq!(time_string(0.0), "0:00");
        assert_eq!(time_string(59.9), "0:59");
        assert_eq!(time_string(61.0), "1:01");
        assert_eq!(time_string(3725.0), "62:05");
        assert_eq!(time_string(-0.5), "0:00");
        assert_eq!(time_string(-3.2), "0:00");
        assert_eq!(time_string(f64::NAN), "0:00");
    }

    #[test]
    fn scripts_and_commands() {
        assert_eq!(App::Spotify.command_script(Command::Next), "tell application \"Spotify\" to next track");
        assert_eq!(App::Music.command_script(Command::Previous), "tell application \"Music\" to previous track");
        assert_eq!(App::Music.command_script(Command::PlayPause), "tell application \"Music\" to playpause");
        let spotify = App::Spotify.now_playing_script();
        assert!(spotify.starts_with("if application \"Spotify\" is running then\n    tell application \"Spotify\""));
        assert!(!spotify.contains("{app}"));
        assert!(App::Music.now_playing_script().contains("URL of artwork 1 of currentTrack"));
    }

    #[test]
    fn failure_log_reports_only_changes() {
        let mut log = FailureLog::default();
        assert!(!log.record(None));
        assert!(log.record(Some("timed out")));
        assert!(!log.record(Some("timed out")));
        assert!(log.record(Some("exited 1: not authorized")));
        assert!(!log.record(None));
        assert!(log.record(Some("exited 1: not authorized")));
    }

    #[test]
    fn variant_from_config() {
        assert_eq!(Variant::from_config(Some("vertical")), Variant::Vertical);
        assert_eq!(Variant::from_config(Some("horizontal")), Variant::Horizontal);
        assert_eq!(Variant::from_config(Some("box")), Variant::Horizontal);
        assert_eq!(Variant::from_config(None), Variant::Horizontal);
    }
}
