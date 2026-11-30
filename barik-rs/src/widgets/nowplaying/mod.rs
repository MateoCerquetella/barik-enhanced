//! Now Playing widget (Swift `Widgets/NowPlaying` + `MenuBarPopupVariantView`).

use super::variant;
use super::*;
use crate::config;
use crate::perf::{self, Source};
use crate::poll::Poller;
use std::time::Duration;

mod model;
mod source;

use model::{time_string, App, Command, Playback, Song, Variant};

const VARIANT_KEY: &str = "widgets.default.nowplaying.popup.view-variant";
const MAX_QUEUED_COMMANDS: usize = 8;
/// Every poll spawns `osascript`, so even max-performance mode waits this long.
const MIN_INTERVAL: Duration = Duration::from_secs(1);

/// Encoded artwork for one URL. The `Arc` stays the same while the track
/// does, so the host can key its decoded-image cache on the pointer.
#[derive(Clone, Debug)]
struct Art {
    url: String,
    bytes: Arc<Vec<u8>>,
}

impl PartialEq for Art {
    fn eq(&self, o: &Self) -> bool {
        self.url == o.url && Arc::ptr_eq(&self.bytes, &o.bytes)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct NowPlaying {
    song: Option<Song>,
    /// While a new track's art downloads, the previous art stays (Swift did
    /// the same); a track without art clears it.
    art: Option<Art>,
}

/// Art download bookkeeping, shared by the poller and the download threads.
/// Bounds the cache to the shown art and the work to one download per URL.
#[derive(Debug, Default)]
struct ArtJobs {
    loading: Option<String>,
    failed: Option<String>,
}

impl ArtJobs {
    /// Claims a download of `url` unless it is shown, loading, or failed last.
    fn start(&mut self, url: &str, shown: Option<&Art>) -> bool {
        if url.is_empty()
            || shown.is_some_and(|a| a.url == url)
            || self.loading.as_deref() == Some(url)
            || self.failed.as_deref() == Some(url)
        {
            return false;
        }
        self.loading = Some(url.to_owned());
        true
    }

    fn finish(&mut self, url: &str, ok: bool) {
        if self.loading.as_deref() == Some(url) {
            self.loading = None;
        }
        if ok {
            self.failed = None;
        } else {
            self.failed = Some(url.to_owned());
        }
    }
}

/// Stores downloaded art if its track is still the one shown.
fn publish_art(state: &Shared<NowPlaying>, url: &str, bytes: Vec<u8>) {
    let mut n = state.lock();
    if n.song.as_ref().is_some_and(|s| s.art_url == url) {
        n.art = Some(Art { url: url.to_owned(), bytes: Arc::new(bytes) });
        drop(n);
        crate::sys::invalidate();
    }
}

/// Downloads art on its own thread so a slow server never delays song
/// state or queued playback commands.
fn request_art(state: &Shared<NowPlaying>, jobs: &Arc<Mutex<ArtJobs>>, url: &str) {
    let shown = state.lock().art.clone();
    if !jobs.lock().unwrap_or_else(|e| e.into_inner()).start(url, shown.as_ref()) {
        return;
    }
    let (state, thread_jobs, url) = (state.clone(), jobs.clone(), url.to_owned());
    let spawned = std::thread::Builder::new().name("barik-nowplaying-art".into()).spawn(move || {
        let bytes = source::load_art(&url);
        thread_jobs.lock().unwrap_or_else(|e| e.into_inner()).finish(&url, bytes.is_some());
        if let Some(b) = bytes {
            publish_art(&state, &url, b);
        }
    });
    if spawned.is_err() {
        jobs.lock().unwrap_or_else(|e| e.into_inner()).loading = None;
    }
}

struct NowPlayingWidget {
    state: Shared<NowPlaying>,
    commands: Shared<Vec<(App, Command)>>,
    variant: Variant,
    poller: Poller,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(NowPlaying::default());
    let commands: Shared<Vec<(App, Command)>> = Shared::new(Vec::new());
    let (s, q) = (state.clone(), commands.clone());
    let jobs = Arc::new(Mutex::new(ArtJobs::default()));
    let mut scripts = source::Scripts::default();
    let interval = || perf::interval(Source::NowPlaying).max(MIN_INTERVAL);
    let poller = Poller::spawn("nowplaying", interval, move || {
        let pending = std::mem::take(&mut *q.lock());
        for (app, cmd) in pending {
            scripts.execute(app, cmd);
        }
        let song = scripts.fetch_now_playing();
        let url = song.as_ref().map(|x| x.art_url.clone()).unwrap_or_default();
        let playing = song.is_some();
        // Updated under one lock: an art download may publish concurrently.
        let mut n = s.lock();
        let clear_art = playing && url.is_empty() && n.art.is_some();
        let changed = clear_art || n.song != song;
        if clear_art {
            n.art = None;
        }
        n.song = song;
        drop(n);
        if changed {
            crate::sys::invalidate();
        }
        if playing {
            request_art(&s, &jobs, &url);
        }
    });
    Box::new(NowPlayingWidget {
        state,
        commands,
        variant: Variant::from_config(config::get_str(cfg, "popup.view-variant")),
        poller,
    })
}

fn art_image(art: Option<&Art>, side: f64, radius: f64) -> Node {
    match art {
        Some(a) => image(ImageSrc::Bytes(a.bytes.clone()), side, side).radius(radius),
        None => Node::Empty,
    }
}

fn rounded(side: f64, radius: f64, fill: Color) -> Node {
    Node::Shape { shape: Shape::Rounded(radius), fill, stroke: None, w: Some(side), h: Some(side) }
}

/// Swift `AlbumArtView`: 20pt art, shrunk and darkened with a pause glyph when paused.
fn bar_art(art: Option<&Art>, paused: bool, icon: Color) -> Node {
    let side = if paused { 18.0 } else { 20.0 };
    zstack(vec![
        art_image(art, side, 4.0),
        rounded(side, 4.0, Color::BLACK.opacity(0.3)).when(paused && art.is_some()),
        symbol("pause.fill").color(icon).when(paused),
    ])
    .frame(20.0, 20.0)
}

/// Swift `SongTextView`.
fn song_text(song: &Song, bar_height: f64, fg: Color) -> Node {
    if bar_height >= 30.0 {
        vstack(
            -1.0,
            vec![
                text(&song.title).size(11.0).weight(Weight::Medium).pad_edges(0.0, 0.0, 0.0, 2.0),
                text(&song.artist).size(10.0).color(fg.opacity(0.8)).pad_edges(0.0, 0.0, 0.0, 2.0),
            ],
        )
        .align(Align::Start)
    } else {
        text(format!("{} — {}", song.artist, song.title)).size(12.0)
    }
}

/// Popup art: scaled to 90% and dimmed while paused (`RotateAnimatedCachedImage`).
fn popup_art(art: Option<&Art>, paused: bool, side: f64) -> Node {
    let shown = if paused { side * 0.9 } else { side };
    zstack(vec![art_image(art, shown, 10.0), rounded(side, 10.0, Color::BLACK.opacity(0.3)).when(paused)])
        .frame(side, side)
}

fn time_row(song: &Song) -> Node {
    hstack(
        8.0,
        vec![
            text(time_string(song.position)).size(10.0).mono_digits(),
            progress(fraction(song), None, 4.0, Color::WHITE, Color::WHITE.opacity(0.2)),
            text(format!("-{}", time_string(song.duration - song.position))).size(10.0).mono_digits(),
        ],
    )
    .color(Color::GRAY)
}

fn fraction(song: &Song) -> f64 {
    if song.duration > 0.0 {
        (song.position / song.duration).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn controls(song: &Song) -> Node {
    hstack(
        40.0,
        vec![
            symbol("backward.fill").size(20.0).msg("previous", Arg::None),
            symbol(if song.state == Playback::Paused { "play.fill" } else { "pause.fill" })
                .size(30.0)
                .msg("playpause", Arg::None),
            symbol("forward.fill").size(20.0).msg("next", Arg::None),
        ],
    )
}

fn vertical_popup(song: &Song, art: Option<&Art>) -> Node {
    vstack(
        15.0,
        vec![
            popup_art(art, song.state == Playback::Paused, 200.0),
            vstack(
                0.0,
                vec![
                    text(&song.title).size(15.0).weight(Weight::Medium).lines(0).text_align(Align::Center),
                    text(&song.artist)
                        .size(15.0)
                        .weight(Weight::Light)
                        .color(Color::WHITE.opacity(0.6))
                        .lines(0)
                        .text_align(Align::Center),
                ],
            ),
            time_row(song),
            controls(song),
        ],
    )
    .pad_h(25.0)
    .pad_v(30.0)
    .width(300.0)
}

fn horizontal_popup(song: &Song, art: Option<&Art>) -> Node {
    let info = vstack(
        0.0,
        vec![
            text(&song.title).size(13.0).weight(Weight::Medium).lines(0),
            text(&song.artist).size(13.0).weight(Weight::Light).color(Color::WHITE.opacity(0.6)).lines(0),
        ],
    )
    .align(Align::Start)
    .pad_edges(0.0, 0.0, 0.0, 8.0)
    .fill_w(Align::Start);
    vstack(
        15.0,
        vec![
            hstack(15.0, vec![popup_art(art, song.state == Playback::Paused, 60.0), info]),
            time_row(song),
            controls(song),
        ],
    )
    .pad_h(25.0)
    .pad_v(20.0)
    .frame(300.0, 180.0)
}

impl Widget for NowPlayingWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let n = self.state.lock();
        let Some(song) = &n.song else { return Node::Empty };
        let h = cx.bar_height();
        let row = hstack(
            8.0,
            vec![
                bar_art(n.art.as_ref(), song.state == Playback::Paused, cx.theme.icon),
                song_text(song, h, cx.theme.foreground),
            ],
        );
        let content = if h < 38.0 {
            row
        } else {
            // shortcut: translucent fill stands in for the Material blur, as in `bar_item`.
            let fill = if cx.theme.dark { Color::BLACK.opacity(0.35) } else { Color::WHITE.opacity(0.18) };
            row.pad_h(if h < 45.0 { 8.0 } else { 12.0 })
                .height(if h < 45.0 { 30.0 } else { 38.0 })
                .bg(fill, Shape::Capsule)
                .border(cx.theme.no_active, 1.0, Shape::Capsule)
        };
        content.color(cx.theme.foreground).height(38.0).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let n = self.state.lock();
        let content = match (&n.song, self.variant) {
            (None, _) => Node::Empty,
            (Some(song), Variant::Vertical) => vertical_popup(song, n.art.as_ref()),
            (Some(song), Variant::Horizontal) => horizontal_popup(song, n.art.as_ref()),
        };
        Some(variant::variant_view(content, &Variant::SWITCHER, self.variant.key()))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        let cmd = match name {
            "previous" => Command::Previous,
            "playpause" => Command::PlayPause,
            "next" => Command::Next,
            variant::MSG => {
                let v = Variant::from_config(Some(arg.str()));
                if v != self.variant {
                    self.variant = v;
                    if let Err(e) = config::edit_value(VARIANT_KEY, v.key(), true) {
                        eprintln!("barik: nowplaying: saving popup variant: {e}");
                    }
                    crate::sys::invalidate();
                }
                return;
            }
            _ => return,
        };
        // The app whose song the popup shows, not the first running player.
        let Some(app) = self.state.lock().song.as_ref().map(|s| s.app) else { return };
        {
            let mut q = self.commands.lock();
            if q.len() < MAX_QUEUED_COMMANDS {
                q.push((app, cmd));
            }
        }
        // The poller runs the command and refreshes right after it.
        self.poller.poke();
    }

    fn reconfigure(&mut self, cfg: &Table) -> bool {
        let v = Variant::from_config(config::get_str(cfg, "popup.view-variant"));
        if v != self.variant {
            self.variant = v;
            crate::sys::invalidate();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::Playback;

    fn art(url: &str) -> Art {
        Art { url: url.into(), bytes: Arc::new(vec![1, 2, 3]) }
    }

    fn song(app: App, url: &str) -> Song {
        Song {
            app,
            state: Playback::Playing,
            title: "T".into(),
            artist: "A".into(),
            art_url: url.into(),
            position: 0.0,
            duration: 1.0,
        }
    }

    #[test]
    fn art_jobs_load_each_url_once_and_skip_failures() {
        let mut jobs = ArtJobs::default();
        assert!(!jobs.start("https://a/1", Some(&art("https://a/1"))));
        assert!(!jobs.start("", None));
        assert!(jobs.start("https://a/2", Some(&art("https://a/1"))));
        assert!(!jobs.start("https://a/2", None), "already loading");
        // A track change while the first download runs starts another.
        assert!(jobs.start("https://a/3", None));
        jobs.finish("https://a/2", false);
        assert_eq!(jobs.loading.as_deref(), Some("https://a/3"));
        assert!(!jobs.start("https://a/2", None), "failed last");
        jobs.finish("https://a/3", true);
        assert_eq!((jobs.loading.as_deref(), jobs.failed.as_deref()), (None, None));
        assert!(jobs.start("https://a/2", None));
    }

    #[test]
    fn art_is_published_only_for_the_shown_track() {
        let state = Shared::new(NowPlaying { song: Some(song(App::Music, "u2")), art: Some(art("u1")) });
        publish_art(&state, "u1", vec![7]);
        assert_eq!(state.lock().art.as_ref().unwrap().bytes.as_slice(), &[1, 2, 3]);
        publish_art(&state, "u2", vec![9]);
        let n = state.lock();
        let a = n.art.as_ref().unwrap();
        assert_eq!((a.url.as_str(), a.bytes.as_slice()), ("u2", &[9u8][..]));
    }

    #[test]
    fn remaining_time_never_renders_negative() {
        let mut s = song(App::Spotify, "");
        s.position = 215.4;
        s.duration = 212.0;
        let scene = render(
            &time_row(&s),
            &crate::ui::tests::FakeMeasure,
            Size::new(INF, INF),
            &ScrollOffsets::new(),
            Color::WHITE,
        );
        let texts: Vec<String> = scene
            .draws
            .iter()
            .filter_map(|d| if let Draw::Text { text, .. } = d { Some(text.clone()) } else { None })
            .collect();
        assert_eq!(texts, ["3:35", "-0:00"]);
        assert_eq!(fraction(&s), 1.0);
        s.duration = 0.0;
        assert_eq!(fraction(&s), 0.0);
    }

    #[test]
    fn commands_target_the_shown_app_and_reconfigure_keeps_state() {
        let state = Shared::new(NowPlaying { song: Some(song(App::Music, "")), art: None });
        let commands = Shared::new(Vec::new());
        let poller = Poller::spawn("np-test", || Duration::from_secs(3600), || {});
        let mut w = NowPlayingWidget { state, commands: commands.clone(), variant: Variant::Horizontal, poller };
        w.on_action("next", &Arg::None);
        assert_eq!(*commands.lock(), vec![(App::Music, Command::Next)]);
        assert!(w.reconfigure(&"[popup]\nview-variant = \"vertical\"".parse().unwrap()));
        assert_eq!(w.variant, Variant::Vertical);
        assert!(w.state.lock().song.is_some());
        w.state.lock().song = None;
        w.on_action("playpause", &Arg::None);
        assert_eq!(commands.lock().len(), 1);
    }
}
