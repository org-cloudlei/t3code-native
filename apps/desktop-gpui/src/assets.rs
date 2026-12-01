use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

// Lucide icons as the web draws them, and the web's file-type icons; see `build.rs`.
include!(concat!(env!("OUT_DIR"), "/lucide.rs"));

/// Logos rendered from `apps/web/src/components/Icons.tsx`, and `SnapShotIcon` from
/// `settings/SettingsSidebarNav.tsx`.
const LOGOS: &[(&str, &[u8])] = &[
    // `PreviewUnreachable`'s `ErrorIcon`.
    (
        "app-icons/PreviewError.svg",
        include_bytes!("../assets/icons/PreviewError.svg"),
    ),
    // `ScreenRotationIcon` and `BrowserViewportResizeHandles`' corner grips.
    (
        "app-icons/ScreenRotation.svg",
        include_bytes!("../assets/icons/ScreenRotation.svg"),
    ),
    // `DeviceDuoGlyph`'s closed and open poses, on the Android fold controls.
    (
        "app-icons/DeviceFoldClosed.svg",
        include_bytes!("../assets/icons/DeviceFoldClosed.svg"),
    ),
    (
        "app-icons/DeviceFoldOpen.svg",
        include_bytes!("../assets/icons/DeviceFoldOpen.svg"),
    ),
    (
        "app-icons/ResizeCorner.svg",
        include_bytes!("../assets/icons/ResizeCorner.svg"),
    ),
    (
        "app-icons/ResizeCornerMirrored.svg",
        include_bytes!("../assets/icons/ResizeCornerMirrored.svg"),
    ),
    // The annotation overlay's adjust and aspect-ratio buttons (`PickPreload.ts`).
    (
        "app-icons/AnnotationAdjust.svg",
        include_bytes!("../assets/icons/AnnotationAdjust.svg"),
    ),
    (
        "app-icons/AnnotationAspectLocked.svg",
        include_bytes!("../assets/icons/AnnotationAspectLocked.svg"),
    ),
    (
        "app-icons/AnnotationAspectUnlocked.svg",
        include_bytes!("../assets/icons/AnnotationAspectUnlocked.svg"),
    ),
    (
        "app-icons/OpenAI.svg",
        include_bytes!("../assets/icons/OpenAI.svg"),
    ),
    (
        "app-icons/ClaudeAI.svg",
        include_bytes!("../assets/icons/ClaudeAI.svg"),
    ),
    (
        "app-icons/CursorIcon.svg",
        include_bytes!("../assets/icons/CursorIcon.svg"),
    ),
    (
        "app-icons/KiroIcon.svg",
        include_bytes!("../assets/icons/KiroIcon.svg"),
    ),
    (
        "app-icons/AntigravityIcon.svg",
        include_bytes!("../assets/icons/AntigravityIcon.svg"),
    ),
    (
        "app-icons/ACPRegistryIcon.svg",
        include_bytes!("../assets/icons/ACPRegistryIcon.svg"),
    ),
    (
        "app-icons/AnthropicIcon.svg",
        include_bytes!("../assets/icons/AnthropicIcon.svg"),
    ),
    (
        "app-icons/OpenRouterIcon.svg",
        include_bytes!("../assets/icons/OpenRouterIcon.svg"),
    ),
    (
        "app-icons/OllamaIcon.svg",
        include_bytes!("../assets/icons/OllamaIcon.svg"),
    ),
    (
        "app-icons/VisualStudioCode.svg",
        include_bytes!("../assets/icons/VisualStudioCode.svg"),
    ),
    (
        "app-icons/Zed.svg",
        include_bytes!("../assets/icons/Zed.svg"),
    ),
    (
        "app-icons/SendArrow.svg",
        include_bytes!("../assets/icons/SendArrow.svg"),
    ),
    (
        "app-icons/T3Wordmark.svg",
        include_bytes!("../assets/icons/T3Wordmark.svg"),
    ),
    // Lucide `star`, `zap` and `play` with `fill-current`, which a stroked icon cannot take on.
    (
        "app-icons/PlayFilled.svg",
        include_bytes!("../assets/icons/PlayFilled.svg"),
    ),
    (
        "app-icons/StarFilled.svg",
        include_bytes!("../assets/icons/StarFilled.svg"),
    ),
    (
        "app-icons/ZapFilled.svg",
        include_bytes!("../assets/icons/ZapFilled.svg"),
    ),
    (
        "app-icons/SnapShot.svg",
        include_bytes!("../assets/icons/SnapShot.svg"),
    ),
    // `MacScreenRecordingIcon` and `MacAccessibilityIcon`'s white marks; the tile is drawn.
    (
        "app-icons/MacScreenRecordingGlyph.svg",
        include_bytes!("../assets/icons/MacScreenRecordingGlyph.svg"),
    ),
    (
        "app-icons/MacAccessibilityGlyph.svg",
        include_bytes!("../assets/icons/MacAccessibilityGlyph.svg"),
    ),
    // The theme editor's resize corner (`ThemeEditorPanel.tsx`).
    (
        "app-icons/ResizeCorner.svg",
        include_bytes!("../assets/icons/ResizeCorner.svg"),
    ),
    // The GitHub and GitLab marks (`packages/source-control-*/src/shared/icon.ts`).
    (
        "app-icons/GitHub.svg",
        include_bytes!("../assets/icons/GitHub.svg"),
    ),
    (
        "app-icons/GitLab.svg",
        include_bytes!("../assets/icons/GitLab.svg"),
    ),
    // `EnvironmentMachineIcon`'s glyphs that Lucide lacks.
    (
        "app-icons/Linux.svg",
        include_bytes!("../assets/icons/Linux.svg"),
    ),
    (
        "app-icons/MacMini.svg",
        include_bytes!("../assets/icons/MacMini.svg"),
    ),
    (
        "app-icons/MacStudio.svg",
        include_bytes!("../assets/icons/MacStudio.svg"),
    ),
    // `AppleIcon` and `AndroidIcon`, on About's mobile app buttons.
    (
        "app-icons/Apple.svg",
        include_bytes!("../assets/icons/Apple.svg"),
    ),
    (
        "app-icons/Android.svg",
        include_bytes!("../assets/icons/Android.svg"),
    ),
    // `SKILL_CHIP_ICON_SVG`: Lucide `box` at the chip's 1.85 stroke.
    (
        "app-icons/SkillChip.svg",
        include_bytes!("../assets/icons/SkillChip.svg"),
    ),
    // `OnePasswordIcon`, on secret source pickers.
    (
        "app-icons/OnePassword.svg",
        include_bytes!("../assets/icons/OnePassword.svg"),
    ),
    // `LinearIcon` and `JiraIcon`, on Settings' issue trackers.
    (
        "app-icons/LinearIcon.svg",
        include_bytes!("../assets/icons/LinearIcon.svg"),
    ),
    (
        "app-icons/JiraIcon.svg",
        include_bytes!("../assets/icons/JiraIcon.svg"),
    ),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = LOGOS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some((_, bytes)) = LUCIDE
            .iter()
            .chain(FILE_ICONS)
            .find(|(name, _)| *name == path)
        {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some((_, bytes)) = crate::ui::markdown::ICONS
            .iter()
            .find(|(name, _)| *name == path)
        {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(svg) = crate::ui::settings::icon_picker::svg(path) {
            return Ok(Some(Cow::Owned(svg.into_bytes())));
        }
        // gpui-kit's own icons (inside its widgets) get the web's lighter stroke too.
        Ok(gpui_kit::assets::Assets
            .load(path)?
            .map(|bytes| match std::str::from_utf8(&bytes) {
                Ok(svg) if svg.contains("stroke-width=\"2\"") => Cow::Owned(
                    svg.replace("stroke-width=\"2\"", "stroke-width=\"1.75\"")
                        .into_bytes(),
                ),
                _ => bytes,
            }))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(
            LUCIDE
                .iter()
                .chain(FILE_ICONS)
                .map(|(name, _)| SharedString::from(*name))
                .filter(|name| name.starts_with(path)),
        );
        paths.extend(
            crate::ui::markdown::ICONS
                .iter()
                .map(|(name, _)| SharedString::from(*name))
                .filter(|name| name.starts_with(path)),
        );
        paths.extend(
            LOGOS
                .iter()
                .map(|(name, _)| SharedString::from(*name))
                .filter(|name| name.starts_with(path)),
        );
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

pub const FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
];
