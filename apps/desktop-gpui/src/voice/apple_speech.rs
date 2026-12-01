//! "On this Mac" dictation (`speech/AppleSpeech.ts` and `speech/appleSpeech.ts`): the macOS bridge
//! that turns a recording into text on this Mac, with no environment involved. Electron runs a
//! Swift helper on SpeechAnalyzer, which only Swift can call; here SFSpeechRecognizer does the
//! same work through objc2, restricted to on-device recognition so audio never leaves the Mac.

use super::speech::SAMPLE_RATE;

/// `DesktopAppleSpeechResult`'s failure codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    UnsupportedLocale,
    Failed,
}

/// The longest recording the bridge takes (`MAX_PCM_BYTES`): five minutes.
const MAX_SAMPLES: usize = SAMPLE_RATE as usize * 5 * 60;

/// `supportsAppleSpeechLocale`: the same language, whatever the region.
pub fn supports_locale(available: &[String], locale: &str) -> bool {
    let language = |tag: &str| tag.to_ascii_lowercase().split(['-', '_']).next().unwrap_or("").to_owned();
    let wanted = language(locale);
    available.iter().any(|candidate| language(candidate) == wanted)
}

/// `resolveAppleSpeechLocale`: the preference if Apple Speech knows its language, else the
/// first system language it knows, else the first system language.
pub fn resolve_locale(available: &[String], preference: &str, system: &[String]) -> Option<String> {
    if supports_locale(available, preference) {
        return Some(preference.to_owned());
    }
    system
        .iter()
        .find(|locale| supports_locale(available, locale))
        .or_else(|| system.first())
        .cloned()
}

/// `encodeSpeechWav`: 16 kHz mono Float32 PCM as the 16-bit WAV the recognizer reads.
pub fn encode_wav(pcm: &[f32]) -> Vec<u8> {
    let data = pcm.len() as u32 * 2;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for sample in pcm {
        let clamped = if sample.is_finite() { sample.clamp(-1., 1.) } else { 0. };
        wav.extend_from_slice(&((clamped * 32767.).round() as i16).to_le_bytes());
    }
    wav
}

/// Runs `work` on its own thread; the receiver has its result.
pub fn run<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> async_channel::Receiver<T> {
    let (done, result) = async_channel::bounded(1);
    let _ = std::thread::Builder::new()
        .name("apple-speech".into())
        .spawn(move || {
            let _ = done.send_blocking(work());
        });
    result
}

/// The locales probed so far, without waiting for a probe.
pub fn known_locales() -> Vec<String> {
    LOCALES.lock().ok().and_then(|known| known.clone()).unwrap_or_default()
}

/// Probes the locales off the UI thread; the receiver hears once it is done.
pub fn probe() -> async_channel::Receiver<Vec<String>> {
    run(supported_locales)
}

static LOCALES: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

/// The locales this Mac transcribes on device, probed once it gives a definite answer.
pub fn supported_locales() -> Vec<String> {
    if let Ok(known) = LOCALES.lock()
        && let Some(locales) = known.as_ref()
    {
        return locales.clone();
    }
    let probed = platform::supported_locales();
    if let (Some(locales), Ok(mut known)) = (&probed, LOCALES.lock()) {
        *known = Some(locales.clone());
    }
    probed.unwrap_or_default()
}

/// `prepare`: the locale Apple Speech will use for `locale`, asking for permission first.
/// Blocks; run it off the UI thread.
pub fn prepare(locale: &str) -> Result<String, Failure> {
    let available = supported_locales();
    if available.is_empty() {
        return Err(Failure::Unavailable);
    }
    let language = |tag: &str| tag.to_ascii_lowercase().split(['-', '_']).next().unwrap_or("").to_owned();
    let resolved = available
        .iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(locale))
        .or_else(|| available.iter().find(|candidate| language(candidate) == language(locale)))
        .ok_or(Failure::UnsupportedLocale)?;
    platform::prepare(resolved)
}

/// `transcribe`: the recording's text. Blocks; run it off the UI thread.
pub fn transcribe(locale: &str, pcm: &[f32]) -> Result<String, Failure> {
    if pcm.is_empty() || pcm.len() > MAX_SAMPLES {
        return Err(Failure::Failed);
    }
    let path = std::env::temp_dir().join(format!("t3-apple-speech-{}.wav", uuid::Uuid::new_v4()));
    std::fs::write(&path, encode_wav(pcm)).map_err(|_| Failure::Failed)?;
    let result = platform::transcribe(locale, &path);
    let _ = std::fs::remove_file(&path);
    result
}

#[cfg(target_os = "macos")]
mod platform {
    use super::Failure;
    use block2::RcBlock;
    use objc2::AnyThread;
    use objc2::rc::Retained;
    use objc2_foundation::{NSError, NSLocale, NSOperationQueue, NSString, NSURL};
    use objc2_speech::{
        SFSpeechRecognitionResult, SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
        SFSpeechURLRecognitionRequest,
    };
    use std::path::Path;
    use std::time::Duration;

    fn identifier(locale: &NSLocale) -> String {
        locale.localeIdentifier().to_string().replace('_', "-")
    }

