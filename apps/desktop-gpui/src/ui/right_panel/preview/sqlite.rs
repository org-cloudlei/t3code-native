//! A SQLite database (`BinaryViewer`'s database view over `binaryPreview.worker`): SQLite opens
//! the file's bytes in memory, read-only, on a thread of its own. A table shows 50 rows at a
//! time, at most 50 columns and 1,024 characters a cell, blobs by their size.

use crate::i18n::t_jsx;
use super::{failure, fetch, loading, notice, toolbar};
use super::table::{columns_label, rows_label};
use crate::model::file_preview::{format_size, group_digits};
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `SQLITE_PAGE_SIZE`.
pub const PAGE: usize = 50;
const MAX_TABLES: usize = 100;
const MAX_COLUMNS: usize = 50;

/// `quote`: an identifier in double quotes.
fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub struct Database {
    connection: rusqlite::Connection,
    tables: Vec<(String, u64)>,
}

/// The worker's `sqlite` open: the user tables (not virtual ones) and their row counts.
pub fn open(bytes: &[u8]) -> Result<Database, String> {
    let failed = |_| "Could not read this file.".to_owned();
    let mut connection = rusqlite::Connection::open_in_memory().map_err(failed)?;
    connection
        .deserialize_read_exact("main", std::io::Cursor::new(bytes), bytes.len(), true)
        .map_err(failed)?;
    connection
        .execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")
        .map_err(failed)?;
    let names: Vec<String> = connection
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type='table' AND substr(name, 1, 7) != 'sqlite_' AND sql NOT LIKE 'CREATE VIRTUAL TABLE%' ORDER BY name LIMIT 101",
        )
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<_, _>>()
        })
        .map_err(failed)?;
    if names.len() > MAX_TABLES {
        return Err("Database previews are limited to 100 tables.".into());
    }
    let mut tables = Vec::with_capacity(names.len());
    for name in names {
        let count: i64 = connection
            .query_row(&format!("SELECT count(*) FROM {}", quote(&name)), [], |row| row.get(0))
            .map_err(failed)?;
        tables.push((name, count.max(0) as u64));
    }
    Ok(Database { connection, tables })
}

impl Database {
    /// The worker's `rows`: the shown columns and a page of text cells.
    pub fn rows(&self, table: &str, page: usize) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
        if !self.tables.iter().any(|(name, _)| name == table) {
            return Err("This table is unavailable.".into());
        }
        let failed = |_| "This table is unavailable.".to_owned();
        let mut columns: Vec<String> = self
            .connection
            .prepare(&format!("PRAGMA table_xinfo({})", quote(table)))
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| Ok((row.get::<_, String>(1)?, row.get::<_, i64>(6)?)))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(failed)?
            .into_iter()
            .filter(|(_, hidden)| *hidden != 1)
            .map(|(name, _)| name)
            .collect();
        columns.truncate(MAX_COLUMNS);
        if columns.is_empty() {
            return Ok((columns, Vec::new()));
        }
        let fields: Vec<String> = columns
            .iter()
            .map(|name| {
                let field = quote(name);
                format!(
                    "CASE WHEN typeof({field}) = 'blob' THEN '[blob: ' || length({field}) || CASE length({field}) WHEN 1 THEN ' byte]' ELSE ' bytes]' END ELSE substr(CAST({field} AS TEXT), 1, 1024) END"
                )
            })
            .collect();
        let query = format!(
            "SELECT {} FROM {} LIMIT {PAGE} OFFSET {}",
            fields.join(","),
            quote(table),
            page * PAGE
        );
        let count = columns.len();
        let rows = self
            .connection
            .prepare(&query)
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| {
                        (0..count)
                            .map(|index| {
                                Ok(row
                                    .get::<_, Option<String>>(index)?
                                    .unwrap_or_else(|| "NULL".into()))
                            })
                            .collect::<Result<Vec<_>, _>>()
                    })?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(failed)?;
        Ok((columns, rows))
    }
}

enum Job {
    Rows { table: String, page: usize },
}

