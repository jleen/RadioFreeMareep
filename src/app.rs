//! The GUI: playlist on the left, folder browser on the right.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{
    self, Color32, Id, Key, KeyboardShortcut, Modifiers, PointerButton, Rect, Sense, Stroke,
    TextStyle, TextWrapMode, Vec2, WidgetText,
};

use crate::browser::{self, Index, Item, Kind};
use crate::config::Config;
use crate::m3u::{self, Playlist};

const APP_NAME: &str = "RadioFreeMareep";
/// Search results beyond this many aren't shown.
const SEARCH_LIMIT: usize = 100;

// ---------------------------------------------------------------- selection

/// Multi-selection over list indices: click, Ctrl-click, Shift-click, arrows.
#[derive(Default)]
struct Selection {
    set: BTreeSet<usize>,
    /// Fixed end of a Shift range.
    anchor: Option<usize>,
    /// Moving end: where arrow keys go from.
    cursor: Option<usize>,
}

impl Selection {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn contains(&self, i: usize) -> bool {
        self.set.contains(&i)
    }

    fn indices(&self) -> Vec<usize> {
        self.set.iter().copied().collect()
    }

    fn select_only(&mut self, i: usize) {
        self.set = BTreeSet::from([i]);
        self.anchor = Some(i);
        self.cursor = Some(i);
    }

    fn select_range(&mut self, r: Range<usize>) {
        if r.is_empty() {
            return self.clear();
        }
        self.anchor = Some(r.start);
        self.cursor = Some(r.end - 1);
        self.set = r.collect();
    }

    fn select_all(&mut self, len: usize) {
        self.set = (0..len).collect();
    }

    fn click(&mut self, i: usize, m: Modifiers) {
        if m.shift {
            let a = self.anchor.unwrap_or(i);
            if !m.command {
                self.set.clear();
            }
            self.set.extend(a.min(i)..=a.max(i));
            self.cursor = Some(i);
        } else if m.command {
            if !self.set.remove(&i) {
                self.set.insert(i);
            }
            self.anchor = Some(i);
            self.cursor = Some(i);
        } else {
            self.select_only(i);
        }
    }

    /// Arrow-key movement. Returns the new cursor, to scroll to.
    fn step(&mut self, delta: isize, len: usize, extend: bool) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let new = match self.cursor {
            Some(c) => c.saturating_add_signed(delta).min(len - 1),
            None if delta < 0 => len - 1,
            None => 0,
        };
        if extend {
            let a = *self.anchor.get_or_insert(new);
            self.set = (a.min(new)..=a.max(new)).collect();
            self.cursor = Some(new);
        } else {
            self.select_only(new);
        }
        Some(new)
    }

    /// Keep indices valid after the list shrank.
    fn clamp(&mut self, len: usize) {
        self.set.retain(|&i| i < len);
        if self.anchor.is_some_and(|a| a >= len) {
            self.anchor = None;
        }
        if self.cursor.is_some_and(|c| c >= len) {
            self.cursor = None;
        }
    }
}

// ---------------------------------------------------------------- browser state

struct Browser {
    /// `None` means the list of drives (Windows only).
    dir: Option<PathBuf>,
    items: Vec<Item>,
    sel: Selection,
    path_edit: String,
    error: Option<String>,
    search: Search,
    /// The list shows search results instead of `dir`'s contents.
    in_results: bool,
}

#[derive(Default)]
struct Search {
    root: Option<PathBuf>,
    query: String,
    /// Built lazily, on first use of the search box.
    index: Option<Index>,
    /// An index being built on a background thread.
    pending: Option<Receiver<Index>>,
    /// Number of matches, including those past `SEARCH_LIMIT`.
    total: usize,
}

impl Browser {
    fn new(dir: Option<PathBuf>, search_root: Option<PathBuf>) -> Self {
        let mut b = Self {
            dir: None,
            items: Vec::new(),
            sel: Selection::default(),
            path_edit: String::new(),
            error: None,
            search: Search {
                root: search_root,
                ..Search::default()
            },
            in_results: false,
        };
        b.navigate(dir);
        b
    }

