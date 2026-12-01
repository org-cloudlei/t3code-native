//! The floating theme editor (`ThemeEditorPanel.tsx`, `ThemeEditorHost.tsx`,
//! `themeEditorStore.ts`, `ThemeColorPicker.tsx`, `ThemeCssEditor.tsx`): name, appearance, the
//! guided or advanced colors with their pickers, custom CSS, and saving. While it is open the
//! draft paints the whole app (`applyThemeColorPreview`). Custom CSS is kept and saved with the
//! theme, but this client cannot render it.

mod groups;
pub(crate) mod picker;

use super::kit;
use crate::i18n::{t, t_text, t_with};
use crate::state::Stores;
use crate::i18n::t_jsx;
use crate::theme::custom::{self, CustomTheme};
use crate::theme::palette::{self, Appearance, ThemeColors};
use crate::theme::{self, color::Color};
use crate::ui::dialog::{self, Variant};
use crate::ui::pages::Anchors;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use groups::{GROUPS, SIMPLE_ROLES};
use picker::Hsv;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const PANEL_MARGIN: f32 = 8.;
const PANEL_MIN_WIDTH: f32 = 280.;
const PANEL_MIN_HEIGHT: f32 = 220.;
/// Above toasts (`z-100`), below the popups it opens.
const PANEL_PRIORITY: usize = 90;

/// `ThemeEditorSessionInput`.
#[derive(Clone, Debug)]
pub struct Session {
    pub editing: Option<String>,
    pub seed: Option<String>,
    pub seed_name: Option<String>,
    pub initial: Appearance,
}

struct Layer {
    host: Entity<Host>,
}

impl Global for Layer {}

pub struct Host {
    editor: Option<Entity<ThemeEditor>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.editor {
            Some(editor) => div().absolute().inset_0().child(
                deferred(div().absolute().inset_0().child(editor.clone()))
                    .with_priority(PANEL_PRIORITY),
            ),
            None => div(),
        }
    }
}

pub fn init(cx: &mut App) {
    if cx.has_global::<Layer>() {
        return;
    }
    let host = cx.new(|_| Host { editor: None });
    cx.set_global(Layer { host });
}

/// What the root view draws over everything (`ThemeEditorHost` in `__root.tsx`).
pub fn views(cx: &App) -> Vec<AnyView> {
    cx.try_global::<Layer>()
        .map(|layer| vec![layer.host.clone().into()])
        .unwrap_or_default()
}

pub fn is_open(cx: &App) -> bool {
    cx.try_global::<Layer>()
        .is_some_and(|layer| layer.host.read(cx).editor.is_some())
}

/// `openThemeEditor`: a fresh session in place of any open one.
pub fn open(session: Session, window: &mut Window, cx: &mut App) {
    init(cx);
    let host = cx.global::<Layer>().host.clone();
    let editor = cx.new(|cx| ThemeEditor::new(session, window, cx));
    let focus = editor.read(cx).name.read(cx).focus_handle(cx);
    host.update(cx, |host, cx| {
        host.editor = Some(editor.clone());
        cx.notify();
    });
    editor.update(cx, |editor, cx| editor.push_preview(cx));
    focus.focus(window, cx);
}

/// `closeThemeEditor`: the selection paints again (`restoreTheme`).
pub fn close(cx: &mut App) {
    let Some(host) = cx.try_global::<Layer>().map(|l| l.host.clone()) else {
        return;
    };
    host.update(cx, |host, cx| {
        host.editor = None;
        cx.notify();
    });
    theme::set_preview(None, cx);
}

/// `toggleThemeEditorForTheme`: closes an open editor, or opens one seeded with the theme the
/// shown appearance uses.
pub fn toggle(window: &mut Window, cx: &mut App) {
    if is_open(cx) {
        close(cx);
        return;
    }
    let picked = theme::picked(cx);
    let initial = picked.appearance;
    open(
        Session {
            editing: None,
            seed: picked.owner(initial).map(str::to_owned),
            seed_name: None,
            initial,
        },
        window,
        cx,
    );
}

/// Where a theme came from: its colors, whether the guided generator made it, and its CSS.
struct Source {
    definition: palette::Definition,
    managed: bool,
    css: Option<String>,
}

/// `getThemeDefinition` for the editor: built-ins, then device themes, then published ones.
fn source_of(id: &str, cx: &App) -> Option<Source> {
    let id = palette::normalize_id(id);
    if let Some(definition) = palette::builtin_definitions().iter().find(|d| d.id == id) {
        return Some(Source {
            definition: definition.clone(),
            managed: false,
            css: None,
        });
    }
    let applied = theme::applied(cx);
    if let Some(custom) = applied.custom.iter().find(|t| t.id() == id) {
        return Some(Source {
            definition: custom.definition.clone(),
            managed: custom.managed,
            css: custom.css.clone(),
        });
    }
    let definition = applied.published.iter().find(|d| d.id == id)?.clone();
    let raw = applied.published_source(id);
    let has = |key: &str| raw.and_then(|r| r.get(key)).is_some();
    // Only the pure seeded form is guided-generator output (`environmentThemeDefinition`).
    let managed = has("canvas") && has("accent") && !has("colors") && !has("variants");
    let css = raw
        .and_then(|r| r.get("css"))
        .and_then(Value::as_str)
        .filter(|css| !css.is_empty())
        .map(str::to_owned);
    Some(Source {
        definition,
        managed,
        css,
    })
}

fn slot(appearance: Appearance) -> usize {
    usize::from(appearance.is_dark())
}

#[derive(Clone)]
struct Snapshot {
    colors: [ThemeColors; 2],
    dirty: [bool; 2],
    regenerate: bool,
}

/// The open color picker (`ThemeColorPickerPanel`).
struct Picker {
    role: &'static str,
    label: String,
    hsv: Hsv,
    alpha: String,
    hex: Entity<InputState>,
    rgb: Entity<InputState>,
    snapshot: Snapshot,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy)]
enum Gesture {
    Move { dx: f32, dy: f32, width: f32 },
    Resize { pointer: Point<Pixels>, origin: Point<Pixels>, size: Size<Pixels> },
    Plane,
    Hue,
}

/// The name field's placeholder: the theme's own name field reads "Theme name" while editing.
fn name_placeholder(editing: bool) -> String {
    if editing { t("Theme name") } else { t("e.g. Aurora") }
}

