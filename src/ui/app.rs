use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, CursorStyle, Entity, FocusHandle, Focusable, KeyBinding, MouseButton,
    MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, SharedString,
    UniformListScrollHandle, Window, actions, div, prelude::*, px,
};
use notify::RecommendedWatcher;

use crate::assets::{
    ICON_FOLDER_OPEN, ICON_FOLDER_PLUS, ICON_GRAPH, ICON_INSPECTOR, ICON_PLUS, ICON_REFRESH,
    ICON_SEARCH, ICON_SIDEBAR, ICON_SPLIT, ICON_TABLE,
};
use crate::colors::{ColorStore, format_hex, parse_hex};
use crate::graph::{ForceGraph, GraphOptions, NodeKind};
use crate::theme::Theme;
use crate::ui::input::{InputStyle, PaperInput};
use crate::ui::primitives::{
    ButtonVariant, action_button, icon, kbd_hint, segmented_item, segmented_track, tool_button,
};
use crate::vault::search::fuzzy_score;
use crate::vault::{
    VaultIndex, WATCHER_POLL_INTERVAL, create_folder_dir, create_note_file, drain_watcher_ready,
    start_vault_watcher, trash_paths,
};

/// Progressive disclosure step inside crowded folders (inspired by `giay-ui` `hang-hoa` `STEP = 20`).
pub const SIDEBAR_FOLDER_PAGE_STEP: usize = 20;

actions!(
    rustidian,
    [
        OpenPalette,
        OpenFolder,
        NewNote,
        NewFolder,
        ViewGraph,
        ViewTable,
        ViewSplit,
        ToggleSidebar,
        ToggleInspector,
        ReheatGraph,
        FitGraph,
        RefreshVault,
        EscapeAction,
        QuitApp,
    ]
);

