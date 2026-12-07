//! The CSV / TSV table (spec 022 contracts/desktop.md "CSV"): gpui-kit's
//! `DataTable` over a parsed `Table`, a row-number column, view-only sort,
//! delimiter / encoding menus and the header toggle. Parsing and sorting run
//! off the UI thread; the old table stays until the new one is ready.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::base::v_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::keys;
use crate::preview::csv::{
    self, Delimiter, Encoding, SortDir, Table, column_name, column_widths, shown,
};
use crate::ui::preview::CopyCells;
use crate::ui::theme::{Look, MONO_FAMILY, TEXT_BODY, TEXT_SMALL, UI_FAMILY};

/// Sorting more rows than this runs in the background with a note.
const SORT_INLINE: u32 = 100_000;

fn group(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub struct CsvDelegate {
    table: Arc<Table>,
    order: Option<Arc<Vec<u32>>>,
    header: bool,
    delimiter: Delimiter,
    widths: Vec<u32>,
    sort: Option<(u32, SortDir)>,
    sorting: bool,
    muted: Hsla,
}

impl CsvDelegate {
    /// The table row shown at view row `ix`.
    fn row(&self, ix: usize) -> u32 {
        match &self.order {
            Some(o) => o.get(ix).copied().unwrap_or(0),
            None => ix as u32 + u32::from(self.header),
        }
    }

    fn data_rows(&self) -> u32 {
        self.table.rows().saturating_sub(u32::from(self.header))
    }

    /// Sorts by the current column (inline, or in the background for big tables).
    fn resort(&mut self, cx: &mut Context<TableState<Self>>) {
        let Some((col, dir)) = self.sort else {
            self.order = None;
            cx.notify();
            return;
        };
        let (table, header, d) = (self.table.clone(), self.header, self.delimiter);
        if table.rows() <= SORT_INLINE {
            self.order = Some(Arc::new(csv::sort(&table, col, dir, header, d)));
            cx.notify();
            return;
        }
        self.sorting = true;
        cx.notify();
        cx.spawn(async move |state, cx| {
            let order = cx
                .background_executor()
                .spawn(async move { csv::sort(&table, col, dir, header, d) })
                .await;
            let _ = state.update(cx, |s, cx| {
                let d = s.delegate_mut();
                if d.sort == Some((col, dir)) {
                    d.order = Some(Arc::new(order));
                }
                d.sorting = false;
                cx.notify();
            });
        })
        .detach();
    }
}

impl TableDelegate for CsvDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.table.columns as usize + 1
    }

    fn rows_count(&self, _: &App) -> usize {
        self.data_rows() as usize
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        if col_ix == 0 {
            let digits = group(self.data_rows().max(1)).len() as f32;
            return Column::new("row", "#")
                .width(px((digits * 8.0 + 20.0).clamp(40.0, 120.0)))
                .fixed_left()
                .resizable(false)
                .text_right();
        }
        let c = col_ix as u32 - 1;
        let name = if self.header {
            shown(self.table.cell(0, c)).into_owned()
        } else {
            column_name(c)
        };
        let chars = self.widths.get(c as usize).copied().unwrap_or(8) as f32;
        let mut col = Column::new(format!("c{c}"), name)
            .width(px((chars * 8.0 + 20.0).clamp(48.0, 480.0)))
            .min_width(px(48.))
            .max_width(px(480.))
            .sortable();
        if let Some((sc, dir)) = self.sort
            && sc == c
        {
            col = match dir {
                SortDir::Asc => col.ascending(),
                SortDir::Desc => col.descending(),
            };
        }
        col
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if col_ix == 0 {
            return;
        }
        let c = col_ix as u32 - 1;
        self.sort = match sort {
            ColumnSort::Ascending => Some((c, SortDir::Asc)),
            ColumnSort::Descending => Some((c, SortDir::Desc)),
            ColumnSort::Default => None,
        };
        self.resort(cx);
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .truncate()
            .font_family(UI_FAMILY)
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(TEXT_SMALL))
            .child(self.column(col_ix, cx).name)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if col_ix == 0 {
            return div()
                .w_full()
                .text_right()
                .text_size(px(TEXT_SMALL))
                .text_color(self.muted)
                .child(group(row_ix as u32 + 1))
                .into_any_element();
        }
        let cell = self.table.cell(self.row(row_ix), col_ix as u32 - 1);
        let text = shown(cell).into_owned();
        let long = text.chars().count() > 40 || text.len() < cell.len();
        let full = SharedString::from(cell.to_owned());
        div()
            .id(("csv-cell", row_ix * 1024 + col_ix))
            .w_full()
            .truncate()
            .font_family(MONO_FAMILY)
            .text_size(px(TEXT_BODY))
            .child(text)
            .when(long, |d| {
                d.tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
            })
            .into_any_element()
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        if col_ix == 0 {
            return Some(group(row_ix as u32 + 1).into());
        }
        Some(
            shown(self.table.cell(self.row(row_ix), col_ix as u32 - 1))
                .into_owned()
                .into(),
        )
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        if col_ix == 0 {
            return (row_ix + 1).to_string();
        }
        self.table
            .cell(self.row(row_ix), col_ix as u32 - 1)
            .to_owned()
    }
}

