//! `ProviderInstanceIcon` as the Welcome page draws it: each agent's own logo in its own colors
//! (`components/Icons.tsx` and the provider packages' `icon`), and `AgentLogoStack`'s
//! `grayscale opacity-60` preview. GPUI's `svg()` paints one color through a mask, so these are
//! rasterized as whole SVG documents instead, at the window's scale.

use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

const GROK_0: &str = "M9.26905 15.284L17.2479 9.36086C17.6391 9.07047 18.1981 9.18374 18.3845 9.63478C19.3655 12.0135 18.9272 14.8721 16.9755 16.8349C15.0238 18.7976 12.3082 19.228 9.8261 18.2477L7.1146 19.5102C11.0037 22.1834 15.7263 21.5223 18.6774 18.5525C21.0182 16.1985 21.7432 12.9897 21.0653 10.0961L21.0714 10.1023C20.0884 5.85143 21.3131 4.15233 23.8218 0.677913C23.8812 0.595532 23.9406 0.513151 24 0.428711L20.6987 3.74866V3.73836L9.267 15.2861";
const GROK_1: &str = "M7.62249 16.7237C4.83113 14.0422 5.3124 9.89222 7.69417 7.49905C9.45541 5.72786 12.341 5.00497 14.86 6.06768L17.5653 4.81138C17.0779 4.45714 16.4533 4.07613 15.7365 3.80839C12.4966 2.46764 8.6178 3.13492 5.98413 5.78141C3.45081 8.32904 2.65415 12.2463 4.02219 15.5889C5.04412 18.0871 3.36889 19.8541 1.68137 21.6377C1.08337 22.2699 0.483318 22.9022 0 23.5716L7.62045 16.7257";
const MUSE_0: &str = "m31.06,125.96c0,10.98 2.41,19.41 5.56,24.51 4.13,6.68 10.29,9.51 16.57,9.51 8.1,0 15.51-2.01 29.79-21.76 11.44-15.83 24.92-38.05 33.99-51.98l15.36-23.6c10.67-16.39 23.02-34.61 37.18-46.96 11.56-10.08 24.03-15.68 36.58-15.68 21.07,0 41.14,12.21 56.5,35.11 16.81,25.08 24.97,56.67 24.97,89.27 0,19.38-3.82,33.62-10.32,44.87-6.28,10.88-18.52,21.75-39.11,21.75l0-31.02c17.63,0 22.03-16.2 22.03-34.74 0-26.42-6.16-55.74-19.73-76.69-9.63-14.86-22.11-23.94-35.84-23.94-14.85,0-26.8,11.2-40.23,31.17-7.14,10.61-14.47,23.54-22.7,38.13l-9.06,16.05c-18.2,32.27-22.81,39.62-31.91,51.75-15.95,21.24-29.57,29.29-47.5,29.29-21.27,0-34.72-9.21-43.05-23.09-6.8-11.31-10.14-26.15-10.14-43.06z";
const MUSE_1: &str = "m24.49,37.3c14.24-21.95 34.79-37.3 58.36-37.3 13.65,0 27.22,4.04 41.39,15.61 15.5,12.65 32.02,33.48 52.63,67.81l7.39,12.32c17.84,29.72 27.99,45.01 33.93,52.22 7.64,9.26 12.99,12.02 19.94,12.02 17.63,0 22.03-16.2 22.03-34.74l27.4-.86c0,19.38-3.82,33.62-10.32,44.87-6.28,10.88-18.52,21.75-39.11,21.75-12.8,0-24.14-2.78-36.68-14.61-9.64-9.08-20.91-25.21-29.58-39.71l-25.79-43.08c-12.94-21.62-24.81-37.74-31.68-45.04-7.39-7.85-16.89-17.33-32.05-17.33-12.27,0-22.69,8.61-31.41,21.78z";
const MUSE_2: &str = "m82.35,31.23c-12.27,0-22.69,8.61-31.41,21.78-12.33,18.61-19.88,46.33-19.88,72.95 0,10.98 2.41,19.41 5.56,24.51l-26.48,17.44c-6.8-11.31-10.14-26.15-10.14-43.06 0-30.75 8.44-62.8 24.49-87.55 14.24-21.95 34.79-37.3 58.36-37.3z";
const FX_0: &str = "M237.89 0C243.18 0 249.38 1.42 253.03 3.07L255.09 4.01L250.08 18.63L247.68 17.75C244.9 16.72 241.94 15.8 238.49 15.8C234.98 15.8 232.79 16.56 231.08 18.32C229.23 20.23 227.63 23.64 226.23 29.76L226.23 29.76L226.23 29.76L225.14 34.85H241.67L260.43 34.95L260.69 34.95L260.84 35.17L278.85 61.63L296.74 34.95H320.87L291.68 76.74L322.1 119.75H299.33L299.18 119.55L241.14 40.48L239.35 49.4H222.07L205.69 127.21C203.93 135.71 201.19 142.84 196.78 147.87C192.27 153.01 186.2 155.75 178.34 155.75C174.18 155.75 170.75 155.11 167.91 154.11L166.24 153.52V137.18L166.9 137.4L169.53 138.28C172.18 139.16 174.41 139.8 177.14 139.8C178.53 139.8 179.7 139.53 180.73 138.98C181.76 138.43 182.68 137.6 183.52 136.44C185.3 133.99 186.72 130.13 187.9 124.67L203.76 49.4H189.87L191.76 39.44L192.04 39.35L206.82 34.47L208.15 28.64C210.52 18.21 213.77 10.94 218.71 6.32C223.74 1.61 230.13 0 237.89 0ZM273.99 99.08L260.07 120.25H234.54L261 82.02L273.99 99.08Z";
const PI_0: &str = "M165.29 165.29H517.36V400H400V517.36H282.65V634.72H165.29ZM282.65 282.65V400H400V282.65Z";
const PI_1: &str = "M517.36 400H634.72V634.72H517.36Z";