pub fn register_app_keybindings(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let (k, o, n, sn, v1, v2, v3, b, i, r, q) = (
        "cmd-k",
        "cmd-o",
        "cmd-n",
        "cmd-shift-n",
        "cmd-1",
        "cmd-2",
        "cmd-3",
        "cmd-b",
        "cmd-i",
        "cmd-r",
        "cmd-q",
    );
    #[cfg(not(target_os = "macos"))]
    let (k, o, n, sn, v1, v2, v3, b, i, r, q) = (
        "ctrl-k",
        "ctrl-o",
        "ctrl-n",
        "ctrl-shift-n",
        "ctrl-1",
        "ctrl-2",
        "ctrl-3",
        "ctrl-b",
        "ctrl-i",
        "ctrl-r",
        "ctrl-q",
    );

    cx.bind_keys([
        KeyBinding::new(k, OpenPalette, None),
        KeyBinding::new(o, OpenFolder, None),
        KeyBinding::new(n, NewNote, None),
        KeyBinding::new(sn, NewFolder, None),
        KeyBinding::new(v1, ViewGraph, None),
        KeyBinding::new(v2, ViewTable, None),
        KeyBinding::new(v3, ViewSplit, None),
        KeyBinding::new(b, ToggleSidebar, None),
        KeyBinding::new(i, ToggleInspector, None),
        KeyBinding::new(r, RefreshVault, None),
        KeyBinding::new(q, QuitApp, None),
        KeyBinding::new("escape", EscapeAction, None),
        KeyBinding::new("r", ReheatGraph, Some("RustidianWorkspace")),
        KeyBinding::new("f", FitGraph, Some("RustidianWorkspace")),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    Graph,
    Table,
    Split,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    None,
    File(usize),
    Folder(String),
    Unresolved(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickFilter {
    All,
    Markdown,
    BrokenLinks,
    Orphans,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Name,
    Folder,
    Links,
    Backlinks,
    Size,
    Modified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateKind {
    Note,
    Folder,
}

#[derive(Clone, Copy, Debug)]
pub enum DragMode {
    None,
    PanGraph { last_pos: Point<Pixels> },
    DragNode { node_id: usize, moved: bool },
    ResizeSidebar { start_x: Pixels, start_w: f32 },
    ResizeInspector { start_x: Pixels, start_w: f32 },
}

#[derive(Clone, Debug)]
pub struct ToastNotice {
    pub message: SharedString,
    pub is_error: bool,
    pub expires_at: Instant,
}

pub struct RustidianApp {
    pub(crate) focus_handle: FocusHandle,
    pub(crate) vault: VaultIndex,
    pub(crate) colors: ColorStore,
    pub(crate) graph: ForceGraph,
    pub(crate) view_mode: ViewMode,

    // Navigation & Filtering
    pub(crate) selection: Selection,
    pub(crate) folder_filter: Option<String>,
    pub(crate) tag_filter: Option<String>,
    pub(crate) quick_filter: QuickFilter,

    // Bounded Collapsible Explorer Tree State (handles large folders cleanly!)
    pub(crate) expanded_folders: HashSet<String>,
    pub(crate) folder_file_limits: HashMap<String, usize>,
    pub(crate) root_files_expanded: bool,
    pub(crate) tags_expanded: bool,
    pub(crate) sidebar_query: String,
    pub(crate) sidebar_filter_input: Entity<PaperInput>,

    // Custom Hex Color Input (Inspector)
    pub(crate) color_hex_input: Entity<PaperInput>,

    // Table State
    pub(crate) table_query: String,
    pub(crate) table_filter_input: Entity<PaperInput>,
    pub(crate) table_sort: SortColumn,
    pub(crate) table_sort_asc: bool,
    pub(crate) table_selected: HashSet<usize>,
    pub(crate) table_scroll: UniformListScrollHandle,

    // Graph Interaction
    pub(crate) graph_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) hovered_node: Option<usize>,
    pub(crate) drag_mode: DragMode,
    pub(crate) needs_initial_fit: bool,

    // Layout Panes
    pub(crate) show_sidebar: bool,
    pub(crate) show_inspector: bool,
    pub(crate) sidebar_width: f32,
    pub(crate) inspector_width: f32,

    // Overlays (Command Palette + Inline New Note/Folder modal)
    pub(crate) palette_open: bool,
    pub(crate) palette_query: String,
    pub(crate) palette_selected: usize,
    pub(crate) palette_input: Entity<PaperInput>,

    pub(crate) create_modal: Option<CreateKind>,
    pub(crate) create_input: Entity<PaperInput>,

    // Feedback & OS Watcher
    pub(crate) toast: Option<ToastNotice>,
    _watcher: Option<RecommendedWatcher>,
    watcher_rx: Option<mpsc::Receiver<()>>,
}

/// Computes smart default expanded folders:
/// - Small vaults (<= 25 files): expand top-level folders so everything is immediately visible.
/// - Large real folders (> 25 files, e.g., codebases): keep subfolders collapsed on launch
///   so the left panel never expands endlessly.
fn default_expanded_folders(vault: &VaultIndex) -> HashSet<String> {
    if vault.files.len() <= 25 {
        vault
            .folders
            .iter()
            .filter(|f| f.depth == 0)
            .map(|f| f.rel_path.clone())
            .collect()
    } else {
        HashSet::new()
    }
}

impl RustidianApp {
    pub fn new(initial_path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let vault = VaultIndex::scan(&initial_path).unwrap_or_else(|_| {
            VaultIndex::scan(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
                .expect("fallback vault directory must be readable")
        });

        let colors = ColorStore::load(&vault.root);
        let expanded_folders = default_expanded_folders(&vault);
        let root_files_expanded = vault.files.len() <= 40 || vault.folders.is_empty();
        let tags_expanded = !vault.tags.is_empty() && vault.tags.len() <= 12;

        let (watcher, watcher_rx) = match start_vault_watcher(&vault.root) {
            Ok((w, rx)) => (Some(w), Some(rx)),
            Err(_) => (None, None),
        };

        let graph = ForceGraph::from_vault(&vault, GraphOptions::default(), None, None, None);

        let initial_selection = vault
            .file_by_rel_path("README.md")
            .or_else(|| vault.files.first())
            .map(|f| Selection::File(f.id))
            .unwrap_or(Selection::None);

        let weak_self = cx.entity().downgrade();

        // Sidebar sticky quick-filter input
        let sidebar_filter_input = cx.new(|cx| {
            let mut input = PaperInput::new("Filter explorer...", InputStyle::Compact, cx);
            let weak = weak_self.clone();
            input.set_on_change(move |text, _, cx| {
                let text = text.to_string();
                let _ = weak.update(cx, |this, cx| {
                    this.sidebar_query = text;
                    cx.notify();
                });
            });
            let weak_esc = weak_self.clone();
            input.set_on_cancel(move |window, cx| {
                let _ = weak_esc.update(cx, |this, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                });
            });
            input
        });

        // Inspector custom hex color input
        let color_hex_input = cx.new(|cx| {
            let mut input = PaperInput::new("#0f766e", InputStyle::Compact, cx);
            let weak_sub = weak_self.clone();
            input.set_on_submit(move |text, window, cx| {
                let raw = text.to_string();
                let _ = weak_sub.update(cx, |this, cx| {
                    this.apply_custom_hex_to_selection(&raw, window, cx);
                });
            });
            let weak_esc = weak_self.clone();
            input.set_on_cancel(move |window, cx| {
                let _ = weak_esc.update(cx, |this, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                });
            });
            input
        });

        // Table search input
        let table_filter_input = cx.new(|cx| {
            let mut input =
                PaperInput::new("Filter files, folders, #tags...", InputStyle::Compact, cx);
            let weak = weak_self.clone();
            input.set_on_change(move |text, _, cx| {
                let text = text.to_string();
                let _ = weak.update(cx, |this, cx| {
                    this.table_query = text;
                    cx.notify();
                });
            });
            let weak = weak_self.clone();
            input.set_on_cancel(move |window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                });
            });
            input
        });

        // Command palette input
        let palette_input = cx.new(|cx| {
            let mut input = PaperInput::new(
                "Search files, unresolved links, #tags, or commands...",
                InputStyle::Palette,
                cx,
            );
            let weak = weak_self.clone();
            input.set_on_change(move |text, _, cx| {
                let text = text.to_string();
                let _ = weak.update(cx, |this, cx| {
                    this.palette_query = text;
                    this.palette_selected = 0;
                    cx.notify();
                });
            });
            let weak_submit = weak_self.clone();
            input.set_on_submit(move |_, window, cx| {
                let _ = weak_submit.update(cx, |this, cx| {
                    this.execute_palette_selected(window, cx);
                });
            });
            let weak_cancel = weak_self.clone();
            input.set_on_cancel(move |window, cx| {
                let _ = weak_cancel.update(cx, |this, cx| {
                    this.close_palette(window, cx);
                });
            });
            let weak_up = weak_self.clone();
            let weak_down = weak_self.clone();
            input.set_on_arrows(
                move |_, cx| {
                    let _ = weak_up.update(cx, |this, cx| {
                        this.move_palette_selection(-1, cx);
                    });
                },
                move |_, cx| {
                    let _ = weak_down.update(cx, |this, cx| {
                        this.move_palette_selection(1, cx);
                    });
                },
            );
            input
        });

        // Create Note / Folder modal input
        let create_input = cx.new(|cx| {
            let mut input = PaperInput::new(
                "Note title or path (e.g. Notes/Ideas)",
                InputStyle::Compact,
                cx,
            );
            let weak_submit = weak_self.clone();
            input.set_on_submit(move |text, window, cx| {
                let name = text.to_string();
                let _ = weak_submit.update(cx, |this, cx| {
                    this.commit_create_modal(&name, window, cx);
                });
            });
            let weak_cancel = weak_self.clone();
            input.set_on_cancel(move |window, cx| {
                let _ = weak_cancel.update(cx, |this, cx| {
                    this.create_modal = None;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                });
            });
            input
        });

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        // Background animation & filesystem watcher loop
        let loop_weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let mut last_watch_poll = Instant::now();
            loop {
                let active_physics = loop_weak
                    .read_with(cx, |this, _| !this.graph.is_settled())
                    .unwrap_or(false);

                let delay = if active_physics {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(180)
                };
                cx.background_executor().timer(delay).await;

                let ok = loop_weak.update(cx, |this, cx| {
                    let mut dirty = false;

                    if !this.graph.is_settled() {
                        this.graph.step();
                        dirty = true;
                    }

                    if last_watch_poll.elapsed() >= WATCHER_POLL_INTERVAL {
                        last_watch_poll = Instant::now();
                        let fs_changed = this
                            .watcher_rx
                            .as_ref()
                            .is_some_and(drain_watcher_ready);
                        if fs_changed {
                            this.reload_vault_internal(false, cx);
                            dirty = true;
                        }
                    }

                    if let Some(toast) = &this.toast {
                        if Instant::now() >= toast.expires_at {
                            this.toast = None;
                            dirty = true;
                        }
                    }

                    if dirty {
                        cx.notify();
                    }
                });

                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            focus_handle,
            vault,
            colors,
            graph,
            view_mode: ViewMode::Graph,
            selection: initial_selection,
            folder_filter: None,
            tag_filter: None,
            quick_filter: QuickFilter::All,
            expanded_folders,
            folder_file_limits: HashMap::new(),
            root_files_expanded,
            tags_expanded,
            sidebar_query: String::new(),
            sidebar_filter_input,
            color_hex_input,
            table_query: String::new(),
            table_filter_input,
            table_sort: SortColumn::Name,
            table_sort_asc: true,
            table_selected: HashSet::new(),
            table_scroll: UniformListScrollHandle::new(),
            graph_bounds: Rc::new(Cell::new(Bounds::default())),
            hovered_node: None,
            drag_mode: DragMode::None,
            needs_initial_fit: true,
            show_sidebar: true,
            show_inspector: true,
            sidebar_width: Theme::SIDEBAR_DEFAULT_W,
            inspector_width: Theme::INSPECTOR_DEFAULT_W,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            palette_input,
            create_modal: None,
            create_input,
            _watcher: watcher,
            watcher_rx,
            toast: None,
        }
    }

    pub(crate) fn show_toast(&mut self, message: impl Into<SharedString>, is_error: bool) {
        self.toast = Some(ToastNotice {
            message: message.into(),
            is_error,
            expires_at: Instant::now() + Duration::from_secs(3),
        });
    }

    pub(crate) fn has_active_filters(&self) -> bool {
        self.folder_filter.is_some()
            || self.tag_filter.is_some()
            || self.quick_filter != QuickFilter::All
            || !self.sidebar_query.trim().is_empty()
            || !self.table_query.trim().is_empty()
    }

    pub(crate) fn clear_all_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_filter = None;
        self.tag_filter = None;
        self.quick_filter = QuickFilter::All;
        self.sidebar_query.clear();
        self.table_query.clear();
        self.sidebar_filter_input
            .update(cx, |inp, cx| inp.clear(window, cx));
        self.table_filter_input
            .update(cx, |inp, cx| inp.clear(window, cx));
        self.rebuild_graph(cx);
    }

    // ── Editable Color Overrides (Individual File or Folder) ─────────────────
    pub(crate) fn set_file_color_override(
        &mut self,
        rel_path: &str,
        hex: u32,
        cx: &mut Context<Self>,
    ) {
        self.colors.set_file_color(rel_path, hex);
        if let Err(err) = self.colors.save(&self.vault.root) {
            self.show_toast(format!("Could not save color: {err}"), true);
        } else {
            self.show_toast(format!("Updated color to {}", format_hex(hex)), false);
        }
        cx.notify();
    }

    pub(crate) fn reset_file_color_override(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        if self.colors.clear_file_color(rel_path) {
            let _ = self.colors.save(&self.vault.root);
            self.show_toast("Reset file to hierarchy color", false);
            cx.notify();
        }
    }

    pub(crate) fn set_folder_color_override(
        &mut self,
        folder_rel: &str,
        hex: u32,
        cx: &mut Context<Self>,
    ) {
        self.colors.set_folder_color(folder_rel, hex);
        if let Err(err) = self.colors.save(&self.vault.root) {
            self.show_toast(format!("Could not save folder color: {err}"), true);
        } else {
            self.show_toast(
                format!("Updated {folder_rel}/ to {}", format_hex(hex)),
                false,
            );
        }
        cx.notify();
    }

    pub(crate) fn reset_folder_color_override(
        &mut self,
        folder_rel: &str,
        cx: &mut Context<Self>,
    ) {
        if self.colors.clear_folder_color(folder_rel) {
            let _ = self.colors.save(&self.vault.root);
            self.show_toast(format!("Reset {folder_rel}/ to hierarchy color"), false);
            cx.notify();
        }
    }

    pub(crate) fn apply_custom_hex_to_selection(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hex) = parse_hex(raw) else {
            self.show_toast("Enter a valid hex color like #0f766e or #1a73e8", true);
            cx.notify();
            return;
        };
        match self.selection.clone() {
            Selection::File(fid) => {
                if let Some(rel) = self.vault.files.get(fid).map(|f| f.rel_path.clone()) {
                    self.set_file_color_override(&rel, hex, cx);
                }
            }
            Selection::Folder(folder_rel) => {
                self.set_folder_color_override(&folder_rel, hex, cx);
            }
            _ => {}
        }
        window.focus(&self.focus_handle, cx);
    }

    pub(crate) fn open_vault_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match VaultIndex::scan(&path) {
            Ok(vault) => {
                let label = vault.name.clone();
                let count = vault.files.len();
                let colors = ColorStore::load(&vault.root);
                let expanded_folders = default_expanded_folders(&vault);
                let root_files_expanded = vault.files.len() <= 40 || vault.folders.is_empty();
                let tags_expanded = !vault.tags.is_empty() && vault.tags.len() <= 12;

                let (watcher, watcher_rx) = match start_vault_watcher(&vault.root) {
                    Ok((w, rx)) => (Some(w), Some(rx)),
                    Err(_) => (None, None),
                };
                self.folder_filter = None;
                self.tag_filter = None;
                self.quick_filter = QuickFilter::All;
                self.sidebar_query.clear();
                self.table_query.clear();
                self.table_selected.clear();
                self.expanded_folders = expanded_folders;
                self.folder_file_limits.clear();
                self.root_files_expanded = root_files_expanded;
                self.tags_expanded = tags_expanded;
                self.hovered_node = None;
                self.selection = vault
                    .file_by_rel_path("README.md")
                    .or_else(|| vault.files.first())
                    .map(|f| Selection::File(f.id))
                    .unwrap_or(Selection::None);
                self.graph = ForceGraph::from_vault(&vault, self.graph.options, None, None, None);
                self.needs_initial_fit = true;
                self.vault = vault;
                self.colors = colors;
                self._watcher = watcher;
                self.watcher_rx = watcher_rx;
                self.show_toast(format!("Opened {label} ({count} files)"), false);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("Could not open folder: {err}"), true);
                cx.notify();
            }
        }
    }

    pub(crate) fn reload_vault_internal(&mut self, announce: bool, cx: &mut Context<Self>) {
        let prev_selected_rel = match &self.selection {
            Selection::File(id) => self.vault.files.get(*id).map(|f| f.rel_path.clone()),
            _ => None,
        };
        let prev_folder = match &self.selection {
            Selection::Folder(f) => Some(f.clone()),
            _ => None,
        };
        let prev_unresolved = match &self.selection {
            Selection::Unresolved(k) => Some(k.clone()),
            _ => None,
        };

        let root = self.vault.root.clone();
        match VaultIndex::scan(&root) {
            Ok(vault) => {
                let new_selection = if let Some(rel) = prev_selected_rel {
                    vault
                        .file_by_rel_path(&rel)
                        .map(|f| Selection::File(f.id))
                        .unwrap_or(Selection::None)
                } else if let Some(folder) = prev_folder {
                    if vault.folders.iter().any(|f| f.rel_path == folder) {
                        Selection::Folder(folder)
                    } else {
                        Selection::None
                    }
                } else if let Some(key) = prev_unresolved {
                    if vault.unresolved.iter().any(|u| u.key == key) {
                        Selection::Unresolved(key)
                    } else {
                        Selection::None
                    }
                } else {
                    Selection::None
                };

                self.table_selected.retain(|id| *id < vault.files.len());
                let prev_graph = self.graph.clone();
                self.graph = ForceGraph::from_vault(
                    &vault,
                    self.graph.options,
                    self.folder_filter.as_deref(),
                    self.tag_filter.as_deref(),
                    Some(&prev_graph),
                );
                self.vault = vault;
                self.selection = new_selection;
                if announce {
                    self.show_toast(
                        format!("Indexed {} files", self.vault.files.len()),
                        false,
                    );
                }
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("Refresh failed: {err}"), true);
                cx.notify();
            }
        }
    }

    pub(crate) fn rebuild_graph(&mut self, cx: &mut Context<Self>) {
        let prev = self.graph.clone();
        self.graph = ForceGraph::from_vault(
            &self.vault,
            self.graph.options,
            self.folder_filter.as_deref(),
            self.tag_filter.as_deref(),
            Some(&prev),
        );
        cx.notify();
    }

    pub(crate) fn select_file(&mut self, file_id: usize, cx: &mut Context<Self>) {
        if let Some(file) = self.vault.files.get(file_id) {
            // Auto-expand ancestor folders in sidebar so selected file stays visible in hierarchy
            let mut cur = file.folder.as_str();
            while !cur.is_empty() {
                self.expanded_folders.insert(cur.to_string());
                cur = match cur.rfind('/') {
                    Some(idx) => &cur[..idx],
                    None => "",
                };
            }
            self.selection = Selection::File(file_id);
            self.show_inspector = true;
            cx.notify();
        }
    }

    pub(crate) fn select_folder(&mut self, folder_rel: String, cx: &mut Context<Self>) {
        self.selection = Selection::Folder(folder_rel);
        self.show_inspector = true;
        cx.notify();
    }

    pub(crate) fn focus_file_in_graph(&mut self, file_id: usize, cx: &mut Context<Self>) {
        self.select_file(file_id, cx);
        if self.view_mode == ViewMode::Table {
            self.view_mode = ViewMode::Graph;
        }
        if let Some(node_id) = self.graph.node_for_file(file_id) {
            if let Some(node) = self.graph.nodes.get(node_id) {
                self.graph.pan_x = node.x;
                self.graph.pan_y = node.y;
                self.graph.zoom = self.graph.zoom.max(1.1);
            }
        }
        cx.notify();
    }

    pub(crate) fn materialize_unresolved_link(&mut self, target: &str, cx: &mut Context<Self>) {
        let folder = self.folder_filter.as_deref().unwrap_or("");
        match create_note_file(&self.vault.root, folder, target) {
            Ok(path) => {
                let rel = path
                    .strip_prefix(&self.vault.root)
                    .map(crate::vault::normalize_rel_path)
                    .unwrap_or_default();
                self.reload_vault_internal(false, cx);
                if let Some(file) = self.vault.file_by_rel_path(&rel) {
                    let fid = file.id;
                    self.select_file(fid, cx);
                }
                self.show_toast(format!("Created {rel}"), false);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("Could not create note: {err}"), true);
                cx.notify();
            }
        }
    }

    pub(crate) fn trash_file_ids(&mut self, ids: &[usize], cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = ids
            .iter()
            .filter_map(|id| self.vault.files.get(*id).map(|f| f.abs_path.clone()))
            .collect();
        if paths.is_empty() {
            return;
        }
        match trash_paths(&paths) {
            Ok(moved) => {
                self.table_selected.clear();
                self.reload_vault_internal(false, cx);
                let noun = if moved == 1 { "file" } else { "files" };
                self.show_toast(format!("Moved {moved} {noun} to Trash"), false);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("Trash failed: {err}"), true);
                cx.notify();
            }
        }
    }

    pub(crate) fn filtered_table_files(&self) -> Vec<usize> {
        let mut rows: Vec<(usize, i32)> = self
            .vault
            .files
            .iter()
            .filter_map(|file| {
                if let Some(folder) = &self.folder_filter {
                    let prefix = format!("{folder}/");
                    if file.folder != *folder && !file.folder.starts_with(&prefix) {
                        return None;
                    }
                }
                if let Some(tag) = &self.tag_filter {
                    if !file.tags.iter().any(|t| t == tag) {
                        return None;
                    }
                }
                match self.quick_filter {
                    QuickFilter::All => {}
                    QuickFilter::Markdown => {
                        if !file.is_markdown {
                            return None;
                        }
                    }
                    QuickFilter::BrokenLinks => {
                        if file.broken_link_count() == 0 {
                            return None;
                        }
                    }
                    QuickFilter::Orphans => {
                        if file.resolved_link_count() > 0 || !file.backlinks.is_empty() {
                            return None;
                        }
                    }
                }

                if self.table_query.trim().is_empty() {
                    Some((file.id, 0))
                } else {
                    let haystack = format!(
                        "{} {} {} {}",
                        file.title,
                        file.rel_path,
                        file.folder,
                        file.tags
                            .iter()
                            .map(|t| format!("#{t}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                    fuzzy_score(&haystack, &self.table_query).map(|score| (file.id, score))
                }
            })
            .collect();

        if !self.table_query.trim().is_empty() {
            rows.sort_by(|a, b| b.1.cmp(&a.1));
            return rows.into_iter().map(|(id, _)| id).collect();
        }

        let files = &self.vault.files;
        let asc = self.table_sort_asc;
        rows.sort_by(|(a, _), (b, _)| {
            let fa = &files[*a];
            let fb = &files[*b];
            let ord = match self.table_sort {
                SortColumn::Name => fa.name.to_lowercase().cmp(&fb.name.to_lowercase()),
                SortColumn::Folder => fa
                    .folder
                    .to_lowercase()
                    .cmp(&fb.folder.to_lowercase())
                    .then_with(|| fa.name.to_lowercase().cmp(&fb.name.to_lowercase())),
                SortColumn::Links => fa
                    .outgoing_links
                    .len()
                    .cmp(&fb.outgoing_links.len())
                    .then_with(|| fa.name.cmp(&fb.name)),
                SortColumn::Backlinks => fa
                    .backlinks
                    .len()
                    .cmp(&fb.backlinks.len())
                    .then_with(|| fa.name.cmp(&fb.name)),
                SortColumn::Size => fa.size_bytes.cmp(&fb.size_bytes),
                SortColumn::Modified => fa.modified.cmp(&fb.modified),
            };
            if asc { ord } else { ord.reverse() }
        });

        rows.into_iter().map(|(id, _)| id).collect()
    }

    pub(crate) fn prompt_open_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Folder as Vault".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(dir) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        this.open_vault_path(dir, cx);
                    });
                }
            }
        })
        .detach();
    }

    pub(crate) fn open_create_modal(
        &mut self,
        kind: CreateKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_open = false;
        self.create_modal = Some(kind);
        self.create_input.update(cx, |input, cx| {
            input.clear(window, cx);
            window.focus(&input.focus_handle(cx), cx);
        });
        cx.notify();
    }

    pub(crate) fn commit_create_modal(
        &mut self,
        raw_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.create_modal.take() else {
            return;
        };
        let target_folder = match &self.selection {
            Selection::Folder(f) => f.as_str(),
            _ => self.folder_filter.as_deref().unwrap_or(""),
        };
        match kind {
            CreateKind::Note => match create_note_file(&self.vault.root, target_folder, raw_name) {
                Ok(path) => {
                    let rel = path
                        .strip_prefix(&self.vault.root)
                        .map(crate::vault::normalize_rel_path)
                        .unwrap_or_default();
                    self.reload_vault_internal(false, cx);
                    if let Some(file) = self.vault.file_by_rel_path(&rel) {
                        let fid = file.id;
                        self.select_file(fid, cx);
                        // Edge case from giay-ui `hang-hoa`: tell user clearly if active filter hides newly created file
                        let hidden_by_filter = self.has_active_filters()
                            && !self.filtered_table_files().contains(&fid);
                        if hidden_by_filter {
                            self.show_toast(
                                format!("Created {rel} (hidden by active filter)"),
                                false,
                            );
                        } else {
                            self.show_toast(format!("Created {rel}"), false);
                        }
                    } else {
                        self.show_toast(format!("Created {rel}"), false);
                    }
                }
                Err(err) => {
                    self.show_toast(format!("{err}"), true);
                }
            },
            CreateKind::Folder => match create_folder_dir(&self.vault.root, target_folder, raw_name)
            {
                Ok(path) => {
                    let rel = path
                        .strip_prefix(&self.vault.root)
                        .map(crate::vault::normalize_rel_path)
                        .unwrap_or_default();
                    self.reload_vault_internal(false, cx);
                    self.expanded_folders.insert(rel.clone());
                    self.selection = Selection::Folder(rel.clone());
                    self.rebuild_graph(cx);
                    self.show_toast(format!("Created folder {rel}/"), false);
                }
                Err(err) => {
                    self.show_toast(format!("{err}"), true);
                }
            },
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create_modal = None;
        self.palette_open = true;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.palette_input.update(cx, |input, cx| {
            input.clear(window, cx);
            window.focus(&input.focus_handle(cx), cx);
        });
        cx.notify();
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn fit_graph_now(&mut self, cx: &mut Context<Self>) {
        let bounds = self.graph_bounds.get();
        let w = f32::from(bounds.size.width).max(600.0);
        let h = f32::from(bounds.size.height).max(400.0);
        self.graph.fit_to_viewport(w, h);
        self.needs_initial_fit = false;
        cx.notify();
    }

    // ── Action Handlers ──────────────────────────────────────────────────────
    fn on_open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open {
            self.close_palette(window, cx);
        } else {
            self.open_palette(window, cx);
        }
    }

    fn on_open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open_folder(cx);
    }

    fn on_new_note(&mut self, _: &NewNote, window: &mut Window, cx: &mut Context<Self>) {
        self.open_create_modal(CreateKind::Note, window, cx);
    }

    fn on_new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.open_create_modal(CreateKind::Folder, window, cx);
    }

    fn on_view_graph(&mut self, _: &ViewGraph, _: &mut Window, cx: &mut Context<Self>) {
        self.view_mode = ViewMode::Graph;
        cx.notify();
    }

    fn on_view_table(&mut self, _: &ViewTable, _: &mut Window, cx: &mut Context<Self>) {
        self.view_mode = ViewMode::Table;
        cx.notify();
    }

    fn on_view_split(&mut self, _: &ViewSplit, _: &mut Window, cx: &mut Context<Self>) {
        self.view_mode = ViewMode::Split;
        cx.notify();
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.show_sidebar = !self.show_sidebar;
        cx.notify();
    }

    fn on_toggle_inspector(&mut self, _: &ToggleInspector, _: &mut Window, cx: &mut Context<Self>) {
        self.show_inspector = !self.show_inspector;
        cx.notify();
    }

    fn on_reheat_graph(&mut self, _: &ReheatGraph, _: &mut Window, cx: &mut Context<Self>) {
        for n in &mut self.graph.nodes {
            n.pinned = false;
        }
        self.graph.reheat(0.85);
        cx.notify();
    }

    fn on_fit_graph(&mut self, _: &FitGraph, _: &mut Window, cx: &mut Context<Self>) {
        self.fit_graph_now(cx);
    }

    fn on_refresh_vault(&mut self, _: &RefreshVault, _: &mut Window, cx: &mut Context<Self>) {
        self.reload_vault_internal(true, cx);
    }

    fn on_escape(&mut self, _: &EscapeAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open {
            self.close_palette(window, cx);
        } else if self.create_modal.is_some() {
            self.create_modal = None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else if !self.table_selected.is_empty() {
            self.table_selected.clear();
            cx.notify();
        }
    }

    fn on_quit(&mut self, _: &QuitApp, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }

    fn on_root_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.drag_mode {
            DragMode::ResizeSidebar { start_x, start_w } => {
                let dx = f32::from(ev.position.x - start_x);
                self.sidebar_width = (start_w + dx).clamp(200.0, 420.0);
                cx.notify();
            }
            DragMode::ResizeInspector { start_x, start_w } => {
                let dx = f32::from(start_x - ev.position.x);
                self.inspector_width = (start_w + dx).clamp(270.0, 540.0);
                cx.notify();
            }
            DragMode::PanGraph { last_pos } => {
                let dx = f32::from(ev.position.x - last_pos.x);
                let dy = f32::from(ev.position.y - last_pos.y);
                let zoom = self.graph.zoom.max(0.2);
                self.graph.pan_x -= dx / zoom;
                self.graph.pan_y -= dy / zoom;
                self.drag_mode = DragMode::PanGraph {
                    last_pos: ev.position,
                };
                cx.notify();
            }
            DragMode::DragNode { node_id, .. } => {
                let bounds = self.graph_bounds.get();
                let sx = f32::from(ev.position.x - bounds.origin.x);
                let sy = f32::from(ev.position.y - bounds.origin.y);
                let w = f32::from(bounds.size.width).max(1.0);
                let h = f32::from(bounds.size.height).max(1.0);
                let (wx, wy) = self.graph.screen_to_world(sx, sy, w, h);
                if let Some(node) = self.graph.nodes.get_mut(node_id) {
                    node.x = wx;
                    node.y = wy;
                    node.vx = 0.0;
                    node.vy = 0.0;
                    node.pinned = true;
                }
                self.graph.reheat(0.25);
                self.drag_mode = DragMode::DragNode {
                    node_id,
                    moved: true,
                };
                cx.notify();
            }
            DragMode::None => {}
        }
    }

    fn on_root_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let DragMode::DragNode { node_id, moved } = self.drag_mode {
            if !moved {
                if let Some(node) = self.graph.nodes.get(node_id).cloned() {
                    self.activate_graph_node(&node, false, cx);
                }
            } else if let Some(node) = self.graph.nodes.get_mut(node_id) {
                node.pinned = false;
                self.graph.reheat(0.2);
            }
        }
        if !matches!(self.drag_mode, DragMode::None) {
            self.drag_mode = DragMode::None;
            cx.notify();
        }
    }

    pub(crate) fn activate_graph_node(
        &mut self,
        node: &crate::graph::GraphNode,
        double_click: bool,
        cx: &mut Context<Self>,
    ) {
        match &node.kind {
            NodeKind::File { file_id, .. } => {
                self.select_file(*file_id, cx);
                if double_click {
                    if let Some(file) = self.vault.files.get(*file_id) {
                        cx.open_with_system(&file.abs_path);
                    }
                }
            }
            NodeKind::Folder { rel_path, .. } => {
                // Single click inspects folder (including its color picker!); double-click toggles folder scope
                self.select_folder(rel_path.clone(), cx);
                if double_click {
                    if self.folder_filter.as_deref() == Some(rel_path.as_str()) {
                        self.folder_filter = None;
                    } else {
                        self.folder_filter = Some(rel_path.clone());
                    }
                    self.rebuild_graph(cx);
                }
            }
            NodeKind::Tag { tag } => {
                if self.tag_filter.as_deref() == Some(tag.as_str()) {
                    self.tag_filter = None;
                } else {
                    self.tag_filter = Some(tag.clone());
                }
                self.rebuild_graph(cx);
            }
            NodeKind::Unresolved { key } => {
                if double_click {
                    let target = node.label.clone();
                    self.materialize_unresolved_link(&target, cx);
                } else {
                    self.selection = Selection::Unresolved(key.clone());
                    self.show_inspector = true;
                    cx.notify();
                }
            }
        }
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let vault_name = self.vault.name.clone();
        let file_count = self.vault.files.len();
        let broken_count = self.vault.total_broken_links();
        let shortcut_mod = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };

        div()
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .h(px(Theme::HEADER_H))
            .px(px(10.))
            .bg(Theme::paper())
            .border_b_1()
            .border_color(Theme::hairline())
            // Left: Sidebar toggle + Vault identity + Open Folder
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .child(
                        tool_button("btn-sidebar", ICON_SIDEBAR, self.show_sidebar).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.show_sidebar = !this.show_sidebar;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(6.))
                            .pl(px(4.))
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_size(px(Theme::TEXT_BODY))
                                    .text_color(Theme::ink())
                                    .child("Rustidian"),
                            )
                            .child(
                                div()
                                    .text_size(px(Theme::TEXT_SM))
                                    .text_color(Theme::ink_muted())
                                    .child("/"),
                            )
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_size(px(Theme::TEXT_UI))
                                    .text_color(Theme::ink())
                                    .child(vault_name),
                            )
                            .child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child(format!("{file_count} files")),
                            )
                            .when(broken_count > 0, |this| {
                                this.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .px(px(6.))
                                        .h(px(20.))
                                        .rounded(px(5.))
                                        .bg(Theme::stamp_red_bg())
                                        .text_color(Theme::stamp_red())
                                        .font_family(Theme::font_mono())
                                        .text_size(px(11.))
                                        .cursor_pointer()
                                        .id("topbar-broken-badge")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.quick_filter = QuickFilter::BrokenLinks;
                                            this.view_mode = ViewMode::Table;
                                            cx.notify();
                                        }))
                                        .child(format!("{broken_count} unresolved")),
                                )
                            }),
                    )
                    .child(
                        action_button(
                            "btn-open-folder",
                            "Open",
                            Some(ICON_FOLDER_OPEN),
                            ButtonVariant::Ghost,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prompt_open_folder(cx);
                        })),
                    ),
            )
            // Center: Concentric Segmented Control (Graph | Table | Split)
            .child(
                segmented_track()
                    .child(
                        segmented_item(
                            "mode-graph",
                            "Graph",
                            Some(ICON_GRAPH),
                            self.view_mode == ViewMode::Graph,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_mode = ViewMode::Graph;
                            cx.notify();
                        })),
                    )
                    .child(
                        segmented_item(
                            "mode-table",
                            "Table",
                            Some(ICON_TABLE),
                            self.view_mode == ViewMode::Table,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_mode = ViewMode::Table;
                            cx.notify();
                        })),
                    )
                    .child(
                        segmented_item(
                            "mode-split",
                            "Split",
                            Some(ICON_SPLIT),
                            self.view_mode == ViewMode::Split,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_mode = ViewMode::Split;
                            cx.notify();
                        })),
                    ),
            )
            // Right: Search Palette trigger + New Note + Refresh + Inspector toggle
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("btn-palette-trigger")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(Theme::ROW_H))
                            .px(px(10.))
                            .rounded(px(Theme::RADIUS_TOOL))
                            .bg(Theme::track())
                            .text_color(Theme::ink_muted())
                            .text_size(px(Theme::TEXT_SM))
                            .cursor_pointer()
                            .hover(|s| s.bg(Theme::hover()).text_color(Theme::ink()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_palette(window, cx);
                            }))
                            .child(icon(ICON_SEARCH, 14.0, Theme::ink_muted()))
                            .child("Search...")
                            .child(kbd_hint(if shortcut_mod == "⌘" { "⌘K" } else { "Ctrl+K" })),
                    )
                    .child(
                        action_button(
                            "btn-new-note",
                            "New Note",
                            Some(ICON_PLUS),
                            ButtonVariant::Ink,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_create_modal(CreateKind::Note, window, cx);
                        })),
                    )
                    .child(
                        tool_button("btn-new-folder", ICON_FOLDER_PLUS, false).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.open_create_modal(CreateKind::Folder, window, cx);
                            }),
                        ),
                    )
                    .child(
                        tool_button("btn-refresh", ICON_REFRESH, false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.reload_vault_internal(true, cx);
                            },
                        )),
                    )
                    .child(
                        tool_button("btn-inspector", ICON_INSPECTOR, self.show_inspector).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.show_inspector = !this.show_inspector;
                                cx.notify();
                            }),
                        ),
                    ),
            )
    }

    fn render_splitter(
        &self,
        id: &'static str,
        is_sidebar: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .w(px(1.))
            .h_full()
            .flex_shrink_0()
            .bg(Theme::hairline())
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(Theme::ink()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, _| {
                    if is_sidebar {
                        this.drag_mode = DragMode::ResizeSidebar {
                            start_x: ev.position.x,
                            start_w: this.sidebar_width,
                        };
                    } else {
                        this.drag_mode = DragMode::ResizeInspector {
                            start_x: ev.position.x,
                            start_w: this.inspector_width,
                        };
                    }
                }),
            )
    }

    fn render_create_modal(&self, kind: CreateKind, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match kind {
            CreateKind::Note => "New Markdown Note",
            CreateKind::Folder => "New Folder",
        };
        let target_dir = match &self.selection {
            Selection::Folder(f) => format!("{f}/"),
            _ => self
                .folder_filter
                .as_ref()
                .map(|f| format!("{f}/"))
                .unwrap_or_else(|| "/ (vault root)".to_string()),
        };

        div()
            .id("create-modal-scrim")
            .absolute()
            .inset_0()
            .bg(Theme::scrim())
            .flex()
            .items_start()
            .justify_center()
            .pt(px(96.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.create_modal = None;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("create-modal-card")
                    .w(px(440.))
                    .bg(Theme::paper())
                    .rounded(px(Theme::RADIUS_DIALOG))
                    .shadow(Theme::overlay_shadow())
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_size(px(Theme::TEXT_BODY))
                                    .text_color(Theme::ink())
                                    .child(title),
                            )
                            .child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child(target_dir),
                            ),
                    )
                    .child(self.create_input.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(Theme::TEXT_SM))
                                    .text_color(Theme::ink_muted())
                                    .child("Press Enter to create, Esc to cancel"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        action_button(
                                            "create-cancel",
                                            "Cancel",
                                            None,
                                            ButtonVariant::Secondary,
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.create_modal = None;
                                            window.focus(&this.focus_handle, cx);
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        action_button(
                                            "create-confirm",
                                            "Create",
                                            Some(ICON_PLUS),
                                            ButtonVariant::Ink,
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let text =
                                                this.create_input.read(cx).text().to_string();
                                            this.commit_create_modal(&text, window, cx);
                                        })),
                                    ),
                            ),
                    ),
            )
    }

    fn render_toast(&self) -> Option<impl IntoElement> {
        let toast = self.toast.as_ref()?;
        let bg = if toast.is_error {
            Theme::stamp_red()
        } else {
            Theme::ink()
        };
        Some(
            div()
                .absolute()
                .bottom(px(20.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(px(16.))
                        .py(px(10.))
                        .rounded(px(Theme::RADIUS_DIALOG))
                        .bg(bg)
                        .text_color(Theme::paper())
                        .text_size(px(Theme::TEXT_UI))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .shadow(Theme::overlay_shadow())
                        .child(toast.message.clone()),
                ),
        )
    }
}