/// A CSV file as a table.
pub struct TableView {
    name: String,
    tsv: bool,
    /// The file's bytes (encoding changes decode them again).
    bytes: Arc<Vec<u8>>,
    detected: Encoding,
    encoding: Encoding,
    state: Entity<TableState<CsvDelegate>>,
    /// Parsed at least once.
    ready: bool,
    parsing: Option<Arc<AtomicBool>>,
    _parse: Option<Task<()>>,
}

impl Focusable for TableView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl TableView {
    pub fn new(
        name: &str,
        tsv: bool,
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let detected = csv::detect_encoding(&bytes);
        let delegate = CsvDelegate {
            table: Arc::new(Table::default()),
            order: None,
            header: true,
            delimiter: if tsv {
                Delimiter::Tab
            } else {
                Delimiter::Comma
            },
            widths: Vec::new(),
            sort: None,
            sorting: false,
            muted: Look::get(cx).muted,
        };
        let state = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .cell_selectable(true)
                .row_selectable(true)
                .row_header(false)
                .col_movable(false)
        });
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let mut v = Self {
            name: name.to_owned(),
            tsv,
            bytes: Arc::new(bytes),
            detected,
            encoding: detected,
            state,
            ready: false,
            parsing: None,
            _parse: None,
        };
        v.parse(None, true, cx);
        v
    }

    /// Parses `text` (or the bytes in the current encoding) off the UI thread;
    /// `sniff` picks the delimiter again.
    fn parse(&mut self, text: Option<String>, sniff: bool, cx: &mut Context<Self>) {
        if let Some(c) = self.parsing.take() {
            c.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.parsing = Some(cancel.clone());
        let (bytes, enc, tsv) = (self.bytes.clone(), self.encoding, self.tsv);
        let current = self.state.read(cx).delegate().delimiter;
        let task = cx.background_spawn(async move {
            let text = text.unwrap_or_else(|| csv::decode(&bytes, enc));
            let d = if sniff {
                csv::sniff(&text, tsv)
            } else {
                current
            };
            let table = csv::parse(&text, d, &cancel).ok()?;
            let widths = column_widths(&table, 200);
            Some((table, d, widths))
        });
        self._parse = Some(cx.spawn(async move |this, cx| {
            let Some((table, d, widths)) = task.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                v.parsing = None;
                v.ready = true;
                v.state.update(cx, |s, cx| {
                    let top = s.visible_range().rows().start;
                    let del = s.delegate_mut();
                    del.table = Arc::new(table);
                    del.delimiter = d;
                    del.widths = widths;
                    if del.sort.is_some_and(|(c, _)| c >= del.table.columns) {
                        del.sort = None;
                    }
                    del.resort(cx);
                    let rows = del.data_rows() as usize;
                    s.refresh(cx);
                    if rows > 0 && top > 0 {
                        s.scroll_to_row(top.min(rows - 1), cx);
                    }
                });
                cx.notify();
            });
        }));
    }

    /// New bytes from disk (keeps sort, delimiter, encoding, header, scroll row).
    pub fn set_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.bytes = Arc::new(bytes);
        self.parse(None, false, cx);
    }

    /// The editor buffer after the pause (Table | Code).
    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.parse(Some(text), false, cx);
    }

    fn set_delimiter(&mut self, d: Delimiter, cx: &mut Context<Self>) {
        self.state.update(cx, |s, _| s.delegate_mut().delimiter = d);
        self.parse(None, false, cx);
    }

    fn set_encoding(&mut self, e: Encoding, cx: &mut Context<Self>) {
        self.encoding = e;
        self.parse(None, false, cx);
    }

    fn toggle_header(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            let d = s.delegate_mut();
            d.header = !d.header;
            d.resort(cx);
            s.refresh(cx);
        });
        cx.notify();
    }

    /// Ctrl+C: the selected cell, or the selected row as tab-separated text.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let d = s.delegate();
        let text = match (s.selected_cell(), s.selected_row()) {
            (Some((r, c)), _) if c > 0 => d.table.cell(d.row(r), c as u32 - 1).to_owned(),
            (_, Some(r)) => (0..d.table.columns)
                .map(|c| d.table.cell(d.row(r), c).to_owned())
                .collect::<Vec<_>>()
                .join("\t"),
            _ => return,
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// `12,431 rows × 8 columns` (+ `cut to 1,000,000 rows`).
    pub fn facts(&self, cx: &App) -> Vec<String> {
        if !self.ready {
            return Vec::new();
        }
        let d = self.state.read(cx).delegate();
        let mut out = vec![format!(
            "{} rows × {} columns",
            group(d.data_rows()),
            group(d.table.columns)
        )];
        if d.table.truncated.rows {
            out.push(format!("cut to {} rows", group(csv::MAX_ROWS)));
        }
        if d.sorting {
            out.push("Sorting…".into());
        }
        out
    }

    /// Delimiter and encoding menus, the header toggle.
    pub fn controls(view: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let v = view.read(cx);
        let d = v.state.read(cx).delegate();
        let (current, header) = (d.delimiter, d.header);
        let (enc, detected) = (v.encoding, v.detected);
        let (a, b, c) = (view.clone(), view.clone(), view.clone());
        vec![
            Button::new("csv-delimiter")
                .ghost()
                .xsmall()
                .label(format!("{} ▾", current.label()))
                .tooltip("Delimiter")
                .dropdown_menu(move |mut menu, _, _| {
                    for d in Delimiter::ALL {
                        let a = a.clone();
                        menu = menu.item(
                            PopupMenuItem::new(d.label())
                                .checked(d == current)
                                .on_click(move |_, _, cx| {
                                    a.update(cx, |v, cx| v.set_delimiter(d, cx))
                                }),
                        );
                    }
                    menu
                })
                .into_any_element(),
            Button::new("csv-encoding")
                .ghost()
                .xsmall()
                .label(format!("{} ▾", enc.label()))
                .tooltip("Encoding")
                .dropdown_menu(move |mut menu, _, _| {
                    let mut list = vec![detected];
                    list.extend(csv::menu().into_iter().filter(|e| *e != detected));
                    for (i, e) in list.into_iter().enumerate() {
                        let b = b.clone();
                        let label = if i == 0 {
                            format!("{} (detected)", e.label())
                        } else {
                            e.label()
                        };
                        menu =
                            menu.item(PopupMenuItem::new(label).checked(e == enc).on_click(
                                move |_, _, cx| b.update(cx, |v, cx| v.set_encoding(e, cx)),
                            ));
                    }
                    menu
                })
                .into_any_element(),
            Button::new("csv-header")
                .ghost()
                .xsmall()
                .label("First row is header")
                .selected(header)
                .on_click(move |_, _, cx| c.update(cx, |v, cx| v.toggle_header(cx)))
                .into_any_element(),
        ]
    }
}

