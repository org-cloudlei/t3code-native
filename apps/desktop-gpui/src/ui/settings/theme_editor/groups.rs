//! `THEME_EDITOR_ROLE_GROUPS` and the role labels (`ThemeEditorPanel.tsx`,
//! `ThemeColorPicker.tsx`).

use crate::i18n::t;

pub const SIMPLE_ROLES: [&str; 2] = ["canvas", "accent"];

pub struct Family {
    pub label: &'static str,
    pub role: &'static str,
    pub roles: &'static [&'static str],
}

pub struct Group {
    pub title: &'static str,
    pub families: &'static [Family],
}

pub const GROUPS: &[Group] = &[
    Group {
        title: "Foundation",
        families: &[
            Family {
                label: "Background",
                role: "canvas",
                roles: &["canvas", "chrome", "toolbar"],
            },
            Family {
                label: "Surface",
                role: "surface",
                roles: &["surface"],
            },
            Family {
                label: "Raised surface",
                role: "surfaceRaised",
                roles: &["surfaceRaised"],
            },
            Family {
                label: "Overlay",
                role: "surfaceOverlay",
                roles: &["surfaceOverlay"],
            },
            Family {
                label: "Text",
                role: "text",
                roles: &["text", "toolbarForeground", "toolbarControlForeground"],
            },
            Family {
                label: "Muted text",
                role: "mutedForeground",
                roles: &[
                    "textMuted",
                    "mutedForeground",
                    "placeholder",
                    "secondaryLabel",
                    "iconMuted",
                    "sidebarMutedForeground",
                ],
            },
            Family {
                label: "Border",
                role: "border",
                roles: &["border", "toolbarBorder", "sidebarBorder"],
            },
            Family {
                label: "Input",
                role: "input",
                roles: &["input"],
            },
        ],
    },
    Group {
        title: "Brand & content",
        families: &[
            Family {
                label: "Subtle surface",
                role: "secondary",
                roles: &["secondary", "secondaryForeground", "muted", "toolbarControl"],
            },
            Family {
                label: "Highlight surface",
                role: "accentSurface",
                roles: &[
                    "accentSurface",
                    "accentSurfaceForeground",
                    "toolbarControlHover",
                ],
            },
            Family {
                label: "Accent",
                role: "accent",
                roles: &[
                    "accent",
                    "accentForeground",
                    "focus",
                    "update",
                    "updateForeground",
                    "updateSurface",
                    "terminalCursor",
                ],
            },
            Family {
                label: "Action",
                role: "messageAction",
                roles: &[
                    "messageAction",
                    "messageActionForeground",
                    "messageActionHover",
                ],
            },
            Family {
                label: "Message surface",
                role: "messageSurface",
                roles: &["messageSurface", "messageForeground"],
            },
            Family {
                label: "Code surface",
                role: "codeBackground",
                roles: &["codeBackground", "codeForeground"],
            },
        ],
    },
    Group {
        title: "Search",
        families: &[
            Family {
                label: "Search matches",
                role: "searchMatchBackground",
                roles: &["searchMatchBackground", "searchMatchForeground"],
            },
            Family {
                label: "Current match",
                role: "searchMatchActiveBackground",
                roles: &["searchMatchActiveBackground", "searchMatchActiveForeground"],
            },
        ],
    },
    Group {
        title: "Context",
        families: &[
            Family {
                label: "Sidebar background",
                role: "sidebar",
                roles: &["sidebar", "sidebarForeground"],
            },
            Family {
                label: "Sidebar controls",
                role: "sidebarControlSurface",
                roles: &["sidebarControlSurface"],
            },
            Family {
                label: "Sidebar selection",
                role: "sidebarRowSelected",
                roles: &["sidebarRowHover", "sidebarRowActive", "sidebarRowSelected"],
            },
            Family {
                label: "Terminal background",
                role: "terminalBackground",
                roles: &[
                    "terminalBackground",
                    "terminalForeground",
                    "terminalSelection",
                    "terminalScrollbar",
                    "terminalScrollbarHover",
                ],
            },
        ],
    },
    Group {
        title: "Status",
        families: &[
            Family {
                label: "Error",
                role: "error",
                roles: &["error", "errorForeground", "errorSurface"],
            },
            Family {
                label: "Warning",
                role: "warning",
                roles: &["warning", "warningForeground", "warningSurface"],
            },
        ],
    },
];