    fn navigate(&mut self, dir: Option<PathBuf>) {
        self.sel.clear();
        self.error = None;
        self.in_results = false;
        match &dir {
            Some(d) => match browser::list_dir(d) {
                Ok(items) => self.items = items,
                Err(e) => {
                    self.items.clear();
                    self.error = Some(format!("Can't read folder: {e}"));
                }
            },
            None => self.items = browser::list_drives(),
        }
        self.path_edit = dir
            .as_deref()
            .map(|d| d.display().to_string())
            .unwrap_or_default();
        self.dir = dir;
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        if self.in_results {
            return self.reindex(ctx);
        }
        let sel = std::mem::take(&mut self.sel);
        self.navigate(self.dir.clone());
        self.sel = sel;
        self.sel.clamp(self.items.len());
    }

    fn can_go_up(&self) -> bool {
        if self.in_results {
            return false;
        }
        match &self.dir {
            Some(d) => d.parent().is_some() || cfg!(windows),
            None => false,
        }
    }

    /// Go to the parent folder and select the folder we came from.
    /// Returns its index, to scroll to.
    fn go_up(&mut self) -> Option<usize> {
        let child = self.dir.clone()?;
        if !self.can_go_up() {
            return None;
        }
        self.navigate(child.parent().map(Path::to_path_buf));
        let i = self.items.iter().position(|it| it.path == child)?;
        self.sel.select_only(i);
        Some(i)
    }

    fn set_search_root(&mut self, root: PathBuf, ctx: &egui::Context) {
        self.search.root = Some(root);
        self.search.index = None;
        self.reindex(ctx);
    }

    /// Build the search index in the background. The old one, if any,
    /// stays in use until the new one is ready.
    fn reindex(&mut self, ctx: &egui::Context) {
        let Some(root) = self.search.root.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Index::build(&root));
            ctx.request_repaint();
        });
        self.search.pending = Some(rx);
    }

    fn ensure_index(&mut self, ctx: &egui::Context) {
        if self.search.index.is_none() && self.search.pending.is_none() {
            self.reindex(ctx);
        }
    }

    /// Pick up a finished index, and redo the search with it.
    fn poll_index(&mut self) {
        let Some(rx) = &self.search.pending else {
            return;
        };
        match rx.try_recv() {
            Ok(index) => {
                self.search.index = Some(index);
                self.search.pending = None;
                if self.in_results {
                    self.run_search();
                }
            }
            Err(TryRecvError::Disconnected) => self.search.pending = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    /// Show the results for the current query, or go back to the folder
    /// if the query is empty.
    fn run_search(&mut self) {
        if self.search.query.trim().is_empty() {
            if self.in_results {
                self.navigate(self.dir.clone());
            }
            return;
        }
        self.in_results = true;
        self.sel.clear();
        self.error = None;
        (self.items, self.search.total) = match &self.search.index {
            Some(idx) => idx.search(self.search.query.trim(), SEARCH_LIMIT),
            None => (Vec::new(), 0),
        };
    }

    /// Audio and playlist files among the selected items, in list order.
    fn selected_files(&self) -> Vec<PathBuf> {
        self.sel
            .indices()
            .into_iter()
            .filter_map(|i| self.items.get(i))
            .filter(|it| it.kind != Kind::Dir)
            .map(|it| it.path.clone())
            .collect()
    }
}

// ---------------------------------------------------------------- app

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Playlist,
    Browser,
}

#[derive(Clone, Copy)]
enum Action {
    New,
    Open,
    Quit,
}

enum Modal {
    Message(String),
    Unsaved(Action),
}

/// Drag payloads.
struct PlaylistDrag(Vec<usize>);
struct FilesDrag(Vec<PathBuf>);

pub struct App {
    cfg: Config,
    saved_cfg: Config,
    playlist: Option<Playlist>,
    pl_sel: Selection,
    br: Browser,
    focus: Pane,
    modal: Option<Modal>,
    status: String,
    allow_close: bool,
    title: String,
    scroll_pl_to: Option<usize>,
    scroll_br_to: Option<usize>,
}

impl App {
    pub fn new(cfg: Config) -> Self {
        let start_dir = cfg
            .browse_dir
            .clone()
            .filter(|d| d.is_dir())
            .or_else(dirs::audio_dir)
            .or_else(dirs::home_dir)
            .or_else(|| std::env::current_dir().ok());
        let mut app = Self {
            br: Browser::new(start_dir, cfg.search_root.clone()),
            saved_cfg: cfg.clone(),
            cfg,
            playlist: None,
            pl_sel: Selection::default(),
            focus: Pane::Browser,
            modal: None,
            status: String::new(),
            allow_close: false,
            title: String::new(),
            scroll_pl_to: None,
            scroll_br_to: None,
        };
        if let Some(p) = app.cfg.last_playlist.clone().filter(|p| p.is_file()) {
            app.open_playlist(p);
        }
        app
    }

