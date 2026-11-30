use super::color::{Css, canonical, parse};
use super::palette::{self, Appearance, Selection};

fn hex(css: Css) -> String {
    let alpha = (css.a * 100.).round() as u32;
    if alpha == 100 {
        css.hex()
    } else {
        format!("{}@{alpha}", css.hex())
    }
}

/// Chromium converts OKLCH in single precision, so a channel that lands on .5 can round either
/// way: compare painted colors to one 8-bit step.
fn near(css: Css, expected: &str) -> bool {
    let (color, alpha) = expected.split_once('@').unwrap_or((expected, "100"));
    let want = u32::from_str_radix(&color[1..], 16).unwrap();
    let got = u32::from_str_radix(&css.hex()[1..], 16).unwrap();
    let channel = |v: u32, shift: u32| ((v >> shift) & 0xff) as i32;
    [16, 8, 0]
        .iter()
        .all(|&shift| (channel(want, shift) - channel(got, shift)).abs() <= 1)
        && (css.a * 100.).round() as u32 == alpha.parse::<u32>().unwrap()
}

fn standard(dark: bool) -> palette::Tokens {
    palette::tokens(None, Appearance::of(dark))
}

/// The values `theme.rs` hard-coded before the engine (tuned against Electron). Each row is
/// (token, light, dark); the derived tokens match them exactly, within one 8-bit step where
/// noted.
#[test]
fn t3_code_tokens_match_the_previous_hand_tuned_values() {
    for dark in [false, true] {
        let t = standard(dark);
        let s = t.app_sidebar;
        let rows: [(&str, Css, &str, &str); 31] = [
            ("background", t.background, "#fcfcfc", "#000000"),
            ("foreground", t.foreground, "#18181b", "#f5f5f5"),
            ("popover", t.popover, "#ffffff", "#111111"),
            ("primary", t.primary, "#1b4ed8", "#346bf1"),
            ("secondary", t.secondary, "#fafafa", "#ffffff@3"),
            (
                "secondary_foreground",
                t.secondary_foreground,
                "#27272a",
                "#f5f5f5",
            ),
            ("muted", t.muted, "#fafafa", "#ffffff@3"),
            ("muted_foreground", t.muted_foreground, "#71717b", "#a1a1a1"),
            ("accent", t.accent, "#f4f4f5", "#ffffff@4"),
            (
                "accent_foreground",
                t.accent_foreground,
                "#18181b",
                "#f5f5f5",
            ),
            ("border", t.border, "#e4e4e7", "#ffffff@8"),
            ("input", t.input, "#d4d4d8", "#ffffff@11"),
            ("sidebar", s.bg, "#fafafa", "#000000"),
            ("sidebar_foreground", s.foreground, "#18181b", "#f1f3f7"),
            ("sidebar_border", s.border, "#e4e4e7", "#ffffff@8"),
            ("sidebar_accent", s.row_active, "#ffffff", "#1a1b1b"),
            ("link", t.info_foreground, "#1447e6", "#51a2ff"),
            ("message_surface", t.message_surface, "#ebebed", "#1e1e1e"),
            ("icon_muted", t.icon_muted, "#71717b", "#a1a1a1"),
            // Was #868690; the dump's `color(srgb 0.523513 0.523558 0.558312)` is #85868e.
            ("sidebar_icon", t.sidebar_icon, "#85868e", "#8b8b8b"),
            ("indigo", t.indigo, "#4f39f6", "#a3b3ff"),
            (
                "secondary_label",
                t.sidebar_secondary_label,
                "#71717b",
                "#8f8f8f",
            ),
            ("row_hover", s.row_hover, "#fcfcfc", "#131314"),
            ("row_selected", s.row_selected, "#ffffff", "#111111"),
            // The open thread's row; `thread-t3-code-dark.dump` paints it
            // `color(srgb 0.945098 0.952941 0.968627 / 0.11)` over the black sidebar.
            ("row_active", s.row_active, "#ffffff", "#1a1b1b"),
            ("sidebar_muted", s.muted_foreground, "#71717b", "#a3a3a3"),
            (
                "composer_outline",
                t.composer_outline,
                "#000000@8",
                "#ffffff@5",
            ),
            ("info_foreground", t.info_foreground, "#1447e6", "#51a2ff"),
            (
                "success_foreground",
                t.success_foreground,
                "#007a55",
                "#00d492",
            ),
            (
                "warning_foreground",
                t.warning_foreground,
                "#bb4d00",
                "#ffb900",
            ),
            ("error_foreground", t.error_foreground, "#c10007", "#ff6467"),
        ];
        for (name, value, light, dark_value) in rows {
            let expected = if dark { dark_value } else { light };
            let mode = if dark { "dark" } else { "light" };
            // Chromium's compositing rounds these mixes either way of .5.
            if matches!(name, "sidebar_icon" | "sidebar_accent" | "row_active") {
                assert!(near(value, expected), "{name} ({mode}): {}", hex(value));
            } else {
                assert_eq!(hex(value), expected, "{name} ({mode})");
            }
        }
        assert_eq!(
            hex(t.composer_glass.with_alpha(t.composer_glass.a * 0.8)),
            if dark { "#111111@80" } else { "#ffffff@80" }
        );
    }
}

