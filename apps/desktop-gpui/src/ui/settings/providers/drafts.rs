//! Text fields that commit when they lose focus or on Enter (`ui/draft-input.tsx`,
//! `useCommitOnBlur`), kept by key across renders so lists of rows (variables, arguments,
//! custom models) each hold their own field.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Saves a committed draft; `false` rejects it, and the field keeps the typed text.
pub type Commit = Rc<dyn Fn(String, &mut Window, &mut App) -> bool>;

#[derive(Clone, Copy, Default)]
pub struct DraftOptions {
    /// `type="password"`.
    pub masked: bool,
    pub align: Option<TextAlign>,
}

struct Draft {
    state: Entity<InputState>,
    placeholder: SharedString,
    /// The source value the field last showed.
    shown: Rc<RefCell<String>>,
    /// A committed value waiting for its echo, and the source value it was committed against.
    pending: Rc<RefCell<Option<(String, String)>>>,
    rejected: Rc<RefCell<bool>>,
    commit: Rc<RefCell<Option<Commit>>>,
    used: bool,
    _subscription: Subscription,
}

pub struct Drafts {
    map: HashMap<SharedString, Draft>,
    /// Where Enter moves focus, which blurs the field as the web's Enter does.
    focus: FocusHandle,
}

impl Drafts {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            map: HashMap::new(),
            focus,
        }
    }

    /// The field for `key`, showing `value` unless it is being edited, saving through `commit`.
    #[allow(clippy::too_many_arguments)]
    pub fn input(
        &mut self,
        key: impl Into<SharedString>,
        value: &str,
        placeholder: &str,
        options: DraftOptions,
        window: &mut Window,
        cx: &mut App,
        commit: impl Fn(String, &mut Window, &mut App) -> bool + 'static,
    ) -> Entity<InputState> {
        let key = key.into();
        let draft = self
            .map
            .entry(key)
            .or_insert_with(|| create(value, options, self.focus.clone(), window, cx));
        draft.used = true;
        *draft.commit.borrow_mut() = Some(Rc::new(commit));
        let state = draft.state.clone();
        if draft.placeholder.as_ref() != placeholder {
            draft.placeholder = SharedString::from(placeholder.to_owned());
            let placeholder = draft.placeholder.clone();
            state.update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        }
        let focused = state.read(cx).focus_handle(cx).is_focused(window);
        let pending = draft.pending.borrow().clone();
        let shown_value = match pending {
            Some((committed, against)) if against == value => committed,
            _ => {
                draft.pending.borrow_mut().take();
                value.to_owned()
            }
        };
        let rejected = *draft.rejected.borrow();
        if !focused && !rejected && state.read(cx).value().as_ref() != shown_value {
            state.update(cx, |s, cx| s.set_value(shown_value.clone(), window, cx));
        }
        if !focused && !rejected {
            *draft.shown.borrow_mut() = value.to_owned();
        }
        state
    }

    /// Whether the field's last commit was refused (`aria-invalid`).
    pub fn rejected(&self, key: &str) -> bool {
        self.map
            .get(key)
            .is_some_and(|draft| *draft.rejected.borrow())
    }

    /// Starts a render: fields not asked for again before [`Drafts::sweep`] are dropped.
    pub fn mark(&mut self) {
        for draft in self.map.values_mut() {
            draft.used = false;
        }
    }

    pub fn sweep(&mut self) {
        self.map.retain(|_, draft| draft.used);
    }

    /// Every field, so "/" types into them instead of jumping to search.
    pub fn inputs(&self) -> Vec<Entity<InputState>> {
        self.map.values().map(|d| d.state.clone()).collect()
    }
}

fn create(
    value: &str,
    options: DraftOptions,
    focus: FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> Draft {
    let state = cx.new(|cx| {
        let mut state = InputState::new(window, cx).masked(options.masked);
        if let Some(align) = options.align {
            state.set_text_align(align, cx);
        }
        state.set_value(value.to_owned(), window, cx);
        state
    });
    let shown = Rc::new(RefCell::new(value.to_owned()));
    let pending: Rc<RefCell<Option<(String, String)>>> = Rc::new(RefCell::new(None));
    let rejected = Rc::new(RefCell::new(false));
    let commit: Rc<RefCell<Option<Commit>>> = Rc::new(RefCell::new(None));
    let subscription = {
        let (shown, pending, rejected, commit) =
            (shown.clone(), pending.clone(), rejected.clone(), commit.clone());
        window.subscribe(&state, cx, move |state, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    *rejected.borrow_mut() = false;
                    return;
                }
                InputEvent::PressEnter { .. } => {
                    // Enter blurs the field; the blur commits.
                    focus.focus(window, cx);
                    return;
                }
                InputEvent::Blur => {}
                _ => return,
            }
            let next = state.read(cx).value().to_string();
            let source = shown.borrow().clone();
            let last = pending
                .borrow()
                .as_ref()
                .map(|(committed, _)| committed.clone())
                .unwrap_or_else(|| source.clone());
            if next == last {
                return;
            }
            let Some(save) = commit.borrow().clone() else {
                return;
            };
            if save(next.clone(), window, cx) {
                *rejected.borrow_mut() = false;
                *pending.borrow_mut() = Some((next, source));
            } else {
                *rejected.borrow_mut() = true;
            }
            window.refresh();
        })
    };
    Draft {
        state,
        placeholder: SharedString::default(),
        shown,
        pending,
        rejected,
        commit,
        used: true,
        _subscription: subscription,
    }
}
