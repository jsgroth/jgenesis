use crate::cddrive::cdd::{CdDrive, State};
use cdrom::cdtime::CdTime;
use cdrom::cue::CueSheet;
use std::borrow::Cow;

#[derive(Debug, Clone, Copy)]
pub struct CddPosition {
    pub track_number: u8,
    pub absolute: CdTime, // From disc start
    pub relative: CdTime, // From track start
}

#[derive(Debug, Clone)]
pub struct CddDebugState {
    // Making this a string is a bit gross but I'd rather not expose the internal enum to the frontend
    pub state: Cow<'static, str>,
    pub playing_audio: bool,
    pub raw_status: [u8; 10],
    pub position: CddPosition,
    pub fader_volume: u16,
    pub current_volume: u16,
    pub disc_toc: Option<CueSheet>,
}

impl CdDrive {
    pub fn to_debug_state(&self) -> CddDebugState {
        let state = match self.state {
            State::MotorStopped => "Motor stopped".into(),
            State::NoDisc => "No disc".into(),
            State::PreparingToPlay { time, .. } => format!("Preparing to read at {time}").into(),
            State::Playing(_) => "Reading".into(),
            State::Paused(_) => "Paused".into(),
            State::Seeking { seek_time, .. } => format!("Seeking to {seek_time}").into(),
            State::TrackSkipping { skip_time, .. } => {
                format!("Track skipping to {skip_time}").into()
            }
            State::FastForwarding(_) => "Fast forwarding".into(),
            State::Rewinding(_) => "Rewinding".into(),
            State::DiscStart => "Paused at disc start".into(),
            State::DiscEnd(_) => "Paused at disc end".into(),
            State::TrayOpening { .. } => "Opening tray".into(),
            State::TrayOpen { .. } => "Tray open".into(),
            State::TrayClosing => "Closing tray".into(),
            State::InvalidCommand(_) => "Received invalid command".into(),
            State::ReadingToc => "Reading TOC".into(),
        };

        let (track_number, absolute_time, relative_time) = self
            .disc
            .as_ref()
            .map(|disc| {
                let current_time = self.state.current_time();
                match disc.cue().find_track_by_time(current_time) {
                    Some(track) => (track.number, current_time, current_time - track.start_time),
                    None => {
                        let last_track = disc.cue().last_track();
                        (last_track.number + 1, current_time, CdTime::ZERO)
                    }
                }
            })
            .unwrap_or((0, CdTime::ZERO, CdTime::ZERO));

        CddDebugState {
            state,
            playing_audio: matches!(self.state, State::Playing(_)) && self.loaded_audio_sector,
            raw_status: self.status,
            position: CddPosition {
                track_number,
                absolute: absolute_time,
                relative: relative_time,
            },
            fader_volume: self.fader_volume,
            current_volume: self.current_volume,
            disc_toc: self.disc.as_ref().map(|disc| disc.cue().clone()),
        }
    }
}