/// Where the engine follows `index.css` and the old constants did not.
#[test]
fn t3_code_tokens_that_now_follow_the_css() {
    let light = standard(false);
    let dark = standard(true);
    assert_eq!(hex(light.warning), "#fe9a00");
    // `--error: color-mix(in srgb, red-500 90%, white)` (#fb4b53 matched no CSS).
    assert_eq!(hex(dark.error), "#fb414a");
    assert_eq!(hex(light.error), "#fb2c36");
    // `--secondary-label` resolves at `:root` to the muted foreground; #8f8f8f is the dark
    // app sidebar's own value, which stays on `sidebar_secondary_label`.
    assert_eq!(hex(dark.secondary_label), "#a1a1a1");
    // The settings navigation sits on `:root`'s sidebar hierarchy: the card, with `--muted`
    // rows (measured #111111 and #181818 in `settings-t3-code-dark.png`).
    assert_eq!(hex(dark.nav.bg), "#111111");
    assert_eq!(hex(dark.nav.row_selected), "#181818");
    assert_eq!(hex(light.nav.row_selected), "#ffffff");
}

fn builtin(id: &str) -> &'static palette::Definition {
    palette::find(&[], id).unwrap()
}

fn themed(id: &str, dark: bool) -> palette::Tokens {
    palette::tokens(Some(builtin(id)), Appearance::of(dark))
}

