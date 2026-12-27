use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use gpui::{Hsla, Rgba, hsla, rgb, rgba};
use serde::{Deserialize, Serialize};

use crate::vault::VaultIndex;

const COLOR_STORE_FILE: &str = ".rustidian-colors.json";

/// A curated harmonious color swatch tuned to **Perplexity** editorial restraint
/// and **Google Material 3 / Categorical Visualization** light-background contrast.
#[derive(Clone, Copy, Debug)]
pub struct ColorSwatch {
    pub id: &'static str,
    pub name: &'static str,
    /// Primary high-contrast accent (M3 Tone ~40, legible on `#ffffff`).
    pub accent_hex: u32,
    /// Soft container tint (M3 Tone ~95) for subtle paper washes & chips.
    pub tint_hex: u32,
}

/// 8 categorical branch hues ordered to maximize perceptual separation between
/// adjacent top-level folders, followed by neutral Paper Ink.
pub const BRANCH_PALETTE: &[ColorSwatch] = &[
    ColorSwatch {
        id: "teal",
        name: "Perplexity Teal",
        accent_hex: 0x0f766e,
        tint_hex: 0xe6f4f1,
    },
    ColorSwatch {
        id: "blue",
        name: "Google Blue",
        accent_hex: 0x1a73e8,
        tint_hex: 0xe8f0fe,
    },
    ColorSwatch {
        id: "amber",
        name: "Warm Ochre",
        accent_hex: 0xc26401,
        tint_hex: 0xfef3e2,
    },
    ColorSwatch {
        id: "green",
        name: "Google Green",
        accent_hex: 0x188038,
        tint_hex: 0xe6f4ea,
    },
    ColorSwatch {
        id: "violet",
        name: "Royal Violet",
        accent_hex: 0x7627bb,
        tint_hex: 0xf3e8fd,
    },
    ColorSwatch {
        id: "coral",
        name: "Terracotta",
        accent_hex: 0xd93025,
        tint_hex: 0xfce8e6,
    },
    ColorSwatch {
        id: "indigo",
        name: "Cobalt Indigo",
        accent_hex: 0x3f51b5,
        tint_hex: 0xe8eaf6,
    },
    ColorSwatch {
        id: "rose",
        name: "Berry Rose",
        accent_hex: 0xb80672,
        tint_hex: 0xfce4ec,
    },
];

pub const PICKER_SWATCHES: &[ColorSwatch] = &[
    BRANCH_PALETTE[0],
    BRANCH_PALETTE[1],
    BRANCH_PALETTE[2],
    BRANCH_PALETTE[3],
    BRANCH_PALETTE[4],
    BRANCH_PALETTE[5],
    BRANCH_PALETTE[6],
    BRANCH_PALETTE[7],
    ColorSwatch {
        id: "ink",
        name: "Paper Ink",
        accent_hex: 0x2c3036,
        tint_hex: 0xf0f1f3,
    },
];

/// Default color for vault-root files (files not nested inside a subfolder).
const ROOT_FILE_HEX: u32 = 0x3b4856;

/// Resolved visual colors for a file or folder node.
#[derive(Clone, Copy, Debug)]
pub struct ResolvedColor {
    /// Raw 24-bit RGB hex of the resolved accent color.
    pub hex: u32,
    /// Primary stroke / dot / text accent color.
    pub accent: Rgba,
    /// Subtle soft paper fill / chip tint (`Tone ~95` blended toward white).
    pub tint: Rgba,
    /// Translucent halo for folder hubs & focused nodes.
    pub halo: Hsla,
    /// Quiet branch edge stroke for containment lines.
    pub edge: Rgba,
    /// Whether this exact item has an explicit user override (vs inherited/default).
    pub is_custom: bool,
    /// Human-readable origin (`"Custom"`, `"Inherited from src"`, `"Hierarchy default"`).
    pub source: ColorSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSource {
    HierarchyDefault,
    InheritedFolder,
    CustomOverride,
}

/// Persistent per-vault user color overrides stored in `<vault>/.rustidian-colors.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ColorStore {
    /// Individual file overrides keyed by normalized relative path (e.g. `src/main.rs` -> `#1a73e8`).
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    /// Folder overrides keyed by normalized relative folder path (e.g. `src/pages` -> `#0f766e`).
    /// Descendant folders and files inherit this unless they have their own override.
    #[serde(default)]
    pub folders: BTreeMap<String, String>,
}

