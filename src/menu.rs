//! Các lệnh và menu (thanh menu trong cửa sổ và Global Menu của Plasma dùng chung danh sách).

use w11ui::MenuItem as M;
use w11ui::json::write::Indent;

use crate::tab::Mode;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Ctrl+N: tài liệu trống ngay.
    NewDoc,
    /// "+" và Ctrl+T: trang Bắt đầu ở tab mới.
    StartTab,
    NewWindow,
    Open,
    OpenRecent(usize),
    ClearRecent,
    /// Dán từ clipboard thành tab mới.
    PasteNewTab,
    Compare,
    CompareWithFile,
    Save,
    SaveAs,
    ExportCsv,
    Reload,
    OpenFolder,
    CopyFilePath,
    CloseTab,
    CloseWindow,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    FindNext,
    FindPrev,
    CopyPath,
    CopyValue,
    CopyBlock,
    EditValue,
    RenameKey,
    AddAfter,
    AddChild,
    DeleteNode,
    Format,
    Minify,
    SortKeys,
    SetIndent(Indent),
    GotoError,
    NextProblem,
    SetMode(Mode),
    ExpandAll,
    CollapseAll,
    ExpandDepth(usize),
    ToggleQuery,
    ToggleInspector,
    ToggleStatusBar,
    ToggleMinimap,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FontColors,
    SetLanguage(usize),
    ChooseSchema,
    SchemaAuto,
    SchemaOff,
    About,
    NextTab,
    PrevTab,
}

pub struct MenuState {
    pub start: bool,
    pub doc: bool,
    pub compare: bool,
    pub mode: Mode,
    pub indent: Indent,
    pub query: bool,
    pub inspector: bool,
    pub status_bar: bool,
    pub minimap: bool,
    pub has_path: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub editable: bool,
    pub node: bool,
    pub container: bool,
    pub table: bool,
    pub error: bool,
    pub schema_off: bool,
    pub schema_manual: bool,
    pub problems: bool,
    pub recent: Vec<String>,
    pub lang: String,
}

pub enum Entry {
    Item {
        label: String,
        action: Action,
        keys: &'static [&'static str],
        enabled: bool,
        icon: &'static str,
        check: Option<bool>,
    },
    Sub {
        label: String,
        children: Vec<Entry>,
    },
    Sep,
}

fn item(label: String, action: Action, keys: &'static [&'static str], icon: &'static str) -> Entry {
    Entry::Item {
        label,
        action,
        keys,
        enabled: true,
        icon,
        check: None,
    }
}

impl Entry {
    fn enabled(mut self, e: bool) -> Self {
        if let Entry::Item { enabled, .. } = &mut self {
            *enabled = e;
        }
        self
    }

    fn checked(mut self, c: bool) -> Self {
        if let Entry::Item { check, .. } = &mut self {
            *check = Some(c);
        }
        self
    }
}