/// Computed colors from the Electron dumps (`ref/thread-*.dump`, `ref/settings-*.png`), as
/// Chromium paints them.
#[test]
fn builtin_tokens_match_electron() {
    let p = |value: &str| parse(value).unwrap().painted();
    let chat = themed("t3-chat", false);
    // The sidebar's `text-sidebar-foreground`, a selected row, its title (`--foreground`) and
    // its metadata (`--sidebar-muted-foreground`), and the status icons (`--muted-foreground`).
    assert_eq!(
        hex(chat.app_sidebar.foreground),
        hex(p("oklab(0.396296 0.00658818 -0.0242552)"))
    );
    assert_eq!(
        hex(chat.app_sidebar.row_selected),
        hex(p("oklch(0.978851 0.001321 106.424)"))
    );
    assert_eq!(
        hex(chat.sidebar_text),
        hex(p("oklab(0.325698 0.0951597 -0.06654)"))
    );
    assert_eq!(
        hex(chat.app_sidebar.muted_foreground),
        hex(p("oklab(0.494754 0.190072 -0.0181544)"))
    );
    assert_eq!(
        hex(chat.muted_foreground),
        hex(p("oklab(0.428932 0.163128 -0.0161902)"))
    );
    // `--sidebar-icon-color`: `color(srgb 0.715642 0.205754 0.490231)`.
    assert!(
        near(chat.sidebar_icon, "#b6347d"),
        "{}",
        hex(chat.sidebar_icon)
    );
    // The canvas, inline code on T3 Chat light (`--message-surface`, `--message-foreground`).
    assert_eq!(
        hex(chat.background),
        hex(p("oklch(0.982446 0.010114 325.653)"))
    );
    assert_eq!(
        hex(chat.inline_code_bg),
        hex(p("oklch(0.926746 0.037898 332.6)"))
    );
    assert_eq!(
        hex(chat.inline_code_fg),
        hex(p("oklab(0.354591 0.0570529 -0.0741704)"))
    );
    // The code block's header: `color(srgb 0.403891 0.235319 0.545134 / 0.72)`.
    assert!(
        near(chat.code_block_header, "#673c8b@72"),
        "{}",
        hex(chat.code_block_header)
    );
    // The pressed wrap toggle: `--secondary` / `--secondary-foreground`.
    assert_eq!(
        hex(chat.secondary),
        hex(p("oklch(0.869588 0.06751 334.899)"))
    );
    assert_eq!(
        hex(chat.secondary_foreground),
        hex(p("oklab(0.444777 0.109546 -0.077279)"))
    );

    // The open thread's row (`--sidebar-row-active`) in `thread-grove-dark.dump`.
    let grove = themed("grove", true);
    assert_eq!(
        hex(grove.app_sidebar.row_active),
        hex(p("oklch(0.41688 0.056069 159.165)"))
    );
    assert_eq!(
        hex(grove.background),
        hex(p("oklch(0.260865 0.02152 162.75)"))
    );
    assert_eq!(
        hex(grove.muted_foreground),
        hex(p("oklab(0.715427 -0.0107743 0.00162407)"))
    );
    assert_eq!(
        hex(grove.placeholder),
        hex(p("oklab(0.739243 -0.0016191 -0.00152177)"))
    );
    assert_eq!(
        hex(grove.foreground),
        hex(p("oklab(0.990339 0.00694335 -0.00474709)"))
    );
    // Settings navigation in `settings-grove-dark.png`: #21362b with a #325c46 selected row.
    assert!(near(grove.nav.bg, "#21362b"), "{}", hex(grove.nav.bg));
    assert!(
        near(grove.nav.row_selected, "#325c46"),
        "{}",
        hex(grove.nav.row_selected)
    );

    let chat_dark = themed("t3-chat", true);
    assert_eq!(
        hex(chat_dark.muted_foreground),
        hex(p("oklab(0.880303 0.0293774 -0.00915226)"))
    );
    // `settings-t3-chat-dark.png`: navigation #171018, selected row #261922.
    assert!(
        near(chat_dark.nav.bg, "#171018"),
        "{}",
        hex(chat_dark.nav.bg)
    );
    assert!(
        near(chat_dark.nav.row_selected, "#261922"),
        "{}",
        hex(chat_dark.nav.row_selected)
    );
    let chat_light = themed("t3-chat", false);
    assert!(
        near(chat_light.nav.bg, "#f2e1f4"),
        "{}",
        hex(chat_light.nav.bg)
    );
    assert!(
        near(chat_light.nav.row_selected, "#f8f8f7"),
        "{}",
        hex(chat_light.nav.row_selected)
    );
    let grove_light = themed("grove", false);
    assert!(
        near(grove_light.nav.row_selected, "#b2d2c3"),
        "{}",
        hex(grove_light.nav.row_selected)
    );
}

#[test]
fn every_builtin_has_both_appearances_and_artwork() {
    for definition in palette::builtin_definitions() {
        assert_eq!(definition.modes(), [Appearance::Light, Appearance::Dark]);
        assert!(definition.sidebar_artwork);
        for mode in [Appearance::Light, Appearance::Dark] {
            assert!(
                palette::stage_art(Some(definition), mode).is_some(),
                "{}",
                definition.id
            );
        }
    }
    let labels: Vec<_> = palette::builtin_definitions()
        .iter()
        .map(|d| d.label.as_str())
        .collect();
    assert_eq!(labels, ["T3 Chat", "Grove", "Ocean", "Ember", "Iris"]);
}

