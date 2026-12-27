# Rustidian UI Rules (Giấy UI Specification)

Rustidian translates the design rules of **Giấy UI** (`giay-ui`: `base.css`, `agent.css`, `editor.css`, `coder.css`, and `goods.css`) into a native Rust + GPUI desktop file manager and second-brain force graph.

## 1. Three Core Rules

1. **Square paper, rounded controls** (*"Giấy thì góc vuông, chỉ thứ bấm được mới bo góc"*)
   - Content surfaces, sheets, preview cards, table containers, and graph canvas stay square (`0px` corner radius).
   - Only clickable/interactive elements are rounded: buttons (`6px`–`8px`), tool icon buttons (`7px`), inputs (`7px`–`10px`), popovers & command palette (`10px`–`12px`).
   - Nested controls obey **concentric corner math**: `outer_radius = inner_radius + padding` (e.g., segmented controls use `6px` inner + `2px` padding = `8px` outer; large controls use `12px + 4px = 16px`).

2. **Dashed = unfinished, solid = settled** (*"Nét đứt là chưa xong, nét liền là xong"*)
   - Unresolved `[[wikilinks]]` (ghost notes not yet created on disk) render with dashed borders in the inspector and dashed node outlines / dashed edges in the force graph.
   - Once created as a real file on disk, the border and link edge immediately turn solid.
   - Empty drop targets and pending creation rows use dashed outlines (`#c9cdd3`).

3. **Color only when it carries meaning** (*"Màu chỉ dùng khi có nghĩa"*)
   - Default chrome stays pure paper white (`#ffffff`) and ink (`#151515`), separated by `1px` hairlines (`rgba(0, 0, 0, 0.10)`).
   - **Hierarchy Tonal Palette (Perplexity + Google Material 3 Light-Mode Guidelines)**:
     - Top-level folders automatically separate across 8 high-contrast, light-paper categorical hues (`Perplexity Teal #0f766e`, `Google Blue #1a73e8`, `Warm Ochre #c26401`, `Google Green #188038`, `Royal Violet #7627bb`, `Terracotta #d93025`, `Cobalt Indigo #3f51b5`, `Berry Rose #b80672`).
     - Deeper subfolders and files step smoothly along a tonal luminance gradient by hierarchy depth (`depth 0 → 1 → 2 → 3+`) with soft `Tone ~95` paper washes.
     - Every individual file and folder color is editable by the user in the Inspector (curated swatches or custom `#RRGGBB` hex) and persisted per vault in `.rustidian-colors.json`.
   - **Stamp Red (`#b3122a`)**: Reserved strictly for items requiring user attention — broken/unresolved links (paired with dashed strokes), filesystem errors, and destructive actions (Move to Trash).
   - **Ballpoint Blue (`#2438c4`)**: Active link focus fallback when neutral.
   - **Added Green (`#17723a`)**: Positive confirmations.

## 2. Color Tokens

| Token (Giấy UI) | Rust Constant | Value | Usage |
| --- | --- | --- | --- |
| `--nen` / `--giay` | `PAPER` | `#ffffff` | Main canvas, sheets, table rows, preview surface |
| `--nen-phu` | `SURFACE` | `#f7f8f9` | Left rail sidebar, sticky headers, subtle code blocks |
| `--ranh` | `TRACK` | `#f0f1f3` | Segmented control tracks, filter pills, tag chips |
| `--re` | `HOVER` | `#eceef0` | Hover state on rows, tool buttons, secondary buttons |
| *(active)* | `SELECTED` | `#e4e6e9` | Active row selection in sidebar and table |
| `--muc` | `INK` | `#151515` | Primary text, primary buttons, focused outlines |
| `--muc-nhat` | `INK_MUTED` | `#53575d` | Secondary text, metadata, icons (7:1 contrast on white) |
| `--ke` | `HAIRLINE` | `rgba(0, 0, 0, 0.10)` | `1px` pane dividers, table grid lines, control borders |
| `--vach` | `RULE` | `#c9cdd3` | Dashed borders, input resting borders, graph resting edges |
| `--do` | `STAMP_RED` | `#b3122a` | Broken links, errors, destructive confirmations |
| `--bi` | `BALLPOINT_BLUE` | `#2438c4` | Active focus highlight, newly created nodes/links |
| `--them` | `ADDED_GREEN` | `#17723a` | Positive status / created file confirmations |

## 3. All-Day Desktop Tool Density

Inherited from `coder.css` (`viet-ma`) and `goods.css` (`hang-hoa`):

- **Row height**: `28px` (sidebar tree rows, table rows, tool buttons, inline inputs)
- **Header bar**: `44px` main top bar; `36px` secondary pane headers & zero-jump toolbar
- **Type scale**:
  - `12px` / `18px` line-height: Monospace paths, file sizes, timestamps, counts, keyboard hints (`kbd`)
  - `13px` / `20px` line-height: Primary UI chrome, tree labels, table cells, menus, inspector lists
  - `14px` / `22px` line-height: Paper document body preview, dialog headings, command palette input
- **Iconography**: `16px × 16px` stroke icons (`1.7px` stroke width, round linecap & linejoin), `14px` in compact rows.
- **Zero-jump toolbars**: Selecting one or more rows in Table view replaces the filter/sort strip with the bulk action strip at the exact same `36px` height so rows never shift vertically.
- **Elevation**:
  - Resting surfaces use `1px` hairlines (`HAIRLINE`), never heavy drop shadows.
  - Floating overlays (Command Palette, Graph HUD, Dark Ink Toast) use crisp paper elevation (`0 0 0 1px rgba(0,0,0,0.07)` + `0 12px 32px rgba(0,0,0,0.14)`).
