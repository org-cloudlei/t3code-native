//! Settings helpers for the web's `<T>` messages that `crate::i18n` leaves to its callers.

/// A rich message as runs of plain text (`false`) and element text (`true`), in order. `{i}`
/// reads `values[i - 1]`, and adjacent plain runs merge so a sentence wraps as one.
pub fn rich_runs(key: &str, values: &[&str]) -> Vec<(String, bool)> {
    use crate::i18n::Rich;
    fn flatten(parts: &[Rich], values: &[&str], out: &mut String) {
        for part in parts {
            match part {
                Rich::Text(text) => out.push_str(text),
                Rich::Value(index) => {
                    let value = (*index as usize).checked_sub(1).and_then(|i| values.get(i));
                    out.push_str(value.copied().unwrap_or_default());
                }
                Rich::Element { children, .. } => flatten(children, values, out),
            }
        }
    }
    let mut runs: Vec<(String, bool)> = Vec::new();
    for part in crate::i18n::t_parts(key) {
        let element = matches!(part, Rich::Element { .. });
        let mut text = String::new();
        flatten(std::slice::from_ref(&part), values, &mut text);
        match runs.last_mut() {
            Some((last, false)) if !element => last.push_str(&text),
            _ => runs.push((text, element)),
        }
    }
    runs
}

/// The confirm dialog's buttons (`ConfirmDialogHost`), Confirm first.
pub fn confirm_answers() -> [gpui_kit::PromptButton; 2] {
    [
        gpui_kit::PromptButton::new(crate::i18n::t_jsx("Confirm")),
        gpui_kit::PromptButton::cancel(crate::i18n::t_jsx("Cancel")),
    ]
}