#[test]
fn selection_resolves_like_use_theme() {
    let resolve = |selection: Selection, system_dark: bool| {
        let (appearance, palette) = palette::resolve(&selection, system_dark, &[]);
        (appearance, palette.map(|p| p.id.as_str()))
    };
    let none = Selection {
        mode: None,
        theme: None,
        light: None,
        dark: None,
    };
    assert_eq!(resolve(none, true), (Appearance::Dark, None));
    let grove = Selection {
        theme: Some("grove"),
        ..none
    };
    assert_eq!(resolve(grove, false), (Appearance::Light, Some("grove")));
    // A dark half wins in dark mode only.
    let mixed = Selection {
        mode: Some(Appearance::Dark),
        dark: Some("t3-chat"),
        ..grove
    };
    assert_eq!(resolve(mixed, false), (Appearance::Dark, Some("t3-chat")));
    let mixed_light = Selection {
        mode: Some(Appearance::Light),
        ..mixed
    };
    assert_eq!(
        resolve(mixed_light, true),
        (Appearance::Light, Some("grove"))
    );
    // Legacy ids still resolve.
    let legacy = Selection {
        theme: Some("t3-ocean"),
        ..none
    };
    assert_eq!(resolve(legacy, false).1, Some("ocean"));
    // An unknown palette is the stock theme.
    let unknown = Selection {
        theme: Some("nope"),
        ..none
    };
    assert_eq!(resolve(unknown, false), (Appearance::Light, None));
}

#[test]
fn published_palettes_render_and_single_appearance_ones_keep_their_mode() {
    let themes = serde_json::json!([
        {"id": "dusk", "name": "Dusk", "appearance": "dark", "canvas": "#1a1625", "accent": "#c084fc"},
        {"id": "paper", "name": " Paper ", "appearance": "light", "colors": {"canvas": "#fbf7ef", "nope": "#000"}},
        {"id": "grove", "name": "Grove copy", "appearance": "light", "colors": {"canvas": "#fff"}},
        {"id": "empty", "name": "Empty", "appearance": "light", "colors": {"canvas": "var(--x)"}},
    ]);
    let published = palette::published_definitions(&themes);
    let ids: Vec<_> = published.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["dusk", "paper"]);
    assert_eq!(published[1].label, "Paper");
    assert_eq!(published[0].single_appearance(), Some(Appearance::Dark));
    assert!(!published[0].sidebar_artwork);
    assert_eq!(published[1].colors.canvas, canonical("#fbf7ef").unwrap());
    // A dark-only palette chosen as the whole theme keeps dark even in light mode.
    let selection = Selection {
        mode: Some(Appearance::Light),
        theme: Some("dusk"),
        light: None,
        dark: None,
    };
    let (appearance, definition) = palette::resolve(&selection, false, &published);
    assert_eq!(appearance, Appearance::Dark);
    assert_eq!(definition.map(|d| d.id.as_str()), Some("dusk"));
    assert!(palette::stage_art(definition, appearance).is_none());
}

