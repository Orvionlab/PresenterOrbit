use super::{Action, Error, Track};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;

impl From<windows::core::Error> for Error {
    fn from(_: windows::core::Error) -> Self {
        Self::Unavailable
    }
}

fn artwork(properties: &Properties) -> windows::core::Result<Option<Vec<u8>>> {
    let stream = properties.Thumbnail()?.OpenReadAsync()?.get()?;
    let size = stream.Size()?;
    if !(1..=4_194_304).contains(&size) {
        return Ok(None);
    }
    let reader = DataReader::CreateDataReader(&stream)?;
    if reader.LoadAsync(size as u32)?.get()? != size as u32 {
        return Ok(None);
    }
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(Some(bytes))
}

pub fn session(
    request: Option<(String, Action)>,
    known: Option<(String, String, String)>,
) -> Result<Option<Track>, Error> {
    let manager = Manager::RequestAsync()?.get()?;
    if manager.GetSessions()?.Size()? == 0 {
        return Ok(None);
    }
    let player = manager.GetCurrentSession()?;
    let source = player.SourceAppUserModelId()?.to_string();
    if let Some((target, action)) = request {
        if source != target {
            return Err(Error::Rejected);
        }
        let accepted = match action.validate()? {
            Action::Previous => player.TrySkipPreviousAsync()?,
            Action::Toggle => player.TryTogglePlayPauseAsync()?,
            Action::Next => player.TrySkipNextAsync()?,
            Action::Seek(seconds) => {
                let time = player.GetTimelineProperties()?;
                let target = time.StartTime()?.Duration as f64 + seconds * 1e7;
                if target > time.EndTime()?.Duration as f64
                    || !player
                        .GetPlaybackInfo()?
                        .Controls()?
                        .IsPlaybackPositionEnabled()?
                {
                    return Err(Error::Rejected);
                }
                player.TryChangePlaybackPositionAsync(target.round() as i64)?
            }
        }
        .get()?;
        if !accepted {
            return Err(Error::Rejected);
        }
    }
    let info = player.GetPlaybackInfo()?;
    let playing = match info.PlaybackStatus()? {
        Status::Playing => true,
        Status::Paused => false,
        _ => return Ok(None),
    };
    let controls = info.Controls()?;
    let props = player.TryGetMediaPropertiesAsync()?.get()?;
    let title = props.Title()?.to_string();
    let artist = props.Artist()?.to_string();
    let unchanged = known
        .as_ref()
        .is_some_and(|(s, t, a)| s == &source && t == &title && a == &artist);
    let artwork = if unchanged {
        None
    } else {
        artwork(&props).ok().flatten()
    };
    let timeline = player.GetTimelineProperties().ok().and_then(|time| {
        let start = time.StartTime().ok()?.Duration as f64;
        let duration = (time.EndTime().ok()?.Duration as f64 - start) / 1e7;
        let mut position = (time.Position().ok()?.Duration as f64 - start) / 1e7;
        if playing {
            let updated = time.LastUpdatedTime().ok()?.UniversalTime;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs_f64();
            let elapsed = now + 11644473600. - updated as f64 / 1e7;
            if updated > 0 && elapsed > 0. {
                position += elapsed;
            }
        }
        (duration > 0.).then(|| (position.clamp(0., duration), duration))
    });
    Ok(Some(Track {
        source,
        title,
        artist,
        playing,
        timeline,
        previous: controls.IsPreviousEnabled()?,
        toggle: controls.IsPlayPauseToggleEnabled()?,
        next: controls.IsNextEnabled()?,
        seekable: controls.IsPlaybackPositionEnabled()?,
        artwork: artwork.map(super::Artwork::Bytes),
    }))
}
