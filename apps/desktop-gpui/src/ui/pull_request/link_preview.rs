//! `PullRequestLinkPreview`'s card: what `pullRequests.preview` says of a pull request a link
//! points at (its repository, number, state, title, author and age), read while the card shows
//! and kept a minute, as the web's environment query keeps it.

use crate::model::change_request::{Actor, Reference, state_key, state_label};
use crate::state::Stores;
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long the pointer rests on a link before its card opens, and lingers after it leaves.
pub const OPEN_DELAY: Duration = Duration::from_millis(350);
pub const CLOSE_DELAY: Duration = Duration::from_millis(120);
/// `PreviewCardPopup className="w-80"`.
pub const WIDTH: f32 = 320.;
const STALE: Duration = Duration::from_secs(60);

/// `PullRequestPreview`.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub repository: String,
    pub number: u64,
    pub title: String,
    /// `None` for a deleted account (`author: null`), shown as `ghost`.
    pub author: Option<Actor>,
    pub state: String,
    pub is_draft: bool,
    pub created_at: String,
}

impl Preview {
    pub fn parse(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            repository: text("repository")?,
            number: value.get("number").and_then(Value::as_u64).filter(|n| *n > 0)?,
            title: text("title")?,
            author: value
                .get("author")
                .filter(|a| !a.is_null())
                .and_then(|a| serde_json::from_value(a.clone()).ok()),
            state: text("state")?,
            is_draft: value.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
            created_at: text("createdAt").unwrap_or_default(),
        })
    }
}

enum Read {
    Pending,
    Loaded(Rc<Preview>),
    Failed,
}

#[derive(Default)]
pub struct Previews {
    reads: HashMap<String, (Read, Instant)>,
}

struct Global(Entity<Previews>);
impl gpui_kit::Global for Global {}

pub fn store(cx: &mut App) -> Entity<Previews> {
    if let Some(global) = cx.try_global::<Global>() {
        return global.0.clone();
    }
    let entity = cx.new(|_| Previews::default());
    cx.set_global(Global(entity.clone()));
    entity
}

/// What a card shows: the preview, or the caller's fallback once the read failed.
pub enum Shown {
    Nothing,
    Card(Rc<Preview>),
    Failed,
}

impl Previews {
    /// Reads the preview unless a fresh one is here or on its way.
    pub fn ensure(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let key = reference.key();
        if self.reads.get(&key).is_some_and(|(read, at)| matches!(read, Read::Pending) || at.elapsed() < STALE) {
            return;
        }
        self.reads.insert(key.clone(), (Read::Pending, Instant::now()));
        let reply = Stores::get(cx).client.call_with_reply("pullRequests.preview", reference.to_json());
        cx.spawn(async move |this, cx| {
            let read = match reply.recv().await {
                Ok(Ok(value)) => Preview::parse(&value).map_or(Read::Failed, |p| Read::Loaded(Rc::new(p))),
                _ => Read::Failed,
            };
            let _ = this.update(cx, |this, cx| {
                this.reads.insert(key, (read, Instant::now()));
                cx.notify();
            });
        })
        .detach();
    }

    /// `card = preview ?? summary`: a newer read replaces an older one only once it lands.
    pub fn shown(&self, reference: &Reference) -> Shown {
        match self.reads.get(&reference.key()) {
            Some((Read::Loaded(preview), _)) => Shown::Card(preview.clone()),
            Some((Read::Failed, _)) => Shown::Failed,
            _ => Shown::Nothing,
        }
    }
}

/// The pull request the panel already read, standing in while the preview is on its way
/// (`useSharedPullRequestSummary`); it carries no age of its own.
pub fn summary(reference: &Reference, cx: &App) -> Option<Preview> {
    let detail = super::store::read(cx)?.slot(reference)?.detail.clone()?;
    Some(Preview {
        repository: detail.repository.clone(),
        number: detail.number,
        title: detail.title.clone(),
        author: detail.author.clone(),
        state: detail.state.clone(),
        is_draft: detail.is_draft,
        created_at: String::new(),
    })
}

/// The card's contents (`p-3`): repository, number and state, then the title, then the author
/// and when it was opened.
pub fn card(preview: &Preview, window: &mut Window, cx: &mut App) -> Div {
    let theme = cx.theme().clone();
    let key = state_key(&preview.state, preview.is_draft);
    let (icon, tone) = super::parts::state_glyph(key, cx);
    let author = match &preview.author {
        None => "ghost".to_owned(),
        Some(actor) => match actor.name.as_deref().filter(|name| *name != actor.login) {
            Some(name) => format!("{name} (@{})", actor.login),
            None => actor.login.clone(),
        },
    };
    let login = preview.author.as_ref().map_or("ghost", |a| a.login.as_str()).to_owned();
    let avatar = crate::ui::avatar::avatar(
        &login,
        preview.author.as_ref().and_then(|a| a.avatar_url.as_deref()),
        16.,
        window,
        cx,
    );
    let opened = (!preview.created_at.is_empty())
        .then(|| crate::i18n::t_text("opened {1}", &[&crate::ui::pages::ago(&preview.created_at)], None));
    v_flex()
        .p_3()
        .min_w_0()
        .child(
            h_flex()
                .min_w_0()
                .gap(px(6.))
                .tw_2xs()
                .text_color(theme.muted_foreground)
                .child(div().min_w_0().truncate().child(preview.repository.clone()))
                .child(div().flex_none().child(format!("#{}", preview.number)))
                .child(div().child("·"))
                .child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .child(icon.size(px(12.)).text_color(tone))
                        .child(state_label(key)),
                ),
        )
        .child(
            div()
                .mt_1()
                .tw(14., 19.25)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(preview.title.clone()),
        )
        .child(
            h_flex()
                .mt_2()
                .min_w_0()
                .gap(px(6.))
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(avatar)
                .child(div().min_w_0().truncate().child(author))
                .when_some(opened, |d, opened| {
                    d.child(div().child("·")).child(div().flex_none().child(opened))
                }),
        )
}

/// `PreviewCardPopup`: `rounded-lg border bg-popover shadow-lg`, above its link.
pub fn popup(content: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .w(px(WIDTH))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow(vec![
            BoxShadow {
                color: hsla(0., 0., 0., 0.1),
                offset: point(px(0.), px(10.)),
                blur_radius: px(15.),
                spread_radius: px(-3.),
                inset: false,
            },
            BoxShadow {
                color: hsla(0., 0., 0., 0.1),
                offset: point(px(0.), px(4.)),
                blur_radius: px(6.),
                spread_radius: px(-4.),
                inset: false,
            },
        ])
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::Preview;
    use serde_json::json;

    #[test]
    fn previews_read_the_contract_and_keep_ghosts() {
        let preview = Preview::parse(&json!({
            "projectId": "p", "repository": "acme/app", "number": 7, "title": "Fix it",
            "url": "https://github.com/acme/app/pull/7", "author": null, "state": "open",
            "isDraft": true, "createdAt": "2026-11-30T10:00:00.000Z"
        }))
        .unwrap();
        assert_eq!(preview.author, None);
        assert!(preview.is_draft);
        assert_eq!(preview.repository, "acme/app");
        assert!(Preview::parse(&json!({"repository": "a/b", "number": 0, "title": "x", "state": "open"})).is_none());
    }
}