/// Phím tắt như hiện trong menu trong cửa sổ ("Ctrl+Shift+F").
pub fn keys_text(keys: &[&str]) -> String {
    keys.iter()
        .map(|k| match *k {
            "Control" => "Ctrl".to_string(),
            "=" => "+".to_string(),
            k if k.len() == 1 => k.to_uppercase(),
            k => k.to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub fn build(st: &MenuState) -> Vec<(String, Vec<Entry>)> {
    use Action::*;
    let doc = st.doc;
    let mut recent: Vec<Entry> = st
        .recent
        .iter()
        .enumerate()
        .map(|(i, l)| item(l.clone(), OpenRecent(i), &[], ""))
        .collect();
    if recent.is_empty() {
        recent.push(item(tr!("act.no_recent"), ClearRecent, &[], "").enabled(false));
    } else {
        recent.push(Entry::Sep);
        recent.push(item(
            tr!("act.clear_recent"),
            ClearRecent,
            &[],
            "edit-clear-history",
        ));
    }
    let file = vec![
        item(
            tr!("act.new_doc"),
            NewDoc,
            &["Control", "n"],
            "document-new",
        ),
        item(tr!("act.start_tab"), StartTab, &["Control", "t"], "tab-new"),
        item(
            tr!("act.new_window"),
            NewWindow,
            &["Control", "Shift", "n"],
            "window-new",
        ),
        item(tr!("act.open"), Open, &["Control", "o"], "document-open"),
        Entry::Sub {
            label: tr!("act.recent"),
            children: recent,
        },
        item(
            tr!("act.paste_new"),
            PasteNewTab,
            &["Control", "Shift", "v"],
            "edit-paste",
        ),
        Entry::Sep,
        item(tr!("act.save"), Save, &["Control", "s"], "document-save").enabled(doc),
        item(
            tr!("act.save_as"),
            SaveAs,
            &["Control", "Shift", "s"],
            "document-save-as",
        )
        .enabled(doc),
        item(tr!("act.export_csv"), ExportCsv, &[], "document-export").enabled(st.table),
        Entry::Sep,
        item(tr!("act.reload"), Reload, &["F5"], "view-refresh").enabled(st.has_path),
        item(
            tr!("act.open_folder"),
            OpenFolder,
            &[],
            "document-open-folder",
        )
        .enabled(st.has_path),
        item(
            tr!("act.copy_file_path"),
            CopyFilePath,
            &[],
            "edit-copy-path",
        )
        .enabled(st.has_path),
        Entry::Sep,
        item(
            tr!("act.close_tab"),
            CloseTab,
            &["Control", "w"],
            "tab-close",
        ),
        item(
            tr!("act.close_window"),
            CloseWindow,
            &["Control", "Shift", "w"],
            "window-close",
        ),
    ];
    let text = doc && st.mode.shows_text();
    let indents = [Indent::Two, Indent::Four, Indent::Tab]
        .into_iter()
        .map(|i| {
            item(indent_name(i), SetIndent(i), &[], "")
                .checked(st.indent == i)
                .enabled(doc)
        })
        .collect();
    let edit = vec![
        item(tr!("act.undo"), Undo, &["Control", "z"], "edit-undo").enabled(st.can_undo),
        item(tr!("act.redo"), Redo, &["Control", "y"], "edit-redo").enabled(st.can_redo),
        Entry::Sep,
        item(tr!("act.cut"), Cut, &["Control", "x"], "edit-cut").enabled(text),
        item(tr!("act.copy"), Copy, &["Control", "c"], "edit-copy").enabled(doc),
        item(tr!("act.paste"), Paste, &["Control", "v"], "edit-paste").enabled(text),
        item(
            tr!("act.select_all"),
            SelectAll,
            &["Control", "a"],
            "edit-select-all",
        )
        .enabled(text),
        Entry::Sep,
        item(tr!("act.find"), Find, &["Control", "f"], "edit-find").enabled(doc),
        item(tr!("act.find_next"), FindNext, &["F3"], "go-down-search").enabled(doc),
        item(
            tr!("act.find_prev"),
            FindPrev,
            &["Shift", "F3"],
            "go-up-search",
        )
        .enabled(doc),
        Entry::Sep,
        item(
            tr!("act.copy_path"),
            CopyPath,
            &["Control", "Shift", "c"],
            "edit-copy-path",
        )
        .enabled(st.node),
        item(
            tr!("act.copy_value"),
            CopyValue,
            &["Control", "Alt", "c"],
            "edit-copy",
        )
        .enabled(st.node),
        item(tr!("act.copy_block"), CopyBlock, &[], "edit-copy").enabled(st.node),
        Entry::Sep,
        item(tr!("act.edit_value"), EditValue, &["F2"], "document-edit")
            .enabled(st.editable && st.node && !st.container),
        item(
            tr!("act.rename_key"),
            RenameKey,
            &["Shift", "F2"],
            "edit-rename",
        )
        .enabled(st.editable && st.node),
        item(tr!("act.add_after"), AddAfter, &["Insert"], "list-add")
            .enabled(st.editable && st.node),
        item(
            tr!("act.add_child"),
            AddChild,
            &["Control", "Insert"],
            "list-add",
        )
        .enabled(st.editable && st.container),
        item(
            tr!("act.delete_node"),
            DeleteNode,
            &["Delete"],
            "edit-delete",
        )
        .enabled(st.editable && st.node),
        Entry::Sep,
        item(
            tr!("act.format"),
            Format,
            &["Control", "Shift", "f"],
            "format-indent-more",
        )
        .enabled(doc && !st.error),
        item(
            tr!("act.minify"),
            Minify,
            &["Control", "Shift", "m"],
            "format-indent-less",
        )
        .enabled(doc && !st.error),
        item(tr!("act.sort_keys"), SortKeys, &[], "view-sort-ascending").enabled(doc && !st.error),
        Entry::Sub {
            label: tr!("act.indent"),
            children: indents,
        },
        Entry::Sep,
        item(tr!("act.goto_error"), GotoError, &["F8"], "dialog-error").enabled(st.error),
        item(
            tr!("act.next_problem"),
            NextProblem,
            &["Shift", "F8"],
            "dialog-warning",
        )
        .enabled(st.problems),
    ];
    let langs: Vec<Entry> = w11ui::i18n::LANGUAGES
        .iter()
        .enumerate()
        .map(|(i, (code, name))| {
            item((*name).into(), SetLanguage(i), &[], "").checked(st.lang == *code)
        })
        .collect();
    let depths = (1..=5)
        .map(|n| item(tr!("act.depth_n", n = n), ExpandDepth(n), &[], "").enabled(doc))
        .collect();
    let mode = |m: Mode, label: String, keys: &'static [&'static str], icon: &'static str| {
        item(label, SetMode(m), keys, icon)
            .checked(doc && st.mode == m)
            .enabled(doc)
    };
    let view = vec![
        mode(
            Mode::Tree,
            tr!("mode.tree"),
            &["Control", "1"],
            "view-list-tree",
        ),
        mode(
            Mode::Text,
            tr!("mode.text"),
            &["Control", "2"],
            "text-x-generic",
        ),
        mode(
            Mode::Split,
            tr!("mode.split"),
            &["Control", "3"],
            "view-split-left-right",
        ),
        mode(
            Mode::Table,
            tr!("mode.table"),
            &["Control", "4"],
            "view-list-details",
        ),
        Entry::Sep,
        item(
            tr!("act.expand_all"),
            ExpandAll,
            &["Control", "Shift", "="],
            "expand-all",
        )
        .enabled(doc),
        item(
            tr!("act.collapse_all"),
            CollapseAll,
            &["Control", "Shift", "-"],
            "collapse-all",
        )
        .enabled(doc),
        Entry::Sub {
            label: tr!("act.expand_depth"),
            children: depths,
        },
        Entry::Sep,
        item(tr!("act.query"), ToggleQuery, &["Control", "j"], "")
            .checked(doc && st.query)
            .enabled(doc),
        item(tr!("act.inspector"), ToggleInspector, &["Alt", "p"], "")
            .checked(doc && st.inspector)
            .enabled(doc),
        item(tr!("act.status_bar"), ToggleStatusBar, &[], "")
            .checked(st.status_bar)
            .enabled(!st.start),
        item(tr!("act.minimap"), ToggleMinimap, &[], "")
            .checked(st.minimap)
            .enabled(doc),
        Entry::Sep,
        Entry::Sub {
            label: tr!("act.zoom"),
            children: vec![
                item(tr!("act.zoom_in"), ZoomIn, &["Control", "="], "zoom-in"),
                item(tr!("act.zoom_out"), ZoomOut, &["Control", "-"], "zoom-out"),
                item(
                    tr!("act.zoom_reset"),
                    ZoomReset,
                    &["Control", "0"],
                    "zoom-original",
                ),
            ],
        },
        item(
            tr!("act.font_colors"),
            FontColors,
            &[],
            "preferences-desktop-font",
        ),
        Entry::Sub {
            label: tr!("menu.language"),
            children: langs,
        },
    ];
    let tools = vec![
        item(tr!("act.compare"), Compare, &["Control", "d"], "kdiff3"),
        item(
            tr!("act.compare_with"),
            CompareWithFile,
            &["Control", "Shift", "d"],
            "",
        )
        .enabled(doc),
        Entry::Sep,
        item(tr!("act.choose_schema"), ChooseSchema, &[], "").enabled(doc),
        item(tr!("act.schema_auto"), SchemaAuto, &[], "")
            .checked(doc && !st.schema_off && !st.schema_manual)
            .enabled(doc),
        item(tr!("act.schema_off"), SchemaOff, &[], "")
            .checked(doc && st.schema_off)
            .enabled(doc),
    ];
    let help = vec![item(tr!("act.about"), About, &[], "help-about")];
    let _ = st.compare;
    vec![
        (tr!("menu.file"), file),
        (tr!("menu.edit"), edit),
        (tr!("menu.view"), view),
        (tr!("menu.tools"), tools),
        (tr!("menu.help"), help),
    ]
}

pub fn indent_name(i: Indent) -> String {
    match i {
        Indent::Two => tr!("indent.two"),
        Indent::Four => tr!("indent.four"),
        Indent::Tab => tr!("indent.tab"),
    }
}

/// Cùng menu cho Global Menu của Plasma.
pub fn global(menus: &[(String, Vec<Entry>)]) -> Vec<M<Action>> {
    fn conv(e: &Entry) -> M<Action> {
        match e {
            Entry::Sep => M::separator(),
            Entry::Sub { label, children } => {
                M::submenu(label.clone(), children.iter().map(conv).collect())
            }
            Entry::Item {
                label,
                action,
                keys,
                enabled,
                icon,
                check,
            } => {
                let mut m = M::action(label.clone(), *action).enabled(*enabled);
                if !keys.is_empty() {
                    m = m.shortcut(keys);
                }
                if !icon.is_empty() {
                    m = m.icon(icon);
                }
                if let Some(c) = check {
                    m = m.checked(*c);
                }
                m
            }
        }
    }
    menus
        .iter()
        .map(|(l, items)| M::submenu(l.clone(), items.iter().map(conv).collect()))
        .collect()
}
