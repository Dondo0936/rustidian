use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, CursorStyle, Entity, FocusHandle, Focusable, KeyBinding, MouseButton,
    MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, SharedString,
    UniformListScrollHandle, Window, actions, div, prelude::*, px,
};
use notify::RecommendedWatcher;

use crate::assets::{
    ICON_CLOUD, ICON_FOLDER_OPEN, ICON_FOLDER_PLUS, ICON_GRAPH, ICON_INSPECTOR, ICON_PLUS,
    ICON_REFRESH, ICON_SEARCH, ICON_SIDEBAR, ICON_SPLIT, ICON_TABLE,
};
use crate::colors::{ColorStore, format_hex, parse_hex};
use crate::graph::{ForceGraph, GraphOptions, NodeKind};
use crate::theme::Theme;
use crate::ui::drive_modal::DriveModalTab;
use crate::ui::input::{InputStyle, PaperInput};
use crate::ui::preview::{QuickLookFile, trigger_native_preview};
use crate::ui::primitives::{
    ButtonVariant, action_button, icon, kbd_hint, segmented_item, segmented_track, tool_button,
};
use crate::ui::tooltip::{TooltipExt, mod_shortcut};
use crate::vault::drive::{
    CloudProvider, DetectedDrive, RecentLocations, detect_cloud_drives, infer_cloud_provider,
    paths_match,
};
use crate::vault::drive_oauth::{
    DEFAULT_OAUTH_TIMEOUT, DriveScope, KEYCHAIN_ACCOUNT_NAME, KEYCHAIN_SERVICE_URL, OAuthConfig,
    OAuthEndpoints, OAuthTokens, ensure_valid_token, exchange_code, fetch_account_email,
    is_valid_broker_url, is_valid_google_client_id, start_loopback_session,
};
use crate::vault::drive_sync::{DriveApiClient, RemoteFolder, SyncReport, local_mirror_dir};
use crate::vault::search::fuzzy_score;
use crate::vault::{
    VaultIndex, WATCHER_POLL_INTERVAL, create_folder_dir, create_note_file_ex, drain_watcher_ready,
    start_vault_watcher, trash_paths,
};

/// Minimum cursor movement (px) before a graph node press transitions from click to drag.
const NODE_DRAG_THRESHOLD_PX: f32 = 4.0;

/// Progressive disclosure step inside crowded folders (inspired by `giay-ui` `hang-hoa` `STEP = 20`).
pub const SIDEBAR_FOLDER_PAGE_STEP: usize = 20;