impl Focusable for RustidianApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RustidianApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let center_content = match self.view_mode {
            ViewMode::Graph => div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.render_graph_view(cx)),
            ViewMode::Table => div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.render_table_view(window, cx)),
            ViewMode::Split => div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_grow(3.0)
                        .flex_shrink(1.0)
                        .flex_basis(px(0.))
                        .min_h(px(220.))
                        .flex()
                        .flex_col()
                        .child(self.render_graph_view(cx)),
                )
                .child(div().h(px(1.)).w_full().flex_shrink_0().bg(Theme::hairline()))
                .child(
                    div()
                        .flex_grow(2.0)
                        .flex_shrink(1.0)
                        .flex_basis(px(0.))
                        .min_h(px(180.))
                        .flex()
                        .flex_col()
                        .child(self.render_table_view(window, cx)),
                ),
        };

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::paper())
            .text_color(Theme::ink())
            .font_family(Theme::font_ui())
            .text_size(px(Theme::TEXT_UI))
            .key_context("RustidianWorkspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_open_palette))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_new_note))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(Self::on_view_graph))
            .on_action(cx.listener(Self::on_view_table))
            .on_action(cx.listener(Self::on_view_split))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_inspector))
            .on_action(cx.listener(Self::on_reheat_graph))
            .on_action(cx.listener(Self::on_fit_graph))
            .on_action(cx.listener(Self::on_refresh_vault))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_quit))
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .child(self.render_top_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .when(self.show_sidebar, |this| {
                        this.child(self.render_sidebar(cx))
                            .child(self.render_splitter("split-sidebar", true, cx))
                    })
                    .child(center_content)
                    .when(self.show_inspector, |this| {
                        this.child(self.render_splitter("split-inspector", false, cx))
                            .child(self.render_inspector(cx))
                    }),
            )
            .when(self.palette_open, |this| {
                this.child(self.render_palette_overlay(cx))
            })
            .when_some(self.create_modal, |this, kind| {
                this.child(self.render_create_modal(kind, cx))
            })
            .children(self.render_toast())
    }
}
