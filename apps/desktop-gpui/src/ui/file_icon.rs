//! `PierreEntryIcon.tsx`: the file-type icon beside a path, resolved as `pierre-icons.ts` does over
//! @pierre/trees' complete set. The svgs and tables come from `scripts/sync-file-icons.mjs`.

use super::widgets::lucide;
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

include!("../../assets/file-icons/rules.rs");

fn lookup(table: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// `getExtensionCandidates`: every dotted suffix of the lowercased name, longest first.
fn extension_candidates(name: &str) -> Vec<String> {
    let lower = name.to_lowercase();
    let segments: Vec<&str> = lower.split('.').collect();
    (1..segments.len())
        .map(|i| segments[i..].join("."))
        .collect()
}

/// The icon file under `file-icons/` and the token that colors it (`resolvePierreIconForEntry`).
pub(crate) fn resolve(path: &str) -> (&'static str, Option<&'static str>) {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_lowercase();
    if let Some(file) = lookup(T3_BY_FILE_NAME, &lower) {
        return (file, None);
    }
    let candidates = extension_candidates(name);
    for extension in &candidates {
        if let Some(file) = lookup(T3_BY_EXTENSION, extension) {
            // The web names the image token for HEIC, which the table maps without one.
            return (file, (file == "image").then_some("image"));
        }
    }
    let token = lookup(BUILT_IN_BY_FILE_NAME, &lower)
        .or_else(|| {
            candidates.iter().find_map(|extension| {
                lookup(COMPLETE_OVERRIDES, extension)
                    .or_else(|| lookup(BUILT_IN_BY_EXTENSION, extension))
            })
        })
        .unwrap_or("default");
    (token, Some(token))
}

fn color(file: &str, token: Option<&str>, dark: bool) -> Hsla {
    let pick = |(_, light, dark_color): &(&str, u32, u32)| -> Hsla {
        rgb(if dark { *dark_color } else { *light }).into()
    };
    if let Some(own) = ICON_FILE_COLORS.iter().find(|(name, _, _)| *name == file) {
        return pick(own);
    }
    let token = token.unwrap_or("default");
    TOKEN_COLORS
        .iter()
        .find(|(name, _, _)| *name == token)
        .or_else(|| TOKEN_COLORS.iter().find(|(name, _, _)| *name == "default"))
        .map(pick)
        .unwrap_or_else(|| rgb(0x84848a).into())
}

/// A 16px icon for a workspace entry; folders get lucide's folder in `text-icon-muted`.
pub fn file_icon(path: &str, directory: bool, cx: &App) -> AnyElement {
    file_icon_sized(path, directory, 16., cx)
}

/// `file_icon` at another size, like a panel tab's 12px `PierreEntryIcon`.
pub fn file_icon_sized(path: &str, directory: bool, size: f32, cx: &App) -> AnyElement {
    if directory {
        return lucide(Lucide::Folder)
            .size(px(size))
            .flex_none()
            .text_color(theme::extra(cx).icon_muted)
            .into_any_element();
    }
    let (file, token) = resolve(path);
    svg()
        .path(SharedString::from(format!("file-icons/{file}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color(file, token, cx.theme().is_dark()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{color, resolve};
    use gpui_kit::rgb;

    #[test]
    fn resolves_like_pierre() {
        assert_eq!(resolve("README.md"), ("markdown", Some("markdown")));
        assert_eq!(resolve("src/math.ts"), ("typescript", Some("typescript")));
        assert_eq!(resolve("src/App.tsx"), ("react", Some("react")));
        assert_eq!(resolve("a/math.test.ts"), ("t3-typescript-test", None));
        assert_eq!(resolve("package.json"), ("npm", None));
        assert_eq!(resolve("Dockerfile"), ("docker", Some("docker")));
        assert_eq!(resolve("notes.pdf"), ("t3-pdf", None));
        assert_eq!(resolve("LICENSE"), ("default", Some("default")));
        assert_eq!(resolve("photo.HEIC"), ("image", Some("image")));
    }

    #[test]
    fn colors_follow_the_token_or_the_symbol() {
        assert_eq!(
            color("typescript", Some("typescript"), false),
            rgb(0x1a85d4).into()
        );
        assert_eq!(color("npm", None, false), rgb(0x84848a).into());
        assert_eq!(color("t3-pdf", None, true), rgb(0xff6762).into());
    }
}