/// `createVividThemeColors`, every role, against the web's generator run on the same seeds
/// (`oklch` components as `toCanonicalThemeColor` writes them).
#[test]
fn vivid_palettes_follow_the_web_generator() {
    let cases: [(&str, &str, &str, &str); 3] = [
        (
            "dark",
            "#1a1625",
            "#c084fc",
            "0.212479 0.029604 296.034,0.212479 0.029604 296.034,0.212479 0.029604 296.034,0.950256 0.029505 305.124,0.352479 0.070675 305.504,0.302479 0.050533 305.504,0.950256 0.029505 305.124,0.352479 0.062194 305.504,0.227479 0.038871 305.504,0.262479 0.038871 305.504,0.287479 0.038871 305.504,0.950256 0.029505 305.124,0.633279 0.027901 302.22,0.372479 0.061841 305.504,0.422479 0.070675 305.504,0.721685 0.176688 305.504,0.721685 0.176688 305.504,0.222003 0.03479 328.979,0.312479 0.088344 305.504,0.95 0.029832 305.504,0.272479 0.06 305.504,0.646457 0.041043 306.494,0.64162 0.03187 305.31,0.633279 0.027901 302.22,0.633279 0.027901 302.22,0.655108 0.221148 23.473,0.702184 0.189226 22.228,0.281781 0.055104 354.409,0.772406 0.172798 65.367,0.829017 0.171221 81.038,0.309044 0.035418 52.878,0.721685 0.176688 305.504,0.95 0.029832 305.504,0.352479 0.097179 305.504,0.342479 0.097179 305.504,0.95 0.029832 305.504,0.372479 0.106013 305.504,0.95 0.029832 305.504,0.782313 0.143526 355.416,0.222003 0.03479 328.979,0.841685 0.097885 355.504,0.247479 0.031097 305.504,0.950256 0.029505 305.124,0.433616 0.119353 305.74,0.990339 0.008411 325.64,0.613062 0.176798 305.479,0 0 0,0.257479 0.05442 305.504,0.95 0.029832 305.504,0.662265 0.037453 306.386,0.312479 0.058307 305.504,0.292479 0.07951 305.504,0.332479 0.097179 305.504,0.352479 0.106013 305.504,0.382479 0.070675 305.504,0.212479 0.029604 296.034,0.950256 0.029505 305.124,0.721685 0.176688 305.504,0.392479 0.097179 305.504,0.432479 0.038871 305.504,0.512479 0.038871 305.504",
        ),
        (
            "light",
            "#fbf7ef",
            "#2563eb",
            "0.977026 0.011414 84.578,0.977026 0.011414 84.578,0.977026 0.011414 84.578,0.200479 0.03502 261.357,0.877026 0.059902 262.881,0.927026 0.034861 262.881,0.200479 0.03502 261.357,0.887026 0.054816 262.881,0.962026 0.017902 262.881,0.927026 0.034861 262.881,0.902026 0.045 262.881,0.200479 0.03502 261.357,0.541473 0.011113 260.977,0.857026 0.07 262.881,0.817026 0.08 262.881,0.54615 0.215208 262.881,0.54615 0.215208 262.881,0.990339 0.008411 325.64,0.917026 0.039792 262.881,0.2 0.035 262.881,0.937026 0.029968 262.881,0.519438 0.030283 262.182,0.511252 0.03284 263.048,0.541473 0.011113 260.977,0.541473 0.011113 260.977,0.637823 0.237287 25.436,0.509494 0.208583 28.513,0.941689 0.023937 38.823,0.772406 0.172798 65.367,0.549154 0.156188 45.359,0.957785 0.028859 80.912,0.54615 0.215208 262.881,0.2 0.035 262.881,0.887026 0.054816 262.881,0.897026 0.049769 262.881,0.2 0.035 262.881,0.877026 0.059902 262.881,0.2 0.035 262.881,0.525714 0.193718 312.806,0.990339 0.008411 325.64,0.46615 0.193687 312.881,0.942026 0.027536 262.881,0.200479 0.03502 261.357,0.756305 0.121178 263.035,0.222003 0.03479 328.979,0.576965 0.179952 262.962,0 0 0,0.932026 0.032409 262.881,0.2 0.035 262.881,0.509853 0.031672 262.246,0.907026 0.044761 262.881,0.917026 0.039792 262.881,0.887026 0.054816 262.881,0.877026 0.059902 262.881,0.857026 0.070193 262.881,0.977026 0.011414 84.578,0.200479 0.03502 261.357,0.54615 0.215208 262.881,0.857026 0.070193 262.881,0.817026 0.045 262.881,0.757026 0.045 262.881",
        ),
        (
            "light",
            "oklch(0.97 0.01 80)",
            "#888",
            "0.96936 0.00962 72.662,0.96936 0.00962 72.662,0.96936 0.00962 72.662,0.200193 0 0,0.86936 0 0,0.91936 0.0104 72.662,0.200193 0 0,0.87936 0.0128 72.662,0.95436 0.008 72.662,0.91936 0.008 72.662,0.89436 0.008 72.662,0.200193 0 0,0.536101 0.004378 72.677,0.84936 0 0,0.80936 0 0,0.626754 0 0,0.626754 0 0,0.222003 0.03479 328.979,0.90936 0 0,0.2 0 0,0.92936 0 0,0.512459 0 0,0.507023 0.003565 73.753,0.536101 0.004378 72.677,0.536101 0.004378 72.677,0.637823 0.237287 25.436,0.509494 0.208583 28.513,0.934616 0.02417 32.594,0.772406 0.172798 65.367,0.544698 0.154923 45.359,0.950692 0.027282 76.773,0.626754 0 0,0.2 0 0,0.87936 0 0,0.88936 0 0,0.2 0 0,0.86936 0 0,0.2 0 0,0.605407 0.059702 122.803,0.222003 0.03479 328.979,0.546754 0.06 122.662,0.93436 0.0064 72.662,0.200193 0 0,0.750824 0 0,0.222003 0.03479 328.979,0.569262 0 0,0 0 0,0.92436 0.0112 72.662,0.2 0 0,0.504712 0.00503 71.915,0.89936 0.012 72.662,0.90936 0 0,0.87936 0 0,0.86936 0 0,0.84936 0 0,0.96936 0.00962 72.662,0.200193 0 0,0.626754 0 0,0.84936 0 0,0.80936 0.008 72.662,0.74936 0.008 72.662",
        ),
    ];
    for (mode, canvas, accent, expected) in cases {
        let appearance = if mode == "dark" {
            Appearance::Dark
        } else {
            Appearance::Light
        };
        let colors = palette::vivid_colors(appearance, canvas, accent);
        for (index, (color, expected)) in colors.roles().iter().zip(expected.split(',')).enumerate()
        {
            let parts: Vec<f64> = expected.split(' ').map(|v| v.parse().unwrap()).collect();
            let o = color.oklch;
            let close = (o.l - parts[0]).abs() < 1.5e-6
                && (o.c - parts[1]).abs() < 1.5e-6
                && ((o.h - parts[2] + 180.).rem_euclid(360.) - 180.).abs() < 1.5e-3;
            assert!(
                close,
                "{mode} {canvas} {accent}: role {index} is {} {} {}, the web has {expected}",
                o.l, o.c, o.h
            );
        }
    }
}

