//! Nội dung tab tài liệu: cây, văn bản, song song, bảng; thanh tìm; khung truy vấn (JSONPath /
//! jq); khung chi tiết (đường dẫn, giá trị, giải mã JWT / base64, ngày giờ, màu).

use egui::{Align, Color32, FontId, Id, Key, Pos2, Rect, RichText, Sense, Stroke, Ui, vec2};
use w11ui::icons::{self, Icon};
use w11ui::json::highlight::{self, Palette};
use w11ui::json::view::{self, Event, Part};
use w11ui::json::{Doc, Kind};
use w11ui::tokens as tk;

use crate::app::{App, CtxMenu, Tab};
use crate::editor;
use crate::menu::Action;
use crate::tab::{DocTab, Mode, QueryLang, QueryOut, edit_text};
use crate::{edit, hints, table};

/// Lệnh từ nội dung tab cho app, làm sau khi vẽ xong.
#[derive(Default)]
struct Out {
    acts: Vec<Action>,
    node_acts: Vec<(Action, u32)>,
    toast: Option<String>,
    link: Option<String>,
    ctx_menu: Option<Pos2>,
    close: bool,
    new_tab: Option<String>,
    copy: Option<String>,
    reload: bool,
}

#[derive(Clone, Copy)]
enum NodeCmd {
    Act(Action),
    Expand,
    Collapse,
    Table,
    OpenTab,
}

impl App {
    pub(crate) fn doc_content(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let (bg, fg, pal) = self.colors(ui.visuals());
        let zoom = match self.tabs.get(self.active) {
            Some(Tab::Doc(t)) => t.zoom,
            _ => 100,
        };
        let font = self.mono(&ctx, zoom);
        let i = self.active;
        let Some(Tab::Doc(t)) = self.tabs.get_mut(i) else {
            return;
        };
        let mut out = Out::default();
        content(ui, t, &font, &pal, bg, fg, &mut out);
        // sau khi vẽ
        if let Some(p) = out.ctx_menu {
            self.ctx_menu = Some(CtxMenu {
                pos: p,
                fresh: true,
            });
        }
        if let Some(Tab::Doc(t)) = self.tabs.get(i) {
            self.editor_focused = t.ed.focused;
        }
        for (a, n) in out.node_acts {
            if let Some(Tab::Doc(t)) = self.tabs.get_mut(i) {
                t.tree.selected = Some(n);
            }
            self.node_action(&ctx, a, Some(n));
        }
        if let Some(s) = out.copy {
            ctx.copy_text(s);
            self.toast(tr!("toast.copied"));
        }
        if let Some(s) = out.toast {
            self.toast(s);
        }
        if let Some(l) = out.link {
            crate::app::spawn_detached("xdg-open", l.as_ref());
        }
        if let Some(s) = out.new_tab {
            self.new_doc(s);
        }
        if out.reload {
            self.pending.push(Action::Reload);
        }
        if out.close {
            self.pending.push(Action::CloseTab);
        }
        self.pending.extend(out.acts);
    }
}

fn content(
    ui: &mut Ui,
    t: &mut DocTab,
    font: &FontId,
    pal: &Palette,
    bg: Color32,
    fg: Color32,
    out: &mut Out,
) {
    let ctx = ui.ctx().clone();
    if t.conflict {
        conflict_banner(ui, t, out);
    }
    if t.reading.is_some() || (t.shown.is_none() && t.doc.job.is_some()) {
        loading(ui, t, out);
        return;
    }
    t.loading_since = None;
    if t.find.open {
        find_bar(ui, t, out);
    }
    if t.find.reveal && t.hit_count() > 0 {
        t.find.reveal = false;
        let k = t.find.current;
        t.goto_hit(k);
    }
    if t.query.open {
        query_pane(ui, t, font, pal, bg, out);
    }
    inspector(ui, t, font, pal, bg, out);
    // tài liệu hỏng chưa có cây: mở như văn bản để sửa
    let broken = t.shown.is_none() && t.doc.error().is_some() && !t.is_blank();
    let mode = if broken && !t.mode.shows_text() {
        Mode::Text
    } else {
        t.mode
    };
    if t.doc.error().is_some() && (mode != Mode::Text || broken) {
        error_bar(ui, t, broken, out);
    }
    match mode {
        Mode::Tree => tree(ui, t, font, pal, out),
        Mode::Text => text(ui, t, font, pal, bg, fg, out),
        Mode::Table => table_view(ui, t, font, pal, fg, out),
        Mode::Split => {
            let w = ui.available_width();
            egui::Panel::right(Id::unique(("split_text", t.id)))
                .resizable(true)
                .default_size((w / 2.0).floor())
                .size_range((w * 0.2).max(200.0)..=(w * 0.8).max(220.0))
                .frame(egui::Frame::new().fill(bg))
                .show(ui, |ui| text(ui, t, font, pal, bg, fg, out));
            tree(ui, t, font, pal, out);
        }
    }
    let _ = ctx;
}

