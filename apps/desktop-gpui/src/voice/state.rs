//! What a dictation is doing (`VoiceInputState` in `client-runtime/src/voice-input/controller.ts`)
//! and where its transcript lands in the draft (`resolveTranscriptCommit`).

use crate::i18n::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Preparing,
    Recording,
    Transcribing,
    PostProcessing,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorAction {
    Retry,
    Settings,
}

/// `VoiceInputErrorCode`: which known failure an error is, so the pill labels it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    MicrophoneBlocked,
    DraftUnavailable,
    Unavailable,
    StillTranscribing,
    StartFailed,
    FinishFailed,
    TranscriptionFailed,
    DraftChanged,
    NoSpeech,
    MicrophoneFailed,
    MicrophoneDisconnected,
}

impl ErrorCode {
    /// `VOICE_ERROR_LABELS`.
    pub fn label(self) -> String {
        t(match self {
            Self::MicrophoneBlocked => "Mic blocked",
            Self::DraftUnavailable => "Draft unavailable",
            Self::Unavailable => "Voice input unavailable",
            Self::StillTranscribing => "Still transcribing",
            Self::StartFailed => "Couldn’t start",
            Self::FinishFailed => "Couldn’t finish",
            Self::TranscriptionFailed => "Transcription failed",
            Self::DraftChanged => "Draft changed",
            Self::NoSpeech => "No speech heard",
            Self::MicrophoneFailed => "Mic failed",
            Self::MicrophoneDisconnected => "Mic disconnected",
        })
    }
}

pub const MICROPHONE_PERMISSION_ERROR: &str = "Microphone access is required for voice input. Allow access in your browser or system settings and try again.";

#[derive(Clone, Debug, PartialEq)]
pub struct VoiceState {
    pub phase: Phase,
    pub error: Option<String>,
    pub error_action: Option<ErrorAction>,
    pub error_code: Option<ErrorCode>,
}

impl VoiceState {
    pub const IDLE: VoiceState = VoiceState {
        phase: Phase::Idle,
        error: None,
        error_action: None,
        error_code: None,
    };

    pub fn phase(phase: Phase) -> Self {
        Self {
            phase,
            ..Self::IDLE
        }
    }

    pub fn error(
        error: impl Into<String>,
        action: Option<ErrorAction>,
        code: Option<ErrorCode>,
    ) -> Self {
        Self {
            phase: Phase::Error,
            error: Some(error.into()),
            error_action: action,
            error_code: code,
        }
    }

    /// `voiceInputBlocksSubmission`.
    pub fn blocks_submission(&self) -> bool {
        matches!(
            self.phase,
            Phase::Preparing | Phase::Recording | Phase::Transcribing | Phase::PostProcessing
        )
    }

    /// Idle or failed: a new recording may start.
    pub fn can_start(&self) -> bool {
        matches!(self.phase, Phase::Idle | Phase::Error)
    }

    /// `resolveSpeechPresentation`'s status line.
    pub fn status(&self) -> Option<String> {
        match self.phase {
            Phase::Idle => None,
            Phase::Error => Some(
                self.error
                    .clone()
                    .unwrap_or_else(|| t("Voice input failed")),
            ),
            Phase::Preparing => Some(t("Starting…")),
            Phase::Recording => Some(crate::i18n::t_ctx("Recording", "voice input status")),
            Phase::Transcribing => Some(t("Transcribing…")),
            Phase::PostProcessing => Some(t("Cleaning up…")),
        }
    }
}

/// A draft's text with its selection, as UTF-8 byte offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub owner_key: String,
    pub text: String,
    pub selection: (usize, usize),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Commit {
    Insert { text: String, cursor: usize },
    Stale,
    Empty,
}

const WORD_SPACELESS: [&str; 8] = ["ja", "zh", "cmn", "yue", "th", "lo", "km", "my"];