impl Render for TableView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let d = self.state.read(cx).delegate();
        let t = d.table.truncated;
        let mut notes = Vec::new();
        if t.rows {
            notes.push(format!("Showing the first {} rows", group(csv::MAX_ROWS)));
        }
        if t.columns {
            notes.push(format!(
                "Showing the first {} columns",
                group(csv::MAX_COLUMNS)
            ));
        }
        if t.cells > 0 {
            notes.push(format!(
                "{} long cells are cut — copy a cell for its full text",
                group(t.cells)
            ));
        }
        let label = format!(
            "{}, {} rows, {} columns",
            self.name,
            group(d.data_rows()),
            group(d.table.columns)
        );
        v_flex()
            .id("csv-view")
            .key_context(keys::PREVIEW_CONTEXT)
            .size_full()
            .font_family(UI_FAMILY)
            .on_action(cx.listener(|v, _: &CopyCells, _, cx| v.copy(cx)))
            .children(notes.into_iter().map(|n| {
                div()
                    .flex_none()
                    .px(px(14.))
                    .py(px(4.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child(n)
            }))
            .child(div().flex_1().min_h_0().when(self.ready, |el| {
                el.child(
                    DataTable::new(&self.state)
                        .accessibility_label(label)
                        .stripe(false)
                        .bordered(false),
                )
            }))
    }
}