fn conflict_banner(ui: &mut Ui, t: &mut DocTab, out: &mut Out) {
    let warn = tk::colors(ui.visuals()).warning;
    crate::widgets::info_bar(
        ui,
        warn,
        '!',
        &tr!("status.conflict"),
        &tr!("conflict.text", name = t.title()),
        |ui| {
            // right to left: the safe choice at the edge, the main one left of it
            if ui
                .add(w11ui::button::standard(tr!("conflict.keep")))
                .clicked()
            {
                t.conflict = false;
            }
            if ui
                .add(w11ui::button::standard(tr!("conflict.reload")))
                .clicked()
            {
                out.reload = true;
            }
        },
    );
}

fn error_bar(ui: &mut Ui, t: &mut DocTab, broken: bool, out: &mut Out) {
    let Some(e) = t.doc.error() else { return };
    let c = tk::colors(ui.visuals());
    let mut msg = tr!("status.error_at", l = e.line, c = e.col, msg = e.message());
    if !broken && t.shown.is_some() {
        msg = format!("{msg} · {}", tr!("err.stale_tree"));
    }
    crate::widgets::info_bar(ui, c.danger, '!', &tr!("err.syntax"), &msg, |ui| {
        if ui
            .add(w11ui::button::standard(tr!("act.goto_error")))
            .on_hover_text("F8")
            .clicked()
        {
            out.acts.push(Action::GotoError);
        }
    });
}

fn loading(ui: &mut Ui, t: &mut DocTab, out: &mut Out) {
    let started = *t.loading_since.get_or_insert_with(std::time::Instant::now);
    let (label, p) = if let Some(r) = &t.reading {
        let size = std::fs::metadata(&r.path)
            .map(|m| m.len() as usize)
            .unwrap_or(0);
        (
            tr!("load.reading", size = crate::compare::human_size(size)),
            None,
        )
    } else {
        (
            tr!(
                "load.parsing",
                size = crate::compare::human_size(t.doc.text.len())
            ),
            t.doc.loading(),
        )
    };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
    // Loading: nothing for the first 300 ms (quick jobs do not flash)
    if started.elapsed() < tk::SPINNER_DELAY {
        return;
    }
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() / 2.0 - 80.0).max(tk::SPACE_48));
        // the whole content area: spinner 32
        ui.add(egui::Spinner::new().size(tk::ICON_XL));
        ui.add_space(tk::SPACE_12);
        ui.label(RichText::new(t.title()).size(tk::TEXT_SUBTITLE).strong());
        ui.label(RichText::new(label).color(tk::colors(ui.visuals()).text_secondary));
        if let Some(p) = p {
            ui.add_space(tk::SPACE_8);
            crate::widgets::progress_line(ui, p, 320.0);
            ui.label(
                RichText::new(format!("{}%", (p * 100.0) as u32))
                    .size(tk::TEXT_SMALL)
                    .color(tk::colors(ui.visuals()).text_secondary),
            );
        }
        ui.add_space(tk::SPACE_16);
        if ui
            .add(w11ui::button::standard(tr!("dlg.cancel")).dialog())
            .clicked()
        {
            if let Some(j) = &t.doc.job {
                j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            out.close = true;
        }
    });
}

/// Nút bật / tắt có chữ (Keys, Values, .*, Aa).
fn chip(ui: &mut Ui, text: &str, on: bool, tip: &str) -> egui::Response {
    let font = FontId::proportional(tk::TEXT_SMALL);
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, ui.visuals().text_color());
    let w = (g.size().x + 16.0).max(tk::ICON_BUTTON_W);
    // compact (24) chip in a dense row; "on" = subtle_selected, as every toggle (SegmentedControl)
    let (rect, resp) = ui.allocate_exact_size(vec2(w, tk::CONTROL_H_COMPACT), Sense::click());
    if let Some(f) = icons::subtle_fill(ui, &resp, on) {
        ui.painter().rect_filled(rect, tk::RADIUS_SM, f);
    }
    if resp.has_focus() {
        tk::paint_focus(ui, rect, tk::RADIUS_SM);
    }
    let col = if on {
        tk::colors(ui.visuals()).text_strong
    } else {
        ui.visuals().text_color()
    };
    ui.painter().galley(rect.center() - g.size() / 2.0, g, col);
    resp.on_hover_text(tip)
}