/// Where `position` (a char index) in `before` lands in `text`, after anything inserted at it.
fn map_position(before: &[char], text: &[char], position: usize, suffix_first: bool) -> usize {
    let shared = before.len().min(text.len());
    let ends_match = |offset: usize| before[before.len() - 1 - offset] == text[text.len() - 1 - offset];
    let mut prefix = 0;
    let mut suffix = 0;
    if suffix_first {
        while suffix < shared && ends_match(suffix) {
            suffix += 1;
        }
    }
    while prefix < shared - suffix && before[prefix] == text[prefix] {
        prefix += 1;
    }
    if !suffix_first {
        while suffix < shared - prefix && ends_match(suffix) {
            suffix += 1;
        }
    }
    if position < prefix {
        return position;
    }
    if position >= before.len() - suffix {
        return position + text.len() - before.len();
    }
    text.len() - suffix
}

fn is_latin(c: char) -> bool {
    matches!(c, 'A'..='Z' | 'a'..='z' | '\u{aa}' | '\u{ba}' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{24f}'
        | '\u{1e00}'..='\u{1eff}' | '\u{2c60}'..='\u{2c7f}' | '\u{a720}'..='\u{a7ff}' | '\u{ff21}'..='\u{ff3a}' | '\u{ff41}'..='\u{ff5a}')
}

fn is_mark(c: char) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    // A lone combining mark is not a grapheme of its own once something precedes it.
    let mut pair = String::from("a");
    pair.push(c);
    !c.is_alphanumeric() && pair.graphemes(true).count() == 1
}

fn letter_or_number(c: char) -> bool {
    c.is_alphanumeric() || is_mark(c)
}

