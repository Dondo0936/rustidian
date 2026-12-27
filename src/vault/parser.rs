use std::collections::BTreeSet;

/// A raw `[[wikilink]]` extracted from Markdown text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawWikiLink {
    /// Original target text before `|` and `#` (e.g. `Design/Paper Rules`).
    pub target: String,
    /// Optional display alias after `|` (e.g. `Paper Rules`).
    pub alias: Option<String>,
    /// Whether prefixed with `!` (`![[embed]]`).
    pub is_embed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ParsedMarkdown {
    pub frontmatter_title: Option<String>,
    pub headings: Vec<(u8, String)>,
    pub links: Vec<RawWikiLink>,
    pub tags: Vec<String>,
    pub excerpt: String,
    pub word_count: usize,
    pub preview_lines: Vec<String>,
}

/// Parses YAML frontmatter, `[[wikilinks]]`, `#tags`, headings, excerpt, and preview lines.
pub fn parse_markdown(content: &str) -> ParsedMarkdown {
    let mut out = ParsedMarkdown::default();
    let mut tag_set = BTreeSet::new();

    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let lines: Vec<&str> = content.lines().collect();
    let mut body_start = 0usize;

    // 1. Optional YAML frontmatter (`---` ... `---`)
    if lines.first().map(|l| l.trim()) == Some("---") {
        if let Some(end_idx) = lines
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, l)| {
                let t = l.trim();
                t == "---" || t == "..."
            })
            .map(|(i, _)| i)
        {
            parse_frontmatter(&lines[1..end_idx], &mut out.frontmatter_title, &mut tag_set);
            body_start = end_idx + 1;
        }
    }

    // 2. Body scan (tracking fenced code blocks with matching delimiter & length)
    let mut active_fence: Option<(char, usize)> = None;
    let mut excerpt_buf = String::new();

    for &line in &lines[body_start..] {
        let trimmed = line.trim();
        if let Some((fence_ch, fence_len)) = active_fence {
            if out.preview_lines.len() < 120 {
                out.preview_lines.push(line.to_string());
            }
            if is_closing_fence(trimmed, fence_ch, fence_len) {
                active_fence = None;
            }
            continue;
        } else if let Some(opened) = parse_opening_fence(trimmed) {
            active_fence = Some(opened);
            if out.preview_lines.len() < 120 {
                out.preview_lines.push(line.to_string());
            }
            continue;
        }

        if out.preview_lines.len() < 120 {
            out.preview_lines.push(line.to_string());
        }

        // Heading detection
        if let Some((level, text)) = parse_heading(trimmed) {
            out.headings.push((level, text.to_string()));
        } else if excerpt_buf.chars().count() < 160 && !trimmed.is_empty() && !trimmed.starts_with("---") {
            let clean = trimmed
                .trim_start_matches(['-', '*', '>', ' '])
                .replace("[[", "")
                .replace("]]", "");
            if !clean.is_empty() {
                if !excerpt_buf.is_empty() {
                    excerpt_buf.push(' ');
                }
                excerpt_buf.push_str(&clean);
            }
        }

        out.word_count += trimmed.split_whitespace().count();

        // Strip inline code spans before extracting links and tags
        let stripped = strip_inline_code(line);
        extract_wikilinks(&stripped, &mut out.links);
        extract_inline_tags(&stripped, &mut tag_set);
    }

    if excerpt_buf.chars().count() > 160 {
        let truncated: String = excerpt_buf.chars().take(157).collect();
        out.excerpt = format!("{truncated}...");
    } else {
        out.excerpt = excerpt_buf;
    }

    out.tags = tag_set.into_iter().collect();
    out
}