fn find_bar(ui: &mut Ui, t: &mut DocTab, out: &mut Out) {
    let _ = out;
    let c = tk::colors(ui.visuals());
    let mut close = false;
    // a bar like the toolbar: 36 high, 12 at both ends, line below
    egui::Panel::top(Id::unique(("find", t.id)))
        .exact_size(tk::TOOLBAR_H)
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(tk::margin_bar_single()),
        )
        .show_separator_line(true)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                let f = &mut t.find;
                let (q, _) = crate::widgets::search_box(
                    ui,
                    &mut f.opts.query,
                    Id::unique(("find_q", t.id)),
                    &tr!("find.hint"),
                    300.0,
                );
                if f.focus {
                    q.request_focus();
                    f.focus = false;
                }
                let enter = q.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.spacing_mut().item_spacing.x = tk::SPACE_2;
                let mut keys = f.opts.keys;
                let mut values = f.opts.values;
                if chip(ui, &tr!("find.keys"), keys, &tr!("find.keys_tip")).clicked() {
                    keys = !keys;
                    if !keys && !values {
                        values = true;
                    }
                }
                if chip(ui, &tr!("find.values"), values, &tr!("find.values_tip")).clicked() {
                    values = !values;
                    if !keys && !values {
                        keys = true;
                    }
                }
                f.opts.keys = keys;
                f.opts.values = values;
                if chip(ui, ".*", f.opts.regex, &tr!("find.regex")).clicked() {
                    f.opts.regex = !f.opts.regex;
                }
                if chip(ui, "Aa", f.opts.case, &tr!("find.case")).clicked() {
                    f.opts.case = !f.opts.case;
                }
                ui.add_space(tk::SPACE_8);
                let n = if f.text_hits.is_empty() {
                    f.hits.len()
                } else {
                    f.text_hits.len()
                };
                let (label, col) = if f.error.is_some() {
                    (tr!("find.bad_regex"), c.danger)
                } else if f.job.is_some() {
                    (tr!("find.searching"), c.text_secondary)
                } else if f.opts.query.is_empty() {
                    (String::new(), c.text_secondary)
                } else if n == 0 {
                    (tr!("find.none"), c.danger)
                } else if n >= crate::tab::HIT_LIMIT {
                    (format!("{}/{}+", f.current + 1, n), c.text_secondary)
                } else {
                    (format!("{}/{}", f.current + 1, n), c.text_secondary)
                };
                let r = ui.add_sized(
                    [84.0, tk::CONTROL_H],
                    egui::Label::new(RichText::new(label).size(tk::TEXT_SMALL).color(col)),
                );
                if let Some(e) = &f.error {
                    r.on_hover_text(e);
                }
                ui.spacing_mut().item_spacing.x = tk::SPACE_2;
                let mut step = None;
                if icons::button(
                    ui,
                    Icon::Up,
                    &format!("{} (Shift+F3)", tr!("act.find_prev")),
                    false,
                )
                .clicked()
                {
                    step = Some(false);
                }
                if icons::button(
                    ui,
                    Icon::Down,
                    &format!("{} (F3)", tr!("act.find_next")),
                    false,
                )
                .clicked()
                {
                    step = Some(true);
                }
                if enter {
                    step = Some(!ui.input(|i| i.modifiers.shift));
                    t.find.focus = true;
                }
                if let Some(fw) = step {
                    t.step_hit(fw);
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if icons::button(
                        ui,
                        Icon::Close,
                        &format!("{} (Esc)", tr!("find.close")),
                        false,
                    )
                    .clicked()
                    {
                        close = true;
                    }
                });
            });
        });
    if ui.input(|i| i.key_pressed(Key::Escape)) && t.tree.editing.is_none() {
        close = true;
    }
    if close {
        t.find.open = false;
        t.find.opts.query.clear();
        t.find.hits.clear();
        t.find.nodes.clear();
        t.find.text_hits.clear();
        t.find.done = None;
        t.ed_marks.0 = u64::MAX;
        if t.mode.shows_tree() {
            t.tree.focus = true;
        } else {
            t.ed.request_focus = true;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Cây

fn placeholder(ui: &mut Ui, icon: Icon, title: &str, hint: &str) {
    crate::widgets::empty_state(ui, icon, title, hint, 0.0);
}

fn node_menu(ui: &mut Ui, d: &Doc, i: u32, editable: bool, cmds: &mut Vec<(NodeCmd, u32)>) {
    ctxmenu::begin(ui);
    let mut it =
        |ui: &mut Ui, icon: Option<Icon>, label: String, keys: &str, c: NodeCmd, on: bool| {
            if ctxmenu::item(ui, icon, &label, keys, on).clicked() {
                cmds.push((c, i));
                ui.close();
            }
        };
    let container = d.kind(i).is_container();
    let has_key = d.key(i).is_some() && d.parent(i).is_some_and(|p| !(d.lines && p == 0));
    it(
        ui,
        Some(Icon::Link),
        tr!("act.copy_path"),
        "Ctrl+Shift+C",
        NodeCmd::Act(Action::CopyPath),
        true,
    );
    it(
        ui,
        Some(Icon::Copy),
        tr!("act.copy_value"),
        "Ctrl+Alt+C",
        NodeCmd::Act(Action::CopyValue),
        true,
    );
    it(
        ui,
        Some(Icon::Copy),
        tr!("act.copy_block"),
        "Ctrl+C",
        NodeCmd::Act(Action::CopyBlock),
        true,
    );
    ctxmenu::separator(ui);
    it(
        ui,
        None,
        tr!("act.edit_value"),
        "F2",
        NodeCmd::Act(Action::EditValue),
        editable && !container,
    );
    it(
        ui,
        Some(Icon::Rename),
        tr!("act.rename_key"),
        "Shift+F2",
        NodeCmd::Act(Action::RenameKey),
        editable && has_key,
    );
    it(
        ui,
        Some(Icon::Plus),
        tr!("act.add_after"),
        "Insert",
        NodeCmd::Act(Action::AddAfter),
        editable && d.parent(i).is_some(),
    );
    it(
        ui,
        Some(Icon::Plus),
        tr!("act.add_child"),
        "Ctrl+Insert",
        NodeCmd::Act(Action::AddChild),
        editable && container,
    );
    it(
        ui,
        Some(Icon::Delete),
        tr!("act.delete_node"),
        "Delete",
        NodeCmd::Act(Action::DeleteNode),
        editable && d.parent(i).is_some(),
    );
    if container {
        ctxmenu::separator(ui);
        it(
            ui,
            None,
            tr!("act.expand_subtree"),
            "",
            NodeCmd::Expand,
            true,
        );
        it(
            ui,
            None,
            tr!("act.collapse_subtree"),
            "",
            NodeCmd::Collapse,
            true,
        );
        if d.kind(i) == Kind::Arr {
            it(
                ui,
                Some(Icon::ViewDetails),
                tr!("act.show_table"),
                "",
                NodeCmd::Table,
                true,
            );
        }
        it(
            ui,
            Some(Icon::NewTab),
            tr!("act.open_tab"),
            "",
            NodeCmd::OpenTab,
            true,
        );
    }
}

use w11ui::ctxmenu;

fn tree(ui: &mut Ui, t: &mut DocTab, font: &FontId, pal: &Palette, out: &mut Out) {
    let Some(p) = t.shown.clone() else {
        if t.is_blank() {
            placeholder(ui, Icon::Open, &tr!("empty.title"), &tr!("empty.hint"));
        } else {
            placeholder(
                ui,
                Icon::ViewTree,
                &tr!("empty.no_tree"),
                &tr!("empty.no_tree_hint"),
            );
        }
        return;
    };
    let d = &p.doc;
    if d.is_empty() || t.is_blank() {
        placeholder(ui, Icon::Open, &tr!("empty.title"), &tr!("empty.hint"));
        return;
    }
    let fresh = p.generation == t.doc.generation;
    let editable = fresh && t.format_job.is_none();
    let hint_fn = |d: &Doc, i: u32| hints::hint(d, i);
    let link_tip = tr!("tree.link_tip");
    let marks =
        (t.schema.checked == p.generation && !t.schema.marks.is_empty()).then_some(&t.schema.marks);
    let hits: &[u32] = if t
        .find
        .done
        .as_ref()
        .is_some_and(|(_, g)| *g == p.generation)
    {
        &t.find.nodes
    } else {
        &[]
    };
    let cur_hit = t
        .find
        .hits
        .get(t.find.current)
        .map(|h| h.node)
        .filter(|_| !hits.is_empty());
    let mut look = view::Look::new(font.clone(), ui.visuals().dark_mode);
    look.pal = *pal;
    look.hits = hits;
    look.current_hit = cur_hit;
    look.marks = marks;
    look.editable = editable;
    look.hint = Some(&hint_fn);
    look.link_tip = &link_tip;
    let mut cmds: Vec<(NodeCmd, u32)> = vec![];
    let tree_id = Id::unique(("tree", t.id));
    let ev = view::show(ui, tree_id, d, &mut t.tree, &look, &mut |ui, i| {
        node_menu(ui, d, i, editable, &mut cmds)
    });
    let unit = t.unit();
    for e in ev {
        match e {
            Event::Selected(_) => {}
            Event::StartEdit(i, part) => {
                if !editable {
                    continue;
                }
                let part = if part == Part::Key
                    && !(d.key(i).is_some() && d.parent(i).is_some_and(|x| !(d.lines && x == 0)))
                {
                    Part::Value
                } else {
                    part
                };
                if part == Part::Value && d.kind(i).is_container() {
                    t.tree.toggle(i);
                    continue;
                }
                t.tree.editing = Some(view::Editing::new(i, part, edit_text(d, i, part)));
            }
            Event::Commit { node, part, text } => {
                if !editable || node as usize >= d.len() {
                    continue;
                }
                match part {
                    Part::Key => {
                        if d.key(node).is_some_and(|k| *k == text) {
                            continue;
                        }
                        if let Some(s) = edit::rename_key(d, node, &text) {
                            t.apply(s, Some((d.member_start(node), None)));
                        }
                    }
                    Part::Value => {
                        let lit = edit::literal(&text);
                        if lit == d.raw(node) {
                            continue;
                        }
                        let s = edit::set_value(d, node, &lit);
                        t.apply(s, Some((d.node(node).start as usize, None)));
                    }
                }
            }
            Event::Move {
                node,
                target,
                place,
            } => {
                if !editable {
                    continue;
                }
                match edit::move_node(d, node, target, place, unit) {
                    Some((s, off)) => t.apply(s, Some((off, None))),
                    None => out.toast = Some(tr!("toast.cannot_move")),
                }
            }
            Event::Delete(i) => {
                if editable {
                    out.node_acts.push((Action::DeleteNode, i));
                }
            }
            Event::Insert(i) => {
                if editable {
                    out.node_acts.push((Action::AddAfter, i));
                }
            }
            Event::Link(u) => out.link = Some(u),
        }
    }
    for (c, i) in cmds {
        t.tree.selected = Some(i);
        match c {
            NodeCmd::Act(a) => out.node_acts.push((a, i)),
            NodeCmd::Expand | NodeCmd::Collapse => {
                let on = matches!(c, NodeCmd::Expand);
                let end = d.node(i).next;
                for k in i..end.min(d.len() as u32) {
                    if d.kind(k).is_container() {
                        t.tree.set_open(k, on || k == i && false);
                    }
                }
                if !on {
                    t.tree.set_open(i, false);
                }
            }
            NodeCmd::Table => {
                t.table.set_array(d, Some(i));
                t.table.pinned = true;
                t.mode = Mode::Table;
            }
            NodeCmd::OpenTab => {
                let f = w11ui::json::write::Format::pretty(t.indent);
                out.new_tab = Some(w11ui::json::write::write_node(d, i, f, 0) + "\n");
            }
        }
    }
    // cây → văn bản
    if t.tree.selected != t.last_selected {
        t.last_selected = t.tree.selected;
        if let Some(s) = t.tree.selected.filter(|&s| (s as usize) < d.len())
            && fresh
            && t.mode.shows_text()
        {
            let off = d.member_start(s);
            t.ed.goto(&t.doc, off);
            t.last_cursor = t.ed.cursor;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Văn bản

fn text(
    ui: &mut Ui,
    t: &mut DocTab,
    font: &FontId,
    pal: &Palette,
    bg: Color32,
    fg: Color32,
    out: &mut Out,
) {
    t.editor_marks();
    let fresh = t
        .shown
        .as_ref()
        .filter(|p| p.generation == t.doc.generation)
        .cloned();
    let node = match (&fresh, t.tree.selected) {
        (Some(p), Some(s)) if t.mode == Mode::Split && (s as usize) < p.doc.len() && s != 0 => {
            let n = p.doc.node(s);
            Some(p.doc.member_start(s)..n.end as usize)
        }
        _ => None,
    };
    let unit = t.unit();
    let look = editor::Look {
        font: font.clone(),
        bg,
        fg,
        pal: *pal,
        marks: &t.ed_marks.1,
        node,
        indent: unit,
        line_numbers: true,
    };
    let id = Id::unique(("ed", t.id));
    t.ed.ui(ui, id, &mut t.doc, &look);
    let rect = t.ed.rect;
    if ui.input(|i| i.pointer.secondary_clicked())
        && let Some(p) = ui
            .input(|i| i.pointer.interact_pos())
            .filter(|p| rect.contains(*p))
    {
        out.ctx_menu = Some(p);
    }
    // văn bản → cây
    if t.ed.user_moved && t.ed.cursor != t.last_cursor {
        t.last_cursor = t.ed.cursor;
        if let Some(p) = &fresh {
            let d = &p.doc;
            if !d.is_empty() {
                let n = d.node_at(t.ed.cursor);
                if !(d.lines && n == 0) {
                    t.tree.reveal(d, n);
                    t.last_selected = Some(n);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Bảng

fn table_view(
    ui: &mut Ui,
    t: &mut DocTab,
    font: &FontId,
    pal: &Palette,
    fg: Color32,
    out: &mut Out,
) {
    let Some(p) = t.shown.clone() else {
        placeholder(
            ui,
            Icon::ViewTree,
            &tr!("empty.no_tree"),
            &tr!("empty.no_tree_hint"),
        );
        return;
    };
    let d = &p.doc;
    if t.table.array.is_some_and(|a| a as usize >= d.len()) {
        t.table.on_parsed(d, t.tree.selected);
    }
    let c = tk::colors(ui.visuals());
    egui::Panel::top(Id::unique(("table_head", t.id)))
        .exact_size(tk::TOOLBAR_H)
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(tk::margin_bar_single()),
        )
        .show_separator_line(true)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                match t.table.array {
                    Some(a) => {
                        ui.label(RichText::new(d.path(a)).monospace().strong());
                        ui.label(
                            RichText::new(tr!(
                                "table.size",
                                rows = crate::compare::count(t.table.order.len()),
                                cols = t.table.col_count()
                            ))
                            .color(c.text_secondary)
                            .size(tk::TEXT_SMALL),
                        );
                    }
                    None => {
                        ui.label(RichText::new(tr!("table.none")).color(c.text_secondary));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            t.table.array.is_some(),
                            w11ui::button::standard(tr!("act.export_csv")),
                        )
                        .clicked()
                    {
                        out.acts.push(Action::ExportCsv);
                    }
                    let mut follow = !t.table.pinned;
                    if w11ui::check::checkbox(ui, &mut follow, tr!("table.follow"))
                        .on_hover_text(tr!("table.follow_tip"))
                        .changed()
                    {
                        t.table.pinned = !follow;
                        if follow {
                            t.table.follow(d, t.tree.selected);
                        }
                    }
                });
            });
        });
    if t.table.array.is_none() {
        placeholder(
            ui,
            Icon::ViewDetails,
            &tr!("table.none"),
            &tr!("table.none_hint"),
        );
        return;
    }
    let id = Id::unique(("table", t.id));
    for e in table::show(ui, id, d, &mut t.table, font, pal, fg) {
        match e {
            table::Event::Select(n) => {
                t.tree.reveal(d, n);
                t.last_selected = Some(n);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Truy vấn

fn query_pane(
    ui: &mut Ui,
    t: &mut DocTab,
    font: &FontId,
    pal: &Palette,
    bg: Color32,
    out: &mut Out,
) {
    let ctx = ui.ctx().clone();
    let c = tk::colors(ui.visuals());
    // tài liệu đổi: chạy lại câu cũ
    if let Some((lang, q, g)) = t.query.ran.clone()
        && g != t.doc.generation
        && t.fresh().is_some()
        && t.query.job.is_none()
        && lang == t.query.lang
        && q == t.query.text.trim()
    {
        t.run_query(&ctx);
    }
    let mut close = false;
    egui::Panel::bottom(Id::unique(("query", t.id)))
        .resizable(true)
        .default_size(240.0)
        .size_range(120.0..=(ui.available_height() * 0.8).max(140.0))
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(tk::margin_pane()),
        )
        .show(ui, |ui| {
            // right part first (Mục Khoảng cách §5), the input takes what is left
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), tk::CONTROL_H),
                egui::Layout::right_to_left(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = tk::SPACE_2;
                    if icons::button(
                        ui,
                        Icon::Close,
                        &format!("{} (Ctrl+J)", tr!("query.close")),
                        false,
                    )
                    .clicked()
                    {
                        close = true;
                    }
                    let has = matches!(t.query.out, Some(Ok(_)));
                    if ui
                        .add_enabled_ui(has, |ui| {
                            icons::button(ui, Icon::NewTab, &tr!("query.open_tab"), false)
                        })
                        .inner
                        .clicked()
                    {
                        out.new_tab = query_text(t);
                    }
                    if ui
                        .add_enabled_ui(has, |ui| {
                            icons::button(ui, Icon::Copy, &tr!("query.copy"), false)
                        })
                        .inner
                        .clicked()
                    {
                        out.copy = query_text(t);
                    }
                    ui.add_space(tk::SPACE_4);
                    tk::vsep(ui);
                    ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                    ui.add_space(tk::SPACE_4);
                    let label = match &t.query.out {
                        _ if t.query.job.is_some() => tr!("query.running"),
                        Some(Ok(QueryOut::Nodes(n))) => {
                            tr!("query.count", n = crate::compare::count(n.len()))
                        }
                        Some(Ok(QueryOut::Values(v))) => {
                            tr!("query.count", n = crate::compare::count(v.len()))
                        }
                        _ => String::new(),
                    };
                    ui.label(
                        RichText::new(label)
                            .size(tk::TEXT_SMALL)
                            .color(c.text_secondary),
                    );
                    let run = ui
                        .add(w11ui::button::accent(tr!("query.run")))
                        .on_hover_text("Enter")
                        .clicked();
                    ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = tk::SPACE_2;
                        for (l, name) in [(QueryLang::JsonPath, "JSONPath"), (QueryLang::Jq, "jq")]
                        {
                            let tip = if l == QueryLang::JsonPath {
                                tr!("query.jsonpath_tip")
                            } else {
                                tr!("query.jq_tip")
                            };
                            if chip(ui, name, t.query.lang == l, &tip).clicked()
                                && t.query.lang != l
                            {
                                t.query.lang = l;
                                t.query.out = None;
                                t.query.ran = None;
                                t.query.focus = true;
                            }
                        }
                        ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                        ui.add_space(tk::SPACE_4);
                        let hint = match t.query.lang {
                            QueryLang::JsonPath => "$.store.book[?(@.price < 10)].title",
                            QueryLang::Jq => ".users[] | select(.age > 30) | .name",
                        };
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut t.query.text)
                                .font(FontId::monospace(tk::TEXT_MONO))
                                .hint_text(hint)
                                .desired_width(ui.available_width())
                                .min_size(vec2(0.0, tk::CONTROL_H))
                                .align(egui::Align2::LEFT_CENTER)
                                .id(Id::unique(("query_q", t.id))),
                        );
                        if t.query.focus {
                            r.request_focus();
                            t.query.focus = false;
                        }
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if run || enter {
                            t.run_query(&ctx);
                            t.query.focus = true;
                        }
                    });
                },
            );
            ui.add_space(tk::SPACE_8);
            let mut pick: Option<(usize, u32)> = None;
            egui::Frame::new()
                .fill(bg)
                .corner_radius(tk::RADIUS_MD)
                .stroke(Stroke::new(1.0, c.stroke_divider))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    match &t.query.out {
                        None => {
                            ui.add_space(tk::SPACE_8);
                            ui.horizontal(|ui| {
                                ui.add_space(tk::SPACE_12);
                                ui.label(RichText::new(tr!("query.empty")).color(c.text_secondary));
                            });
                        }
                        Some(Err(e)) => {
                            ui.add_space(tk::SPACE_8);
                            ui.horizontal_wrapped(|ui| {
                                ui.add_space(tk::SPACE_12);
                                ui.label(RichText::new(e).color(c.danger));
                            });
                        }
                        Some(Ok(QueryOut::Nodes(nodes))) => {
                            let Some(p) = t.shown.clone() else { return };
                            let d = &p.doc;
                            let row_h = tk::ROW_H;
                            egui::ScrollArea::vertical()
                                .id_salt(("query_rows", t.id))
                                .auto_shrink(false)
                                .show_rows(ui, row_h, nodes.len(), |ui, range| {
                                    for k in range {
                                        let n = nodes[k];
                                        if n as usize >= d.len() {
                                            continue;
                                        }
                                        let w = ui.available_width();
                                        let (rect, resp) =
                                            ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                                        let sel = t.query.selected == Some(k);
                                        if sel {
                                            ui.painter().rect_filled(
                                                tk::row_fill_rect(rect),
                                                tk::RADIUS_MD,
                                                c.accent_tint,
                                            );
                                        } else if resp.hovered() {
                                            ui.painter().rect_filled(
                                                tk::row_fill_rect(rect),
                                                tk::RADIUS_MD,
                                                c.subtle_hover,
                                            );
                                        }
                                        let path = d.path(n);
                                        let mut job = egui::text::LayoutJob::default();
                                        let fmt = |col: Color32| egui::TextFormat {
                                            font_id: font.clone(),
                                            color: col,
                                            ..Default::default()
                                        };
                                        job.append(&path, 0.0, fmt(pal.key));
                                        job.append("   ", 0.0, fmt(pal.punct));
                                        let v = match d.kind(n) {
                                            k if k.is_container() => view::preview(d, n, 80),
                                            _ => view::short_value(d, n, 120),
                                        };
                                        let vc = match d.kind(n) {
                                            Kind::Str => pal.str,
                                            Kind::Num => pal.num,
                                            Kind::Bool => pal.bool,
                                            Kind::Null => pal.null,
                                            _ => pal.meta,
                                        };
                                        job.append(&v, 0.0, fmt(vc));
                                        let g = ui.fonts_mut(|f| f.layout_job(job));
                                        let clip =
                                            rect.shrink2(vec2(12.0, 0.0)).intersect(ui.clip_rect());
                                        ui.painter().with_clip_rect(clip).galley(
                                            egui::pos2(
                                                rect.min.x + 12.0,
                                                rect.center().y - g.size().y / 2.0,
                                            ),
                                            g,
                                            pal.punct,
                                        );
                                        if resp.clicked() {
                                            pick = Some((k, n));
                                        }
                                    }
                                });
                        }
                        Some(Ok(QueryOut::Values(vals))) => {
                            egui::ScrollArea::both()
                                .id_salt(("query_vals", t.id))
                                .auto_shrink(false)
                                .show(ui, |ui| {
                                    ui.add_space(tk::SPACE_4);
                                    let mut shown = 0usize;
                                    for v in vals {
                                        if shown > 2 << 20 {
                                            ui.label(
                                                RichText::new(tr!("query.truncated"))
                                                    .color(c.text_secondary),
                                            );
                                            break;
                                        }
                                        shown += v.len();
                                        let job = highlight::layout_job(v, font.clone(), pal);
                                        let g = ui.fonts_mut(|f| f.layout_job(job));
                                        ui.horizontal(|ui| {
                                            ui.add_space(tk::SPACE_12);
                                            let (r, _) =
                                                ui.allocate_exact_size(g.size(), Sense::hover());
                                            ui.painter().galley(r.min, g, pal.punct);
                                        });
                                    }
                                });
                        }
                    }
                });
            if let Some((k, n)) = pick {
                t.query.selected = Some(k);
                if let Some(p) = t.shown.clone() {
                    t.tree.reveal(&p.doc, n);
                    t.last_selected = Some(n);
                    if t.mode.shows_text() && p.generation == t.doc.generation {
                        let off = p.doc.member_start(n);
                        t.ed.goto(&t.doc, off);
                        t.last_cursor = t.ed.cursor;
                    }
                    if t.mode == Mode::Table {
                        t.table.reveal_node(&p.doc, n);
                    }
                }
            }
        });
    if close {
        t.query.open = false;
    }
}