    fn message(&mut self, msg: impl Into<String>) {
        self.modal = Some(Modal::Message(msg.into()));
    }

    fn dirty(&self) -> bool {
        self.playlist.as_ref().is_some_and(|p| p.dirty)
    }

    fn open_playlist(&mut self, path: PathBuf) {
        match Playlist::load(path.clone()) {
            Ok(pl) => {
                let missing = pl.tracks.iter().filter(|t| t.missing).count();
                self.status = format!("Opened {} ({} tracks", pl.path.display(), pl.tracks.len());
                if missing > 0 {
                    self.status += &format!(", {missing} missing");
                }
                self.status += ")";
                self.set_playlist(pl);
            }
            Err(e) => self.message(format!("Couldn't open {}:\n{e}", path.display())),
        }
    }

    fn set_playlist(&mut self, pl: Playlist) {
        self.cfg.playlist_dir = Some(pl.dir());
        self.cfg.last_playlist = Some(pl.path.clone());
        self.playlist = Some(pl);
        self.pl_sel.clear();
    }

    fn playlist_dialog(&self) -> rfd::FileDialog {
        let mut d = rfd::FileDialog::new().add_filter("M3U playlist", m3u::PLAYLIST_EXTENSIONS);
        if let Some(dir) = self.cfg.playlist_dir.as_ref().filter(|d| d.is_dir()) {
            d = d.set_directory(dir);
        }
        d
    }

    /// Run an action, first asking about unsaved changes if needed.
    fn request(&mut self, action: Action, ctx: &egui::Context) {
        if self.dirty() {
            self.modal = Some(Modal::Unsaved(action));
        } else {
            self.perform(action, ctx);
        }
    }