enum Event {
    Opened(Vec<(String, u64)>),
    Rows {
        table: String,
        page: usize,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Failed(String),
}

fn serve(bytes: Vec<u8>, jobs: async_channel::Receiver<Job>, events: async_channel::Sender<Event>) {
    let database = match open(&bytes) {
        Ok(database) => database,
        Err(error) => {
            let _ = events.send_blocking(Event::Failed(error));
            return;
        }
    };
    drop(bytes);
    if events.send_blocking(Event::Opened(database.tables.clone())).is_err() {
        return;
    }
    while let Ok(Job::Rows { table, page }) = jobs.recv_blocking() {
        let event = match database.rows(&table, page) {
            Ok((columns, rows)) => Event::Rows {
                table,
                page,
                columns,
                rows,
            },
            Err(error) => Event::Failed(error),
        };
        if events.send_blocking(event).is_err() {
            return;
        }
    }
}

enum Status {
    Loading,
    Failed(String),
    Ready,
}

pub struct SqlitePreview {
    status: Status,
    size: Option<u64>,
    jobs: Option<async_channel::Sender<Job>>,
    tables: Vec<(String, u64)>,
    table: Option<String>,
    page: usize,
    rows: Option<(Vec<SharedString>, Vec<Vec<SharedString>>)>,
    scroll: ScrollHandle,
    _events: Option<Task<()>>,
}

impl SqlitePreview {
    pub fn new(reply: fetch::Reply, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            status: Status::Loading,
            size: None,
            jobs: None,
            tables: Vec::new(),
            table: None,
            page: 0,
            rows: None,
            scroll: ScrollHandle::new(),
            _events: None,
        };
        this._events = Some(cx.spawn(async move |this, cx| {
            let bytes = match reply.recv().await {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.status = Status::Failed(error);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let size = bytes.len() as u64;
            let (jobs, inbox) = async_channel::unbounded();
            let (events, results) = async_channel::unbounded();
            let _ = std::thread::Builder::new()
                .name("sqlite-preview".into())
                .spawn(move || serve(bytes, inbox, events));
            let _ = this.update(cx, |this, _| {
                this.size = Some(size);
                this.jobs = Some(jobs);
            });
            while let Ok(event) = results.recv().await {
                let alive = this
                    .update(cx, |this, cx| {
                        this.receive(event);
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        }));
        this
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Opened(tables) => {
                self.status = Status::Ready;
                self.tables = tables;
                if let Some((first, _)) = self.tables.first().cloned() {
                    self.select(first, 0);
                }
            }
            Event::Rows {
                table,
                page,
                columns,
                rows,
            } if Some(&table) == self.table.as_ref() && page == self.page => {
                self.rows = Some((
                    columns.into_iter().map(SharedString::from).collect(),
                    rows.into_iter()
                        .map(|row| row.into_iter().map(SharedString::from).collect())
                        .collect(),
                ));
            }
            Event::Rows { .. } => {}
            Event::Failed(error) => self.status = Status::Failed(error),
        }
    }

    fn select(&mut self, table: String, page: usize) {
        self.table = Some(table.clone());
        self.page = page;
        self.rows = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        if let Some(jobs) = &self.jobs {
            let _ = jobs.try_send(Job::Rows { table, page });
        }
    }
}


impl Render for SqlitePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        match &self.status {
            Status::Loading => return loading(cx),
            Status::Failed(error) => return failure(error.clone(), None, cx),
            Status::Ready => {}
        }
        let Some((name, count)) = self
            .table
            .as_ref()
            .and_then(|name| self.tables.iter().find(|(table, _)| table == name))
            .cloned()
        else {
            return div()
                .p_6()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(t_jsx("This database has no readable tables."))
                .into_any_element();
        };
        let busy = self.rows.is_none();
        let page = self.page;
        let choices = self
            .tables
            .iter()
            .map(|(table, count)| {
                crate::ui::settings::kit::choice(table.clone(), format!("{table} ({})", rows_label(*count)))
            })
            .collect();
        let view = cx.entity().downgrade();
        let picker = crate::ui::settings::kit::select("sqlite-table", choices, name.clone(), move |value, _, cx| {
            let _ = view.update(cx, |this, cx| {
                if this.rows.is_some() {
                    this.select(value.to_string(), 0);
                    cx.notify();
                }
            });
        })
        .width(240.)
        .enabled(!busy);
        let range = if count == 0 {
            crate::i18n::t("0 rows")
        } else {
            crate::i18n::t_with(
                "{start}–{end} of {total}",
                &[
                    ("start", &group_digits((page * PAGE + 1) as u64)),
                    ("end", &group_digits(count.min(((page + 1) * PAGE) as u64))),
                    ("total", &group_digits(count)),
                ],
            )
        };
        let previous = name.clone();
        let next = name.clone();
        let has_next = ((page + 1) * PAGE) < count as usize;
        let bar = toolbar(cx)
            .gap_2()
            .px_3()
            .text_color(theme.foreground)
            .child(div().min_w(px(128.)).flex_1().child(picker))
            .child(
                super::action("sqlite-previous", Lucide::ChevronLeft, "Previous rows", None, !busy && page > 0, cx)
                    .when(!busy && page > 0, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.select(previous.clone(), page - 1);
                            cx.notify();
                        }))
                    }),
            )
            .child(div().flex_none().child(range))
            .child(
                super::action("sqlite-next", Lucide::ChevronRight, "Next rows", None, !busy && has_next, cx)
                    .when(!busy && has_next, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.select(next.clone(), page + 1);
                            cx.notify();
                        }))
                    }),
            );
        let columns = self
            .rows
            .as_ref()
            .map_or_else(|| crate::i18n::t("… columns"), |(columns, _)| columns_label(columns.len() as u64));
        let size = self.size.map_or(String::new(), |size| format!(" · {}", format_size(size)));
        let status = div()
            .flex_none()
            .border_b_1()
            .border_color(theme.border.opacity(0.6))
            .px_3()
            .py_2()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(format!("{} · {columns}{size}", rows_label(count)));
        let rule = theme.border.opacity(0.6);
        let stripe = theme.muted.opacity(0.3);
        let body: AnyElement = match &self.rows {
            None => loading(cx),
            Some((columns, rows)) => {
                // `min-w-32 max-w-80` cells at their widest line.
                let measure = |text: &str, weight: FontWeight| {
                    let font = Font {
                        family: theme.font_family.clone(),
                        weight,
                        ..Font::default()
                    };
                    text.lines()
                        .take(8)
                        .map(|line| {
                            let line: String = line.chars().take(80).collect();
                            let run = TextRun {
                                len: line.len(),
                                font: font.clone(),
                                color: Hsla::default(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            f32::from(
                                window
                                    .text_system()
                                    .shape_line(line.into(), px(12.), &[run], None)
                                    .width,
                            )
                        })
                        .fold(0f32, f32::max)
                };
                let widths: Vec<f32> = columns
                    .iter()
                    .enumerate()
                    .map(|(index, column)| {
                        let widest = rows
                            .iter()
                            .filter_map(|row| row.get(index))
                            .map(|cell| measure(cell, FontWeight::NORMAL))
                            .fold(measure(column, FontWeight::MEDIUM), f32::max);
                        (widest + 25.).clamp(128., 320.)
                    })
                    .collect();
                let header = h_flex().children(columns.iter().zip(&widths).map(|(column, width)| {
                    div()
                        .w(px(*width))
                        .flex_none()
                        .px_3()
                        .py_2()
                        .border_r_1()
                        .border_b_1()
                        .border_color(rule)
                        .bg(theme.background)
                        .font_weight(FontWeight::MEDIUM)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(column.clone())
                }));
                let lines = rows.iter().enumerate().map(|(index, row)| {
                    h_flex()
                        .items_stretch()
                        .when(index % 2 == 1, |d| d.bg(stripe))
                        .children(row.iter().zip(&widths).map(|(cell, width)| {
                            div()
                                .w(px(*width))
                                .flex_none()
                                .px_3()
                                .py(px(6.))
                                .border_r_1()
                                .border_b_1()
                                .border_color(rule)
                                .child(cell.clone())
                        }))
                });
                div()
                    .id("sqlite-rows")
                    .debug_selector(|| "Database table".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .tw_xs()
                    .child(v_flex().min_w_full().child(header).children(lines))
                    .when(rows.is_empty(), |d| {
                        d.child(
                            div()
                                .p_6()
                                .text_color(theme.muted_foreground)
                                .child(t_jsx("This table is empty.")),
                        )
                    })
                    .into_any_element()
            }
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(bar)
            .child(status)
            .child(notice(
                t_jsx("Read-only. Up to 50 columns and 1,024 characters per cell. Blob contents are omitted."),
                cx,
            ))
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{PAGE, open};

    /// A database of `people` (with a blob column) and a view, serialized.
    pub(crate) fn fixture() -> Vec<u8> {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE people(id INTEGER PRIMARY KEY, name TEXT, photo BLOB, note TEXT);
                 CREATE TABLE \"odd \"\"name\"(x);
                 CREATE VIEW names AS SELECT name FROM people;",
            )
            .unwrap();
        for index in 0..60 {
            connection
                .execute(
                    "INSERT INTO people(name, photo, note) VALUES (?1, ?2, ?3)",
                    rusqlite::params![
                        format!("Person {index}"),
                        if index == 0 { vec![1u8] } else { vec![1u8, 2, 3] },
                        if index == 1 { None } else { Some("x".repeat(2000)) },
                    ],
                )
                .unwrap();
        }
        connection.serialize("main").unwrap().to_vec()
    }

    #[test]
    fn tables_and_pages_read_like_the_worker() {
        let database = open(&fixture()).unwrap();
        assert_eq!(
            database.tables,
            vec![("odd \"name".to_owned(), 0), ("people".to_owned(), 60)]
        );
        let (columns, rows) = database.rows("people", 0).unwrap();
        assert_eq!(columns, ["id", "name", "photo", "note"]);
        assert_eq!(rows.len(), PAGE);
        assert_eq!(rows[0][2], "[blob: 1 byte]");
        assert_eq!(rows[1][2], "[blob: 3 bytes]");
        assert_eq!(rows[1][3], "NULL");
        assert_eq!(rows[0][3].len(), 1024);
        assert_eq!(database.rows("people", 1).unwrap().1.len(), 10);
        assert!(database.rows("names", 0).is_err());
        assert!(open(b"not a database").is_err());
    }
}
