use tiny_skia::Pixmap;

#[derive(Clone)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
    pub position: f64,
    /// Zero when the player does not report a length.
    pub duration: f64,
    pub art: Option<std::sync::Arc<Pixmap>>,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub track: Option<Track>,
    /// `None` when there is no audio output device.
    pub volume: Option<f32>,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    PlayPause,
    Previous,
    Next,
    Seek(f64),
    Volume(f32),
    ToggleMute,
}

pub fn format_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Turns a Windows AppUserModelId into something readable.
pub fn app_name(id: &str) -> String {
    let lower = id.to_lowercase();
    const KNOWN: &[(&str, &str)] = &[
        ("spotify", "Spotify"),
        ("msedge", "Edge"),
        ("chrome", "Chrome"),
        ("firefox", "Firefox"),
        ("308046b0af4a39cb", "Firefox"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("vlc", "VLC"),
        ("zunemusic", "Media Player"),
        ("applemusic", "Apple Music"),
    ];
    if let Some((_, name)) = KNOWN.iter().find(|(key, _)| lower.contains(key)) {
        return (*name).to_string();
    }
    let tail = id.rsplit(['!', '\\']).next().unwrap_or(id);
    tail.trim_end_matches(".exe").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(format_time(65.9), "1:05");
        assert_eq!(format_time(3723.0), "1:02:03");
        assert_eq!(format_time(-3.0), "0:00");
    }

    #[test]
    fn app_names() {
        assert_eq!(
            app_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
            "Spotify"
        );
        assert_eq!(app_name("MSEdge"), "Edge");
        assert_eq!(app_name("foobar2000.exe"), "foobar2000");
    }
}