    fn perform(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::New => {
                let picked = self
                    .playlist_dialog()
                    .set_title("New playlist: choose where to save it")
                    .set_file_name("playlist.m3u")
                    .save_file();
                if let Some(mut path) = picked {
                    if !m3u::is_playlist(&path) {
                        path.set_extension("m3u");
                    }
                    self.status = format!("New playlist {}", path.display());
                    self.set_playlist(Playlist::new(path));
                }
            }
            Action::Open => {
                if let Some(path) = self
                    .playlist_dialog()
                    .set_title("Open playlist")
                    .pick_file()
                {
                    self.open_playlist(path);
                }
            }
            Action::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn save(&mut self) -> bool {
        let Some(pl) = &mut self.playlist else {
            return false;
        };
        match pl.save() {
            Ok(()) => {
                self.status = format!("Saved {} ({} tracks)", pl.path.display(), pl.tracks.len());
                true
            }
            Err(e) => {
                let msg = format!("Couldn't save {}:\n{e}", pl.path.display());
                self.message(msg);
                false
            }
        }
    }

    /// Add audio files and/or copy in m3u contents, at `at` or the end.
    fn add_paths(&mut self, paths: &[PathBuf], at: Option<usize>) {
        if paths.is_empty() {
            return;
        }
        let Some(pl) = &mut self.playlist else {
            return self.message("Create or open a playlist first (New / Open at the top left).");
        };
        let imported = match pl.import(paths) {
            Ok(i) => i,
            Err(e) => return self.message(format!("Couldn't read playlist:\n{e}")),
        };
        let n = imported.tracks.len();
        let range = pl.insert(at.unwrap_or(pl.tracks.len()), imported.tracks);
        let dir = pl.dir();
        if n > 0 {
            self.pl_sel.select_range(range.clone());
            self.scroll_pl_to = Some(range.end - 1);
            self.status = format!("Added {n} track{}", if n == 1 { "" } else { "s" });
        }
        if !imported.refused.is_empty() {
            let mut msg = format!(
                "Skipped {} file(s): there's no relative path to them from the playlist's \
                 folder (different drive?).\n\nPlaylist folder: {}\n",
                imported.refused.len(),
                dir.display()
            );
            for p in imported.refused.iter().take(10) {
                msg += &format!("\n{}", p.display());
            }
            if imported.refused.len() > 10 {
                msg += "\n…";
            }
            self.message(msg);
        }
    }

    fn delete_selected(&mut self) {
        let Some(pl) = &mut self.playlist else { return };
        let idx = self.pl_sel.indices();
        let Some(&first) = idx.first() else { return };
        pl.remove(&idx);
        // Select whatever moved into the gap, so repeated Del keeps going.
        if pl.tracks.is_empty() {
            self.pl_sel.clear();
        } else {
            self.pl_sel.select_only(first.min(pl.tracks.len() - 1));
        }
    }

    /// Activate the browser item at `i`: enter a folder, or add the
    /// selected files (or just this one, if it isn't part of the selection).
    fn activate_browser_item(&mut self, i: usize) {
        let Some(item) = self.br.items.get(i).cloned() else {
            return;
        };
        if item.kind == Kind::Dir {
            self.br.navigate(Some(item.path));
            return;
        }
        let files = if self.br.sel.contains(i) {
            self.br.selected_files()
        } else {
            vec![item.path]
        };
        self.add_paths(&files, None);
    }

    fn browse_up(&mut self) {
        self.scroll_br_to = self.br.go_up();
    }

    // ------------------------------------------------------------ input

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let sc = |m, k| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        if sc(Modifiers::COMMAND, Key::S) {
            self.save();
        }
        if sc(Modifiers::COMMAND, Key::O) {
            self.request(Action::Open, ctx);
        }
        if sc(Modifiers::COMMAND, Key::N) {
            self.request(Action::New, ctx);
        }
        if sc(Modifiers::NONE, Key::F5) {
            self.br.refresh(ctx);
        }
        if ctx.egui_wants_keyboard_input() {
            return; // typing in the path or search box
        }

        let key = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        // Shift variants first: plain matching ignores extra Shift.
        let step = if key(Modifiers::SHIFT, Key::ArrowUp) {
            Some((-1, true))
        } else if key(Modifiers::SHIFT, Key::ArrowDown) {
            Some((1, true))
        } else if key(Modifiers::NONE, Key::ArrowUp) {
            Some((-1, false))
        } else if key(Modifiers::NONE, Key::ArrowDown) {
            Some((1, false))
        } else {
            None
        };
        let select_all = key(Modifiers::COMMAND, Key::A);

        match self.focus {
            Pane::Playlist => {
                let len = self.playlist.as_ref().map_or(0, |p| p.tracks.len());
                if let Some((d, ext)) = step {
                    self.scroll_pl_to = self.pl_sel.step(d, len, ext);
                }
                if select_all {
                    self.pl_sel.select_all(len);
                }
                if key(Modifiers::NONE, Key::Delete) || key(Modifiers::NONE, Key::Backspace) {
                    self.delete_selected();
                }
                if key(Modifiers::NONE, Key::Escape) {
                    self.pl_sel.clear();
                }
            }
            Pane::Browser => {
                let len = self.br.items.len();
                if let Some((d, ext)) = step {
                    self.scroll_br_to = self.br.sel.step(d, len, ext);
                }
                if select_all {
                    self.br.sel.select_all(len);
                }
                if key(Modifiers::NONE, Key::Enter)
                    && let Some(c) = self.br.sel.cursor
                {
                    self.activate_browser_item(c);
                }
                if key(Modifiers::NONE, Key::Backspace) || key(Modifiers::ALT, Key::ArrowUp) {
                    self.browse_up();
                }
                if key(Modifiers::NONE, Key::Escape) {
                    self.br.sel.clear();
                }
            }
        }
    }