fn parse_frontmatter(
    lines: &[&str],
    title: &mut Option<String>,
    tags: &mut BTreeSet<String>,
) {
    let mut in_tags_list = false;

    for &raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if in_tags_list {
            if let Some(item) = trimmed.strip_prefix('-') {
                let tag = normalize_tag(item);
                if !tag.is_empty() {
                    tags.insert(tag);
                }
                continue;
            } else {
                in_tags_list = false;
            }
        }

        if let Some((key, rest)) = trimmed.split_once(':') {
            let key = key.trim().to_ascii_lowercase();
            let val = rest.trim();
            match key.as_str() {
                "title" if !val.is_empty() => {
                    let cleaned = val.trim_matches(['"', '\'']).trim();
                    if !cleaned.is_empty() {
                        *title = Some(cleaned.to_string());
                    }
                }
                "tags" | "tag" => {
                    if val.is_empty() {
                        in_tags_list = true;
                    } else if val.starts_with('[') && val.ends_with(']') {
                        for piece in val[1..val.len() - 1].split(',') {
                            let tag = normalize_tag(piece);
                            if !tag.is_empty() {
                                tags.insert(tag);
                            }
                        }
                    } else {
                        for piece in val.split([',', ' ']) {
                            let tag = normalize_tag(piece);
                            if !tag.is_empty() {
                                tags.insert(tag);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.starts_with(' ') || rest.starts_with('\t') {
            let text = rest.trim().trim_end_matches('#').trim();
            if !text.is_empty() {
                return Some((hashes as u8, text));
            }
        }
    }
    None
}

fn parse_opening_fence(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    // CommonMark: backtick info strings may not contain backticks (prevents inline ```foo``` opening a fence)
    if first == '`' && trimmed[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(trimmed: &str, fence_ch: char, open_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == fence_ch).count();
    count >= open_len && trimmed[count..].trim().is_empty()
}

fn strip_inline_code(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run_start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - run_start;
            // Find matching closing run of exact same length
            let mut search = i;
            let mut closed_at = None;
            while search < bytes.len() {
                if bytes[search] == b'`' {
                    let c_start = search;
                    while search < bytes.len() && bytes[search] == b'`' {
                        search += 1;
                    }
                    if search - c_start == tick_len {
                        closed_at = Some(search);
                        break;
                    }
                } else {
                    search += 1;
                }
            }
            if let Some(end) = closed_at {
                out.push(' ');
                i = end;
            } else {
                // Unclosed backticks are literal characters, not a code span
                out.push_str(&line[run_start..i]);
            }
        } else {
            let ch = line[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn extract_wikilinks(line: &str, out: &mut Vec<RawWikiLink>) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let is_embed = i > 0 && bytes[i - 1] == b'!';
            let start = i + 2;
            if let Some(rel_end) = line[start..].find("]]") {
                let inner = line[start..start + rel_end].trim();
                if !inner.is_empty() {
                    let (target_part, alias) = match inner.split_once('|') {
                        Some((t, a)) => {
                            let a_trim = a.trim();
                            (
                                t.trim(),
                                if a_trim.is_empty() {
                                    None
                                } else {
                                    Some(a_trim.to_string())
                                },
                            )
                        }
                        None => (inner, None),
                    };

                    // Strip heading anchor (`[[Note#Section]]` -> `Note`)
                    let target = target_part
                        .split_once('#')
                        .map(|(t, _)| t.trim())
                        .unwrap_or(target_part)
                        .trim();

                    if !target.is_empty() {
                        out.push(RawWikiLink {
                            target: target.to_string(),
                            alias,
                            is_embed,
                        });
                    }
                }
                i = start + rel_end + 2;
                continue;
            }
        }
        i += 1;
    }
}

fn extract_inline_tags(line: &str, tags: &mut BTreeSet<String>) {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut idx = 0;
    while idx < chars.len() {
        let (byte_pos, ch) = chars[idx];
        if ch == '#' {
            let prev_ok = if idx == 0 {
                true
            } else {
                let prev = chars[idx - 1].1;
                let is_md_anchor = prev == '(' && idx >= 2 && chars[idx - 2].1 == ']';
                let is_wikilink_heading = prev == '[' && idx >= 2 && chars[idx - 2].1 == '[';
                !is_md_anchor
                    && !is_wikilink_heading
                    && (prev.is_whitespace() || matches!(prev, '(' | '[' | ',' | ';' | ':'))
            };

            if prev_ok && idx + 1 < chars.len() {
                let first = chars[idx + 1].1;
                // Exclude headings (`# `) and numeric hex/issue codes (`#123`, `#fff`)
                if first.is_alphabetic() {
                    let mut end = idx + 1;
                    while end < chars.len() {
                        let c = chars[end].1;
                        if c.is_alphanumeric() || matches!(c, '_' | '-' | '/') {
                            end += 1;
                        } else {
                            break;
                        }
                    }
                    let end_byte = if end < chars.len() {
                        chars[end].0
                    } else {
                        line.len()
                    };
                    let raw = &line[byte_pos + 1..end_byte];
                    if !is_hex_color_literal(raw) {
                        let tag = normalize_tag(raw);
                        if !tag.is_empty() {
                            tags.insert(tag);
                        }
                    }
                    idx = end;
                    continue;
                }
            }
        }
        idx += 1;
    }
}

fn is_hex_color_literal(raw: &str) -> bool {
    if !matches!(raw.len(), 3 | 4 | 6 | 8) || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    if raw.bytes().any(|b| b.is_ascii_digit()) {
        return true;
    }
    if raw.len() == 6 || raw.len() == 8 {
        return true;
    }
    // 3-char all-letter repeated hex like `#fff`, `#eee`, `#ccc`
    let mut bytes = raw.bytes().map(|b| b.to_ascii_lowercase());
    if let Some(first) = bytes.next() {
        bytes.all(|b| b == first)
    } else {
        false
    }
}

fn normalize_tag(raw: &str) -> String {
    raw.trim()
        .trim_matches(['"', '\'', '#'])
        .trim_end_matches('/')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_wikilinks_and_tags() {
        let md = r#"---
title: Custom Title
tags: [Rust, UI/Paper]
---

# Heading One

Links to [[Force Graph]], [[Design/Paper Rules|Paper Rules]], and [[Vault Index#Section]].
Ignores `[[InCode]]` and `#not-a-tag`.

Inline #second-brain and #graph/physics tags.

```markdown
[[FencedLink]]
#fenced-tag
```
"#;

        let parsed = parse_markdown(md);
        assert_eq!(parsed.frontmatter_title.as_deref(), Some("Custom Title"));
        assert_eq!(parsed.headings, vec![(1, "Heading One".to_string())]);
        assert_eq!(parsed.links.len(), 3);
        assert_eq!(parsed.links[0].target, "Force Graph");
        assert_eq!(parsed.links[1].target, "Design/Paper Rules");
        assert_eq!(parsed.links[1].alias.as_deref(), Some("Paper Rules"));
        assert_eq!(parsed.links[2].target, "Vault Index");

        assert!(parsed.tags.contains(&"rust".to_string()));
        assert!(parsed.tags.contains(&"ui/paper".to_string()));
        assert!(parsed.tags.contains(&"second-brain".to_string()));
        assert!(parsed.tags.contains(&"graph/physics".to_string()));
        assert!(!parsed.tags.contains(&"not-a-tag".to_string()));
        assert!(!parsed.tags.contains(&"fenced-tag".to_string()));
    }

    #[test]
    fn parses_multiline_frontmatter_tags() {
        let md = "---\ntags:\n  - alpha\n  - Beta\n---\nHello world.\n";
        let parsed = parse_markdown(md);
        assert_eq!(parsed.tags, vec!["alpha".to_string(), "beta".to_string()]);
        assert_eq!(parsed.excerpt, "Hello world.");
    }

    #[test]
    fn handles_bom_empty_title_nested_fences_and_anchor_links() {
        let md = "\u{feff}---\ntitle: \"\"\ntags: [valid, Tiếng-Việt]\n---\n\nSee [jump](#section-anchor) and [[#LocalHeading]].\nHex colors #fff #ffffff #c26401 #b3122a #abcdef are not tags.\nUnclosed ` backtick still allows [[Real Link]] and #real-tag.\nDouble-backtick ``[[Hidden]] #hidden-tag`` is ignored.\n\n````markdown\n```\n[[StillFenced]]\n#still-fenced\n~~~\n````\n\nAfter fence [[Visible Link]].\n";
        let parsed = parse_markdown(md);
        assert_eq!(parsed.frontmatter_title, None);
        assert_eq!(
            parsed.tags,
            vec![
                "real-tag".to_string(),
                "tiếng-việt".to_string(),
                "valid".to_string(),
            ]
        );
        let targets: Vec<&str> = parsed.links.iter().map(|l| l.target.as_str()).collect();
        assert_eq!(targets, vec!["Real Link", "Visible Link"]);
    }
}
