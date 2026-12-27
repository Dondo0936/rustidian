# Rustidian

A native **pure-Rust** desktop file manager for **macOS** and **Windows** structured as an Obsidian-style second-brain **force-directed graph** — GPU-rendered with [GPUI](https://gpui.rs) and styled to the tactile paper rules of [Giấy UI](https://github.com/Dondo0936/giay-ui).

<p align="center">
  <img src="docs/media/demo.gif" alt="Rustidian interactive demo showing force-directed graph, hierarchy zones, inspector preview, split view, table batch actions, command palette, and cloud drive" width="960" />
</p>

## Major Features

| Feature | Description | Preview |
| --- | --- | --- |
| **Spatial Force-Directed Graph & Hierarchy Zones** | Auto-layouts any folder on disk from directories, `[[wikilinks]]`, and `#tags`. Top-level folders render largest with square `0px` paper tabs and stacked-sheet silhouettes, tapering down to nested subfolders and leaf files with directional arrows, toggleable **Paper Desk Territories (`Zones`)**, ancestor-chain spotlight, and a clickable live Breadcrumb bar. | <img src="docs/media/feature-graph-zones.png" alt="Spatial force-directed graph with hierarchy zones, stacked paper folders, tapered directional arrows, and breadcrumb bar" width="460" /> |
| **Paper Inspector, Unresolved Links & Editable Hierarchy Colors** | Bounded collapsible Explorer tree paired with a live square Paper Inspector: Perplexity/Google tonal branch colors (editable per file or folder via swatches or `#hex`, persisted in `.rustidian-colors.json`), outgoing `[[wikilinks]]` with dashed Stamp Red unresolved markers + 1-click **Create**, incoming backlinks, inline Markdown/code/image preview, and native macOS Quick Look (`Space`). | <img src="docs/media/feature-inspector-preview.png" alt="Square paper inspector with editable hierarchy colors, dashed unresolved link creation, backlinks, and inline Markdown preview" width="460" /> |
| **Dense Table View & Zero-Jump Batch Bar** | Sortable virtualized file table (`Name`, `Folder`, `Links`, `Back`, `Tags`, `Size`, `Modified`) with branch-tinted folder pills and broken-link counters. Selecting rows swaps the filter bar into a batch action bar (**Reveal**, **Open**, **Move to Trash**) at the exact same height with zero layout jump. | <img src="docs/media/feature-table-batch.png" alt="Dense sortable file table with multi-selection zero-jump batch action bar" width="460" /> |
| **Split View (Graph + Table)** | Explore spatial folder territories and cross-folder `[[wikilinks]]` above while filtering, sorting, and batch-managing files below — with synchronized selection, live filesystem watching (`notify`), and instant inspector updates. | <img src="docs/media/feature-split-view.png" alt="Split view combining force-directed graph and dense file table" width="460" /> |
| **Fuzzy Command Palette (`⌘K` / `Ctrl+K`)** | Diacritic-insensitive fuzzy jump across files, unresolved ghost links (create notes directly), folders, `#tags`, and app commands — complemented by 1.5s hover-dwell dark-ink tooltips on every control. | <img src="docs/media/feature-palette.png" alt="Fuzzy command palette filtering files, commands, and tags" width="460" /> |
| **2-Tier Cloud Drive (`⇧⌘D` / `Ctrl+Shift+D`)** | **Tier 1** auto-discovers locally mounted Google Drive for Desktop, iCloud Drive, OneDrive, and Dropbox for zero-OAuth 1-click vaults. **Tier 2** adds pure-Rust Google OAuth 2.0 PKCE (`S256`) sign-in (`drive.file` scope, native OS Keychain token encryption, optional Token Broker URL, and bidirectional local mirror sync). | <img src="docs/media/feature-cloud-drive.png" alt="Connect Cloud Drive modal with Local Drives discovery and 1-click Google Account PKCE sign-in" width="460" /> |

## Design Grammar (Giấy UI)

Rustidian follows the visual principles documented in [`UI_RULES.md`](UI_RULES.md) (inspired by [Giấy UI](https://github.com/Dondo0936/giay-ui)):

- **White paper (`#ffffff`) & crisp ink (`#151515`)** — square `0px` paper surfaces and folder tabs contrasted with concentrically rounded clickable controls.
- **Dashed = unfinished / unresolved** — broken `[[wikilinks]]` and unconnected states carry dashed borders and Stamp Red (`#b3122a`) accents.
- **Meaningful color only** — branch hierarchy colors separate folder territories across the Explorer, Graph, Table, and Inspector, while every file or folder remains individually recolorable.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `⌘K` / `Ctrl+K` | Open Command Palette |
| `⌘1` / `Ctrl+1` | Graph View |
| `⌘2` / `Ctrl+2` | Table View |
| `⌘3` / `Ctrl+3` | Split View (Graph + Table) |
| `Space` | Native Quick Look (macOS) / System Preview |
| `⌘N` / `Ctrl+N` | Create New Note |
| `⇧⌘N` / `Ctrl+Shift+N` | Create New Folder |
| `⌘O` / `Ctrl+O` | Open Local Folder |
| `⇧⌘D` / `Ctrl+Shift+D` | Connect Cloud Drive |
| `⌘B` / `Ctrl+B` | Toggle Left Explorer Sidebar |
| `⌘I` / `Ctrl+I` | Toggle Right Paper Inspector |
| `R` | Reheat Force-Directed Graph |
| `F` | Fit Graph to Viewport |
| `Esc` | Close Overlay / Clear Selection |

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
- **Windows**: MSVC build tools (`x86_64-pc-windows-msvc`); renders natively via DirectX 11.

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