impl ColorStore {
    pub fn load(vault_root: &Path) -> Self {
        let path = vault_root.join(COLOR_STORE_FILE);
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, vault_root: &Path) -> anyhow::Result<()> {
        let path = vault_root.join(COLOR_STORE_FILE);
        if self.files.is_empty() && self.folders.is_empty() {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
            return Ok(());
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(&path, json)?;
        Ok(())
    }

    pub fn set_file_color(&mut self, rel_path: &str, hex: u32) {
        self.files.insert(rel_path.to_string(), format_hex(hex));
    }

    pub fn clear_file_color(&mut self, rel_path: &str) -> bool {
        self.files.remove(rel_path).is_some()
    }

    pub fn set_folder_color(&mut self, folder_rel: &str, hex: u32) {
        self.folders.insert(folder_rel.to_string(), format_hex(hex));
    }

    pub fn clear_folder_color(&mut self, folder_rel: &str) -> bool {
        self.folders.remove(folder_rel).is_some()
    }

    /// Resolves a folder's color:
    /// 1. Explicit folder override on `folder_rel`
    /// 2. Inherited override from nearest ancestor folder (tonally stepped by depth difference)
    /// 3. Default hierarchy palette (unique hue per top-level folder, tonally stepped down depth)
    pub fn resolve_folder(&self, vault: &VaultIndex, folder_rel: &str) -> ResolvedColor {
        if let Some(hex_str) = self.folders.get(folder_rel) {
            if let Some(hex) = parse_hex(hex_str) {
                return build_resolved(hex, true, ColorSource::CustomOverride);
            }
        }

        // Check ancestor folder overrides
        let mut ancestor = parent_of(folder_rel);
        let mut steps_below = 1usize;
        while !ancestor.is_empty() {
            if let Some(hex_str) = self.folders.get(ancestor) {
                if let Some(base_hex) = parse_hex(hex_str) {
                    let stepped = tonal_step_for_depth(base_hex, steps_below);
                    return build_resolved(stepped, false, ColorSource::InheritedFolder);
                }
            }
            ancestor = parent_of(ancestor);
            steps_below += 1;
        }

        let depth = folder_rel.matches('/').count();
        let base_hex = top_level_branch_hex(vault, folder_rel);
        let stepped = tonal_step_for_depth(base_hex, depth);
        build_resolved(stepped, false, ColorSource::HierarchyDefault)
    }

    /// Resolves a file's color:
    /// 1. Individual file override (always wins!)
    /// 2. Nearest ancestor folder override (tonally stepped slightly softer than its parent folder)
    /// 3. Default hierarchy palette (branch hue from top-level folder + depth tonal gradient)
    pub fn resolve_file(&self, vault: &VaultIndex, rel_path: &str, folder_rel: &str) -> ResolvedColor {
        if let Some(hex_str) = self.files.get(rel_path) {
            if let Some(hex) = parse_hex(hex_str) {
                return build_resolved(hex, true, ColorSource::CustomOverride);
            }
        }

        if folder_rel.is_empty() {
            return build_resolved(ROOT_FILE_HEX, false, ColorSource::HierarchyDefault);
        }

        // Check folder overrides from immediate parent upward
        let mut cur = folder_rel;
        let mut steps_below = 1usize;
        while !cur.is_empty() {
            if let Some(hex_str) = self.folders.get(cur) {
                if let Some(base_hex) = parse_hex(hex_str) {
                    let stepped = tonal_step_for_depth(base_hex, steps_below);
                    return build_resolved(stepped, false, ColorSource::InheritedFolder);
                }
            }
            cur = parent_of(cur);
            steps_below += 1;
        }

        let file_depth = folder_rel.matches('/').count() + 1;
        let base_hex = top_level_branch_hex(vault, folder_rel);
        let stepped = tonal_step_for_depth(base_hex, file_depth);
        build_resolved(stepped, false, ColorSource::HierarchyDefault)
    }
}

/// Assigns each top-level folder (`depth == 0`) a distinct harmonious hue from `BRANCH_PALETTE`
/// based on its sorted index in the vault so neighboring folders naturally separate in hue.
fn top_level_branch_hex(vault: &VaultIndex, folder_rel: &str) -> u32 {
    let top_segment = folder_rel.split('/').next().unwrap_or(folder_rel);
    let mut top_idx = 0usize;
    for folder in &vault.folders {
        if folder.depth == 0 {
            if folder.rel_path == top_segment {
                return BRANCH_PALETTE[top_idx % BRANCH_PALETTE.len()].accent_hex;
            }
            top_idx += 1;
        }
    }
    // Deterministic fallback hash
    let hash = top_segment
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    BRANCH_PALETTE[hash % BRANCH_PALETTE.len()].accent_hex
}

/// Applies a Google Material 3-inspired tonal gradient along folder depth:
/// - Depth 0: saturated branch anchor
/// - Depth 1..3+: progressively lifted slightly in luminance & softened slightly in saturation
///   while staying crisp and readable (>= 4.5:1 visual weight) on `#ffffff` paper.
fn tonal_step_for_depth(base_hex: u32, depth: usize) -> u32 {
    if depth == 0 {
        return base_hex;
    }
    let (r, g, b) = unpack_rgb(base_hex);
    let (h, s, l) = rgb_to_hsl(r, g, b);

    let step = (depth.min(4)) as f32;
    // Gently shift hue +/- 5 deg per depth for subtle organic gradient + lift luminance smoothly
    let new_h = (h + step * 0.016).rem_euclid(1.0);
    let new_s = (s * (1.0 - step * 0.045)).clamp(0.28, 0.90);
    let new_l = (l + step * 0.048).clamp(0.24, 0.56);

    let (nr, ng, nb) = hsl_to_rgb(new_h, new_s, new_l);
    pack_rgb(nr, ng, nb)
}

fn build_resolved(hex: u32, is_custom: bool, source: ColorSource) -> ResolvedColor {
    let (r, g, b) = unpack_rgb(hex);
    let (h, s, l) = rgb_to_hsl(r, g, b);

    // Subtle M3 Tone 95 paper tint (blended 91% toward white)
    let tint_hex = blend_toward_white(hex, 0.90);
    // Quiet branch containment edge (blended 64% toward white so edges never overpower nodes)
    let edge_hex = blend_toward_white(hex, 0.62);

    ResolvedColor {
        hex,
        accent: rgb(hex),
        tint: rgb(tint_hex),
        halo: hsla(h, s.min(0.85), l.clamp(0.35, 0.58), 0.14),
        edge: rgb(edge_hex),
        is_custom,
        source,
    }
}

pub fn with_alpha(hex: u32, alpha: u8) -> Rgba {
    rgba(((hex & 0x00ff_ffff) << 8) | (alpha as u32))
}

pub fn format_hex(hex: u32) -> String {
    format!("#{:06x}", hex & 0x00ff_ffff)
}

pub fn parse_hex(input: &str) -> Option<u32> {
    let trimmed = input.trim();
    let hex_part = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if hex_part.len() == 6 {
        u32::from_str_radix(hex_part, 16).ok()
    } else if hex_part.len() == 3 {
        let mut chars = hex_part.chars();
        let r = chars.next()?.to_digit(16)?;
        let g = chars.next()?.to_digit(16)?;
        let b = chars.next()?.to_digit(16)?;
        Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
    } else {
        None
    }
}

fn parent_of(rel: &str) -> &str {
    match rel.rfind('/') {
        Some(idx) => &rel[..idx],
        None => "",
    }
}

fn blend_toward_white(hex: u32, white_ratio: f32) -> u32 {
    let (r, g, b) = unpack_rgb(hex);
    let inv = 1.0 - white_ratio;
    let nr = (r * inv + white_ratio).clamp(0.0, 1.0);
    let ng = (g * inv + white_ratio).clamp(0.0, 1.0);
    let nb = (b * inv + white_ratio).clamp(0.0, 1.0);
    pack_rgb(nr, ng, nb)
}

fn unpack_rgb(hex: u32) -> (f32, f32, f32) {
    (
        ((hex >> 16) & 0xff) as f32 / 255.0,
        ((hex >> 8) & 0xff) as f32 / 255.0,
        (hex & 0xff) as f32 / 255.0,
    )
}

fn pack_rgb(r: f32, g: f32, b: f32) -> u32 {
    let ri = (r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let gi = (g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let bi = (b.clamp(0.0, 1.0) * 255.0).round() as u32;
    (ri << 16) | (gi << 8) | bi
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    if (max - min).abs() < 1e-6 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() < 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s <= 1e-6 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_rgb = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            return p + (q - p) * 6.0 * t;
        }
        if t < 0.5 {
            return q;
        }
        if t < 2.0 / 3.0 {
            return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
        }
        p
    };
    (
        hue_to_rgb(h + 1.0 / 3.0),
        hue_to_rgb(h),
        hue_to_rgb(h - 1.0 / 3.0),
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn assigns_distinct_colors_by_hierarchy_and_respects_overrides() {
        let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let vault = VaultIndex::scan(&sample).unwrap();
        let mut store = ColorStore::default();

        let arch = store.resolve_folder(&vault, "Architecture");
        let design = store.resolve_folder(&vault, "Design");
        assert_ne!(arch.hex, design.hex, "different top-level folders should get different colors");

        let file_in_design = store.resolve_file(&vault, "Design/Paper Rules.md", "Design");
        assert_ne!(
            file_in_design.hex, design.hex,
            "child file should step tonally from its parent folder"
        );
        assert_eq!(file_in_design.source, ColorSource::HierarchyDefault);

        // Folder override cascades to children
        store.set_folder_color("Design", 0x0f766e);
        let cascaded = store.resolve_file(&vault, "Design/Paper Rules.md", "Design");
        assert_eq!(cascaded.source, ColorSource::InheritedFolder);

        // Individual file override wins over folder override
        store.set_file_color("Design/Paper Rules.md", 0x7627bb);
        let custom = store.resolve_file(&vault, "Design/Paper Rules.md", "Design");
        assert_eq!(custom.hex, 0x7627bb);
        assert_eq!(custom.source, ColorSource::CustomOverride);
    }

    #[test]
    fn parses_3_and_6_digit_hex_strings() {
        assert_eq!(parse_hex("#1a73e8"), Some(0x1a73e8));
        assert_eq!(parse_hex(" #1A73E8 "), Some(0x1a73e8));
        assert_eq!(parse_hex("0f766e"), Some(0x0f766e));
        assert_eq!(parse_hex("#0af"), Some(0x00aaff));
        assert_eq!(parse_hex("not-hex"), None);
        assert_eq!(parse_hex("#+12345"), None);
        assert_eq!(parse_hex("+12345"), None);
        assert_eq!(parse_hex("##1a73e8"), None);
        assert_eq!(parse_hex("#12345"), None);
    }

    #[test]
    fn saves_reloads_and_cleans_up_empty_color_store() {
        let dir = std::env::temp_dir().join(format!("rustidian_colors_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut store = ColorStore::default();
        store.set_file_color("Notes/Test.md", 0x1a73e8);
        store.set_folder_color("Notes", 0x0f766e);
        store.save(&dir).unwrap();

        let store_file = dir.join(COLOR_STORE_FILE);
        assert!(store_file.exists());

        let loaded = ColorStore::load(&dir);
        assert_eq!(loaded.files.get("Notes/Test.md").map(String::as_str), Some("#1a73e8"));
        assert_eq!(loaded.folders.get("Notes").map(String::as_str), Some("#0f766e"));

        store.clear_file_color("Notes/Test.md");
        store.clear_folder_color("Notes");
        store.save(&dir).unwrap();
        assert!(!store_file.exists(), "empty store should remove .rustidian-colors.json");

        let _ = fs::remove_dir_all(&dir);
    }
}
