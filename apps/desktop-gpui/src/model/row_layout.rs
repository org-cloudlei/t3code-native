//! Sidebar thread card layouts (`packages/client-runtime/src/threadRowLayout.ts`): which items
//! each line of a card holds, stored sparse in the `sidebarRowLayout` client setting so ids are
//! never renamed and items added later take their default line.

use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Line {
    Top,
    Middle,
    Bottom,
    Hidden,
}

impl Line {
    pub const ALL: [Line; 4] = [Line::Top, Line::Middle, Line::Bottom, Line::Hidden];

    pub fn key(self) -> &'static str {
        match self {
            Line::Top => "top",
            Line::Middle => "middle",
            Line::Bottom => "bottom",
            Line::Hidden => "hidden",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Line::Top => "Top",
            Line::Middle => "Middle",
            Line::Bottom => "Bottom",
            Line::Hidden => "Hidden",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Title,
    ProjectIcon,
    ProjectName,
    Environment,
    Branch,
    Terminals,
    PullRequest,
    Issues,
    Agents,
    Subagents,
    Time,
    Spacer,
}

impl Item {
    pub const ALL: [Item; 12] = [
        Item::Title,
        Item::ProjectIcon,
        Item::ProjectName,
        Item::Environment,
        Item::Branch,
        Item::Terminals,
        Item::PullRequest,
        Item::Issues,
        Item::Agents,
        Item::Subagents,
        Item::Time,
        Item::Spacer,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Item::Title => "title",
            Item::ProjectIcon => "projectIcon",
            Item::ProjectName => "projectName",
            Item::Environment => "environment",
            Item::Branch => "branch",
            Item::Terminals => "terminals",
            Item::PullRequest => "pullRequest",
            Item::Issues => "issues",
            Item::Agents => "agents",
            Item::Subagents => "subagents",
            Item::Time => "time",
            Item::Spacer => "spacer",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Item::Title => "Thread title",
            Item::ProjectIcon => "Project icon",
            Item::ProjectName => "Project name",
            Item::Environment => "Environment",
            Item::Branch => "Branch and worktree",
            Item::Terminals => "Running terminals",
            Item::PullRequest => "Pull request",
            Item::Issues => "Linked issues",
            Item::Agents => "Provider",
            Item::Subagents => "Running subagents",
            Item::Time => "Time and status",
            Item::Spacer => "Spacer",
        }
    }

    fn parse(id: &str) -> Option<Item> {
        Item::ALL.into_iter().find(|item| item.id() == id)
    }

