# Rustidian

A native Rust desktop file manager for **macOS** and **Windows** designed as a second-brain **force-directed graph**, built in pure Rust with [GPUI](https://gpui.rs) and styled strictly to the **Giấy UI** design rules.

## Features

- **Force-Directed Knowledge Graph** — Auto-layouts any folder on your disk from directories, `[[wikilinks]]`, and `#tags`. Supports smooth pan, zoom-to-cursor, node dragging, hover neighborhood spotlight, folder/tag/broken-link layer toggles, and live physics settle/reheat.
- **Real Native File Manager** — Open any folder via native macOS/Windows dialogs or CLI argument, watch live filesystem changes (`notify`), create Markdown notes or folders, materialize unresolved `[[links]]` into real `.md` files with one click, reveal in Finder/Explorer, open in system default app, and safely move files to OS Trash / Recycle Bin.
- **Dense Table View + Zero-Jump Batch Bar** — Sortable virtualized file table (Name, Folder, Links, Backlinks, Tags, Size, Modified) where multi-selection swaps the filter strip into a batch action strip at the exact same height.
- **Square Paper Inspector** — Inspect outgoing `[[links]]` (unresolved links highlighted with dashed borders + stamp red and a one-click `Create` button), incoming backlinks, `#tags`, and live file preview.
- **Command Palette (`⌘K` / `Ctrl+K`)** — Diacritic-insensitive fuzzy jump across files, folders, tags, and app commands.
- **Giấy UI Design Rules** — White pages, `#151515` ink, square paper surfaces vs. concentrically rounded clickable controls, dashed outlines for unfinished/unresolved items, and semantic color only where meaningful. See [`UI_RULES.md`](UI_RULES.md).

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `⌘K` / `Ctrl+K` | Open Command Palette |
| `⌘1` / `Ctrl+1` | Graph View |
| `⌘2` / `Ctrl+2` | Table View |
| `⌘3` / `Ctrl+3` | Split View (Graph + Table) |
| `⌘N` / `Ctrl+N` | Create New Note |
| `⌘O` / `Ctrl+O` | Open Folder |
| `⌘B` / `Ctrl+B` | Toggle Left Sidebar |
| `⌘I` / `Ctrl+I` | Toggle Right Inspector |
| `R` | Reheat Force-Directed Graph |
| `F` | Fit Graph to Viewport |
| `Esc` | Close Palette / Clear Selection |

## Build & Run

Requires the latest stable Rust toolchain (`rustup update stable`).

```bash
# Run with the bundled sample vault
cargo run

# Or open any real folder / Obsidian vault on disk
cargo run -- /path/to/your/folder
```

### Platform Requirements

- **macOS**: Xcode Command Line Tools only (`xcode-select --install`, no full Xcode needed thanks to `runtime_shaders`); renders natively via Metal.
- **Windows**: MSVC build tools (`x86_64-pc-windows-msvc`), renders natively via DirectX 11.

## Google Drive Setup (Local + 1-Click OAuth Releases)

Open **Connect Cloud Drive** (`⇧⌘D` / `Ctrl+Shift+D`) to connect Google Drive via either tier:

- **Tier 1 — Local Cloud Drive Mounts (Zero OAuth):** Auto-detects locally mounted **Google Drive for Desktop**, **iCloud Drive**, **OneDrive**, and **Dropbox** folders with 1-click root or subfolder vaults and no OAuth setup required.
- **Tier 2 — In-App Google Account Sign-In (`drive.file` PKCE + Local Mirror Sync):** Defaults to Google's non-restricted `drive.file` scope (no Google CASA security audit required), creating and syncing a dedicated `Rustidian` folder in your Drive while encrypting OAuth tokens exclusively in your native OS Keychain.
  - **Self-builders:** Create a Desktop App OAuth Client ID (`*.apps.googleusercontent.com`) in Google Cloud Console and enter it under **Advanced: Custom OAuth Client**, or export `RUSTIDIAN_GOOGLE_CLIENT_ID` at runtime.
  - **1-Click Open-Source Releases (zero secrets in Git):** Official or team release builds can bundle a public Desktop Client ID and an optional stateless Token Broker URL at compile time (`option_env!`):

```bash
RUSTIDIAN_GOOGLE_CLIENT_ID="1234567890-abc.apps.googleusercontent.com" \
RUSTIDIAN_OAUTH_BROKER_URL="https://oauth.your-domain.workers.dev" \
cargo build --release
```

When `RUSTIDIAN_OAUTH_BROKER_URL` is configured, Google authorization and `userinfo` requests go straight to Google while token exchange/refresh `POST` requests route to `{broker_url}/token` (for example, a tiny stateless Cloudflare Worker holding `GOOGLE_CLIENT_SECRET` server-side so no secret is ever shipped in the binary). Precedence is always **saved custom input → runtime environment variable → compile-time bundled config**, and power users can expand **Advanced: Custom OAuth Client** to override or clear settings anytime.

## Tests

```bash
cargo test
```

## License

[MIT](LICENSE)
