//! `playSnapShotSound`: Whoosh or Click when a capture starts, played off the UI thread on an
//! output opened only for the sound's length.

use super::service::Sound;
use std::io::Cursor;

static WHOOSH: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../web/src/assets/snap-shot-whoosh.mp3"
));
static CLICK: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../web/src/assets/snap-shot-click.mp3"
));

pub fn play(sound: Sound) {
    let bytes = match sound {
        Sound::SoftPop => WHOOSH,
        Sound::CameraShutter => CLICK,
    };
    let _ = std::thread::Builder::new()
        .name("snapshot-sound".into())
        .spawn(move || {
            if let Ok(mut sink) = rodio::DeviceSinkBuilder::open_default_sink() {
                sink.log_on_drop(false);
                if let Ok(player) = rodio::play(sink.mixer(), Cursor::new(bytes)) {
                    player.sleep_until_end();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_capture_sounds_decode() {
        for bytes in [super::WHOOSH, super::CLICK] {
            assert!(rodio::Decoder::new(std::io::Cursor::new(bytes)).is_ok());
        }
    }
}