    // ------------------------------------------------------------ drawing

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            if ui.button("New…").on_hover_text("Ctrl+N").clicked() {
                self.request(Action::New, &ctx);
            }
            if ui.button("Open…").on_hover_text("Ctrl+O").clicked() {
                self.request(Action::Open, &ctx);
            }
            let can_save = self.dirty();
            if ui
                .add_enabled(can_save, egui::Button::new("Save"))
                .on_hover_text("Ctrl+S")
                .clicked()
            {
                self.save();
            }
            ui.separator();
            match &self.playlist {
                Some(pl) => {
                    let mut text = pl.path.display().to_string();
                    if pl.dirty {
                        text += "  •";
                    }
                    ui.add(egui::Label::new(text).truncate());
                }
                None => {
                    ui.weak("No playlist open");
                }
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak("Double-click or drag to add · drag to reorder · Del to remove");
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(self.status.as_str()).truncate());
                });
            });
        });
    }

    fn playlist_pane(&mut self, ui: &mut egui::Ui) {
        let pane_rect = ui.max_rect();
        let focused = self.focus == Pane::Playlist;
        let count = self.playlist.as_ref().map_or(0, |p| p.tracks.len());
        ui.horizontal(|ui| {
            ui.strong("Playlist");
            ui.weak(format!("({count})"));
        });
        ui.separator();

        let Some(pl) = &self.playlist else {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.weak("Use New… or Open… to pick a playlist.");
            });
            return;
        };

        let ctx = ui.ctx().clone();
        let pointer = ctx.pointer_hover_pos();
        let dragging_rows = egui::DragAndDrop::has_payload_of_type::<PlaylistDrag>(&ctx);
        let dragging_files = egui::DragAndDrop::has_payload_of_type::<FilesDrag>(&ctx);
        let dragging = dragging_rows || dragging_files;

        let mut rects: Vec<Rect> = Vec::with_capacity(pl.tracks.len());
        let mut clicked: Option<(usize, Modifiers)> = None;
        let mut drag_started: Option<usize> = None;
        let mut trash: Option<usize> = None;
        let mut clicked_empty = false;
        let scroll_to = self.scroll_pl_to.take();

        let scroll = egui::ScrollArea::vertical()
            .id_salt("playlist_scroll")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                autoscroll_while_dragging(ui, dragging, pointer);
                for (i, t) in pl.tracks.iter().enumerate() {
                    let color = if t.missing {
                        ui.visuals().error_fg_color
                    } else {
                        ui.visuals().text_color()
                    };
                    let id = Id::unique(("pl_row", i));
                    let r = list_row(ui, id, &t.text, color, self.pl_sel.contains(i), focused);
                    let tip = match (&t.abs, t.missing) {
                        (Some(p), true) => format!("{}\n(file not found)", p.display()),
                        (Some(p), false) => p.display().to_string(),
                        (None, _) => t.text.clone(),
                    };
                    let r = r.on_hover_text_at_pointer(tip);
                    if r.contains_pointer() && !dragging && trash_button(ui, r.rect, id) {
                        trash = Some(i);
                    } else if r.clicked_by(PointerButton::Primary) {
                        clicked = Some((i, ui.input(|inp| inp.modifiers)));
                    }
                    if r.drag_started_by(PointerButton::Primary) {
                        drag_started = Some(i);
                    }
                    if scroll_to == Some(i) {
                        r.scroll_to_me(None);
                    }
                    rects.push(r.rect);
                }
                let rest = ui.allocate_response(ui.available_size(), Sense::click());
                clicked_empty = rest.clicked();
            });

        if let Some(i) = trash {
            if let Some(pl) = &mut self.playlist {
                pl.remove(&[i]);
            }
            self.pl_sel.clear();
        } else if let Some((i, m)) = clicked {
            self.pl_sel.click(i, m);
        } else if clicked_empty {
            self.pl_sel.clear();
        }
        if let Some(i) = drag_started {
            if !self.pl_sel.contains(i) {
                self.pl_sel.select_only(i);
            }
            egui::DragAndDrop::set_payload(&ctx, PlaylistDrag(self.pl_sel.indices()));
        }

        // Drop handling: show an insertion line and act on release.
        let list_rect = scroll.inner_rect;
        if dragging && let Some(p) = pointer.filter(|p| pane_rect.contains(*p)) {
            let at = rects
                .iter()
                .position(|r| p.y < r.center().y)
                .unwrap_or(rects.len());
            let y = match (rects.get(at), rects.last()) {
                (Some(r), _) => r.top(),
                (None, Some(last)) => last.bottom(),
                (None, None) => list_rect.top(),
            };
            let y = y.clamp(list_rect.top() + 1.0, list_rect.bottom() - 1.0);
            ui.painter().hline(
                list_rect.x_range(),
                y,
                Stroke::new(2.0, ui.visuals().selection.stroke.color),
            );
            if ctx.input(|i| i.pointer.any_released()) {
                // Note: take_payload discards a payload of the wrong type,
                // so check the type with payload() first.
                if let Some(d) = egui::DragAndDrop::payload::<PlaylistDrag>(&ctx) {
                    egui::DragAndDrop::clear_payload(&ctx);
                    if let Some(pl) = &mut self.playlist
                        && !d.0.is_empty()
                    {
                        let r = pl.move_tracks(&d.0, at);
                        self.pl_sel.select_range(r);
                    }
                } else if let Some(d) = egui::DragAndDrop::take_payload::<FilesDrag>(&ctx) {
                    self.add_paths(&d.0, Some(at));
                }
            }
        }

        if ui.input(|i| i.pointer.any_pressed()) && pointer.is_some_and(|p| pane_rect.contains(p)) {
            self.focus = Pane::Playlist;
        }
    }

    fn browser_pane(&mut self, ui: &mut egui::Ui) {
        let pane_rect = ui.max_rect();
        let focused = self.focus == Pane::Browser;
        let ctx = ui.ctx().clone();
        self.br.poll_index();

        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.br.can_go_up(), egui::Button::new("⬆"))
                .on_hover_text("Up (Backspace)")
                .clicked()
            {
                self.browse_up();
            }
            if ui.button("⟳").on_hover_text("Refresh (F5)").clicked() {
                self.br.refresh(&ctx);
            }
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.br.path_edit)
                    .desired_width(f32::INFINITY)
                    .hint_text("Type a folder path and press Enter"),
            );
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let p = PathBuf::from(self.br.path_edit.trim());
                if p.is_dir() {
                    self.br.navigate(Some(m3u::normalize(&p)));
                } else {
                    self.br.error = Some(format!("Not a folder: {}", p.display()));
                }
            }
        });
        self.search_bar(ui);
        ui.separator();
        if let Some(e) = &self.br.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        if self.br.in_results {
            self.results_header(ui);
        }

        let mut clicked: Option<(usize, Modifiers)> = None;
        let mut activated: Option<usize> = None;
        let mut drag_started: Option<usize> = None;
        let mut go_up = false;
        let mut clicked_empty = false;
        let scroll_to = self.scroll_br_to.take();
        let show_up = self.br.can_go_up();

        egui::ScrollArea::vertical()
            .id_salt(("browser_scroll", self.br.dir.clone(), self.br.in_results))
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let text_color = ui.visuals().text_color();
                if show_up {
                    let r = list_row(ui, Id::unique("br_up"), "📁 ..", text_color, false, focused);
                    go_up = r.double_clicked();
                }
                for (i, item) in self.br.items.iter().enumerate() {
                    let (icon, color) = match item.kind {
                        Kind::Dir => ("📁", text_color),
                        Kind::Audio => ("🎵", text_color),
                        Kind::Playlist => ("📃", ui.visuals().hyperlink_color),
                    };
                    let label = format!("{icon} {}", item.name);
                    let id = Id::unique(("br_row", i));
                    let r = list_row(ui, id, &label, color, self.br.sel.contains(i), focused);
                    if r.double_clicked() {
                        activated = Some(i);
                    } else if r.clicked_by(PointerButton::Primary) {
                        clicked = Some((i, ui.input(|inp| inp.modifiers)));
                    }
                    if r.drag_started_by(PointerButton::Primary) && item.kind != Kind::Dir {
                        drag_started = Some(i);
                    }
                    if scroll_to == Some(i) {
                        r.scroll_to_me(Some(egui::Align::Center));
                    }
                }
                let rest = ui.allocate_response(ui.available_size(), Sense::click());
                clicked_empty = rest.clicked();
            });

        if go_up {
            self.browse_up();
        } else if let Some(i) = activated {
            self.activate_browser_item(i);
        } else if let Some((i, m)) = clicked {
            self.br.sel.click(i, m);
        } else if clicked_empty {
            self.br.sel.clear();
        }
        if let Some(i) = drag_started {
            if !self.br.sel.contains(i) {
                self.br.sel.select_only(i);
            }
            let files = self.br.selected_files();
            if !files.is_empty() {
                egui::DragAndDrop::set_payload(&ctx, FilesDrag(files));
            }
        }

        if ui.input(|i| i.pointer.any_pressed())
            && ctx
                .pointer_hover_pos()
                .is_some_and(|p| pane_rect.contains(p))
        {
            self.focus = Pane::Browser;
        }
    }

    /// The search-root pin and the search box.
    fn search_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            let here = self.br.dir.clone().filter(|_| !self.br.in_results);
            let root = self.br.search.root.clone();
            let mut tip = "Search this folder and its subfolders".to_string();
            if let Some(r) = &root {
                tip += &format!("\n(now searching {})", r.display());
            }
            let pin = egui::Button::new("📌").selected(here.is_some() && here == root);
            if ui
                .add_enabled(here.is_some(), pin)
                .on_hover_text(&tip)
                .on_disabled_hover_text(&tip)
                .clicked()
                && let Some(dir) = here
            {
                self.br.set_search_root(dir, &ctx);
                self.br.run_search();
            }

            let hint = match &root {
                Some(r) => {
                    let name = r.file_name().unwrap_or(r.as_os_str()).to_string_lossy();
                    format!("Search {name}")
                }
                None => "To search, pick a folder with 📌".to_string(),
            };
            let edit = ui.add_enabled(
                root.is_some(),
                egui::TextEdit::singleline(&mut self.br.search.query)
                    .desired_width(f32::INFINITY)
                    .hint_text(hint),
            );
            if edit.gained_focus() {
                self.br.ensure_index(&ctx);
            }
            // Clicking back into the box returns to the results.
            if edit.changed() || (edit.gained_focus() && !self.br.in_results) {
                self.br.run_search();
            }
            // Enter moves to the first result, ready for Enter or arrows.
            if edit.lost_focus()
                && ui.input(|i| i.key_pressed(Key::Enter))
                && self.br.in_results
                && !self.br.items.is_empty()
            {
                self.br.sel.select_only(0);
                self.focus = Pane::Browser;
            }
        });
    }

    fn results_header(&self, ui: &mut egui::Ui) {
        let s = &self.br.search;
        let root = s.root.as_deref().map(Path::display);
        let root = root.map(|r| r.to_string()).unwrap_or_default();
        ui.horizontal(|ui| {
            if s.pending.is_some() {
                ui.spinner();
            }
            let text = match (s.index.is_some(), s.total) {
                (false, _) => format!("Indexing {root}…"),
                (true, 0) => format!("No matches in {root}"),
                (true, n) if n > SEARCH_LIMIT => {
                    format!("First {SEARCH_LIMIT} of {n} matches in {root}")
                }
                (true, n) => format!("{n} match{} in {root}", if n == 1 { "" } else { "es" }),
            };
            ui.add(egui::Label::new(egui::RichText::new(text).weak()).truncate());
        });
    }

    /// A small label following the mouse while dragging.
    fn drag_ghost(&self, ctx: &egui::Context) {
        let text = if let Some(d) = egui::DragAndDrop::payload::<PlaylistDrag>(ctx) {
            match d.0.as_slice() {
                [i] => self
                    .playlist
                    .as_ref()
                    .and_then(|p| p.tracks.get(*i))
                    .map(|t| t.text.clone())
                    .unwrap_or_default(),
                many => format!("{} tracks", many.len()),
            }
        } else if let Some(d) = egui::DragAndDrop::payload::<FilesDrag>(ctx) {
            match d.0.as_slice() {
                [p] => p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                many => format!("{} files", many.len()),
            }
        } else {
            return;
        };
        let Some(p) = ctx.pointer_hover_pos() else {
            return;
        };
        egui::Area::new(Id::unique("drag_ghost"))
            .order(egui::Order::Tooltip)
            .fixed_pos(p + Vec2::new(14.0, 10.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(text);
                });
            });
    }

    fn modal(&mut self, ctx: &egui::Context) {
        let Some(modal) = &self.modal else { return };
        let mut close = false;
        let mut then: Option<Action> = None;
        let mut save_then: Option<Action> = None;
        let resp = egui::Modal::new(Id::unique("modal")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            match modal {
                Modal::Message(msg) => {
                    ui.label(msg.as_str());
                    ui.add_space(8.0);
                    if ui.button("OK").clicked() {
                        close = true;
                    }
                }
                Modal::Unsaved(action) => {
                    let name = self
                        .playlist
                        .as_ref()
                        .and_then(|p| p.path.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    ui.label(format!("Save changes to {name}?"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            save_then = Some(*action);
                        }
                        if ui.button("Don't save").clicked() {
                            then = Some(*action);
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
            }
        });
        if resp.should_close() {
            close = true;
        }
        if close || then.is_some() || save_then.is_some() {
            self.modal = None;
        }
        if let Some(a) = save_then {
            if self.save() {
                self.perform(a, ctx);
            }
        } else if let Some(a) = then {
            self.perform(a, ctx);
        }
    }

    fn sync_window(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.modal = Some(Modal::Unsaved(Action::Quit));
        }

        let title = match &self.playlist {
            Some(pl) => {
                let name = pl.path.file_name().unwrap_or_default().to_string_lossy();
                format!("{name}{} — {APP_NAME}", if pl.dirty { " •" } else { "" })
            }
            None => APP_NAME.to_string(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        if let Some(r) = ctx.input(|i| i.viewport().inner_rect) {
            self.cfg.window_size = Some([r.width(), r.height()]);
        }
        self.cfg.browse_dir = self.br.dir.clone().or(self.cfg.browse_dir.take());
        self.cfg.search_root = self.br.search.root.clone();
        // Persist folder changes right away; window size only on exit.
        let mut cmp = self.cfg.clone();
        cmp.window_size = self.saved_cfg.window_size;
        if cmp != self.saved_cfg {
            self.saved_cfg = cmp;
            self.saved_cfg.save();
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if self.modal.is_none() {
            self.add_paths(&dropped, None);
            self.handle_keys(&ctx);
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(2.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        let half = (ui.available_width() / 2.0).max(200.0);
        egui::Panel::left("playlist")
            .resizable(true)
            .default_size(half)
            .show(ui, |ui| self.playlist_pane(ui));
        egui::CentralPanel::default().show(ui, |ui| self.browser_pane(ui));

        self.drag_ghost(&ctx);
        self.modal(&ctx);
        self.sync_window(&ctx);
    }

    fn on_exit(&mut self) {
        self.cfg.save();
    }
}

// ---------------------------------------------------------------- widgets

/// One full-width list row with truncated text. Clickable and draggable.
fn list_row(
    ui: &mut egui::Ui,
    id: Id,
    text: &str,
    color: Color32,
    selected: bool,
    pane_focused: bool,
) -> egui::Response {
    let pad = 4.0;
    let height = ui.text_style_height(&TextStyle::Body) + 2.0 * pad;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let mut color = color;
        if selected {
            let fill = if pane_focused {
                v.selection.bg_fill
            } else {
                v.selection.bg_fill.gamma_multiply(0.45)
            };
            ui.painter().rect_filled(rect, 2.0, fill);
            if pane_focused {
                color = v.selection.stroke.color;
            }
        } else if resp.contains_pointer() && !egui::DragAndDrop::has_any_payload(ui.ctx()) {
            ui.painter()
                .rect_filled(rect, 2.0, v.widgets.hovered.weak_bg_fill);
        }
        let galley = WidgetText::from(text).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            rect.width() - 2.0 * pad - 22.0,
            TextStyle::Body,
        );
        let pos = egui::pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);
    }
    resp
}

/// A faint delete icon at the right end of a hovered row.
fn trash_button(ui: &mut egui::Ui, row: Rect, row_id: Id) -> bool {
    let size = row.height();
    let rect = Rect::from_min_size(egui::pos2(row.right() - size, row.top()), Vec2::splat(size));
    let resp = ui
        .interact(rect, row_id.with("trash"), Sense::click())
        .on_hover_text("Remove (Del)");
    let color = if resp.hovered() {
        ui.visuals().error_fg_color
    } else {
        ui.visuals().weak_text_color()
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "🗑",
        egui::FontId::proportional(size * 0.6),
        color,
    );
    resp.clicked()
}

/// Scroll the list when dragging near its top or bottom edge.
fn autoscroll_while_dragging(ui: &mut egui::Ui, dragging: bool, pointer: Option<egui::Pos2>) {
    let Some(p) = pointer.filter(|_| dragging) else {
        return;
    };
    let clip = ui.clip_rect();
    if !clip.x_range().contains(p.x) {
        return;
    }
    let edge = 28.0;
    let speed = if p.y < clip.top() + edge && p.y > clip.top() - edge {
        8.0
    } else if p.y > clip.bottom() - edge && p.y < clip.bottom() + edge {
        -8.0
    } else {
        return;
    };
    ui.scroll_with_delta(Vec2::new(0.0, speed));
    ui.ctx().request_repaint();
}