pub struct ThemeEditor {
    stores: Stores,
    /// The locale the fields' placeholders were last set in.
    placeholder_locale: &'static str,
    pub focus: FocusHandle,
    editing: Option<CustomTheme>,
    name: Entity<InputState>,
    filter: Entity<InputState>,
    css: Entity<TextareaState>,
    name_text: String,
    query: String,
    css_text: String,
    appearance: Appearance,
    advanced: bool,
    colors: [ThemeColors; 2],
    dirty: [bool; 2],
    regenerate: bool,
    css_open: bool,
    /// `tabIndents`: Tab indents until Escape hands it back to focus movement.
    css_tab_indents: bool,
    error: Option<String>,
    minimized: bool,
    selected: Option<&'static str>,
    applied_merge_key: Option<String>,
    /// Set by edits made without a window at hand; the next render refills the hex fields.
    fields_stale: bool,
    fields: HashMap<&'static str, Entity<InputState>>,
    picker: Option<Picker>,
    picker_closed: Option<(&'static str, Instant)>,
    anchors: Anchors,
    position: Option<Point<Pixels>>,
    size: Option<Size<Pixels>>,
    gesture: Option<Gesture>,
    panel_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    plane_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    hue_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ThemeEditor {
    fn new(session: Session, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let editing = session.editing.as_deref().and_then(|id| {
            theme::applied(cx)
                .custom
                .iter()
                .find(|t| t.id() == id)
                .cloned()
        });
        let source = match &editing {
            Some(theme) => Some(Source {
                definition: theme.definition.clone(),
                managed: theme.managed,
                css: theme.css.clone(),
            }),
            None => session.seed.as_deref().and_then(|id| source_of(id, cx)),
        };
        let mut colors = [
            custom::standard_colors(Appearance::Light),
            custom::standard_colors(Appearance::Dark),
        ];
        let mut appearance = session.initial;
        if let Some(source) = &source {
            let definition = &source.definition;
            colors[slot(definition.appearance)] = definition.colors;
            if let Some(variant) = definition.variant {
                colors[slot(definition.appearance.other())] = variant;
            }
            if definition.colors_for(session.initial).is_none() {
                appearance = definition.appearance;
            }
        }
        let name_text = editing
            .as_ref()
            .map(|t| t.label().to_owned())
            .or(session.seed_name.clone())
            .unwrap_or_default();
        let editing_placeholder = editing.is_some();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(name_placeholder(editing_placeholder))
                .default_value(name_text.clone())
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("Filter colors")));
        let css_text = source
            .as_ref()
            .and_then(|s| s.css.clone())
            .unwrap_or_default();
        let css = cx.new(|cx| TextareaState::new(window, cx).default_value(css_text.clone()));
        let advanced = source.as_ref().is_some_and(|s| !s.managed);
        let mut subscriptions = vec![
            cx.subscribe(&name, |this, state, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.name_text = state.read(cx).value().to_string();
                    this.error = None;
                    this.sync_merge(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&filter, |this, state, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.query = state.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.subscribe(&css, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.css_text = state.read(cx).value().to_string();
                    theme::set_preview_css(this.preview_css(), cx);
                    cx.notify();
                }
                InputEvent::Focus => {
                    this.css_tab_indents = true;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        let mut fields = HashMap::new();
        let roles = SIMPLE_ROLES.iter().copied().chain(
            GROUPS
                .iter()
                .flat_map(|g| g.families.iter().map(|f| f.role)),
        );
        for role in roles {
            if fields.contains_key(role) {
                continue;
            }
            let input = cx.new(|cx| InputState::new(window, cx));
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, state, event: &InputEvent, window, cx| {
                    this.on_field(role, state.read(cx).value().to_string(), event, window, cx)
                },
            ));
            fields.insert(role, input);
        }
        let mut editor = Self {
            stores,
            placeholder_locale: crate::i18n::locale(),
            focus: cx.focus_handle(),
            editing,
            name,
            filter,
            css,
            name_text,
            query: String::new(),
            css_open: !css_text.is_empty(),
            css_text,
            css_tab_indents: true,
            appearance,
            advanced,
            colors,
            dirty: [false; 2],
            regenerate: advanced,
            error: None,
            minimized: false,
            selected: None,
            applied_merge_key: None,
            fields_stale: false,
            fields,
            picker: None,
            picker_closed: None,
            anchors: Anchors::default(),
            position: None,
            size: None,
            gesture: None,
            panel_bounds: Rc::default(),
            plane_bounds: Rc::default(),
            hue_bounds: Rc::default(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        editor.sync_fields(window, cx);
        editor
    }

    fn library(&self, cx: &App) -> Vec<CustomTheme> {
        theme::applied(cx).custom.clone()
    }

    /// `mergeTarget`: another device theme this name already belongs to.
    fn merge_target(&self, cx: &App) -> Option<CustomTheme> {
        let normalized = self.name_text.trim().to_lowercase();
        if normalized.is_empty() {
            return None;
        }
        let target_id = custom::id_from_name(&self.name_text);
        let editing_id = self.editing.as_ref().map(|t| t.id().to_owned());
        self.library(cx).into_iter().find(|theme| {
            Some(theme.id()) != editing_id.as_deref()
                && (theme.id() == target_id || theme.label().trim().to_lowercase() == normalized)
        })
    }

    /// The merge-key effect: a name that matches a theme with one appearance switches to the
    /// free one.
    fn sync_merge(&mut self, cx: &mut Context<Self>) {
        let target = if self.editing.is_some() {
            None
        } else {
            self.merge_target(cx)
        };
        let key = target.as_ref().map(|t| {
            let modes: Vec<&str> = t
                .modes()
                .iter()
                .map(|m| if m.is_dark() { "dark" } else { "light" })
                .collect();
            format!("{}:{}", t.id(), modes.join(","))
        });
        if key == self.applied_merge_key {
            return;
        }
        self.applied_merge_key = key;
        if let Some(target) = target {
            let taken = target.modes();
            if taken.len() == 1 && taken.contains(&self.appearance) {
                self.appearance = self.appearance.other();
                self.push_preview(cx);
                self.fields_stale = true;
            }
        }
    }

    /// `appearanceLockReason`.
    fn lock_reason(&self, appearance: Appearance, cx: &App) -> Option<String> {
        let dark = appearance.is_dark();
        if let Some(editing) = &self.editing
            && !editing.modes().contains(&appearance)
        {
            let label = [("label", editing.label())];
            return Some(if dark {
                t_with("“{label}” has no dark palette. Create a theme with the same name to add one.", &label)
            } else {
                t_with("“{label}” has no light palette. Create a theme with the same name to add one.", &label)
            });
        }
        if self.editing.is_none()
            && let Some(target) = self.merge_target(cx)
            && target.modes().contains(&appearance)
        {
            let label = [("label", target.label())];
            return Some(if dark {
                t_with("“{label}” already has a dark palette.", &label)
            } else {
                t_with("“{label}” already has a light palette.", &label)
            });
        }
        None
    }

    /// The draft's CSS, else what the theme it edits already carries.
    fn preview_css(&self) -> Option<String> {
        if self.css_text.trim().is_empty() {
            None
        } else {
            Some(self.css_text.clone())
        }
    }

    fn push_preview(&self, cx: &mut App) {
        theme::set_preview_css(self.preview_css(), cx);
        theme::set_preview(
            Some((self.colors[slot(self.appearance)], self.appearance)),
            cx,
        );
    }

    /// The hex fields follow the colors, except the one being typed in.
    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let colors = self.colors[slot(self.appearance)];
        for (role, input) in &self.fields {
            if input.read(cx).focus_handle(cx).is_focused(window) {
                continue;
            }
            let Some(color) = colors.role(role) else {
                continue;
            };
            let hex = custom::color_hex(color);
            if input.read(cx).value().as_ref() != hex {
                input.update(cx, |state, cx| state.set_value(hex, window, cx));
            }
        }
        if let Some(picker) = &self.picker {
            let current = picker::hsv_to_hex(picker.hsv);
            for (input, text) in [
                (&picker.hex, current.clone()),
                (&picker.rgb, picker::rgb_text(&current)),
            ] {
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                if !focused && input.read(cx).value().as_ref() != text {
                    input.update(cx, |state, cx| state.set_value(text, window, cx));
                }
            }
        }
    }

    /// `updateColor`.
    fn update_color(
        &mut self,
        role: &'static str,
        value: Color,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = slot(self.appearance);
        let current = self.colors[index];
        let mut next = current;
        if let Some(slot) = next.role_mut(role) {
            *slot = value;
        }
        let simple = SIMPLE_ROLES.contains(&role);
        self.colors[index] = if self.advanced {
            custom::update_family(self.appearance, &current, role, value)
        } else if simple {
            custom::managed_colors(self.appearance, &next)
        } else {
            next
        };
        if !self.advanced && simple {
            self.dirty[index] = true;
        }
        if self.advanced {
            self.regenerate = true;
        }
        self.push_preview(cx);
        self.sync_fields(window, cx);
        cx.notify();
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            colors: self.colors,
            dirty: self.dirty,
            regenerate: self.regenerate,
        }
    }

    /// `selectThemeRole`: a role outside the guided pair turns on advanced mode.
    fn select_role(&mut self, role: &'static str, cx: &mut Context<Self>) {
        let visible = groups::family_of(role).map(|f| f.role).unwrap_or(role);
        self.selected = Some(visible);
        if !SIMPLE_ROLES.contains(&visible) && !self.advanced {
            self.advanced = true;
            self.query.clear();
        }
        cx.notify();
    }

    fn toggle_role(&mut self, role: &'static str, cx: &mut Context<Self>) {
        self.selected = if self.selected == Some(role) {
            None
        } else {
            Some(role)
        };
        cx.notify();
    }

    fn on_field(
        &mut self,
        role: &'static str,
        text: String,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.colors[slot(self.appearance)].role(role);
        match event {
            InputEvent::Focus => self.select_role(role, cx),
            InputEvent::Change => {
                // Shorthand is usually a longer hex mid-deletion, so commit it on blur instead.
                if picker::is_short_hex(&text) {
                    return;
                }
                if let Some(color) = crate::theme::color::canonical(&text)
                    && current.map(custom::color_hex) != Some(custom::color_hex(color))
                {
                    self.update_color(role, color, window, cx);
                }
                cx.notify();
            }
            InputEvent::Blur => {
                if picker::is_short_hex(&text)
                    && let Some(color) = crate::theme::color::canonical(&text)
                {
                    self.update_color(role, color, window, cx);
                }
                self.sync_fields(window, cx);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {}
        }
    }

    /// `handleAdvancedChange`.
    fn set_advanced(&mut self, checked: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.advanced = checked;
        if !checked {
            if self.selected.is_some_and(|r| !SIMPLE_ROLES.contains(&r)) {
                self.selected = None;
            }
            if self.regenerate {
                let both = self.editing.as_ref().is_some_and(|t| t.modes().len() > 1);
                let appearances = if both {
                    vec![Appearance::Light, Appearance::Dark]
                } else {
                    vec![self.appearance]
                };
                for appearance in appearances {
                    let index = slot(appearance);
                    self.dirty[index] = true;
                    self.colors[index] = custom::managed_colors(appearance, &self.colors[index]);
                }
                self.regenerate = false;
                self.push_preview(cx);
            }
        }
        self.sync_fields(window, cx);
        cx.notify();
    }

    fn set_appearance(&mut self, appearance: Appearance, window: &mut Window, cx: &mut Context<Self>) {
        if self.lock_reason(appearance, cx).is_some() || appearance == self.appearance {
            return;
        }
        self.appearance = appearance;
        self.push_preview(cx);
        self.sync_fields(window, cx);
        cx.notify();
    }

    fn open_picker(&mut self, role: &'static str, label: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((closed, at)) = self.picker_closed.take()
            && closed == role
            && at.elapsed() < Duration::from_millis(400)
        {
            return;
        }
        self.select_role(role, cx);
        let color = self.colors[slot(self.appearance)]
            .role(role)
            .unwrap_or(Color::opaque(crate::theme::color::Oklch::new(0., 0., 0.)));
        let full = custom::color_hex(color);
        let hex = full[..7].to_owned();
        let alpha = match &full[7..] {
            "ff" => String::new(),
            other => other.to_owned(),
        };
        let hex_input = cx.new(|cx| InputState::new(window, cx).default_value(hex.clone()));
        let rgb_input =
            cx.new(|cx| InputState::new(window, cx).default_value(picker::rgb_text(&hex)));
        let subscriptions = vec![
            cx.subscribe_in(&hex_input, window, |this, state, event: &InputEvent, window, cx| {
                let text = state.read(cx).value().to_string();
                match event {
                    InputEvent::Change if picker::is_hex6(&text) => {
                        this.picker_commit(picker::hex_to_hsv(&text), window, cx)
                    }
                    InputEvent::Blur => this.sync_fields(window, cx),
                    _ => {}
                }
            }),
            cx.subscribe_in(&rgb_input, window, |this, state, event: &InputEvent, window, cx| {
                let text = state.read(cx).value().to_string();
                match event {
                    InputEvent::Change => {
                        if let Some(hex) = picker::rgb_text_to_hex(&text) {
                            this.picker_commit(picker::hex_to_hsv(&hex), window, cx)
                        }
                    }
                    InputEvent::Blur => this.sync_fields(window, cx),
                    _ => {}
                }
            }),
        ];
        self.picker = Some(Picker {
            role,
            label,
            hsv: picker::hex_to_hsv(&hex),
            alpha,
            hex: hex_input,
            rgb: rgb_input,
            snapshot: self.snapshot(),
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    /// `commitHsv`: the thumb moves at once and the color commits with it.
    fn picker_commit(&mut self, hsv: Hsv, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        picker.hsv = hsv;
        let role = picker.role;
        let text = format!("{}{}", picker::hsv_to_hex(hsv), picker.alpha);
        if let Some(color) = crate::theme::color::canonical(&text) {
            self.update_color(role, color, window, cx);
        }
    }

    /// Closing commits; Escape restores the colors from before the picker opened.
    fn close_picker(&mut self, cancel: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        if cancel {
            self.colors = picker.snapshot.colors;
            self.dirty = picker.snapshot.dirty;
            self.regenerate = picker.snapshot.regenerate;
            self.push_preview(cx);
        }
        self.picker_closed = Some((picker.role, Instant::now()));
        self.gesture = None;
        self.sync_fields(window, cx);
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let viewport = window.viewport_size();
        match self.gesture {
            Some(Gesture::Move { dx, dy, width }) => {
                let x = f32::from(position.x) - dx;
                let y = f32::from(position.y) - dy;
                self.position = Some(clamp_position(viewport, x, y, width));
                cx.notify();
            }
            Some(Gesture::Resize {
                pointer,
                origin,
                size: start,
            }) => {
                let max_w = (f32::from(viewport.width) - PANEL_MARGIN - f32::from(origin.x))
                    .max(PANEL_MIN_WIDTH);
                let max_h = (f32::from(viewport.height) - PANEL_MARGIN - f32::from(origin.y))
                    .max(PANEL_MIN_HEIGHT);
                let w = (f32::from(start.width + position.x - pointer.x))
                    .max(PANEL_MIN_WIDTH)
                    .min(max_w);
                let h = (f32::from(start.height + position.y - pointer.y))
                    .max(PANEL_MIN_HEIGHT)
                    .min(max_h);
                self.size = Some(size(px(w), px(h)));
                cx.notify();
            }
            Some(Gesture::Plane) => {
                if let (Some(bounds), Some(picker)) = (self.plane_bounds.get(), &self.picker) {
                    let hsv = picker::plane_at(bounds, position, picker.hsv.h);
                    self.picker_commit(hsv, window, cx);
                }
            }
            Some(Gesture::Hue) => {
                if let (Some(bounds), Some(picker)) = (self.hue_bounds.get(), &self.picker) {
                    let hsv = Hsv {
                        h: picker::hue_at(bounds, position),
                        ..picker.hsv
                    };
                    self.picker_commit(hsv, window, cx);
                }
            }
            None => {}
        }
    }

    fn end_gesture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.gesture, Some(Gesture::Plane | Gesture::Hue)) {
            self.sync_fields(window, cx);
        }
        self.gesture = None;
        cx.notify();
    }

    fn colors_for_save(&self) -> [ThemeColors; 2] {
        if self.advanced {
            return self.colors;
        }
        [Appearance::Light, Appearance::Dark].map(|appearance| {
            let index = slot(appearance);
            if self.dirty[index] {
                custom::managed_colors(appearance, &self.colors[index])
            } else {
                self.colors[index]
            }
        })
    }

    /// `handleSubmit`.
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.name_text.trim().is_empty() {
            self.error = Some(t("Name your theme first."));
            cx.notify();
            return;
        }
        let target = self.merge_target(cx);
        if let Some(target) = &target
            && let Some(target_css) = &target.css
            && !self.css_text.trim().is_empty()
            && *target_css != self.css_text
        {
            self.error = Some(t_with(
                "“{label}” has different custom CSS. Use the same CSS or pick another name.",
                &[("label", target.label())],
            ));
            cx.notify();
            return;
        }
        let css_for_save = if self.css_text.trim().is_empty() {
            target.as_ref().and_then(|t| t.css.clone())
        } else {
            Some(self.css_text.clone())
        };
        let colors = self.colors_for_save();
        let key = |a: Appearance| if a.is_dark() { "dark" } else { "light" };
        let file = |id: Option<&str>,
                    name: &str,
                    appearance: Appearance,
                    base: &ThemeColors,
                    variants: Vec<(Appearance, ThemeColors)>,
                    managed: bool| {
            let mut value = json!({
                "version": custom::FILE_VERSION,
                "name": name,
                "appearance": key(appearance),
                "colors": custom::colors_value(base),
            });
            if let Some(id) = id {
                value["id"] = json!(id);
            }
            if !variants.is_empty() {
                let mut map = serde_json::Map::new();
                for (mode, colors) in variants {
                    map.insert(key(mode).into(), custom::colors_value(&colors));
                }
                value["variants"] = Value::Object(map);
            }
            if managed {
                value["managed"] = json!(true);
            }
            if let Some(css) = &css_for_save {
                value["css"] = json!(css);
            }
            custom::parse_file(&value)
        };
        let target_variants = |target: &CustomTheme, extra: &[Appearance]| {
            let mut variants: Vec<(Appearance, ThemeColors)> = target
                .definition
                .variant
                .map(|v| vec![(target.definition.appearance.other(), v)])
                .unwrap_or_default();
            for mode in extra {
                variants.retain(|(m, _)| m != mode);
                variants.push((*mode, colors[slot(*mode)]));
            }
            variants.retain(|(m, _)| *m != target.definition.appearance);
            variants
        };
        let outcome: Result<(CustomTheme, bool, Option<String>), String> = (|| {
            if let (Some(editing), Some(target)) = (&self.editing, &target) {
                let edited = editing.modes();
                let taken = target.modes();
                if let Some(collision) = edited.iter().find(|m| taken.contains(m)) {
                    let label = [("label", target.label())];
                    return Err(if collision.is_dark() {
                        t_with("“{label}” already has a dark palette. Pick another name.", &label)
                    } else {
                        t_with("“{label}” already has a light palette. Pick another name.", &label)
                    });
                }
                let mut saved = file(
                    Some(target.id()),
                    target.label(),
                    target.definition.appearance,
                    &target.definition.colors,
                    target_variants(target, &edited),
                    target.managed && !self.advanced,
                )?;
                saved.collection = target.collection.clone();
                return Ok((saved, false, Some(editing.id().to_owned())));
            }
            if let Some(editing) = &self.editing {
                let base = editing.definition.appearance;
                let variants = if editing.modes().len() > 1 {
                    vec![(base.other(), colors[slot(base.other())])]
                } else {
                    Vec::new()
                };
                let mut saved = file(
                    Some(editing.id()),
                    &self.name_text,
                    base,
                    &colors[slot(base)],
                    variants,
                    !self.advanced,
                )?;
                saved.collection = editing.collection.clone();
                return Ok((saved, false, None));
            }
            if let Some(target) = &target {
                if target.modes().contains(&self.appearance) {
                    return Err(t_with(
                        "“{label}” already has light and dark palettes. Pick another name.",
                        &[("label", target.label())],
                    ));
                }
                let mut saved = file(
                    Some(target.id()),
                    target.label(),
                    target.definition.appearance,
                    &target.definition.colors,
                    target_variants(target, &[self.appearance]),
                    target.managed && !self.advanced,
                )?;
                saved.collection = target.collection.clone();
                return Ok((saved, false, None));
            }
            let saved = file(
                None,
                &self.name_text,
                self.appearance,
                &colors[slot(self.appearance)],
                Vec::new(),
                !self.advanced,
            )?;
            Ok((saved, true, None))
        })();
        let (saved, created, retired) = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let merged = target.is_some();
        let mut result: Result<CustomTheme, String> = Err(String::new());
        self.stores.prefs.update(cx, |store, cx| {
            store.update(
                |prefs| {
                    result = if created {
                        custom::install(prefs, saved.clone())
                    } else {
                        custom::update(prefs, saved.clone())
                    };
                    if result.is_ok()
                        && let Some(retired) = &retired
                    {
                        custom::remove(prefs, std::slice::from_ref(retired));
                    }
                },
                cx,
            )
        });
        let saved = match result {
            Ok(saved) => saved,
            Err(error) => {
                self.error = Some(if error.is_empty() {
                    if self.editing.is_some() {
                        t("Could not save the theme.")
                    } else {
                        t("Could not create the theme.")
                    }
                } else {
                    error
                });
                cx.notify();
                return;
            }
        };
        // `ThemeEditorHost.handleSaved`: a new or merged theme becomes the theme; an edited
        // one repaints where it is in use.
        if created || merged {
            theme::set_theme(Some(saved.id().to_owned()), cx);
        }
        close(cx);
    }

    fn header_button(
        &self,
        id: &'static str,
        icon: Lucide,
        label: Option<String>,
        pressed: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (accent, foreground) = (theme.accent, theme.foreground);
        let button = h_flex()
            .id(id)
            .flex_none()
            .h(px(24.))
            .gap(px(6.))
            .justify_center()
            .rounded(px(8.))
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(foreground)
            .cursor_pointer()
            .when(pressed, |b| b.bg(theme.secondary))
            .hover(move |s| s.bg(accent))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                lucide(icon)
                    .size(px(14.))
                    .text_color(theme.muted_foreground)
                    .when(label.is_some(), |i| i.mx(px(-2.))),
            );
        match label {
            Some(label) => button.px(px(7.)).child(label),
            None => button.w(px(24.)),
        }
    }

    fn render_field(
        &self,
        role: &'static str,
        label: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = self.selected == Some(role);
        let color = self.colors[slot(self.appearance)]
            .role(role)
            .map(|c| c.painted().hsla())
            .unwrap_or(black());
        let input = self.fields.get(role).cloned();
        let invalid = input.as_ref().is_some_and(|input| {
            let text = input.read(cx).value();
            crate::theme::color::canonical(&text).is_none()
        });
        let (muted, foreground) = (theme.muted_foreground, theme.foreground);
        let ring = theme.ring;
        let label_button = div()
            .id(SharedString::from(format!("theme-role-{role}")))
            .flex_1()
            .min_w_0()
            .truncate()
            .rounded(px(6.))
            .tw_sm()
            .text_color(muted)
            .cursor_pointer()
            .hover(move |s| s.text_color(foreground))
            .tooltip(tip(if selected {
                t_with("Hide where {label} is used", &[("label", &label)])
            } else {
                t_with("Show where {label} is used", &[("label", &label)])
            }))
            .child(label.clone())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_role(role, cx)));
        let swatch_label = label.clone();
        let swatch = div()
            .id(SharedString::from(format!("theme-swatch-{role}")))
            .relative()
            .size(px(24.))
            .flex_none()
            .rounded_full()
            .border_1()
            .border_color(theme.foreground.opacity(0.3))
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .bg(color)
                    .shadow(vec![BoxShadow {
                        color: hsla(0., 0., 0., 0.1),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(3.),
                        spread_radius: px(0.),
                        inset: false,
                    }]),
            )
            .child(self.anchors.recorder(format!("swatch-{role}")))
            .tooltip(tip(t_with("Choose {label} color", &[("label", &label)])))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_picker(role, swatch_label.clone(), window, cx)
            }));
        let hex = input.map(|input| {
            let frame = div()
                .w(px(112.))
                .flex_none()
                .rounded(px(8.))
                .border_1()
                .border_color(if invalid {
                    theme.danger.opacity(0.36)
                } else {
                    theme.input
                })
                .bg(dialog::control_fill(cx))
                .shadow(dialog::control_shadow());
            crate::ui::widgets::input_focus_ring(frame, &input.read(cx).focus_handle(cx), cx)
                .child(
                    Input::new(&input)
                        .appearance(false)
                        .h(px(26.))
                        .px(px(9.))
                        .py_0()
                        .text_size(px(12.))
                        .font_family(theme.mono_font_family.clone()),
                )
        });
        h_flex()
            .min_h(px(44.))
            .min_w_0()
            .gap_2()
            .rounded(px(8.))
            .px_2()
            .py(px(6.))
            .when(selected, |d| {
                d.bg(theme.accent.opacity(0.6)).shadow(vec![BoxShadow {
                    color: ring,
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: true,
                }])
            })
            .child(label_button)
            .child(
                h_flex()
                    .ml_auto()
                    .flex_none()
                    .gap_2()
                    .child(swatch)
                    .children(hex),
            )
            .into_any_element()
    }

    fn render_colors(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        if !self.advanced {
            return v_flex()
                .gap_1()
                .children(SIMPLE_ROLES.iter().map(|role| {
                    let label = if *role == "canvas" { t("Background") } else { t("Accent") };
                    self.render_field(role, label, cx)
                }))
                .into_any_element();
        }
        let query = self.query.trim().to_lowercase();
        let mut sections = Vec::new();
        for group in GROUPS {
            let families: Vec<_> = group
                .families
                .iter()
                .filter(|family| {
                    query.is_empty()
                        || std::iter::once(groups::text(family.label))
                            .chain(family.roles.iter().map(|r| groups::role_label(r)))
                            .collect::<Vec<_>>()
                            .join(" ")
                            .to_lowercase()
                            .contains(&query)
                })
                .collect();
            if families.is_empty() {
                continue;
            }
            sections.push(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(groups::text(group.title)),
                    )
                    .child(v_flex().gap_1().children(
                        families
                            .iter()
                            .map(|family| self.render_field(family.role, groups::text(family.label), cx)),
                    ))
                    .into_any_element(),
            );
        }
        if sections.is_empty() {
            sections.push(
                div()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t_jsx("No matches."))
                    .into_any_element(),
            );
        }
        v_flex().gap_5().children(sections).into_any_element()
    }

    fn render_appearance_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let segment = |appearance: Appearance, cx: &mut Context<Self>| {
            let pressed = appearance == self.appearance;
            let lock = self.lock_reason(appearance, cx);
            let label = if appearance.is_dark() { "Dark" } else { "Light" };
            let hover_bg = if dark {
                theme.input.opacity(0.32)
            } else {
                theme.background.opacity(0.55)
            };
            let foreground = theme.foreground;
            div()
                .id(SharedString::from(format!("theme-appearance-{label}")))
                .h(px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .map(|d| {
                    if pressed {
                        d.bg(if dark {
                            theme.input.opacity(0.72)
                        } else {
                            theme.background
                        })
                        .text_color(theme.foreground)
                        .shadow(vec![BoxShadow {
                            color: hsla(0., 0., 0., 0.1),
                            offset: point(px(0.), px(1.)),
                            blur_radius: px(2.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                    } else {
                        d.text_color(theme.muted_foreground)
                            .hover(move |s| s.bg(hover_bg).text_color(foreground))
                    }
                })
                .when(lock.is_some(), |d| d.opacity(0.64))
                .when_some(lock, |d, lock| d.tooltip(tip(lock)))
                .child(if appearance.is_dark() { t("Dark") } else { t("Light") })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_appearance(appearance, window, cx)
                }))
        };
        let light = segment(Appearance::Light, cx);
        let dark_segment = segment(Appearance::Dark, cx);
        h_flex()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(8.))
            .bg(theme.input.opacity(0.4))
            .child(light)
            .child(dark_segment)
            .into_any_element()
    }

    fn render_css(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let fold = h_flex()
            .id("theme-css-fold")
            .flex_none()
            .h(px(24.))
            .px(px(7.))
            .gap(px(6.))
            .rounded(px(8.))
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground)
            .cursor_pointer()
            .hover({
                let accent = theme.accent;
                move |s| s.bg(accent)
            })
            .child(
                lucide(if self.css_open {
                    Lucide::ChevronDown
                } else {
                    Lucide::ChevronRight
                })
                .size(px(14.))
                .mx(px(-2.))
                .text_color(theme.muted_foreground),
            )
            .child(t_jsx("Custom CSS"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.css_open = !this.css_open;
                cx.notify();
            }));
        let body = self.css_open.then(|| {
            let position = self.css.read(cx).cursor_position();
            let frame = v_flex()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.input)
                .bg(crate::theme::extra(cx).code_block_bg);
            let editor = crate::ui::widgets::input_focus_ring(
                frame,
                &self.css.read(cx).focus_handle(cx),
                cx,
            )
            .child(
                div()
                    .h(px(208.))
                    .px(px(8.))
                    .py(px(10.))
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .capture_action(cx.listener(|this, _: &input::Escape, _, cx| {
                        if this.css_tab_indents {
                            this.css_tab_indents = false;
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &input::IndentInline, window, cx| {
                        if !this.css_tab_indents {
                            cx.stop_propagation();
                            window.focus_next(cx);
                        }
                    }))
                    .child(
                        Textarea::new(&self.css)
                            .appearance(false)
                            .xsmall()
                            .h_full()
                            .aria_label(t("Custom CSS")),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .border_t_1()
                    .border_color(theme.input)
                    .px_3()
                    .py_1()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .child("CSS")
                    .child(t_text(
                        "Ln {1}, Col {2}",
                        &[&(position.line + 1).to_string(), &(position.character + 1).to_string()],
                        None,
                    )),
            );
            let clear = kit::ghost_button("theme-css-clear", None, 14., t_jsx("Clear CSS"), cx)
                .text_color(theme.foreground)
                .when(self.css_text.is_empty(), |b| b.opacity(0.64))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.css_text.clear();
                    this.css
                        .update(cx, |state, cx| state.set_value("", window, cx));
                    cx.notify();
                }));
            v_flex()
                .gap_2()
                .child(
                    div()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Saved with this theme and included when you export it. Web and desktop only. Rules that load remote files are ignored.")),
                )
                .child(
                    div()
                        .tw_xs()
                        .text_color(crate::theme::extra(cx).warning_foreground)
                        .child("The native desktop client saves custom CSS but does not render it."),
                )
                .child(v_flex().gap_2().child(editor).child(
                    h_flex()
                        .items_start()
                        .justify_between()
                        .gap_2()
                        .child(
                            div().tw_xs().text_color(theme.muted_foreground).child(
                                if self.css_tab_indents {
                                    t("Tab indents. Shift+Tab unindents. Press Escape, then Tab to leave.")
                                } else {
                                    t("Tab moves to the next control.")
                                },
                            ),
                        )
                        .child(clear),
                ))
        });
        v_flex().gap_2().child(div().child(fold)).children(body).into_any_element()
    }

    fn render_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let target = self.anchors.get(&format!("swatch-{}", picker.role))?;
        let theme = cx.theme().clone();
        let current: Hsla = crate::theme::color::canonical(&picker::hsv_to_hex(picker.hsv))
            .map(|c| c.painted().hsla())
            .unwrap_or(black());
        let hsv = picker.hsv;
        let (plane_bounds, hue_bounds) = (self.plane_bounds.clone(), self.hue_bounds.clone());
        let thumb_ring = vec![BoxShadow {
            color: hsla(0., 0., 0., 0.4),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        }];
        let plane = div()
            .id("theme-picker-plane")
            .relative()
            .h(px(128.))
            .rounded(px(8.))
            .overflow_hidden()
            .cursor_crosshair()
            .bg(picker::pure_hue(hsv.h))
            .children(picker::plane_layers())
            .child(
                canvas(
                    move |bounds, _, _| plane_bounds.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div().absolute().inset(px(6.)).child(
                    div()
                        .absolute()
                        .left(relative(hsv.s))
                        .top(relative(1. - hsv.v))
                        .ml(px(-6.))
                        .mt(px(-6.))
                        .size(px(12.))
                        .rounded_full()
                        .border_2()
                        .border_color(white())
                        .shadow(thumb_ring.clone()),
                ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.gesture = Some(Gesture::Plane);
                    if let (Some(bounds), Some(picker)) = (this.plane_bounds.get(), &this.picker) {
                        let hsv = picker::plane_at(bounds, event.position, picker.hsv.h);
                        this.picker_commit(hsv, window, cx);
                    }
                }),
            );
        let hue = div()
            .id("theme-picker-hue")
            .relative()
            .h(px(24.))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(picker::hue_track())
            .child(
                canvas(move |bounds, _, _| hue_bounds.set(Some(bounds)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                div().absolute().top_0().bottom_0().left(px(8.)).right(px(8.)).child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .left(relative(hsv.h / 360.))
                        .ml(px(-8.))
                        .size(px(16.))
                        .rounded_full()
                        .border_2()
                        .border_color(white())
                        .bg(picker::pure_hue(hsv.h))
                        .shadow(thumb_ring),
                ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.gesture = Some(Gesture::Hue);
                    if let (Some(bounds), Some(picker)) = (this.hue_bounds.get(), &this.picker) {
                        let hsv = Hsv {
                            h: picker::hue_at(bounds, event.position),
                            ..picker.hsv
                        };
                        this.picker_commit(hsv, window, cx);
                    }
                }),
            );
        let field = |caption: &'static str, input: &Entity<InputState>, dot: bool, grow: f32| {
            let frame = h_flex()
                .min_w_0()
                .gap_2()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.input)
                .bg(theme.background)
                .px_2()
                .when(dot, |d| {
                    d.child(div().size(px(14.)).flex_none().rounded_full().bg(current))
                });
            let frame = frame.track_focus(&input.read(cx).focus_handle(cx)).focus({
                let ring = theme.ring;
                move |s| s.border_color(ring)
            });
            v_flex()
                .min_w_0()
                .flex_basis(px(0.))
                .flex_grow(grow)
                .gap_1()
                .child(
                    div()
                        .px_1()
                        .text_size(px(10.))
                        .line_height(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(crate::ui::tracked::tracked(caption, 0.1)),
                )
                .child(
                    frame.child(
                        div().flex_1().min_w_0().child(
                            Input::new(input)
                                .appearance(false)
                                .h(px(30.))
                                .px_0()
                                .py_0()
                                .text_size(px(12.))
                                .font_family(theme.mono_font_family.clone()),
                        ),
                    ),
                )
        };
        let panel = popup::surface(cx)
            .w(px(288.))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if this.gesture.is_none() {
                    this.close_picker(false, window, cx)
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                this.close_picker(true, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_picker(true, window, cx);
                }
            }))
            .child(
                h_flex()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.border.opacity(0.7))
                    .px_4()
                    .py_3()
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .tw_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(picker.label.clone()),
                            )
                            .child(
                                div()
                                    .tw_2xs()
                                    .text_color(theme.muted_foreground)
                                    .child(t_jsx("Choose a color")),
                            ),
                    )
                    .child(div().size(px(28.)).flex_none().rounded_full().bg(current)),
            )
            .child(
                v_flex()
                    .gap_3()
                    .p_3()
                    .child(plane)
                    .child(hue)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(field("HEX", &picker.hex, true, 1.))
                            .child(field("RGB", &picker.rgb, false, 1.2)),
                    ),
            );
        let _ = window;
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::TopRight)
                    .attach(target, Anchor::BottomRight)
                    .offset(point(px(0.), px(10.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            )
            .with_priority(100)
            .into_any_element(),
        )
    }
}

