//! `playNotificationSound` (`apps/web/src/threadNotifications.ts`): the web's alert sounds,
//! decoded and played off the UI thread. Each play opens the default output for as long as the
//! sound lasts, so no audio stream (or its callback thread) runs between alerts.

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Completion,
    Input,
}

static COMPLETION: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../web/src/assets/notification-completion.mp3"
));
static INPUT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../web/src/assets/notification-input.mp3"
));

/// Whether each sound is playing; input and completion alerts keep separate slots.
static PLAYING: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

pub fn play(sound: Sound) {
    let (bytes, playing) = match sound {
        Sound::Completion => (COMPLETION, &PLAYING[0]),
        Sound::Input => (INPUT, &PLAYING[1]),
    };
    // A burst of the same alert plays once rather than clipping over itself.
    if playing.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("notification-sound".into())
        .spawn(move || {
            // No output device, or one that is busy, skips the alert like a suspended context.
            if let Ok(mut sink) = rodio::DeviceSinkBuilder::open_default_sink() {
                sink.log_on_drop(false);
                if let Ok(player) = rodio::play(sink.mixer(), Cursor::new(bytes)) {
                    player.sleep_until_end();
                }
            }
            playing.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        playing.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_web_sounds_decode() {
        use rodio::Source;
        for bytes in [super::COMPLETION, super::INPUT] {
            let decoder = rodio::Decoder::new(std::io::Cursor::new(bytes)).unwrap();
            let rate = decoder.sample_rate().get() as usize;
            let channels = decoder.channels().get() as usize;
            let seconds = decoder.count() as f32 / (rate * channels) as f32;
            assert!((0.2..3.).contains(&seconds), "{seconds}s");
        }
    }
}
