//! Plays the chosen background video for the camera. Frames go into the background library's
//! feed while a camera reads it; when none has for a while, the player stops.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use calling::{BackgroundFeed, BackgroundPicture};
use gpui_kit::*;

use crate::app_state::AppState;
use crate::video_player::{self, DecodedFrame, PlaybackPhase, VideoPlayerSession};

const WATCH_PERIOD: Duration = Duration::from_millis(250);
/// The camera reads the feed on every frame; this long without a read means no camera shows it.
const UNREAD_GRACE: Duration = Duration::from_secs(2);
/// About 15 frames a second: a background needs no more, and each frame is scaled to the camera.
const FRAME_GAP: Duration = Duration::from_millis(66);

pub fn install(state: &Entity<AppState>, cx: &mut App) {
    let feed = state.read(cx).call_backgrounds.video_feed.clone();
    let executor = cx.background_executor().clone();
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        if !executor.spawn(async { video_player::available() }).await {
            return;
        }
        let known = state.update(cx, |state, cx| {
            state.call_video_backgrounds = true;
            cx.notify();
        });
        if known.is_err() {
            return;
        }
        let mut playing: Option<(PathBuf, VideoPlayerSession)> = None;
        loop {
            executor.timer(WATCH_PERIOD).await;
            if state.upgrade().is_none() {
                return;
            }
            let wanted = feed.source().filter(|_| feed.read_within(UNREAD_GRACE));
            if playing.as_ref().map(|(path, _)| path) == wanted.as_ref() {
                continue;
            }
            // Dropping the session shuts its player down.
            playing = wanted.and_then(|path| {
                let session = video_player::open_looped(path.clone())
                    .inspect_err(|error| log::warn!("background video: {error}"))
                    .ok()?;
                executor
                    .spawn(forward_frames(
                        session.updates(),
                        feed.clone(),
                        path.clone(),
                    ))
                    .detach();
                Some((path, session))
            });
        }
    })
    .detach();
}

async fn forward_frames(
    updates: crate::video_player::PlayerUpdates,
    feed: BackgroundFeed,
    path: PathBuf,
) {
    let mut last: Option<Instant> = None;
    while let Some(update) = updates.next().await {
        if let PlaybackPhase::Error(error) = &update.snapshot.phase {
            log::warn!("background video: {error}");
            return;
        }
        let Some(frame) = update.frame else {
            continue;
        };
        if last.is_some_and(|shown| shown.elapsed() < FRAME_GAP) {
            continue;
        }
        // A player for a file no longer chosen may still deliver one frame.
        if feed.source().as_ref() != Some(&path) {
            return;
        }
        last = Some(Instant::now());
        if let Some(picture) = picture_of(&frame) {
            feed.push(picture);
        }
    }
}

fn picture_of(frame: &DecodedFrame) -> Option<BackgroundPicture> {
    let rgb = frame
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
        .collect();
    BackgroundPicture::from_rgb(rgb, frame.width as usize, frame.height as usize)
}

#[cfg(test)]
mod tests {
    use super::{DecodedFrame, picture_of};

    #[test]
    fn a_decoded_frame_becomes_a_picture_in_rgb_order() {
        let frame = DecodedFrame {
            width: 2,
            height: 1,
            bgra: vec![10, 20, 30, 255, 1, 2, 3, 255],
        };
        let picture = picture_of(&frame).unwrap();
        assert_eq!(picture.size(), (2, 1));
        assert_eq!(picture.covering(2, 1), vec![30, 20, 10, 3, 2, 1]);
    }
}