fn clamp_position(viewport: Size<Pixels>, x: f32, y: f32, width: f32) -> Point<Pixels> {
    let max_x = (f32::from(viewport.width) - width - PANEL_MARGIN).max(PANEL_MARGIN);
    let max_y = (f32::from(viewport.height) - 48.).max(PANEL_MARGIN);
    point(
        px(x.max(PANEL_MARGIN).min(max_x)),
        px(y.max(PANEL_MARGIN).min(max_y)),
    )
}

impl Render for ThemeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = crate::i18n::locale();
        if self.placeholder_locale != locale {
            self.placeholder_locale = locale;
            let name = name_placeholder(self.editing.is_some());
            self.name.update(cx, |s, cx| s.set_placeholder(name, window, cx));
            self.filter.update(cx, |s, cx| s.set_placeholder(t("Filter colors"), window, cx));
        }
        if self.fields_stale {
            self.fields_stale = false;
            self.sync_fields(window, cx);
        }
        let theme = cx.theme().clone();
        let viewport = window.viewport_size();
        let editing = self.editing.is_some();
        let target = self.merge_target(cx);
        let title = if editing { t("Edit theme") } else { t("Create theme") };
        let status = match self.selected {
            Some(role) => {
                if self.advanced {
                    groups::editor_label(role)
                } else {
                    groups::role_label(role)
                }
            }
            None => t("Select a color below"),
        };
        let shown_size = self.size.map(|s| {
            size(
                s.width
                    .min(viewport.width - px(PANEL_MARGIN * 2.))
                    .max(px(PANEL_MIN_WIDTH)),
                s.height
                    .min(viewport.height - px(PANEL_MARGIN * 2.))
                    .max(px(PANEL_MIN_HEIGHT)),
            )
        });
        let default_width = px(416.).min(viewport.width - px(32.));
        let width = shown_size.map(|s| s.width).unwrap_or(default_width);
        let position = self
            .position
            .map(|p| clamp_position(viewport, f32::from(p.x), f32::from(p.y), f32::from(width)));
        let max_height = px(672.).min(viewport.height - px(96.));
        let close_button = self
            .header_button("theme-editor-close", Lucide::X, None, false, cx)
            .tooltip(tip(t("Close the theme editor")))
            .on_click(|_, _, cx| close(cx));
        let minimize = self
            .header_button(
                "theme-editor-minimize",
                if self.minimized {
                    Lucide::ChevronUp
                } else {
                    Lucide::ChevronDown
                },
                None,
                false,
                cx,
            )
            .tooltip(tip(if self.minimized {
                t("Expand the theme editor")
            } else {
                t("Minimize the theme editor")
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.minimized = !this.minimized;
                cx.notify();
            }));
        let stores = self.stores.clone();
        let inspect = self
            .header_button(
                "theme-editor-inspect",
                Lucide::MousePointer2,
                Some(t("Inspect")),
                false,
                cx,
            )
            .tooltip(tip(t("Pick a color from the app")))
            .on_click(move |_, _, cx| {
                stores.notify_error(
                    "Inspecting app colors is not available in the native desktop client yet.",
                    cx,
                )
            });
        let panel_bounds = self.panel_bounds.clone();
        let header = h_flex()
            .id("theme-editor-header")
            .flex_none()
            .gap_1()
            .border_b_1()
            .border_color(theme.border.opacity(0.7))
            .px_3()
            .py_2()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let Some(bounds) = this.panel_bounds.get() else {
                        return;
                    };
                    this.gesture = Some(Gesture::Move {
                        dx: f32::from(event.position.x - bounds.origin.x),
                        dy: f32::from(event.position.y - bounds.origin.y),
                        width: f32::from(bounds.size.width),
                    });
                    cx.notify();
                }),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.popover_foreground)
                            .child(title),
                    )
                    .when(!self.minimized, |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(status),
                        )
                    }),
            )
            .child(inspect)
            .child(minimize)
            .child(close_button);
        let label_cell = |text: String| {
            div()
                .flex_basis(px(0.))
                .flex_grow(1.)
                .min_w_0()
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.popover_foreground)
                .child(text)
        };
        let wide_cell = || {
            div()
                .flex_basis(px(0.))
                .min_w_0()
                .flex_grow(2.)
        };
        let name_field = h_flex()
            .gap_3()
            .child(label_cell(t_jsx("Theme name")))
            .child(wide_cell().child(kit::input_field(&self.name, 0., true, cx).w_full()));
        let appearance_row = h_flex()
            .gap_3()
            .child(label_cell(t_jsx("Appearance")))
            .child(wide_cell().child(h_flex().child(self.render_appearance_toggle(cx))));
        let switch = kit::switch(
            "theme-editor-advanced",
            self.advanced,
            true,
            {
                let view = cx.entity().downgrade();
                move |checked, window, cx| {
                    let _ = view.update(cx, |this, cx| this.set_advanced(checked, window, cx));
                }
            },
            cx,
        );
        let colors_header = h_flex()
            .items_start()
            .gap_3()
            .child(
                v_flex()
                    .flex_basis(px(0.))
                    .flex_grow(1.)
                    .min_w_0()
                    .child(
                        div()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.popover_foreground)
                            .child(t_jsx("Colors")),
                    )
                    .when(!self.advanced, |d| {
                        d.child(
                            div()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(t_jsx("Two colors, rest derived")),
                        )
                    }),
            )
            .child(
                wide_cell().child(
                    h_flex()
                        .min_w_0()
                        .items_start()
                        .gap_3()
                        .when(self.advanced, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                                        if !this.query.is_empty() {
                                            cx.stop_propagation();
                                            this.query.clear();
                                            this.filter.update(cx, |s, cx| s.set_value("", window, cx));
                                            cx.notify();
                                        }
                                    }))
                                    .child(kit::input_field(&self.filter, 0., true, cx).w_full()),
                            )
                        })
                        .child(
                            h_flex()
                                .ml_auto()
                                .flex_none()
                                .gap_2()
                                .pt_0p5()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.popover_foreground)
                                .child(t_jsx("Advanced"))
                                .child(switch),
                        ),
                ),
            );
        let submit_label: SharedString = if editing {
            match &target {
                Some(target) => t_with("Merge into “{label}”", &[("label", target.label())]).into(),
                None => t("Save changes").into(),
            }
        } else {
            match &target {
                Some(_) => {
                    if self.appearance.is_dark() {
                        t("Add dark palette").into()
                    } else {
                        t("Add light palette").into()
                    }
                }
                None => t_jsx("Create theme").into(),
            }
        };
        let submit_icon = match (editing, &target) {
            (true, _) => None,
            (false, Some(_)) => Some(Lucide::Plus),
            (false, None) => Some(Lucide::Paintbrush),
        };
        let can_submit = !self.name_text.trim().is_empty();
        let footer = h_flex()
            .flex_none()
            .justify_end()
            .gap_2()
            .border_t_1()
            .border_color(theme.border.opacity(0.7))
            .px_3()
            .py_2()
            .child(
                dialog::button_with("theme-editor-cancel", None, t_jsx("Cancel"), Variant::Ghost, true, cx)
                    .h(px(28.))
                    .px(px(9.))
                    .gap(px(6.))
                    .on_click(|_, _, cx| close(cx)),
            )
            .child(
                dialog::button_with(
                    "theme-editor-submit",
                    submit_icon,
                    submit_label,
                    Variant::Primary,
                    can_submit,
                    cx,
                )
                .h(px(28.))
                .px(px(9.))
                .gap(px(6.))
                .when(can_submit, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                }),
            );
        let body = (!self.minimized).then(|| {
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("theme-editor-body")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(
                            v_flex()
                                .gap_3()
                                .py_3()
                                .pl_3()
                                .pr(px(6.))
                                .child(name_field)
                                .children(self.error.clone().map(|error| {
                                    div().tw_sm().text_color(theme.danger).child(error)
                                }))
                                .child(appearance_row)
                                .child(
                                    v_flex()
                                        .gap_3()
                                        .child(colors_header)
                                        .child(self.render_colors(cx)),
                                )
                                .child(self.render_css(cx)),
                        ),
                )
                .child(crate::ui::widgets::scrollbar(
                    "theme-editor-scrollbar",
                    &self.scroll,
                    cx,
                ))
        });
        let resize_handle = (!self.minimized).then(|| {
            div()
                .id("theme-editor-resize")
                .absolute()
                .bottom_0()
                .right_0()
                .size(px(20.))
                .p_1()
                .flex()
                .items_end()
                .justify_end()
                .cursor(CursorStyle::ResizeUpLeftDownRight)
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(
                    svg()
                        .path("app-icons/ResizeCorner.svg")
                        .size(px(10.))
                        .text_color(theme.muted_foreground.opacity(0.7)),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let Some(bounds) = this.panel_bounds.get() else {
                            return;
                        };
                        let viewport = window.viewport_size();
                        let origin = clamp_position(
                            viewport,
                            f32::from(bounds.origin.x),
                            f32::from(bounds.origin.y),
                            f32::from(bounds.size.width),
                        );
                        this.position = Some(origin);
                        this.gesture = Some(Gesture::Resize {
                            pointer: event.position,
                            origin,
                            size: bounds.size,
                        });
                        cx.notify();
                    }),
                )
        });
        let gesture_listener = self.gesture.is_some().then(|| {
            let view = cx.entity().downgrade();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = view.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _ = moved.update(cx, |this, cx| this.drag_to(event.position, window, cx));
                        }
                    });
                    let released = view.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _ = released.update(cx, |this, cx| this.end_gesture(window, cx));
                        }
                    });
                },
            )
            .absolute()
            .size_0()
        });
        let picker = self.render_picker(window, cx);
        let panel = v_flex()
            .id("theme-editor-panel")
            .absolute()
            .w(width)
            .map(|d| match position {
                Some(p) => d.left(p.x).top(p.y),
                None => d.right(px(16.)).bottom(px(16.)),
            })
            .map(|d| match (shown_size, self.minimized) {
                (Some(s), false) => d.h(s.height).max_h(viewport.height - px(16.)),
                (_, true) => d,
                (None, false) => d.max_h(max_height),
            })
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .map(|d| popup::dialog_glass(d, cx))
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., if theme.is_dark() { 0.8 } else { 0.55 }),
                offset: point(px(0.), px(16.)),
                blur_radius: px(40.),
                spread_radius: px(-18.),
                inset: false,
            }])
            .text_color(theme.popover_foreground)
            .occlude()
            .track_focus(&self.focus)
            // Text fields take Escape as an action before any key-down listener sees it.
            .on_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                if this.picker.is_some() {
                    this.close_picker(true, window, cx);
                } else {
                    close(cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !event.is_held {
                    cx.stop_propagation();
                    if this.picker.is_some() {
                        this.close_picker(true, window, cx);
                    } else {
                        close(cx);
                    }
                }
            }))
            .child(
                canvas(
                    move |bounds, _, _| panel_bounds.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(header)
            .children(body)
            .when(!self.minimized, |d| d.child(footer))
            .children(resize_handle)
            .children(gesture_listener);
        div().size_full().child(panel).children(picker)
    }
}