fn hex(color: Hsla) -> String {
    let rgba = color.to_rgb();
    format!(
        "#{:02x}{:02x}{:02x}",
        (rgba.r * 255.).round() as u8,
        (rgba.g * 255.).round() as u8,
        (rgba.b * 255.).round() as u8
    )
}

/// A provider package's icon: its `viewBox`, the fill for this appearance, and the paths.
fn package(view_box: &str, fill: &str, paths: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}" fill="{fill}">{paths}</svg>"#)
}

fn path(d: &str) -> String {
    format!(r#"<path d="{d}"/>"#)
}

/// A bundled logo (`assets/icons`) with `fill` set on its root, where its paths inherit it.
fn bundled(name: &str, fill: Option<&str>, cx: &App) -> Option<String> {
    let bytes = cx.asset_source().load(&format!("app-icons/{name}.svg")).ok()??;
    let text = String::from_utf8(bytes.into_owned()).ok()?;
    Some(match fill {
        Some(fill) => text.replacen("<svg ", &format!(r#"<svg fill="{fill}" "#), 1),
        None => text,
    })
}

/// The logo's SVG document, or `None` for a driver that shows initials.
fn document(driver: &str, muted: Hsla, cx: &App) -> Option<String> {
    let dark = cx.theme().is_dark();
    let pick = |light: &'static str, dark_fill: &'static str| if dark { dark_fill } else { light };
    match driver {
        // `fill-current`: the row icon's muted color.
        "codex" | "openai" => bundled("OpenAI", Some(&hex(muted)), cx),
        "claudeAgent" => bundled("ClaudeAI", Some("#d97757"), cx),
        "acpRegistry" => bundled("ACPRegistryIcon", Some(pick("#000000", "#ffffff")), cx),
        "cursor" => bundled("CursorIcon", Some(pick("#26251E", "#EDECEC")), cx),
        "antigravity" | "kiro" => bundled(
            if driver == "kiro" { "KiroIcon" } else { "AntigravityIcon" },
            None,
            cx,
        ),
        "grok" => Some(package("0 0 24 24", pick("#0F0F0F", "#F5F5F5"), &(path(GROK_0) + &path(GROK_1)))),
        "fx" => Some(package("166.241 0 155.861 156", pick("#0F0F0F", "#F5F5F5"), &path(FX_0))),
        "pi" => Some(package(
            "165.29 165.29 469.43 469.43",
            pick("#0F0F0F", "#F5F5F5"),
            &format!(r#"<path d="{PI_0}" fill-rule="evenodd"/>{}"#, path(PI_1)),
        )),
        "opencode" => Some(package(
            "0 0 32 40",
            pick("#211E1E", "#F1ECEC"),
            &format!(
                r#"<path d="M24 32H8V16H24V32Z" fill="{}"/><path d="M24 8H8V32H24V8ZM32 40H0V0H32V40Z"/>"#,
                pick("#CFCECD", "#4B4646")
            ),
        )),
        "muse" => Some(package(
            "0 0 287.56 191",
            "#0081fb",
            &format!(
                r##"<defs><linearGradient id="m1" x1="61" y1="117" x2="259" y2="127" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#0064e1"/><stop offset="0.4" stop-color="#0064e1"/><stop offset="0.83" stop-color="#0073ee"/><stop offset="1" stop-color="#0082fb"/></linearGradient><linearGradient id="m2" x1="45" y1="139" x2="45" y2="66" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#0082fb"/><stop offset="1" stop-color="#0064e0"/></linearGradient></defs>{}<path d="{MUSE_1}" fill="url(#m1)"/><path d="{MUSE_2}" fill="url(#m2)"/>"##,
                path(MUSE_0)
            ),
        )),
        _ => None,
    }
}

thread_local! {
    static CACHE: RefCell<HashMap<(String, u32, bool), Arc<Image>>> = RefCell::new(HashMap::new());
}

/// The logo nested in a `size`-px document at the window's scale, faded to gray for the preview.
fn image(document: &str, size: f32, gray: bool, scale: f32) -> Arc<Image> {
    let key = (document.to_owned(), (size * scale * 100.) as u32, gray);
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let px = (size * scale).round();
                let inner = document.replacen("<svg ", &format!(r#"<svg width="{px}" height="{px}" "#), 1);
                let (defs, open) = if gray {
                    (
                        r#"<defs><filter id="gray" x="0" y="0" width="1" height="1"><feColorMatrix type="saturate" values="0"/></filter></defs>"#,
                        r#"<g filter="url(#gray)" opacity="0.6">"#,
                    )
                } else {
                    ("", "<g>")
                };
                let svg = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{px}" height="{px}" viewBox="0 0 {px} {px}">{defs}{open}{inner}</g></svg>"#
                );
                Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
            })
            .clone()
    })
}

/// `providerInstanceInitials`.
fn initials(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' || c == '’' { c } else { ' ' })
        .collect();
    let mut words: Vec<String> = cleaned
        .split_whitespace()
        .map(|w| w.trim_matches(['\'', '’']).to_owned())
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() == 1 {
        let mut split = String::new();
        let mut previous: Option<char> = None;
        for c in words[0].chars() {
            if c.is_uppercase() && previous.is_some_and(char::is_lowercase) {
                split.push(' ');
            }
            split.push(c);
            previous = Some(c);
        }
        words = split.split_whitespace().map(str::to_owned).collect();
    }
    match words.as_slice() {
        [] => String::new(),
        [one] => one.chars().take(2).collect::<String>().to_uppercase(),
        [first, .., last] => [first, last]
            .iter()
            .filter_map(|w| w.chars().next())
            .collect::<String>()
            .to_uppercase(),
    }
}

/// An agent's logo at `size`, or its initials (`text-3xs font-semibold`) when it has none.
pub fn agent_icon(driver: &str, name: &str, size: f32, gray: bool, window: &Window, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    match document(driver, muted, cx) {
        Some(document) => img(image(&document, size, gray, window.scale_factor()))
            .size(px(size))
            .flex_none()
            .into_any_element(),
        None => div()
            .text_size(px(8.))
            .line_height(px(8.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if gray { muted.opacity(0.6) } else { muted })
            .child(initials(name))
            .into_any_element(),
    }
}

/// The OpenAI mark in one color, as `CodexWelcomeCard` (`fill-foreground`) and the ChatGPT
/// button (`currentColor`) draw it.
pub fn agent_icon_fill(driver: &str, color: Hsla, size: f32, window: &Window, cx: &App) -> AnyElement {
    let name = if driver == "codex" { "OpenAI" } else { driver };
    match bundled(name, Some(&hex(color)), cx) {
        Some(document) => img(image(&document, size, false, window.scale_factor()))
            .size(px(size))
            .flex_none()
            .into_any_element(),
        None => div().size(px(size)).into_any_element(),
    }
}

/// `ui/checkbox.tsx`'s check and dash glyphs (`strokeWidth="3"`), which Lucide's `check` is not.
pub fn checkbox_glyph(indeterminate: bool, color: Hsla, window: &Window) -> AnyElement {
    let d = if indeterminate {
        "M5.252 12h13.496"
    } else {
        "M5.252 12.7 10.2 18.63 18.748 5.37"
    };
    let document = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="{}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="{d}"/></svg>"#,
        hex(color)
    );
    img(image(&document, 12., false, window.scale_factor()))
        .size(px(12.))
        .flex_none()
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::initials;

    #[test]
    fn initials_follow_the_web() {
        assert_eq!(initials("Codex (hub)"), "CH");
        assert_eq!(initials("ClaudeProx"), "CP");
        assert_eq!(initials("Theo's Codex"), "TC");
        assert_eq!(initials("fx"), "FX");
    }
}