/// The preview circles against `ref/appearance.png` (Electron): the center and four points
/// 15px out, for every card and mode, within 8 of 255 per channel (measured worst: 6).
#[test]
fn preview_circles_paint_like_electron() {
    use gpui_kit::{Image, ImageFormat, SvgRenderer};
    let samples: [(&str, Appearance, [u32; 5]); 12] = [
        (
            "t3-code",
            Appearance::Light,
            [0xeeedf7, 0xdad8f7, 0xf6f6f7, 0xf6f6f7, 0xdad8f8],
        ),
        (
            "t3-code",
            Appearance::Dark,
            [0x1c1d25, 0x161618, 0x25283b, 0x26293e, 0x171719],
        ),
        (
            "t3-chat",
            Appearance::Light,
            [0xe875a9, 0xf2b3d0, 0xe568a0, 0xe25393, 0xf4bfd8],
        ),
        (
            "t3-chat",
            Appearance::Dark,
            [0x680a38, 0x71083c, 0x43102d, 0x41102c, 0x7a073e],
        ),
        (
            "grove",
            Appearance::Light,
            [0x73a98a, 0xc3cbb2, 0x5fa383, 0x499773, 0xcfd2bb],
        ),
        (
            "grove",
            Appearance::Dark,
            [0x4e855e, 0x4c956d, 0x475134, 0x484e31, 0x51a074],
        ),
        (
            "ocean",
            Appearance::Light,
            [0x72a4c7, 0xaccbd6, 0x669bc6, 0x518ebf, 0xb8d2da],
        ),
        (
            "ocean",
            Appearance::Dark,
            [0x477695, 0x4f80a5, 0x2c505c, 0x2a4e59, 0x548ab1],
        ),
        (
            "ember",
            Appearance::Light,
            [0xcb9077, 0xe1bbb5, 0xc68869, 0xbe7754, 0xe6c5c0],
        ),
        (
            "ember",
            Appearance::Dark,
            [0x976144, 0xa56b48, 0x613d32, 0x5f3b32, 0xb2734d],
        ),
        (
            "iris",
            Appearance::Light,
            [0xa78ece, 0xd6b9db, 0x9b86cd, 0x8e76c6, 0xdec3df],
        ),
        (
            "iris",
            Appearance::Dark,
            [0x695296, 0x6d58a7, 0x503b5d, 0x4f3959, 0x755eb4],
        ),
    ];
    let renderer = SvgRenderer::new(std::sync::Arc::new(()));
    for (id, mode, expected) in samples {
        let preview = match id {
            "t3-code" => palette::standard_preview(mode),
            id => palette::preview(builtin(id).colors_for(mode).unwrap()),
        };
        let svg = super::preview_svg(&preview, mode, 52.);
        let image = Image::from_bytes(ImageFormat::Svg, svg.into_bytes())
            .to_image_data(renderer.clone())
            .expect("the preview SVG renders");
        let bytes = image.as_bytes(0).unwrap();
        let width = image.size(0).width.0 as usize;
        // GPUI rasterizes SVGs at twice their size.
        assert_eq!(width, 104);
        for (index, (dx, dy)) in [(0, 0), (-15, 0), (15, 0), (0, -15), (0, 15)]
            .into_iter()
            .enumerate()
        {
            let (x, y) = ((52 + 2 * dx) as usize, (52 + 2 * dy) as usize);
            let at = (y * width + x) * 4;
            // BGRA over the card (white enough at these points).
            let alpha = bytes[at + 3] as i32;
            let over = |c: u8| (c as i32 * alpha + 255 * (255 - alpha) + 127) / 255;
            let got = [over(bytes[at + 2]), over(bytes[at + 1]), over(bytes[at])];
            let want = expected[index];
            let want = [
                (want >> 16) as i32 & 0xff,
                (want >> 8) as i32 & 0xff,
                want as i32 & 0xff,
            ];
            let diff = (0..3).map(|i| (got[i] - want[i]).abs()).max().unwrap();
            assert!(
                diff <= 8,
                "{id} {mode:?} point {index}: {got:?} vs {want:?}"
            );
        }
    }
}

/// `--contrast-*` as Chromium resolves and paints them for the stock light theme at 50%, 150%
/// and 200% (`applyAppearanceContrast`): text mixes toward the canvas, then toward black;
/// borders fade, then take on the foreground.
#[test]
fn contrast_mixes_like_chromium() {
    let cases = [
        (50., "#808082", "#b4b4ba", "#f1f1f3"),
        (150., "#040405", "#27272c", "#cbcbce"),
        (200., "#000000", "#000000", "#b1b1b4"),
    ];
    for (percent, foreground, muted, border) in cases {
        let t = palette::contrasted(standard(false), None, palette::Contrast::new(percent));
        let white = Css::white(1.);
        assert!(near(t.foreground.over(white), foreground), "{percent}: {}", hex(t.foreground));
        assert!(near(t.muted_foreground.over(white), muted), "{percent}: {}", hex(t.muted_foreground));
        assert!(near(t.border.over(white), border), "{percent}: {}", hex(t.border));
    }
    // 100% leaves every token as the palette made it.
    assert_eq!(
        palette::contrasted(standard(true), None, palette::Contrast::new(100.)),
        standard(true)
    );
}