/// Kết quả truy vấn thành chữ JSON (chép, mở tab mới).
fn query_text(t: &DocTab) -> Option<String> {
    match t.query.out.as_ref()? {
        Ok(QueryOut::Nodes(n)) => {
            let d = t.tree_doc()?;
            let vals: Vec<serde_json::Value> = n
                .iter()
                .filter(|&&i| (i as usize) < d.len())
                .map(|&i| crate::value::to_value(d, i))
                .collect();
            Some(crate::value::pretty(&serde_json::Value::Array(vals), t.indent.unit()) + "\n")
        }
        Ok(QueryOut::Values(v)) => Some(v.join("\n") + "\n"),
        Err(_) => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Khung chi tiết

fn code_block(ui: &mut Ui, text: &str, font: &FontId, pal: &Palette, bg: Color32, json: bool) {
    let c = tk::colors(ui.visuals());
    egui::Frame::new()
        .fill(bg)
        .corner_radius(tk::RADIUS_MD)
        .stroke(Stroke::new(1.0, c.stroke_divider))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let shown: String = text.chars().take(20_000).collect();
            let mut job = if json {
                highlight::layout_job(&shown, font.clone(), pal)
            } else {
                egui::text::LayoutJob::simple(shown, font.clone(), pal.punct, ui.available_width())
            };
            job.wrap.max_width = ui.available_width();
            let g = ui.fonts_mut(|f| f.layout_job(job));
            let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
            ui.painter().galley(r.min, g, pal.punct);
        });
}