    fn recognizer(locale: &str) -> Option<Retained<SFSpeechRecognizer>> {
        let locale = NSLocale::initWithLocaleIdentifier(NSLocale::alloc(), &NSString::from_str(locale));
        // SAFETY: SFSpeechRecognizer's initializer; nil for a locale it doesn't know.
        unsafe { SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale) }
    }

    pub fn supported_locales() -> Option<Vec<String>> {
        // SAFETY: (all below) SFSpeechRecognizer's class and instance queries.
        let locales = unsafe { SFSpeechRecognizer::supportedLocales() };
        let mut found: Vec<String> = locales
            .iter()
            .filter(|locale| {
                recognizer(&identifier(locale)).is_some_and(|r| unsafe { r.supportsOnDeviceRecognition() })
            })
            .map(|locale| identifier(&locale))
            .collect();
        found.sort();
        Some(found)
    }

    /// `requestAuthorization`, waiting for the person's answer the first time.
    fn authorized() -> bool {
        // SAFETY: the class's authorization calls; the handler runs on another queue.
        unsafe {
            let status = SFSpeechRecognizer::authorizationStatus();
            if status == SFSpeechRecognizerAuthorizationStatus::Authorized {
                return true;
            }
            if status != SFSpeechRecognizerAuthorizationStatus::NotDetermined {
                return false;
            }
            let (answer, answered) = std::sync::mpsc::channel();
            let handler = RcBlock::new(move |status: SFSpeechRecognizerAuthorizationStatus| {
                let _ = answer.send(status == SFSpeechRecognizerAuthorizationStatus::Authorized);
            });
            SFSpeechRecognizer::requestAuthorization(&handler);
            answered.recv_timeout(Duration::from_secs(600)).unwrap_or(false)
        }
    }

    pub fn prepare(locale: &str) -> Result<String, Failure> {
        if !authorized() {
            return Err(Failure::Unavailable);
        }
        // SAFETY: the recognizer's availability queries.
        let ready = recognizer(locale).is_some_and(|r| unsafe { r.isAvailable() && r.supportsOnDeviceRecognition() });
        if !ready {
            return Err(Failure::Unavailable);
        }
        Ok(locale.to_owned())
    }

    pub fn transcribe(locale: &str, path: &Path) -> Result<String, Failure> {
        let recognizer = recognizer(locale).ok_or(Failure::UnsupportedLocale)?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let (done, finished) = std::sync::mpsc::channel::<Result<String, Failure>>();
        // SAFETY: an on-device request for the WAV; results arrive on the recognizer's own queue,
        // never the main thread this may be waiting on.
        let _task = unsafe {
            if !recognizer.supportsOnDeviceRecognition() {
                return Err(Failure::Unavailable);
            }
            recognizer.setQueue(&NSOperationQueue::new());
            let request = SFSpeechURLRecognitionRequest::initWithURL(SFSpeechURLRecognitionRequest::alloc(), &url);
            request.setRequiresOnDeviceRecognition(true);
            request.setShouldReportPartialResults(false);
            let handler = RcBlock::new(move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
                if let Some(result) = result.as_ref()
                    && result.isFinal()
                {
                    let text = result.bestTranscription().formattedString().to_string();
                    let _ = done.send(Ok(text.trim().to_owned()));
                } else if !error.is_null() {
                    let _ = done.send(Err(Failure::Failed));
                }
            });
            recognizer.recognitionTaskWithRequest_resultHandler(&request, &handler)
        };
        finished.recv_timeout(Duration::from_secs(5 * 60)).unwrap_or(Err(Failure::Failed))
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::Failure;
    use std::path::Path;

    pub fn supported_locales() -> Option<Vec<String>> {
        Some(Vec::new())
    }

    pub fn prepare(_: &str) -> Result<String, Failure> {
        Err(Failure::Unavailable)
    }

    pub fn transcribe(_: &str, _: &Path) -> Result<String, Failure> {
        Err(Failure::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_match_by_language() {
        let available = vec!["en-US".to_owned(), "fr-FR".to_owned()];
        assert!(supports_locale(&available, "en-GB"));
        assert!(!supports_locale(&available, "de-DE"));
        let system = vec!["de-DE".to_owned(), "fr-CA".to_owned()];
        assert_eq!(resolve_locale(&available, "en", &system).as_deref(), Some("en"));
        assert_eq!(resolve_locale(&available, "auto", &system).as_deref(), Some("fr-CA"));
        assert_eq!(resolve_locale(&[], "auto", &system).as_deref(), Some("de-DE"));
        assert_eq!(resolve_locale(&[], "auto", &[]), None);
    }

    #[test]
    fn recordings_become_sixteen_bit_wav() {
        let wav = encode_wav(&[0., 1., -1., 2.]);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u16::from_le_bytes([wav[20], wav[21]]), 1);
        assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]), 16_000);
        assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16);
        assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]), 8);
        let samples: Vec<i16> = wav[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(samples, [0, 32767, -32767, 32767]);
        assert_eq!(transcribe("en-US", &[]), Err(Failure::Failed));
    }
}