actions!(
    rustidian,
    [
        OpenPalette,
        OpenFolder,
        OpenDriveModal,
        SyncDrive,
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
    let (k, o, sd, n, sn, v1, v2, v3, b, i, r, q) = (
        "cmd-k",
        "cmd-o",
        "cmd-shift-d",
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
    let (k, o, sd, n, sn, v1, v2, v3, b, i, r, q) = (
        "ctrl-k",
        "ctrl-o",
        "ctrl-shift-d",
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
        KeyBinding::new(sd, OpenDriveModal, None),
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
        KeyBinding::new("r", ReheatGraph, Some("RustidianWorkspace && !PaperInput")),
        KeyBinding::new("f", FitGraph, Some("RustidianWorkspace && !PaperInput")),
        KeyBinding::new(
            "space",
            QuickLookFile,
            Some("RustidianWorkspace && !PaperInput"),
        ),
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
    last_synced_color_state: Option<(Selection, u32)>,
    pending_clear_filter_inputs: bool,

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
    drag_node_start: Option<Point<Pixels>>,
    last_graph_scope: (Option<String>, Option<String>),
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
    pub(crate) create_folder_input: Entity<PaperInput>,

    // Cloud Drive (Tier 1 Local Mounts + Tier 2 Google OAuth PKCE & Drive API v3 Sync)
    pub(crate) drive_modal_open: bool,
    pub(crate) drive_modal_tab: DriveModalTab,
    pub(crate) detected_drives: Vec<DetectedDrive>,
    pub(crate) recent_locations: RecentLocations,
    pub(crate) oauth_config: OAuthConfig,
    pub(crate) oauth_tokens: Option<OAuthTokens>,
    pub(crate) oauth_signing_in: bool,
    pub(crate) oauth_advanced_open: bool,
    oauth_cancel: Option<Arc<AtomicBool>>,
    oauth_generation: u64,
    pub(crate) drive_syncing: bool,
    pub(crate) remote_folders: Vec<RemoteFolder>,
    pub(crate) last_sync_report: Option<SyncReport>,
    pub(crate) oauth_client_id_input: Entity<PaperInput>,
    pub(crate) oauth_client_secret_input: Entity<PaperInput>,
    pub(crate) oauth_broker_url_input: Entity<PaperInput>,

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
        let detected_drives = detect_cloud_drives();
        let mut recent_locations = RecentLocations::load();
        recent_locations.record(
            &vault.root,
            &vault.name,
            infer_cloud_provider(&vault.root),
        );
        let _ = recent_locations.save();
        let oauth_config = OAuthConfig::config_file_path()
            .map(|p| OAuthConfig::load_from(&p))
            .unwrap_or_default();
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
                    this.last_synced_color_state = None;
                    this.sync_color_hex_input(window, cx);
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

        // Create Note modal input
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

        // Create Folder modal input (with folder-appropriate placeholder)
        let create_folder_input = cx.new(|cx| {
            let mut input = PaperInput::new(
                "Folder name or path (e.g. Projects/2026)",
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

        // Cloud Drive OAuth Client ID / Secret inputs (Tier 2 Google Account tab)
        let initial_client_id = oauth_config.client_id.clone();
        let oauth_client_id_input = cx.new(|cx| {
            let mut input = PaperInput::new(
                "123456789-abc.apps.googleusercontent.com",
                InputStyle::Compact,
                cx,
            );
            let weak = weak_self.clone();
            input.set_on_change(move |text, _, cx| {
                let text = text.trim().to_string();
                let _ = weak.update(cx, |this, cx| {
                    this.oauth_config.client_id = text;
                    cx.notify();
                });
            });
            let weak_sub = weak_self.clone();
            input.set_on_submit(move |_, window, cx| {
                let _ = weak_sub.update(cx, |this, cx| {
                    this.start_google_oauth_sign_in(window, cx);
                });
            });
            let weak_esc = weak_self.clone();
            input.set_on_cancel(move |window, cx| {
                let _ = weak_esc.update(cx, |this, cx| {
                    this.close_drive_modal(window, cx);
                });
            });
            input
        });
        if !initial_client_id.is_empty() {
            oauth_client_id_input.update(cx, |inp, cx| {
                inp.set_text(initial_client_id, window, cx);
            });
        }

        let initial_client_secret = oauth_config.client_secret.clone().unwrap_or_default();
        let oauth_client_secret_input = cx.new(|cx| {
            let mut input = PaperInput::new(
                "Optional desktop client secret",
                InputStyle::Compact,
                cx,
            );
            let weak = weak_self.clone();
            input.set_on_change(move |text, _, cx| {
                let trimmed = text.trim().to_string();
                let secret = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };
                let _ = weak.update(cx, |this, cx| {
                    this.oauth_config.client_secret = secret;
                    cx.notify();
                });
            });
            let weak_sub = weak_self.clone();
            input.set_on_submit(move |_, window, cx| {
                let _ = weak_sub.update(cx, |this, cx| {
                    this.start_google_oauth_sign_in(window, cx);
                });
            });
            let weak_esc = weak_self.clone();
            input.set_on_cancel(move |window, cx| {
                let _ = weak_esc.update(cx, |this, cx| {
                    this.close_drive_modal(window, cx);
                });
            });
            input
        });
        if !initial_client_secret.is_empty() {
            oauth_client_secret_input.update(cx, |inp, cx| {
                inp.set_text(initial_client_secret, window, cx);
            });
        }

        let initial_broker_url = oauth_config.broker_url.clone().unwrap_or_default();
        let oauth_broker_url_input = cx.new(|cx| {
            let mut input = PaperInput::new(
                "https://oauth.example.workers.dev (optional)",
                InputStyle::Compact,
                cx,
            );
            let weak = weak_self.clone();
            input.set_on_change(move |text, _, cx| {
                let trimmed = text.trim().to_string();
                let broker = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };
                let _ = weak.update(cx, |this, cx| {
                    this.oauth_config.broker_url = broker;
                    cx.notify();
                });
            });
            let weak_sub = weak_self.clone();
            input.set_on_submit(move |_, window, cx| {
                let _ = weak_sub.update(cx, |this, cx| {
                    this.start_google_oauth_sign_in(window, cx);
                });
            });
            let weak_esc = weak_self.clone();
            input.set_on_cancel(move |window, cx| {
                let _ = weak_esc.update(cx, |this, cx| {
                    this.close_drive_modal(window, cx);
                });
            });
            input
        });
        if !initial_broker_url.is_empty() {
            oauth_broker_url_input.update(cx, |inp, cx| {
                inp.set_text(initial_broker_url, window, cx);
            });
        }

        let oauth_advanced_open = !oauth_config.has_valid_client_id();

        // Load saved Google OAuth tokens asynchronously from the native OS Keychain
        let keychain_read = cx.read_credentials(KEYCHAIN_SERVICE_URL);
        let keychain_weak = cx.entity().downgrade();
        let startup_gen = 0u64;
        cx.spawn(async move |_, cx| {
            if let Ok(Some((_user, bytes))) = keychain_read.await {
                if let Ok(tokens) = OAuthTokens::from_keychain_bytes(&bytes) {
                    let _ = keychain_weak.update(cx, |this, cx| {
                        if this.oauth_generation == startup_gen && this.oauth_tokens.is_none() {
                            this.oauth_tokens = Some(tokens);
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();

        let mut app = Self {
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
            last_synced_color_state: None,
            pending_clear_filter_inputs: false,
            table_query: String::new(),
            table_filter_input,
            table_sort: SortColumn::Name,
            table_sort_asc: true,
            table_selected: HashSet::new(),
            table_scroll: UniformListScrollHandle::new(),
            graph_bounds: Rc::new(Cell::new(Bounds::default())),
            hovered_node: None,
            drag_mode: DragMode::None,
            drag_node_start: None,
            last_graph_scope: (None, None),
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
            create_folder_input,
            drive_modal_open: false,
            drive_modal_tab: DriveModalTab::LocalDrives,
            detected_drives,
            recent_locations,
            oauth_config,
            oauth_tokens: None,
            oauth_signing_in: false,
            oauth_advanced_open,
            oauth_cancel: None,
            oauth_generation: 0,
            drive_syncing: false,
            remote_folders: Vec::new(),
            last_sync_report: None,
            oauth_client_id_input,
            oauth_client_secret_input,
            oauth_broker_url_input,
            _watcher: watcher,
            watcher_rx,
            toast: None,
        };
        app.sync_color_hex_input(window, cx);
        app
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
    fn resolved_selection_hex(&self) -> Option<u32> {
        match &self.selection {
            Selection::File(fid) => self.vault.files.get(*fid).map(|f| {
                self.colors
                    .resolve_file(&self.vault, &f.rel_path, &f.folder)
                    .hex
            }),
            Selection::Folder(folder_rel) => self
                .vault
                .folders
                .iter()
                .any(|f| f.rel_path == *folder_rel)
                .then(|| self.colors.resolve_folder(&self.vault, folder_rel).hex),
            Selection::Unresolved(_) | Selection::None => None,
        }
    }

    fn sync_color_hex_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desired = self
            .resolved_selection_hex()
            .map(|hex| (self.selection.clone(), hex));
        if desired == self.last_synced_color_state {
            return;
        }
        self.last_synced_color_state = desired.clone();
        let next_text = desired
            .map(|(_, hex)| format_hex(hex))
            .unwrap_or_default();
        self.color_hex_input.update(cx, |inp, cx| {
            if inp.text() != next_text {
                inp.set_text(next_text, window, cx);
            }
        });
    }

    pub(crate) fn set_file_color_override(
        &mut self,
        rel_path: &str,
        hex: u32,
        cx: &mut Context<Self>,
    ) {
        self.colors.set_file_color(rel_path, hex);
        self.last_synced_color_state = None;
        if let Err(err) = self.colors.save(&self.vault.root) {
            self.show_toast(format!("Could not save color: {err}"), true);
        } else {
            self.show_toast(format!("Updated color to {}", format_hex(hex)), false);
        }
        cx.notify();
    }

    pub(crate) fn reset_file_color_override(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        if self.colors.clear_file_color(rel_path) {
            self.last_synced_color_state = None;
            if let Err(err) = self.colors.save(&self.vault.root) {
                self.show_toast(format!("Could not save color reset: {err}"), true);
            } else {
                self.show_toast("Reset file to hierarchy color", false);
            }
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
        self.last_synced_color_state = None;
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
            self.last_synced_color_state = None;
            if let Err(err) = self.colors.save(&self.vault.root) {
                self.show_toast(format!("Could not save folder color reset: {err}"), true);
            } else {
                self.show_toast(format!("Reset {folder_rel}/ to hierarchy color"), false);
            }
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
        self.sync_color_hex_input(window, cx);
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
                self.pending_clear_filter_inputs = true;
                self.table_selected.clear();
                self.expanded_folders = expanded_folders;
                self.folder_file_limits.clear();
                self.root_files_expanded = root_files_expanded;
                self.tags_expanded = tags_expanded;
                self.hovered_node = None;
                self.drag_mode = DragMode::None;
                self.drag_node_start = None;
                self.palette_open = false;
                self.palette_query.clear();
                self.palette_selected = 0;
                self.create_modal = None;
                self.selection = vault
                    .file_by_rel_path("README.md")
                    .or_else(|| vault.files.first())
                    .map(|f| Selection::File(f.id))
                    .unwrap_or(Selection::None);
                self.last_synced_color_state = None;
                self.graph = ForceGraph::from_vault(&vault, self.graph.options, None, None, None);
                self.last_graph_scope = (None, None);
                self.needs_initial_fit = true;
                self.vault = vault;
                self.colors = colors;
                self._watcher = watcher;
                self.watcher_rx = watcher_rx;
                let provider = self
                    .oauth_config
                    .synced_folder_id
                    .as_deref()
                    .filter(|fid| paths_match(&self.vault.root, &local_mirror_dir(fid)))
                    .map(|_| CloudProvider::GoogleDrive)
                    .or_else(|| infer_cloud_provider(&self.vault.root));
                let recent_name = self
                    .oauth_config
                    .synced_folder_id
                    .as_deref()
                    .filter(|fid| paths_match(&self.vault.root, &local_mirror_dir(fid)))
                    .and_then(|_| self.oauth_config.synced_folder_name.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&self.vault.name);
                self.recent_locations
                    .record(&self.vault.root, recent_name, provider);
                let _ = self.recent_locations.save();
                let noun = if count == 1 { "file" } else { "files" };
                self.show_toast(format!("Opened {label} ({count} {noun})"), false);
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
        let prev_table_selected_rels: HashSet<String> = self
            .table_selected
            .iter()
            .filter_map(|id| self.vault.files.get(*id).map(|f| f.rel_path.clone()))
            .collect();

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

                // Remap batch selection via stable relative paths instead of raw Vec indices
                self.table_selected = remap_selected_ids(&vault, &prev_table_selected_rels);

                // Clear filters whose targets disappeared on disk
                if let Some(ff) = &self.folder_filter {
                    if !vault.folders.iter().any(|f| f.rel_path == *ff) {
                        self.folder_filter = None;
                    }
                }
                if let Some(tf) = &self.tag_filter {
                    if !vault.tags.contains_key(tf) {
                        self.tag_filter = None;
                    }
                }
                if self.quick_filter == QuickFilter::BrokenLinks
                    && vault.total_broken_links() == 0
                {
                    self.quick_filter = QuickFilter::All;
                }

                let valid_folders: HashSet<&str> =
                    vault.folders.iter().map(|f| f.rel_path.as_str()).collect();
                self.expanded_folders
                    .retain(|f| valid_folders.contains(f.as_str()));
                self.folder_file_limits
                    .retain(|f, _| f.is_empty() || valid_folders.contains(f.as_str()));

                // Reset transient node interaction state before indices change
                self.hovered_node = None;
                if matches!(self.drag_mode, DragMode::DragNode { .. }) {
                    self.drag_mode = DragMode::None;
                    self.drag_node_start = None;
                }

                let prev_graph = self.graph.clone();
                self.graph = ForceGraph::from_vault(
                    &vault,
                    self.graph.options,
                    self.folder_filter.as_deref(),
                    self.tag_filter.as_deref(),
                    Some(&prev_graph),
                );
                self.last_graph_scope = (self.folder_filter.clone(), self.tag_filter.clone());
                self.colors = ColorStore::load(&vault.root);
                self.vault = vault;
                self.selection = new_selection;
                self.last_synced_color_state = None;
                if announce {
                    let count = self.vault.files.len();
                    let noun = if count == 1 { "file" } else { "files" };
                    self.show_toast(format!("Indexed {count} {noun}"), false);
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
        self.hovered_node = None;
        if matches!(self.drag_mode, DragMode::DragNode { .. }) {
            self.drag_mode = DragMode::None;
            self.drag_node_start = None;
        }
        let prev = self.graph.clone();
        self.graph = ForceGraph::from_vault(
            &self.vault,
            self.graph.options,
            self.folder_filter.as_deref(),
            self.tag_filter.as_deref(),
            Some(&prev),
        );
        let new_scope = (self.folder_filter.clone(), self.tag_filter.clone());
        if new_scope != self.last_graph_scope {
            self.last_graph_scope = new_scope;
            let bounds = self.graph_bounds.get();
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w > 60.0 && h > 60.0 {
                self.graph.fit_to_viewport(w, h);
            } else {
                self.needs_initial_fit = true;
            }
        }
        cx.notify();
    }

    pub(crate) fn select_file(&mut self, file_id: usize, cx: &mut Context<Self>) {
        if let Some(file) = self.vault.files.get(file_id) {
            let folder_key = file.folder.clone();
            if folder_key.is_empty() {
                self.root_files_expanded = true;
            } else {
                // Auto-expand ancestor folders in sidebar so selected file stays visible in hierarchy
                let mut cur = folder_key.as_str();
                while !cur.is_empty() {
                    self.expanded_folders.insert(cur.to_string());
                    cur = match cur.rfind('/') {
                        Some(idx) => &cur[..idx],
                        None => "",
                    };
                }
            }
            // Ensure sidebar folder pagination reveals files past the initial 20-item page
            if let Some(pos_in_folder) = self
                .vault
                .files
                .iter()
                .filter(|f| f.folder == folder_key)
                .position(|f| f.id == file_id)
            {
                let needed =
                    ((pos_in_folder / SIDEBAR_FOLDER_PAGE_STEP) + 1) * SIDEBAR_FOLDER_PAGE_STEP;
                let current_limit = self
                    .folder_file_limits
                    .get(&folder_key)
                    .copied()
                    .unwrap_or(SIDEBAR_FOLDER_PAGE_STEP);
                if needed > current_limit {
                    self.folder_file_limits.insert(folder_key, needed);
                }
            }
            self.selection = Selection::File(file_id);
            self.last_synced_color_state = None;
            self.show_inspector = true;
            cx.notify();
        }
    }

    pub(crate) fn select_folder(&mut self, folder_rel: String, cx: &mut Context<Self>) {
        self.selection = Selection::Folder(folder_rel);
        self.last_synced_color_state = None;
        self.show_inspector = true;
        cx.notify();
    }

    pub(crate) fn focus_file_in_graph(&mut self, file_id: usize, cx: &mut Context<Self>) {
        self.select_file(file_id, cx);
        if self.view_mode == ViewMode::Table {
            self.view_mode = ViewMode::Graph;
        }
        // If active filters or orphan toggle hide this file from the graph, clear only what blocks it
        if self.graph.node_for_file(file_id).is_none() {
            if let Some(file) = self.vault.files.get(file_id).cloned() {
                let mut cleared_any = false;
                if let Some(ff) = &self.folder_filter {
                    let prefix = format!("{ff}/");
                    if file.folder != *ff && !file.folder.starts_with(&prefix) {
                        self.folder_filter = None;
                        cleared_any = true;
                    }
                }
                if let Some(tf) = &self.tag_filter {
                    if !file.tags.iter().any(|t| t == tf) {
                        self.tag_filter = None;
                        cleared_any = true;
                    }
                }
                if !self.graph.options.show_orphans && file.is_orphan() {
                    self.graph.options.show_orphans = true;
                    cleared_any = true;
                }
                if cleared_any {
                    self.rebuild_graph(cx);
                    self.show_toast("Cleared conflicting graph filter to show file", false);
                }
            }
        }
        if let Some(node_id) = self.graph.node_for_file(file_id) {
            if let Some(node) = self.graph.nodes.get(node_id) {
                self.graph.pan_x = node.x;
                self.graph.pan_y = node.y;
                self.graph.zoom = self.graph.zoom.max(1.1);
                self.needs_initial_fit = false;
            }
        }
        cx.notify();
    }

    pub(crate) fn materialize_unresolved_link(&mut self, target: &str, cx: &mut Context<Self>) {
        let folder = if target.contains('/') || target.contains('\\') {
            ""
        } else {
            self.folder_filter.as_deref().unwrap_or("")
        };
        match create_note_file_ex(&self.vault.root, folder, target) {
            Ok((path, created_new)) => {
                let rel = path
                    .strip_prefix(&self.vault.root)
                    .map(crate::vault::normalize_rel_path)
                    .unwrap_or_default();
                self.reload_vault_internal(false, cx);
                if let Some(file) = self.vault.file_by_rel_path(&rel) {
                    let fid = file.id;
                    self.select_file(fid, cx);
                }
                if created_new {
                    self.show_toast(format!("Created {rel}"), false);
                } else {
                    self.show_toast(format!("Opened existing {rel}"), false);
                }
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
                        if !file.is_orphan() {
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

        let files = &self.vault.files;
        if !self.table_query.trim().is_empty() {
            rows.sort_by(|(a, sa), (b, sb)| {
                sb.cmp(sa)
                    .then_with(|| files[*a].rel_path.to_lowercase().cmp(&files[*b].rel_path.to_lowercase()))
                    .then_with(|| files[*a].rel_path.cmp(&files[*b].rel_path))
            });
            return rows.into_iter().map(|(id, _)| id).collect();
        }

        let asc = self.table_sort_asc;
        rows.sort_by(|(a, _), (b, _)| {
            let fa = &files[*a];
            let fb = &files[*b];
            let tie = || {
                fa.name
                    .to_lowercase()
                    .cmp(&fb.name.to_lowercase())
                    .then_with(|| fa.rel_path.to_lowercase().cmp(&fb.rel_path.to_lowercase()))
                    .then_with(|| fa.rel_path.cmp(&fb.rel_path))
            };
            let ord = match self.table_sort {
                SortColumn::Name => tie(),
                SortColumn::Folder => fa
                    .folder
                    .to_lowercase()
                    .cmp(&fb.folder.to_lowercase())
                    .then_with(tie),
                SortColumn::Links => fa
                    .outgoing_links
                    .len()
                    .cmp(&fb.outgoing_links.len())
                    .then_with(tie),
                SortColumn::Backlinks => fa.backlinks.len().cmp(&fb.backlinks.len()).then_with(tie),
                SortColumn::Size => fa.size_bytes.cmp(&fb.size_bytes).then_with(tie),
                SortColumn::Modified => fa.modified.cmp(&fb.modified).then_with(tie),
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

    fn active_create_input(&self, kind: CreateKind) -> &Entity<PaperInput> {
        match kind {
            CreateKind::Note => &self.create_input,
            CreateKind::Folder => &self.create_folder_input,
        }
    }

    pub(crate) fn open_create_modal(
        &mut self,
        kind: CreateKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_open = false;
        self.drive_modal_open = false;
        self.create_modal = Some(kind);
        self.active_create_input(kind).update(cx, |input, cx| {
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
        let Some(kind) = self.create_modal else {
            return;
        };
        let target_folder = match &self.selection {
            Selection::Folder(f) => f.as_str(),
            _ => self.folder_filter.as_deref().unwrap_or(""),
        };
        match kind {
            CreateKind::Note => {
                match create_note_file_ex(&self.vault.root, target_folder, raw_name) {
                    Ok((path, created_new)) => {
                        self.create_modal = None;
                        let rel = path
                            .strip_prefix(&self.vault.root)
                            .map(crate::vault::normalize_rel_path)
                            .unwrap_or_default();
                        self.reload_vault_internal(false, cx);
                        if let Some(file) = self.vault.file_by_rel_path(&rel) {
                            let fid = file.id;
                            self.select_file(fid, cx);
                            if !created_new {
                                self.show_toast(format!("Opened existing {rel}"), false);
                            } else {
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
                            }
                        } else {
                            self.show_toast(format!("Created {rel}"), false);
                        }
                        window.focus(&self.focus_handle, cx);
                    }
                    Err(err) => {
                        self.show_toast(format!("{err}"), true);
                        let focus = self.active_create_input(kind).read(cx).focus_handle(cx);
                        window.focus(&focus, cx);
                    }
                }
            }
            CreateKind::Folder => {
                match create_folder_dir(&self.vault.root, target_folder, raw_name) {
                    Ok(path) => {
                        self.create_modal = None;
                        let rel = path
                            .strip_prefix(&self.vault.root)
                            .map(crate::vault::normalize_rel_path)
                            .unwrap_or_default();
                        self.reload_vault_internal(false, cx);
                        let mut cur = rel.as_str();
                        while !cur.is_empty() {
                            self.expanded_folders.insert(cur.to_string());
                            cur = match cur.rfind('/') {
                                Some(idx) => &cur[..idx],
                                None => "",
                            };
                        }
                        self.select_folder(rel.clone(), cx);
                        self.rebuild_graph(cx);
                        self.show_toast(format!("Created folder {rel}/"), false);
                        window.focus(&self.focus_handle, cx);
                    }
                    Err(err) => {
                        self.show_toast(format!("{err}"), true);
                        let focus = self.active_create_input(kind).read(cx).focus_handle(cx);
                        window.focus(&focus, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create_modal = None;
        self.drive_modal_open = false;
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

    // ── Cloud Drive & Google OAuth PKCE Integration (Tier 1 + Tier 2) ────────

    pub(crate) fn open_drive_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.create_modal = None;
        self.drive_modal_open = true;
        self.detected_drives = detect_cloud_drives();
        if self.drive_modal_tab == DriveModalTab::GoogleAccount
            && self.oauth_tokens.is_some()
            && self.remote_folders.is_empty()
            && !self.drive_syncing
        {
            self.refresh_remote_drive_folders(cx);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn close_drive_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drive_modal_open = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn rescan_drives(&mut self, cx: &mut Context<Self>) {
        self.detected_drives = detect_cloud_drives();
        let count = self.detected_drives.len();
        let noun = if count == 1 { "drive" } else { "drives" };
        self.show_toast(format!("Detected {count} cloud {noun}"), false);
        cx.notify();
    }

    pub(crate) fn open_drive_url(&self, url: &str, cx: &mut Context<Self>) {
        cx.open_url(url);
    }

    pub(crate) fn set_oauth_scope(&mut self, scope: DriveScope, cx: &mut Context<Self>) {
        if self.oauth_config.scope != scope {
            self.oauth_config.scope = scope;
            if let Err(err) = self.oauth_config.save() {
                self.show_toast(format!("Could not save OAuth scope: {err}"), true);
            }
            cx.notify();
        }
    }

    pub(crate) fn clear_oauth_client_id(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.oauth_config.client_id.clear();
        self.oauth_client_id_input
            .update(cx, |inp, cx| inp.clear(window, cx));
        let _ = self.oauth_config.save();
        if self.oauth_config.has_valid_client_id() {
            self.oauth_advanced_open = false;
            window.focus(&self.focus_handle, cx);
            self.show_toast("Cleared custom Client ID — using default client", false);
        } else {
            self.oauth_advanced_open = true;
            let focus = self.oauth_client_id_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            self.show_toast("Cleared Client ID input", false);
        }
        cx.notify();
    }

    pub(crate) fn clear_oauth_broker_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.oauth_config.broker_url = None;
        self.oauth_broker_url_input
            .update(cx, |inp, cx| inp.clear(window, cx));
        let _ = self.oauth_config.save();
        window.focus(&self.focus_handle, cx);
        self.show_toast("Cleared Token Broker URL", false);
        cx.notify();
    }

    pub(crate) fn clear_custom_oauth_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.oauth_config.client_id.clear();
        self.oauth_config.client_secret = None;
        self.oauth_config.broker_url = None;
        self.oauth_client_id_input
            .update(cx, |inp, cx| inp.clear(window, cx));
        self.oauth_client_secret_input
            .update(cx, |inp, cx| inp.clear(window, cx));
        self.oauth_broker_url_input
            .update(cx, |inp, cx| inp.clear(window, cx));
        let _ = self.oauth_config.save();
        if self.oauth_config.has_valid_client_id() {
            self.oauth_advanced_open = false;
            window.focus(&self.focus_handle, cx);
            self.show_toast("Cleared custom OAuth settings — using default client", false);
        } else {
            self.oauth_advanced_open = true;
            let focus = self.oauth_client_id_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            self.show_toast("Cleared custom OAuth settings", false);
        }
        cx.notify();
    }

    pub(crate) fn start_google_oauth_sign_in(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Sync latest values from PaperInput fields into OAuthConfig before validating
        let input_id = self.oauth_client_id_input.read(cx).text().trim().to_string();
        let input_secret = self
            .oauth_client_secret_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let input_broker = self
            .oauth_broker_url_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        self.oauth_config.client_id = input_id;
        self.oauth_config.client_secret = if input_secret.is_empty() {
            None
        } else {
            Some(input_secret)
        };
        self.oauth_config.broker_url = if input_broker.is_empty() {
            None
        } else {
            Some(input_broker)
        };

        let Some(client_id) = self.oauth_config.effective_client_id() else {
            self.oauth_advanced_open = true;
            self.show_toast(
                "Enter a Google Desktop Client ID ending in .apps.googleusercontent.com",
                true,
            );
            let focus = self.oauth_client_id_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
            return;
        };
        if !is_valid_google_client_id(&client_id) {
            self.oauth_advanced_open = true;
            self.show_toast(
                "Invalid Client ID — expected a Google Desktop Client ID ending in .apps.googleusercontent.com",
                true,
            );
            let focus = self.oauth_client_id_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        if let Some(broker) = self.oauth_config.effective_broker_url() {
            if !is_valid_broker_url(&broker) {
                self.oauth_advanced_open = true;
                self.show_toast(
                    "Invalid Token Broker URL — expected an https:// URL",
                    true,
                );
                let focus = self.oauth_broker_url_input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                cx.notify();
                return;
            }
        }

        let _ = self.oauth_config.save();
        let endpoints = OAuthEndpoints::for_config(&self.oauth_config);
        let client_secret = if endpoints.uses_broker() {
            None
        } else {
            self.oauth_config.effective_client_secret()
        };
        let scope = self.oauth_config.scope;

        if let Some(prev_cancel) = self.oauth_cancel.take() {
            prev_cancel.store(true, Ordering::SeqCst);
        }
        self.oauth_generation = self.oauth_generation.wrapping_add(1);
        self.drive_syncing = false;
        let sign_in_gen = self.oauth_generation;

        let session = match start_loopback_session(&client_id, scope) {
            Ok(s) => s,
            Err(err) => {
                self.oauth_signing_in = false;
                self.show_toast(format!("Could not start OAuth listener: {err}"), true);
                cx.notify();
                return;
            }
        };

        let auth_url = session.auth_url.clone();
        let redirect_uri = session.redirect_uri.clone();
        let code_verifier = session.pkce.verifier.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();

        self.oauth_cancel = Some(cancel.clone());
        self.oauth_signing_in = true;
        window.focus(&self.focus_handle, cx);
        cx.open_url(&auth_url);
        self.show_toast("Browser opened — complete Google sign-in...", false);
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    let code =
                        session.wait_for_callback(cancel_bg.clone(), DEFAULT_OAUTH_TIMEOUT)?;
                    if cancel_bg.load(Ordering::SeqCst) {
                        anyhow::bail!("Sign-in cancelled");
                    }
                    let mut tokens = exchange_code(
                        &endpoints,
                        &client_id,
                        client_secret.as_deref(),
                        &code,
                        &redirect_uri,
                        &code_verifier,
                    )?;
                    if cancel_bg.load(Ordering::SeqCst) {
                        anyhow::bail!("Sign-in cancelled");
                    }
                    if tokens.email.is_none() {
                        if let Ok(email) = fetch_account_email(&endpoints, &tokens.access_token) {
                            tokens.email = email;
                        }
                    }
                    if cancel_bg.load(Ordering::SeqCst) {
                        anyhow::bail!("Sign-in cancelled");
                    }
                    let folders = DriveApiClient::google()
                        .list_remote_folders(&tokens.access_token, None)
                        .unwrap_or_default();
                    Ok::<(OAuthTokens, Vec<RemoteFolder>), anyhow::Error>((tokens, folders))
                })
                .await;

            match result {
                Ok((tokens, folders)) => {
                    let email_display = tokens
                        .email
                        .clone()
                        .unwrap_or_else(|| "Google Account".to_string());
                    let keychain_bytes = tokens.to_keychain_bytes().ok();
                    let keychain_task = this.update(cx, |this, cx| {
                        if this.oauth_generation != sign_in_gen {
                            return None;
                        }
                        this.oauth_signing_in = false;
                        this.oauth_cancel = None;
                        this.oauth_advanced_open = false;
                        this.oauth_tokens = Some(tokens);
                        this.remote_folders = folders;
                        this.show_toast(format!("Signed in as {email_display}"), false);
                        cx.notify();
                        keychain_bytes.map(|bytes| {
                            cx.write_credentials(
                                KEYCHAIN_SERVICE_URL,
                                KEYCHAIN_ACCOUNT_NAME,
                                &bytes,
                            )
                        })
                    });
                    if let Ok(Some(task)) = keychain_task {
                        if let Err(err) = task.await {
                            let _ = this.update(cx, |this, cx| {
                                if this.oauth_generation != sign_in_gen {
                                    return;
                                }
                                this.show_toast(
                                    format!("Signed in, but OS Keychain save failed: {err}"),
                                    true,
                                );
                                cx.notify();
                            });
                        }
                    }
                }
                Err(err) => {
                    let was_cancelled = cancel.load(Ordering::SeqCst);
                    let _ = this.update(cx, |this, cx| {
                        if this.oauth_generation != sign_in_gen {
                            return;
                        }
                        this.oauth_signing_in = false;
                        this.oauth_cancel = None;
                        if !was_cancelled {
                            this.show_toast(format!("Google sign-in failed: {err}"), true);
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub(crate) fn cancel_google_oauth_sign_in(&mut self, cx: &mut Context<Self>) {
        self.oauth_generation = self.oauth_generation.wrapping_add(1);
        self.drive_syncing = false;
        if let Some(flag) = self.oauth_cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
        if self.oauth_signing_in {
            self.oauth_signing_in = false;
            self.show_toast("Cancelled Google sign-in", false);
            cx.notify();
        }
    }

    pub(crate) fn sign_out_google_account(&mut self, cx: &mut Context<Self>) {
        self.oauth_generation = self.oauth_generation.wrapping_add(1);
        if let Some(flag) = self.oauth_cancel.take() {
            flag.store(true, Ordering::SeqCst);
        }
        self.oauth_signing_in = false;
        self.drive_syncing = false;
        self.oauth_tokens = None;
        self.remote_folders.clear();
        self.last_sync_report = None;
        clear_account_folder_selection(&mut self.oauth_config);
        self.oauth_advanced_open = !self.oauth_config.has_valid_client_id();
        let _ = self.oauth_config.save();
        let del_task = cx.delete_credentials(KEYCHAIN_SERVICE_URL);
        cx.spawn(async move |_, _| {
            let _ = del_task.await;
        })
        .detach();
        self.show_toast("Signed out of Google Drive", false);
        cx.notify();
    }

    pub(crate) fn refresh_remote_drive_folders(&mut self, cx: &mut Context<Self>) {
        if self.drive_syncing {
            return;
        }
        let Some(tokens) = self.oauth_tokens.clone() else {
            self.show_toast("Sign in to Google Drive first", true);
            cx.notify();
            return;
        };
        let op_gen = self.oauth_generation;
        let config = self.oauth_config.clone();
        self.drive_syncing = true;
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    let endpoints = OAuthEndpoints::for_config(&config);
                    let (valid_tokens, refreshed) =
                        ensure_valid_token(&endpoints, &config, &tokens)?;
                    let folders = DriveApiClient::google()
                        .list_remote_folders(&valid_tokens.access_token, None)?;
                    Ok::<(OAuthTokens, bool, Vec<RemoteFolder>), anyhow::Error>((
                        valid_tokens,
                        refreshed,
                        folders,
                    ))
                })
                .await;

            match result {
                Ok((valid_tokens, refreshed, folders)) => {
                    let count = folders.len();
                    let keychain_bytes = if refreshed {
                        valid_tokens.to_keychain_bytes().ok()
                    } else {
                        None
                    };
                    let write_task = this.update(cx, |this, cx| {
                        if this.oauth_generation != op_gen {
                            return None;
                        }
                        this.drive_syncing = false;
                        if refreshed {
                            this.oauth_tokens = Some(valid_tokens);
                        }
                        this.remote_folders = folders;
                        let noun = if count == 1 { "folder" } else { "folders" };
                        this.show_toast(format!("Loaded {count} Google Drive {noun}"), false);
                        cx.notify();
                        keychain_bytes.map(|bytes| {
                            cx.write_credentials(
                                KEYCHAIN_SERVICE_URL,
                                KEYCHAIN_ACCOUNT_NAME,
                                &bytes,
                            )
                        })
                    });
                    if let Ok(Some(task)) = write_task {
                        let _ = task.await;
                    }
                }
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.oauth_generation != op_gen {
                            return;
                        }
                        this.drive_syncing = false;
                        this.show_toast(format!("Could not list Drive folders: {err}"), true);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub(crate) fn select_remote_drive_folder(
        &mut self,
        folder_id: String,
        folder_name: String,
        cx: &mut Context<Self>,
    ) {
        self.oauth_config.synced_folder_id = Some(folder_id);
        self.oauth_config.synced_folder_name = Some(folder_name.clone());
        self.last_sync_report = None;
        if let Err(err) = self.oauth_config.save() {
            self.show_toast(format!("Could not save Drive folder choice: {err}"), true);
        } else {
            self.show_toast(
                format!("Selected \"{folder_name}\" — click Sync Now"),
                false,
            );
        }
        cx.notify();
    }

    pub(crate) fn create_remote_rustidian_folder(&mut self, cx: &mut Context<Self>) {
        if self.drive_syncing {
            return;
        }
        let Some(tokens) = self.oauth_tokens.clone() else {
            self.show_toast("Sign in to Google Drive first", true);
            cx.notify();
            return;
        };
        let op_gen = self.oauth_generation;
        let config = self.oauth_config.clone();
        self.drive_syncing = true;
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    let endpoints = OAuthEndpoints::for_config(&config);
                    let (valid_tokens, refreshed) =
                        ensure_valid_token(&endpoints, &config, &tokens)?;
                    let client = DriveApiClient::google();
                    let folder = client.ensure_rustidian_folder(&valid_tokens.access_token)?;
                    let mut folders = client
                        .list_remote_folders(&valid_tokens.access_token, None)
                        .unwrap_or_default();
                    if !folders.iter().any(|f| f.id == folder.id) {
                        folders.insert(0, folder.clone());
                    }
                    Ok::<(OAuthTokens, bool, RemoteFolder, Vec<RemoteFolder>), anyhow::Error>((
                        valid_tokens,
                        refreshed,
                        folder,
                        folders,
                    ))
                })
                .await;

            match result {
                Ok((valid_tokens, refreshed, folder, folders)) => {
                    let keychain_bytes = if refreshed {
                        valid_tokens.to_keychain_bytes().ok()
                    } else {
                        None
                    };
                    let write_task = this.update(cx, |this, cx| {
                        if this.oauth_generation != op_gen {
                            return None;
                        }
                        this.drive_syncing = false;
                        if refreshed {
                            this.oauth_tokens = Some(valid_tokens);
                        }
                        this.oauth_config.synced_folder_id = Some(folder.id.clone());
                        this.oauth_config.synced_folder_name = Some(folder.name.clone());
                        let _ = this.oauth_config.save();
                        this.remote_folders = folders;
                        this.last_sync_report = None;
                        this.show_toast(
                            format!("Ready to sync \"{}\" — click Sync Now", folder.name),
                            false,
                        );
                        cx.notify();
                        keychain_bytes.map(|bytes| {
                            cx.write_credentials(
                                KEYCHAIN_SERVICE_URL,
                                KEYCHAIN_ACCOUNT_NAME,
                                &bytes,
                            )
                        })
                    });
                    if let Ok(Some(task)) = write_task {
                        let _ = task.await;
                    }
                }
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.oauth_generation != op_gen {
                            return;
                        }
                        this.drive_syncing = false;
                        this.show_toast(
                            format!("Could not create Rustidian folder: {err}"),
                            true,
                        );
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub(crate) fn sync_google_drive_now(&mut self, cx: &mut Context<Self>) {
        if self.drive_syncing {
            return;
        }
        let Some(tokens) = self.oauth_tokens.clone() else {
            self.drive_modal_open = true;
            self.drive_modal_tab = DriveModalTab::GoogleAccount;
            self.show_toast("Sign in to Google Drive first", false);
            cx.notify();
            return;
        };
        let Some(folder_id) = self.oauth_config.synced_folder_id.clone() else {
            self.drive_modal_open = true;
            self.drive_modal_tab = DriveModalTab::GoogleAccount;
            self.show_toast("Select or create a Google Drive folder first", false);
            if self.remote_folders.is_empty() {
                self.refresh_remote_drive_folders(cx);
            } else {
                cx.notify();
            }
            return;
        };

        let op_gen = self.oauth_generation;
        let config = self.oauth_config.clone();
        let folder_name = self
            .oauth_config
            .synced_folder_name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Google Drive".to_string());
        self.drive_syncing = true;
        self.show_toast(format!("Syncing \"{folder_name}\"..."), false);
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg
                .spawn(async move {
                    let endpoints = OAuthEndpoints::for_config(&config);
                    let (valid_tokens, refreshed) =
                        ensure_valid_token(&endpoints, &config, &tokens)?;
                    let local_dir = local_mirror_dir(&folder_id);
                    let report = DriveApiClient::google().sync_folder(
                        &valid_tokens.access_token,
                        &folder_id,
                        &local_dir,
                    )?;
                    Ok::<(OAuthTokens, bool, SyncReport), anyhow::Error>((
                        valid_tokens,
                        refreshed,
                        report,
                    ))
                })
                .await;

            match result {
                Ok((valid_tokens, refreshed, report)) => {
                    let keychain_bytes = if refreshed {
                        valid_tokens.to_keychain_bytes().ok()
                    } else {
                        None
                    };
                    let write_task = this.update(cx, |this, cx| {
                        if this.oauth_generation != op_gen {
                            return None;
                        }
                        this.drive_syncing = false;
                        if refreshed {
                            this.oauth_tokens = Some(valid_tokens);
                        }
                        let summary = report.summary();
                        let mirror_dir = report.local_dir.clone();
                        this.last_sync_report = Some(report);

                        if paths_match(&this.vault.root, &mirror_dir) {
                            this.reload_vault_internal(false, cx);
                        } else if mirror_dir.is_dir() {
                            this.open_vault_path(mirror_dir.clone(), cx);
                        }
                        this.recent_locations.record(
                            &mirror_dir,
                            &folder_name,
                            Some(CloudProvider::GoogleDrive),
                        );
                        let _ = this.recent_locations.save();
                        this.show_toast(format_drive_sync_toast(&summary), false);
                        cx.notify();
                        keychain_bytes.map(|bytes| {
                            cx.write_credentials(
                                KEYCHAIN_SERVICE_URL,
                                KEYCHAIN_ACCOUNT_NAME,
                                &bytes,
                            )
                        })
                    });
                    if let Ok(Some(task)) = write_task {
                        let _ = task.await;
                    }
                }
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.oauth_generation != op_gen {
                            return;
                        }
                        this.drive_syncing = false;
                        this.show_toast(format!("Google Drive sync failed: {err}"), true);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub(crate) fn open_synced_drive_vault(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder_id) = self.oauth_config.synced_folder_id.clone() else {
            self.show_toast("Select or create a Google Drive folder first", false);
            cx.notify();
            return;
        };
        let local_dir = local_mirror_dir(&folder_id);
        if local_dir.is_dir() {
            self.close_drive_modal(window, cx);
            if !paths_match(&self.vault.root, &local_dir) {
                self.open_vault_path(local_dir, cx);
            }
        } else {
            self.sync_google_drive_now(cx);
        }
    }

    pub(crate) fn reheat_graph_now(&mut self, cx: &mut Context<Self>) {
        for n in &mut self.graph.nodes {
            n.pinned = false;
        }
        self.graph.reheat(0.85);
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

    pub(crate) fn preview_selected_file(
        &mut self,
        notify_when_not_file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette_open || self.create_modal.is_some() || self.drive_modal_open {
            return;
        }
        // Focus workspace first so macOS QLPreviewPanel registers Space as the dismiss keystroke
        window.focus(&self.focus_handle, cx);
        match self.selection {
            Selection::File(fid) => {
                if let Some(file) = self.vault.files.get(fid) {
                    if file.abs_path.exists() {
                        let path = file.abs_path.clone();
                        trigger_native_preview(&path, window, cx);
                    } else {
                        self.show_toast("File no longer exists on disk", true);
                        cx.notify();
                    }
                }
            }
            _ => {
                if notify_when_not_file {
                    self.show_toast("Select a file to preview", false);
                    cx.notify();
                }
            }
        }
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

    fn on_open_drive_modal(
        &mut self,
        _: &OpenDriveModal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drive_modal_open {
            self.close_drive_modal(window, cx);
        } else {
            self.open_drive_modal(window, cx);
        }
    }

    fn on_sync_drive(&mut self, _: &SyncDrive, _: &mut Window, cx: &mut Context<Self>) {
        self.sync_google_drive_now(cx);
    }

    fn on_new_note(&mut self, _: &NewNote, window: &mut Window, cx: &mut Context<Self>) {
        self.open_create_modal(CreateKind::Note, window, cx);
    }

    fn on_new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.open_create_modal(CreateKind::Folder, window, cx);
    }

    fn on_view_graph(&mut self, _: &ViewGraph, window: &mut Window, cx: &mut Context<Self>) {
        self.view_mode = ViewMode::Graph;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn on_view_table(&mut self, _: &ViewTable, window: &mut Window, cx: &mut Context<Self>) {
        self.view_mode = ViewMode::Table;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn on_view_split(&mut self, _: &ViewSplit, window: &mut Window, cx: &mut Context<Self>) {
        self.view_mode = ViewMode::Split;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_sidebar = !self.show_sidebar;
        if !self.show_sidebar {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn on_toggle_inspector(
        &mut self,
        _: &ToggleInspector,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_inspector = !self.show_inspector;
        if !self.show_inspector {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn on_reheat_graph(&mut self, _: &ReheatGraph, _: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open || self.create_modal.is_some() || self.drive_modal_open {
            return;
        }
        self.reheat_graph_now(cx);
    }

    fn on_fit_graph(&mut self, _: &FitGraph, _: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open || self.create_modal.is_some() || self.drive_modal_open {
            return;
        }
        self.fit_graph_now(cx);
    }

    fn on_quick_look(&mut self, _: &QuickLookFile, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_selected_file(false, window, cx);
    }

    fn on_refresh_vault(&mut self, _: &RefreshVault, _: &mut Window, cx: &mut Context<Self>) {
        self.reload_vault_internal(true, cx);
    }

    fn on_escape(&mut self, _: &EscapeAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open {
            self.close_palette(window, cx);
        } else if self.drive_modal_open {
            self.close_drive_modal(window, cx);
        } else if self.create_modal.is_some() {
            self.create_modal = None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else if !self.table_selected.is_empty() {
            self.table_selected.clear();
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn on_quit(&mut self, _: &QuitApp, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }

    fn on_root_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.drag_mode {
            DragMode::ResizeSidebar { start_x, start_w } => {
                let dx = f32::from(ev.position.x - start_x);
                let viewport_w = f32::from(window.viewport_size().width);
                let reserved = if self.show_inspector {
                    self.inspector_width + 240.0
                } else {
                    240.0
                };
                let max_w = (viewport_w - reserved).clamp(200.0, 420.0);
                self.sidebar_width = (start_w + dx).clamp(200.0, max_w);
                cx.notify();
            }
            DragMode::ResizeInspector { start_x, start_w } => {
                let dx = f32::from(start_x - ev.position.x);
                let viewport_w = f32::from(window.viewport_size().width);
                let reserved = if self.show_sidebar {
                    self.sidebar_width + 240.0
                } else {
                    240.0
                };
                let max_w = (viewport_w - reserved).clamp(270.0, 540.0);
                self.inspector_width = (start_w + dx).clamp(270.0, max_w);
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
            DragMode::DragNode { node_id, moved } => {
                if !moved {
                    let start = match self.drag_node_start {
                        Some(pos) => pos,
                        None => {
                            self.drag_node_start = Some(ev.position);
                            return;
                        }
                    };
                    if !exceeds_drag_threshold(start, ev.position) {
                        return;
                    }
                }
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

    fn on_root_mouse_up(
        &mut self,
        _: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drag_node_start = None;
        if let DragMode::DragNode { node_id, moved } = self.drag_mode {
            if !moved {
                if let Some(node) = self.graph.nodes.get(node_id).cloned() {
                    self.activate_graph_node(&node, false, cx);
                    window.focus(&self.focus_handle, cx);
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
                    self.last_synced_color_state = None;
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
        let new_folder_kbd = if cfg!(target_os = "macos") {
            "⇧⌘N"
        } else {
            "Ctrl+Shift+N"
        };
        let drive_kbd = if cfg!(target_os = "macos") {
            "⇧⌘D"
        } else {
            "Ctrl+Shift+D"
        };
        let drive_btn_label = if self.drive_syncing {
            "Syncing..."
        } else {
            "Drive"
        };
        let drive_btn_variant = if self.drive_modal_open || self.drive_syncing {
            ButtonVariant::Secondary
        } else {
            ButtonVariant::Ghost
        };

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
                        tool_button("btn-sidebar", ICON_SIDEBAR, self.show_sidebar)
                            .paper_tooltip_with_shortcut(
                                "Toggle Explorer Sidebar",
                                mod_shortcut("B"),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_sidebar = !this.show_sidebar;
                                if !this.show_sidebar {
                                    window.focus(&this.focus_handle, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(6.))
                            .min_w_0()
                            .pl(px(4.))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_size(px(Theme::TEXT_BODY))
                                    .text_color(Theme::ink())
                                    .child("Rustidian"),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(Theme::TEXT_SM))
                                    .text_color(Theme::ink_muted())
                                    .child("/"),
                            )
                            .child(
                                div()
                                    .max_w(px(200.))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_size(px(Theme::TEXT_UI))
                                    .text_color(Theme::ink())
                                    .child(vault_name),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child(format!(
                                        "{file_count} {}",
                                        if file_count == 1 { "file" } else { "files" }
                                    )),
                            )
                            .when(broken_count > 0, |this| {
                                this.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_shrink_0()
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
                                        .paper_tooltip(
                                            "Show notes with unresolved [[wikilinks]] in Table view",
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.quick_filter = QuickFilter::BrokenLinks;
                                            this.view_mode = ViewMode::Table;
                                            if this.filtered_table_files().is_empty()
                                                && (this.folder_filter.is_some()
                                                    || this.tag_filter.is_some())
                                            {
                                                this.folder_filter = None;
                                                this.tag_filter = None;
                                                this.rebuild_graph(cx);
                                            }
                                            window.focus(&this.focus_handle, cx);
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
                        .paper_tooltip_with_shortcut("Open Folder as Vault", mod_shortcut("O"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prompt_open_folder(cx);
                        })),
                    )
                    .child(
                        action_button(
                            "btn-connect-drive",
                            drive_btn_label,
                            Some(ICON_CLOUD),
                            drive_btn_variant,
                        )
                        .paper_tooltip_with_shortcut(
                            "Connect Google Drive & Cloud Storage",
                            drive_kbd,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_drive_modal(window, cx);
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
                        .paper_tooltip_with_shortcut("Force-Directed Graph View", mod_shortcut("1"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.view_mode = ViewMode::Graph;
                            window.focus(&this.focus_handle, cx);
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
                        .paper_tooltip_with_shortcut("Dense File Table View", mod_shortcut("2"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.view_mode = ViewMode::Table;
                            window.focus(&this.focus_handle, cx);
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
                        .paper_tooltip_with_shortcut("Split Graph + Table View", mod_shortcut("3"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.view_mode = ViewMode::Split;
                            window.focus(&this.focus_handle, cx);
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
                            .paper_tooltip_with_shortcut("Open Command Palette", mod_shortcut("K"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_palette(window, cx);
                            }))
                            .child(icon(ICON_SEARCH, 14.0, Theme::ink_muted()))
                            .child("Search...")
                            .child(kbd_hint(if cfg!(target_os = "macos") {
                                "⌘K"
                            } else {
                                "Ctrl+K"
                            })),
                    )
                    .child(
                        action_button(
                            "btn-new-note",
                            "New Note",
                            Some(ICON_PLUS),
                            ButtonVariant::Ink,
                        )
                        .paper_tooltip_with_shortcut("Create New Markdown Note", mod_shortcut("N"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_create_modal(CreateKind::Note, window, cx);
                        })),
                    )
                    .child(
                        tool_button("btn-new-folder", ICON_FOLDER_PLUS, false)
                            .paper_tooltip_with_shortcut("Create New Folder", new_folder_kbd)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_create_modal(CreateKind::Folder, window, cx);
                            })),
                    )
                    .child(
                        tool_button("btn-refresh", ICON_REFRESH, false)
                            .paper_tooltip_with_shortcut("Re-index Vault Files", mod_shortcut("R"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reload_vault_internal(true, cx);
                            })),
                    )
                    .child(
                        tool_button("btn-inspector", ICON_INSPECTOR, self.show_inspector)
                            .paper_tooltip_with_shortcut(
                                "Toggle Inspector Sheet",
                                mod_shortcut("I"),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_inspector = !this.show_inspector;
                                if !this.show_inspector {
                                    window.focus(&this.focus_handle, cx);
                                }
                                cx.notify();
                            })),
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
                    .child(self.active_create_input(kind).clone())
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
                                        .paper_tooltip_with_shortcut("Cancel", "Esc")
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
                                        .paper_tooltip_with_shortcut("Create now", "Enter")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let text = this
                                                .active_create_input(kind)
                                                .read(cx)
                                                .text()
                                                .to_string();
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
        if self.pending_clear_filter_inputs {
            self.pending_clear_filter_inputs = false;
            self.sidebar_filter_input
                .update(cx, |inp, cx| inp.clear(window, cx));
            self.table_filter_input
                .update(cx, |inp, cx| inp.clear(window, cx));
        }
        self.sync_color_hex_input(window, cx);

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
            .on_action(cx.listener(Self::on_open_drive_modal))
            .on_action(cx.listener(Self::on_sync_drive))
            .on_action(cx.listener(Self::on_new_note))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(Self::on_view_graph))
            .on_action(cx.listener(Self::on_view_table))
            .on_action(cx.listener(Self::on_view_split))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_inspector))
            .on_action(cx.listener(Self::on_reheat_graph))
            .on_action(cx.listener(Self::on_fit_graph))
            .on_action(cx.listener(Self::on_quick_look))
            .on_action(cx.listener(Self::on_refresh_vault))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_quit))
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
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
            .when(self.drive_modal_open, |this| {
                this.child(self.render_drive_modal(cx))
            })
            .when_some(self.create_modal, |this, kind| {
                this.child(self.render_create_modal(kind, cx))
            })
            .children(self.render_toast())
    }
}

pub(crate) fn remap_selected_ids(
    vault: &VaultIndex,
    selected_rel_paths: &HashSet<String>,
) -> HashSet<usize> {
    selected_rel_paths
        .iter()
        .filter_map(|rel| vault.file_by_rel_path(rel).map(|f| f.id))
        .collect()
}

pub(crate) fn exceeds_drag_threshold(start: Point<Pixels>, current: Point<Pixels>) -> bool {
    let dx = f32::from(current.x - start.x);
    let dy = f32::from(current.y - start.y);
    dx * dx + dy * dy >= NODE_DRAG_THRESHOLD_PX * NODE_DRAG_THRESHOLD_PX
}

pub(crate) fn clear_account_folder_selection(config: &mut OAuthConfig) {
    config.synced_folder_id = None;
    config.synced_folder_name = None;
}

pub(crate) fn format_drive_sync_toast(summary: &str) -> String {
    if let Some(rest) = summary.strip_prefix("Synced: ") {
        format!("Google Drive synced: {rest}")
    } else {
        format!("Google Drive: {summary}")
    }
}

#[cfg(test)]
mod tests {
    use gpui::{KeyBindingContextPredicate, KeyContext, point};

    use super::*;

    #[test]
    fn single_key_workspace_predicate_excludes_paper_input() {
        let pred = KeyBindingContextPredicate::parse("RustidianWorkspace && !PaperInput").unwrap();
        let workspace = KeyContext::parse("RustidianWorkspace").unwrap();
        let input = KeyContext::parse("PaperInput").unwrap();

        assert!(
            pred.depth_of(&[workspace.clone()]).is_some(),
            "workspace shortcuts (R, F, Space) must fire when workspace is focused"
        );
        assert!(
            pred.depth_of(&[workspace, input]).is_none(),
            "workspace shortcuts must NOT steal keys while PaperInput is focused"
        );
    }

    #[test]
    fn remaps_batch_table_selection_by_rel_path_across_rescan() {
        let dir = std::env::temp_dir().join(format!(
            "rustidian_remap_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Alpha.md"), "# Alpha\n").unwrap();
        std::fs::write(dir.join("Beta.md"), "# Beta\n").unwrap();
        std::fs::write(dir.join("Gamma.md"), "# Gamma\n").unwrap();

        let v1 = VaultIndex::scan(&dir).unwrap();
        let gamma_v1 = v1.file_by_rel_path("Gamma.md").unwrap().id;
        assert_eq!(gamma_v1, 2);

        let selected_rels: HashSet<String> = [v1.files[gamma_v1].rel_path.clone()].into();

        // Deleting Alpha shifts Gamma from index 2 -> 1
        std::fs::remove_file(dir.join("Alpha.md")).unwrap();
        let v2 = VaultIndex::scan(&dir).unwrap();
        let remapped = remap_selected_ids(&v2, &selected_rels);
        let gamma_v2 = v2.file_by_rel_path("Gamma.md").unwrap().id;
        assert_eq!(gamma_v2, 1);
        assert_eq!(remapped, HashSet::from([gamma_v2]));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drag_threshold_filters_sub_4px_trackpad_jitter() {
        let origin = point(px(100.0), px(200.0));
        assert!(!exceeds_drag_threshold(origin, point(px(101.5), px(201.0))));
        assert!(!exceeds_drag_threshold(origin, point(px(102.0), px(203.0))));
        assert!(exceeds_drag_threshold(origin, point(px(104.0), px(200.0))));
        assert!(exceeds_drag_threshold(origin, point(px(103.0), px(203.0))));
    }

    #[test]
    fn sign_out_clears_folder_selection_while_preserving_client_config() {
        let mut cfg = OAuthConfig {
            client_id: "1234567890-abc.apps.googleusercontent.com".to_string(),
            client_secret: Some("secret".to_string()),
            broker_url: Some("https://oauth.rustidian.dev".to_string()),
            scope: DriveScope::FullDrive,
            synced_folder_id: Some("folder_abc".to_string()),
            synced_folder_name: Some("My Vault".to_string()),
        };
        clear_account_folder_selection(&mut cfg);
        assert_eq!(cfg.synced_folder_id, None);
        assert_eq!(cfg.synced_folder_name, None);
        assert_eq!(cfg.client_id, "1234567890-abc.apps.googleusercontent.com");
        assert_eq!(cfg.client_secret.as_deref(), Some("secret"));
        assert_eq!(cfg.broker_url.as_deref(), Some("https://oauth.rustidian.dev"));
        assert_eq!(cfg.scope, DriveScope::FullDrive);
    }

    #[test]
    fn formats_drive_sync_toast_without_duplicate_synced_prefix() {
        assert_eq!(
            format_drive_sync_toast("Synced: 2 pulled, 1 pushed"),
            "Google Drive synced: 2 pulled, 1 pushed"
        );
        assert_eq!(
            format_drive_sync_toast("Already up to date"),
            "Google Drive: Already up to date"
        );
    }
}