    /// `sidebarRowItemForms`: the default form first; empty for items with one look.
    pub fn forms(self) -> &'static [Form] {
        match self {
            Item::Environment | Item::Branch => &[Form::Wide, Form::Compact],
            Item::Title => &[Form::Truncate, Form::Wrap],
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Form {
    Wide,
    Compact,
    Truncate,
    Wrap,
}

impl Form {
    pub fn id(self) -> &'static str {
        match self {
            Form::Wide => "wide",
            Form::Compact => "compact",
            Form::Truncate => "truncate",
            Form::Wrap => "wrap",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Form::Compact => "Icon only",
            Form::Wide => "Icon and name",
            Form::Truncate => "One line",
            Form::Wrap => "Wrap to two lines",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub item: Item,
    pub form: Option<Form>,
    /// Unique within a layout, so spacers can be told apart.
    pub key: String,
}

impl Token {
    fn stored(&self) -> String {
        match self.form {
            Some(form) => format!("{}:{}", self.item.id(), form.id()),
            None => self.item.id().to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub lines: [Vec<Token>; 4],
    /// Lines kept even when empty, so every card has the same height.
    pub keep: Vec<Line>,
}

impl Layout {
    pub fn line(&self, line: Line) -> &[Token] {
        &self.lines[line.index()]
    }

    fn line_mut(&mut self, line: Line) -> &mut Vec<Token> {
        &mut self.lines[line.index()]
    }

    /// The line the title is on (`titleLine`).
    pub fn title_line(&self) -> Line {
        [Line::Top, Line::Middle, Line::Bottom]
            .into_iter()
            .find(|line| self.line(*line).iter().any(|t| t.item == Item::Title))
            .unwrap_or(Line::Middle)
    }

    pub fn shows(&self, item: Item) -> bool {
        !self.line(Line::Hidden).iter().any(|t| t.item == item)
    }

    pub fn form_of(&self, item: Item) -> Option<Form> {
        self.lines
            .iter()
            .flatten()
            .find(|t| t.item == item)
            .and_then(|t| t.form)
    }
}

/// `DEFAULT_STORED_LAYOUT`: the card as it looked before rows could be arranged.
const DEFAULT: [(Line, &[&str]); 4] = [
    (Line::Top, &["projectIcon", "projectName", "spacer", "time"]),
    (Line::Middle, &["title"]),
    (
        Line::Bottom,
        &[
            "environment:wide",
            "spacer",
            "terminals",
            "subagents",
            "pullRequest",
            "issues",
            "agents",
        ],
    ),
    (Line::Hidden, &["branch:wide"]),
];

fn parse_token(stored: &str) -> Option<(Item, Option<Form>)> {
    let mut parts = stored.split(':');
    let item = Item::parse(parts.next()?)?;
    let wanted = parts.next();
    let forms = item.forms();
    let form = (!forms.is_empty()).then(|| {
        forms
            .iter()
            .copied()
            .find(|f| Some(f.id()) == wanted)
            .unwrap_or(forms[0])
    });
    Some((item, form))
}

/// `resolveSidebarRowLayout`.
pub fn resolve(stored: &Value) -> Layout {
    let stored = stored.as_object().cloned().unwrap_or_default();
    let mut layout = Layout::default();
    let mut placed: Vec<Item> = Vec::new();
    let mut spacers = 0;
    let mut place = |layout: &mut Layout, line: Line, (item, form): (Item, Option<Form>)| {
        if item == Item::Spacer {
            if line != Line::Hidden {
                layout.line_mut(line).push(Token {
                    item,
                    form,
                    key: format!("spacer-{spacers}"),
                });
                spacers += 1;
            }
            return;
        }
        if placed.contains(&item) {
            return;
        }
        placed.push(item);
        // Every row needs its title, so a hidden title goes back to the middle line.
        let line = if item == Item::Title && line == Line::Hidden {
            Line::Middle
        } else {
            line
        };
        layout.line_mut(line).push(Token {
            item,
            form,
            key: item.id().to_owned(),
        });
    };
    let stored_line = |line: Line| -> Vec<String> {
        stored
            .get(line.key())
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let has_stored = Line::ALL.iter().any(|line| !stored_line(*line).is_empty());
    // Height is all-or-nothing: an older layout that kept one line keeps both.
    let keeps = has_stored
        && stored
            .get("keep")
            .and_then(Value::as_array)
            .is_some_and(|keep| {
                keep.iter()
                    .any(|v| matches!(v.as_str(), Some("middle" | "bottom")))
            });
    if keeps {
        layout.keep = vec![Line::Middle, Line::Bottom];
    }
    for line in Line::ALL {
        let values: Vec<String> = if has_stored {
            stored_line(line)
        } else {
            DEFAULT[line.index()].1.iter().map(|s| (*s).to_owned()).collect()
        };
        for value in values {
            if let Some(token) = parse_token(&value) {
                place(&mut layout, line, token);
            }
        }
    }
    // Items a saved layout never mentions take their default line.
    for (line, values) in DEFAULT {
        for value in values {
            if let Some(token) = parse_token(value)
                && token.0 != Item::Spacer
            {
                place(&mut layout, line, token);
            }
        }
    }
    layout
}

fn stored_lines(layout: &Layout) -> Map<String, Value> {
    let mut map = Map::new();
    for line in Line::ALL {
        map.insert(
            line.key().into(),
            json!(layout.line(line).iter().map(Token::stored).collect::<Vec<_>>()),
        );
    }
    map.insert(
        "keep".into(),
        json!(layout.keep.iter().map(|l| l.key()).collect::<Vec<_>>()),
    );
    map
}

/// `isDefaultSidebarRowLayout`, compared resolved.
pub fn is_default(layout: &Layout) -> bool {
    stored_lines(layout) == stored_lines(&resolve(&json!({})))
}

/// `storedSidebarRowLayout`: the default saves as `{}`, so later default changes reach it.
pub fn stored(layout: &Layout) -> Value {
    if is_default(layout) {
        json!({})
    } else {
        Value::Object(stored_lines(layout))
    }
}

pub fn find(layout: &Layout, key: &str) -> Option<(Line, usize, Token)> {
    Line::ALL.into_iter().find_map(|line| {
        layout
            .line(line)
            .iter()
            .position(|t| t.key == key)
            .map(|index| (line, index, layout.line(line)[index].clone()))
    })
}

fn without(layout: &Layout, key: &str) -> Layout {
    let mut next = layout.clone();
    for line in next.lines.iter_mut() {
        line.retain(|t| t.key != key);
    }
    next
}

/// `moveSidebarRowToken`: a spacer moved to Hidden is removed; the title cannot be hidden.
pub fn move_token(layout: &Layout, key: &str, line: Line, index: usize) -> Layout {
    let Some((_, _, token)) = find(layout, key) else {
        return layout.clone();
    };
    if token.item == Item::Title && line == Line::Hidden {
        return layout.clone();
    }
    let mut next = without(layout, key);
    if token.item == Item::Spacer && line == Line::Hidden {
        return next;
    }
    let target = next.line_mut(line);
    let index = index.min(target.len());
    target.insert(index, token);
    next
}

pub fn set_form(layout: &Layout, key: &str, form: Form) -> Layout {
    let mut next = layout.clone();
    for token in next.lines.iter_mut().flatten() {
        if token.key == key && token.item.forms().contains(&form) {
            token.form = Some(form);
        }
    }
    next
}

/// Both collapsible lines kept, or neither (`setSidebarRowLineKept` twice).
pub fn set_same_height(layout: &Layout, same: bool) -> Layout {
    Layout {
        keep: if same {
            vec![Line::Middle, Line::Bottom]
        } else {
            Vec::new()
        },
        ..layout.clone()
    }
}

/// `insertSidebarRowSpacer`.
pub fn insert_spacer(layout: &Layout, line: Line, index: usize) -> Layout {
    let used: Vec<&str> = layout.lines.iter().flatten().map(|t| t.key.as_str()).collect();
    let mut n = 0;
    while used.contains(&format!("spacer-{n}").as_str()) {
        n += 1;
    }
    let mut next = layout.clone();
    let target = next.line_mut(line);
    let index = index.min(target.len());
    target.insert(
        index,
        Token {
            item: Item::Spacer,
            form: None,
            key: format!("spacer-{n}"),
        },
    );
    next
}

/// `resolveSidebarRowLines`: what each visible line holds, or `None` when it folds. A line with
/// nothing but agents and spacers folds, and its agents join the title's line.
pub fn resolve_lines(
    lines: [&[Token]; 3],
    title_line: Line,
    keep: &[Line],
    has_content: impl Fn(&Token) -> bool,
) -> [Option<Vec<Token>>; 3] {
    let visible = [Line::Top, Line::Middle, Line::Bottom];
    let folds = |index: usize| {
        let line = visible[index];
        let tokens = lines[index];
        let kept = line != Line::Top && keep.contains(&line) && !tokens.is_empty();
        line != Line::Top
            && line != title_line
            && !kept
            && !tokens
                .iter()
                .any(|t| t.item != Item::Agents && t.item != Item::Spacer && has_content(t))
    };
    let folded: Vec<usize> = (1..3).filter(|index| folds(*index)).collect();
    let folded_agents: Vec<Token> = folded
        .iter()
        .flat_map(|index| lines[*index].iter().filter(|t| t.item == Item::Agents).cloned())
        .collect();
    let resolve = |index: usize| {
        if folded.contains(&index) {
            None
        } else if visible[index] == title_line {
            let mut tokens = lines[index].to_vec();
            tokens.extend(folded_agents.iter().cloned());
            Some(tokens)
        } else {
            Some(lines[index].to_vec())
        }
    };
    [resolve(0), resolve(1), resolve(2)]
}

#[cfg(test)]
mod tests {
    use super::{Form, Item, Line, insert_spacer, is_default, move_token, resolve, resolve_lines, set_form, stored};
    use serde_json::json;

    fn ids(layout: &super::Layout, line: Line) -> Vec<&'static str> {
        layout.line(line).iter().map(|t| t.item.id()).collect()
    }

    #[test]
    fn the_default_layout_is_the_old_card() {
        let layout = resolve(&json!({}));
        assert_eq!(ids(&layout, Line::Top), ["projectIcon", "projectName", "spacer", "time"]);
        assert_eq!(ids(&layout, Line::Middle), ["title"]);
        assert_eq!(ids(&layout, Line::Hidden), ["branch"]);
        assert!(is_default(&layout));
        assert_eq!(stored(&layout), json!({}));
    }

    #[test]
    fn saved_layouts_keep_new_items_and_the_title() {
        let layout = resolve(&json!({"top": ["title", "time"], "hidden": ["title", "projectIcon"]}));
        // Items never mentioned take their default line: the project name rejoins the top.
        assert_eq!(ids(&layout, Line::Top), ["title", "time", "projectName"]);
        assert!(ids(&layout, Line::Bottom).contains(&"agents"));
        assert_eq!(ids(&layout, Line::Hidden), ["projectIcon", "branch"]);
    }

    #[test]
    fn moves_forms_and_spacers_round_trip() {
        let layout = resolve(&json!({}));
        let moved = move_token(&layout, "branch", Line::Bottom, 0);
        assert_eq!(ids(&moved, Line::Bottom)[0], "branch");
        assert_eq!(move_token(&layout, "title", Line::Hidden, 0), layout);
        let removed = move_token(&layout, "spacer-0", Line::Hidden, 0);
        assert!(!ids(&removed, Line::Top).contains(&"spacer"));
        let compact = set_form(&moved, "branch", Form::Compact);
        let again = resolve(&stored(&compact));
        assert_eq!(again.form_of(Item::Branch), Some(Form::Compact));
        let spaced = insert_spacer(&layout, Line::Bottom, usize::MAX);
        assert_eq!(spaced.line(Line::Bottom).last().unwrap().key, "spacer-2");
        assert!(!is_default(&spaced));
    }

    #[test]
    fn empty_lines_fold_and_their_agents_join_the_title() {
        let layout = resolve(&json!({}));
        let lines = [layout.line(Line::Top), layout.line(Line::Middle), layout.line(Line::Bottom)];
        let resolved = resolve_lines(lines, Line::Middle, &[], |t| t.item == Item::Agents || t.item == Item::Title);
        assert!(resolved[2].is_none());
        assert_eq!(resolved[1].as_ref().unwrap().last().unwrap().item, Item::Agents);
        let kept = resolve_lines(lines, Line::Middle, &[Line::Middle, Line::Bottom], |_| false);
        assert!(kept[2].is_some());
    }
}
