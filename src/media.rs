//! Media information, using Windows events on a background thread (no polling).
use std::sync::mpsc::{self, Receiver, Sender};
use windows::{
    core::Result,
    Foundation::{EventRegistrationToken, TypedEventHandler},
    Graphics::Imaging::*,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
};

pub const ART: u32 = 160; // album art is stored as ART x ART pixels

pub enum Cmd { SessionChanged, Changed, Previous, PlayPause, Next }

#[derive(PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub art: Option<Vec<u8>>, // BGRA pixels
}

pub fn start(publish: impl Fn(Option<Track>) + Send + 'static) -> Sender<Cmd> {
    let (tx, rx) = mpsc::channel();
    let events = tx.clone();
    std::thread::spawn(move || { let _ = run(rx, events, publish); });
    tx
}

/// Listens to one media session and stops listening when dropped.
struct Watch {
    session: Session,
    media: EventRegistrationToken,
    playback: EventRegistrationToken,
}

impl Watch {
    fn new(manager: &Manager, tx: &Sender<Cmd>) -> Option<Watch> {
        let session = manager.GetCurrentSession().ok()?;
        let t = tx.clone();
        let media = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = t.send(Cmd::Changed);
            Ok(())
        })).ok()?;
        let t = tx.clone();
        let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = t.send(Cmd::Changed);
            Ok(())
        })).ok()?;
        Some(Watch { session, media, playback })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.media);
        let _ = self.session.RemovePlaybackInfoChanged(self.playback);
    }
}

fn run(rx: Receiver<Cmd>, tx: Sender<Cmd>, publish: impl Fn(Option<Track>)) -> Result<()> {
    let manager = Manager::RequestAsync()?.get()?;
    let t = tx.clone();
    manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = t.send(Cmd::SessionChanged);
        Ok(())
    }))?;

    let mut watch = Watch::new(&manager, &tx);
    publish(watch.as_ref().and_then(|w| read(&w.session).ok()));

    // The thread sleeps here until something happens.
    while let Ok(first) = rx.recv() {
        let (mut switch, mut refresh) = (false, false);
        for cmd in std::iter::once(first).chain(rx.try_iter()) {
            let session = watch.as_ref().map(|w| &w.session);
            match cmd {
                Cmd::SessionChanged => switch = true,
                Cmd::Changed => refresh = true,
                Cmd::Previous => {
                    if let Some(s) = session { let _ = s.TrySkipPreviousAsync().and_then(|a| a.get()); }
                }
                Cmd::PlayPause => {
                    if let Some(s) = session { let _ = s.TryTogglePlayPauseAsync().and_then(|a| a.get()); }
                }
                Cmd::Next => {
                    if let Some(s) = session { let _ = s.TrySkipNextAsync().and_then(|a| a.get()); }
                }
            }
        }
        if switch { watch = Watch::new(&manager, &tx); }
        if switch || refresh {
            publish(watch.as_ref().and_then(|w| read(&w.session).ok()));
        }
    }
    Ok(())
}

fn read(session: &Session) -> Result<Track> {
    let props = session.TryGetMediaPropertiesAsync()?.get()?;
    Ok(Track {
        title: props.Title()?.to_string(),
        artist: props.Artist()?.to_string(),
        playing: session.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing,
        art: read_art(&props).ok(),
    })
}

/// Shrinks the thumbnail and crops its centre to a square.
fn read_art(props: &Properties) -> Result<Vec<u8>> {
    let stream = props.Thumbnail()?.OpenReadAsync()?.get()?;
    let decoder = BitmapDecoder::CreateAsync(&stream)?.get()?;
    let (w, h) = (decoder.PixelWidth()?.max(1), decoder.PixelHeight()?.max(1));
    let short = w.min(h);
    let (sw, sh) = ((w * ART / short).max(ART), (h * ART / short).max(ART));

    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(sw)?;
    transform.SetScaledHeight(sh)?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    transform.SetBounds(BitmapBounds {
        X: (sw - ART) / 2, Y: (sh - ART) / 2, Width: ART, Height: ART,
    })?;

    let data = decoder.GetPixelDataTransformedAsync(
        BitmapPixelFormat::Bgra8,
        BitmapAlphaMode::Premultiplied,
        &transform,
        ExifOrientationMode::IgnoreExifOrientation,
        ColorManagementMode::DoNotColorManage,
    )?.get()?;
    Ok(data.DetachPixelData()?.to_vec())
}
