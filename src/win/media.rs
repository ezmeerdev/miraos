//! Background thread that talks to the system media controls and audio device,
//! so a slow player can never stall the window.

use crate::model::{Command, Snapshot, Track, app_name};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tiny_skia::{ColorU8, Pixmap};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};

const TICKS_PER_SEC: f64 = 10_000_000.0;
/// Seconds between 1601 (Windows epoch) and 1970, in 100 ns ticks.
const EPOCH_GAP: i64 = 116_444_736_000_000_000;

/// Album art of the current song, so it is decoded once per song.
#[derive(Default)]
struct ArtCache {
    key: String,
    art: Option<Arc<Pixmap>>,
    tries: u8,
}

pub fn run(state: Arc<Mutex<Snapshot>>, commands: Receiver<Command>) {
    // SAFETY: called once on this thread before any COM use.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut manager = None;
    let mut cache = ArtCache::default();
    let devices: Option<IMMDeviceEnumerator> =
        // SAFETY: standard COM activation.
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
    let mut next_poll = Instant::now();
    loop {
        let command =
            match commands.recv_timeout(next_poll.saturating_duration_since(Instant::now())) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
        if manager.is_none() {
            manager = Manager::RequestAsync().and_then(|op| op.join()).ok();
        }
        let session = manager
            .as_ref()
            .and_then(|m: &Manager| m.GetCurrentSession().ok());
        // Looked up every time so switching headphones is picked up.
        let volume = devices.as_ref().and_then(|d| endpoint(d).ok());

        if let Some(c) = command {
            let _ = execute(c, session.as_ref(), volume.as_ref());
            // Give the player a moment before reading back.
            next_poll = Instant::now() + Duration::from_millis(120);
            continue;
        }

        let mut snap = Snapshot {
            track: session
                .as_ref()
                .and_then(|s| read_track(s, &mut cache).ok()),
            ..Snapshot::default()
        };
        if let Some(v) = &volume {
            // SAFETY: valid COM interface.
            unsafe {
                snap.volume = v.GetMasterVolumeLevelScalar().ok();
                snap.muted = v.GetMute().is_ok_and(|m| m.as_bool());
            }
        }
        if let Ok(mut shared) = state.lock() {
            *shared = snap;
        }
        next_poll = Instant::now() + Duration::from_millis(500);
    }
}

fn endpoint(devices: &IMMDeviceEnumerator) -> windows::core::Result<IAudioEndpointVolume> {
    // SAFETY: standard COM calls on a live enumerator.
    unsafe {
        devices
            .GetDefaultAudioEndpoint(eRender, eConsole)?
            .Activate(CLSCTX_ALL, None)
    }
}

fn execute(
    c: Command,
    session: Option<&Session>,
    volume: Option<&IAudioEndpointVolume>,
) -> windows::core::Result<()> {
    match (c, session, volume) {
        (Command::PlayPause, Some(s), _) => {
            s.TryTogglePlayPauseAsync()?.join()?;
        }
        (Command::Previous, Some(s), _) => {
            s.TrySkipPreviousAsync()?.join()?;
        }
        (Command::Next, Some(s), _) => {
            s.TrySkipNextAsync()?.join()?;
        }
        (Command::Seek(secs), Some(s), _) => {
            let start = s.GetTimelineProperties()?.StartTime()?.duration;
            s.TryChangePlaybackPositionAsync(start + (secs * TICKS_PER_SEC) as i64)?
                .join()?;
        }
        // SAFETY: valid COM interface, null event context is allowed.
        (Command::Volume(level), _, Some(v)) => unsafe {
            v.SetMute(false, std::ptr::null())?;
            v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null())?;
        },
        // SAFETY: as above.
        (Command::ToggleMute, _, Some(v)) => unsafe {
            v.SetMute(!v.GetMute()?.as_bool(), std::ptr::null())?;
        },
        _ => {}
    }
    Ok(())
}

fn read_track(s: &Session, cache: &mut ArtCache) -> windows::core::Result<Track> {
    let props = s.TryGetMediaPropertiesAsync()?.join()?;
    let title = props.Title()?.to_string_lossy();
    let artist = props.Artist()?.to_string_lossy();
    let app = app_name(&s.SourceAppUserModelId()?.to_string_lossy());
    let playing = s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;

    let timeline = s.GetTimelineProperties()?;
    let start = timeline.StartTime()?.duration;
    let duration = (timeline.EndTime()?.duration - start) as f64 / TICKS_PER_SEC;
    let mut position = (timeline.Position()?.duration - start) as f64 / TICKS_PER_SEC;
    let updated = timeline.LastUpdatedTime()?.universal_time;
    // Players report position rarely; advance it ourselves in between.
    if playing
        && updated > EPOCH_GAP
        && let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH)
    {
        let now = EPOCH_GAP + (now.as_nanos() / 100) as i64;
        position += (now - updated).max(0) as f64 / TICKS_PER_SEC;
    }

    let key = format!("{app}\n{title}\n{artist}");
    if key != cache.key {
        *cache = ArtCache {
            key,
            ..ArtCache::default()
        };
    }
    // Some players publish the thumbnail a little after the title.
    if cache.art.is_none() && cache.tries < 6 {
        cache.tries += 1;
        cache.art = read_art(&props).ok().flatten();
    }

    Ok(Track {
        title,
        artist,
        app,
        playing,
        position: if duration > 0.0 {
            position.clamp(0.0, duration)
        } else {
            position.max(0.0)
        },
        duration: duration.max(0.0),
        art: cache.art.clone(),
    })
}

fn read_art(props: &Properties) -> windows::core::Result<Option<Arc<Pixmap>>> {
    let stream = props.Thumbnail()?.OpenReadAsync()?.join()?;
    let size = stream.Size()?;
    if size == 0 || size > 8 * 1024 * 1024 {
        return Ok(None);
    }
    let reader = DataReader::CreateDataReader(&stream)?;
    reader.LoadAsync(size as u32)?.join()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(decode(&bytes).map(Arc::new))
}

/// Decodes to a small thumbnail so the full-size image is not kept in memory.
fn decode(bytes: &[u8]) -> Option<Pixmap> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let small = reader.decode().ok()?.thumbnail(128, 128).into_rgba8();
    let mut pm = Pixmap::new(small.width(), small.height())?;
    for (dst, src) in pm.pixels_mut().iter_mut().zip(small.pixels()) {
        *dst = ColorU8::from_rgba(src[0], src[1], src[2], src[3]).premultiply();
    }
    Some(pm)
}