fn inspector(
    ui: &mut Ui,
    t: &mut DocTab,
    font: &FontId,
    pal: &Palette,
    bg: Color32,
    out: &mut Out,
) {
    let c = tk::colors(ui.visuals());
    let small = FontId::new(font.size.min(tk::TEXT_MONO), font.family.clone());
    let mut open = t.inspector;
    let mut close = false;
    egui::Panel::right(Id::unique(("inspector", t.id)))
        .resizable(true)
        .default_size(tk::PANE_W)
        .size_range(tk::PANE_RANGE)
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(tk::margin_pane()),
        )
        .show_collapsible(ui, &mut open, |ui| {
            // pane title row: 30 high, title (body strong), × at the end
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), tk::CONTROL_H),
                egui::Layout::right_to_left(Align::Center),
                |ui| {
                    if icons::button(
                        ui,
                        Icon::Close,
                        &format!("{} (Alt+P)", tr!("find.close")),
                        false,
                    )
                    .clicked()
                    {
                        close = true;
                    }
                    ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                        ui.label(
                            RichText::new(tr!("insp.title"))
                                .strong()
                                .size(tk::TEXT_BODY),
                        );
                    });
                },
            );
            ui.add_space(tk::SPACE_8);
            let Some(p) = t.shown.clone() else {
                ui.label(RichText::new(tr!("insp.none")).color(c.text_secondary));
                return;
            };
            let d = &p.doc;
            let Some(i) = t.tree.selected.filter(|&s| (s as usize) < d.len()) else {
                ui.label(RichText::new(tr!("insp.none")).color(c.text_secondary));
                return;
            };
            egui::ScrollArea::vertical()
                .id_salt(("insp_scroll", t.id))
                .auto_shrink(false)
                .show(ui, |ui| {
                    let section = |ui: &mut Ui, s: String| {
                        ui.add_space(tk::SPACE_8);
                        ui.label(
                            RichText::new(s)
                                .size(tk::TEXT_SMALL)
                                .color(c.text_secondary),
                        );
                        ui.add_space(2.0);
                    };
                    section(ui, tr!("insp.path"));
                    ui.horizontal(|ui| {
                        let path = d.path(i);
                        ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
                            if icons::button(ui, Icon::Copy, &tr!("act.copy_path"), false).clicked()
                            {
                                out.copy = Some(path.clone());
                            }
                            ui.with_layout(egui::Layout::left_to_right(Align::Min), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&path).font(small.clone()).color(pal.key),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                    });
                    section(ui, tr!("insp.type"));
                    ui.label(crate::tab::describe(d, i));
                    section(ui, tr!("insp.line"));
                    ui.label(format!("{}", d.line_of_node(i) + 1));
                    if !d.kind(i).is_container() {
                        section(ui, tr!("insp.value"));
                        code_block(ui, d.raw(i), &small, pal, bg, true);
                        if let Some(col) = (d.kind(i) == Kind::Str)
                            .then(|| hints::color(&d.str_value(i)))
                            .flatten()
                        {
                            ui.add_space(tk::SPACE_4);
                            let (r, _) = ui.allocate_exact_size(vec2(64.0, 28.0), Sense::hover());
                            ui.painter().rect_filled(r, tk::RADIUS_MD, col);
                            ui.painter().rect_stroke(
                                r,
                                tk::RADIUS_MD,
                                Stroke::new(1.0, c.stroke_divider),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    if let Some(ms) = t
                        .schema
                        .marks
                        .get(&i)
                        .filter(|_| t.schema.checked == p.generation)
                    {
                        section(ui, tr!("insp.schema"));
                        for m in ms {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("⚠ {}", m.message)).color(c.warning),
                                )
                                .wrap(),
                            );
                        }
                    }
                    for dec in hints::decode(d, i) {
                        section(ui, dec.title.clone());
                        code_block(ui, &dec.body, &small, pal, bg, dec.json);
                        ui.horizontal(|ui| {
                            if ui
                                .add(w11ui::button::subtle(tr!("act.copy")).compact())
                                .clicked()
                            {
                                out.copy = Some(dec.body.clone());
                            }
                            if dec.json
                                && ui
                                    .add(w11ui::button::subtle(tr!("act.open_tab")).compact())
                                    .clicked()
                            {
                                out.new_tab = Some(dec.body.clone() + "\n");
                            }
                        });
                    }
                    if let Some(link) = hints::hint(d, i).and_then(|h| h.link) {
                        ui.add_space(tk::SPACE_8);
                        if ui
                            .add(w11ui::button::standard(tr!("insp.open_link")))
                            .on_hover_text(&link)
                            .clicked()
                        {
                            out.link = Some(link);
                        }
                    }
                });
        });
    if close || open != t.inspector {
        // × in the pane, or its edge dragged closed: as the toolbar button
        out.acts.push(Action::ToggleInspector);
    }
    let _ = Rect::NOTHING;
}