/// `resolveTranscriptCommit`: an edit made while recording is never replaced; the transcript
/// goes after the recorded selection under both alignments of ambiguous repeated text.
pub fn resolve_commit(captured: &Draft, current: Option<&Draft>, transcript: &str, locale: &str) -> Commit {
    let Some(current) = current.filter(|c| c.owner_key == captured.owner_key) else {
        return Commit::Stale;
    };
    let replacement = transcript.trim();
    if replacement.is_empty() {
        return Commit::Empty;
    }
    let before: Vec<char> = captured.text.chars().collect();
    let text: Vec<char> = current.text.chars().collect();
    let index_of = |s: &str, byte: usize| s.char_indices().take_while(|(i, _)| *i < byte).count();
    let captured_end = index_of(&captured.text, captured.selection.1);
    let unchanged = current.text == captured.text;
    let end = if unchanged {
        captured_end
    } else {
        map_position(&before, &text, captured_end, false)
            .max(map_position(&before, &text, captured_end, true))
    };
    let start = if unchanged {
        index_of(&captured.text, captured.selection.0).min(end)
    } else {
        end
    };
    let language = locale
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let mut insertion = replacement.to_owned();
    if start == end && !WORD_SPACELESS.contains(&language.as_str()) {
        let auto = language == "auto";
        let left: Vec<char> = text[start.saturating_sub(2)..start].to_vec();
        let right: Vec<char> = text[start..(start + 2).min(text.len())].to_vec();
        let punctuation_left = |c: char| ".!?,:;)]}'\"".contains(c);
        let punctuation_right = |c: char| "([{'\"".contains(c);
        let left_edge = left.last().is_some_and(|&c| {
            punctuation_left(c) || if auto { c.is_ascii_alphanumeric() } else { letter_or_number(c) }
        });
        let right_edge = right.first().is_some_and(|&c| {
            punctuation_right(c)
                || if auto { c.is_ascii_alphanumeric() } else { c.is_alphanumeric() || is_mark(c) }
        });
        let first = replacement.chars().next();
        let last = replacement.chars().last();
        let left_needs = (!auto || first.is_some_and(|c| is_latin(c) || c.is_numeric()))
            && left_edge
            && right.first().is_none_or(|c| c.is_whitespace());
        let right_needs = (!auto || last.is_some_and(|c| is_latin(c) || c.is_numeric()))
            && right_edge
            && left.last().is_none_or(|c| c.is_whitespace());
        insertion = format!(
            "{}{replacement}{}",
            if left_needs { " " } else { "" },
            if right_needs { " " } else { "" }
        );
    }
    let mut result: String = text[..start].iter().collect();
    result.push_str(&insertion);
    let cursor = result.len();
    result.extend(&text[end..]);
    Commit::Insert {
        text: result,
        cursor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str, start: usize, end: usize) -> Draft {
        Draft {
            owner_key: "owner".into(),
            text: text.into(),
            selection: (start, end),
        }
    }

    fn committed(result: Commit) -> String {
        match result {
            Commit::Insert { text, .. } => text,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn autodetected_languages_keep_script_boundaries() {
        for (text, spoken, expected) in [
            ("Hello", "world", "Hello world"),
            ("Hello", "世界", "Hello世界"),
            ("Hello", "𝟚", "Hello 𝟚"),
            ("你好", "世界", "你好世界"),
        ] {
            let captured = draft(text, text.len(), text.len());
            assert_eq!(committed(resolve_commit(&captured, Some(&captured), spoken, "auto")), expected);
        }
    }

    #[test]
    fn carets_follow_the_recorded_languages_spacing() {
        for (text, caret_chars, spoken, locale, expected) in [
            ("코드를", 3, "검토해 주세요", "ko_KR", "코드를 검토해 주세요"),
            ("𞤀", 1, "𞤦", "ff-Adlm", "𞤀 𞤦"),
            ("नमस्ते", 6, "दुनिया", "hi-IN", "नमस्ते दुनिया"),
            ("Änderungen", 0, "Weitere", "de_DE", "Weitere Änderungen"),
            ("修正キャッシュ", 7, "テストも", "ja-JP", "修正キャッシュテストも"),
            ("โลก", 0, "สวัสดี", "th-TH", "สวัสดีโลก"),
            ("你好", 2, "世界", "cmn-Hans-CN", "你好世界"),
            ("世界", 0, "你好", "cmn-Hans-CN", "你好世界"),
        ] {
            let caret = text.char_indices().nth(caret_chars).map_or(text.len(), |(i, _)| i);
            let captured = draft(text, caret, caret);
            assert_eq!(committed(resolve_commit(&captured, Some(&captured), spoken, locale)), expected);
        }
    }

    #[test]
    fn a_recorded_selection_around_emoji_and_tokens_is_replaced() {
        let text = "Fix 🧪 then $review please";
        let start = text.find("$review").unwrap();
        let captured = draft(text, start, start + "$review".len());
        assert_eq!(
            resolve_commit(&captured, Some(&captured), "use the mobile skill", "en-US"),
            Commit::Insert {
                text: "Fix 🧪 then use the mobile skill please".into(),
                cursor: start + "use the mobile skill".len(),
            }
        );
    }

    #[test]
    fn text_inserted_while_recording_is_kept() {
        for ((start, end), current, expected) in [
            ((6, 11), "hello [cite]world", "hello [cite]world new text"),
            ((6, 11), "hello wo[cite]rld", "hello wo[cite]rld new text"),
            ((6, 6), "hello [cite] world", "hello [cite] new text world"),
            ((0, 5), "hello there hello world", "hello there hello new text world"),
            ((0, 5), "hello hello world", "hello hello new text world"),
        ] {
            let captured = draft("hello world", start, end);
            let result = resolve_commit(&captured, Some(&draft(current, 0, 0)), "new text", "en-US");
            assert_eq!(committed(result), expected, "{current}");
        }
    }

    #[test]
    fn every_citation_inserted_while_recording_stays() {
        let captured = draft("[todo", 0, 1);
        let current = "[A](t3-citation://v1/a)[todo[B](t3-citation://v1/b)";
        let result = resolve_commit(&captured, Some(&draft(current, 0, 0)), "spoken", "en-US");
        assert_eq!(committed(result), format!("{current} spoken"));
    }

    #[test]
    fn an_emoji_changed_while_recording_stays_whole() {
        let captured = draft("🔔", 0, 0);
        let result = resolve_commit(&captured, Some(&draft("🤔", 0, 0)), "hello", "en-US");
        assert_eq!(committed(result), "🤔hello");
    }

    #[test]
    fn a_missing_or_other_draft_gets_nothing() {
        let captured = draft("", 0, 0);
        assert_eq!(resolve_commit(&captured, None, "text", "en-US"), Commit::Stale);
        let mut other = draft("", 0, 0);
        other.owner_key = "other".into();
        assert_eq!(resolve_commit(&captured, Some(&other), "text", "en-US"), Commit::Stale);
        assert_eq!(resolve_commit(&captured, Some(&captured), "  ", "en-US"), Commit::Empty);
    }
}