/// A group title or role label in the UI language (`resolve(label)`).
pub fn text(label: &str) -> String {
    match label {
        "Foundation" => t("Foundation"),
        "Background" => t("Background"),
        "Surface" => t("Surface"),
        "Raised surface" => t("Raised surface"),
        "Overlay" => t("Overlay"),
        "Text" => t("Text"),
        "Muted text" => t("Muted text"),
        "Border" => t("Border"),
        "Input" => t("Input"),
        "Brand & content" => t("Brand & content"),
        "Subtle surface" => t("Subtle surface"),
        "Highlight surface" => t("Highlight surface"),
        "Accent" => t("Accent"),
        "Action" => t("Action"),
        "Message surface" => t("Message surface"),
        "Code surface" => t("Code surface"),
        "Search" => t("Search"),
        "Search matches" => t("Search matches"),
        "Current match" => t("Current match"),
        "Context" => t("Context"),
        "Sidebar background" => t("Sidebar background"),
        "Sidebar controls" => t("Sidebar controls"),
        "Sidebar selection" => t("Sidebar selection"),
        "Terminal background" => t("Terminal background"),
        "Status" => t("Status"),
        "Error" => t("Error"),
        "Warning" => t("Warning"),
        "Toolbar background" => t("Toolbar background"),
        "Toolbar text" => t("Toolbar text"),
        "Toolbar border" => t("Toolbar border"),
        "Toolbar control" => t("Toolbar control"),
        "Toolbar control text" => t("Toolbar control text"),
        "Toolbar control hover" => t("Toolbar control hover"),
        "Accent color" => t("Accent color"),
        "Error text" => t("Error text"),
        "Error background" => t("Error background"),
        "Warning text" => t("Warning text"),
        "Warning background" => t("Warning background"),
        "Update text" => t("Update text"),
        "Update background" => t("Update background"),
        _ => label.to_owned(),
    }
}

/// `getThemeEditorColorFamily`.
pub fn family_of(role: &str) -> Option<&'static Family> {
    GROUPS
        .iter()
        .flat_map(|group| group.families.iter())
        .find(|family| family.roles.contains(&role))
}

/// `getThemeRoleLabel`: the named roles, then the camel-case name spelled out.
pub fn role_label(role: &str) -> String {
    let named = match role {
        "canvas" => Some("Background"),
        "toolbar" => Some("Toolbar background"),
        "toolbarForeground" => Some("Toolbar text"),
        "toolbarBorder" => Some("Toolbar border"),
        "toolbarControl" => Some("Toolbar control"),
        "toolbarControlForeground" => Some("Toolbar control text"),
        "toolbarControlHover" => Some("Toolbar control hover"),
        "accent" => Some("Accent color"),
        "errorForeground" => Some("Error text"),
        "errorSurface" => Some("Error background"),
        "warningForeground" => Some("Warning text"),
        "warningSurface" => Some("Warning background"),
        "updateForeground" => Some("Update text"),
        "updateSurface" => Some("Update background"),
        _ => None,
    };
    if let Some(label) = named {
        return text(label);
    }
    let mut out = String::new();
    for (index, c) in role.chars().enumerate() {
        if index == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_ascii_uppercase() {
            out.push(' ');
            out.push(c);
        } else {
            out.push(c);
        }
    }
    out
}

/// `themeEditorRoleLabel`: a family's label for its roles.
pub fn editor_label(role: &str) -> String {
    family_of(role)
        .map(|family| text(family.label))
        .unwrap_or_else(|| role_label(role))
}

#[cfg(test)]
mod tests {
    use super::{editor_label, role_label};

    #[test]
    fn labels_follow_the_web() {
        assert_eq!(role_label("surfaceRaised"), "Surface Raised");
        assert_eq!(role_label("canvas"), "Background");
        assert_eq!(editor_label("chrome"), "Background");
        assert_eq!(editor_label("terminalScrollbar"), "Terminal background");
    }
}
