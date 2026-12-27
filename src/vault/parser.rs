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

    // 2. Body scan (tracking fenced code blocks)
    let mut in_fence = false;
    let mut excerpt_buf = String::new();

    for &line in &lines[body_start..] {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            if out.preview_lines.len() < 120 {
                out.preview_lines.push(line.to_string());
            }
            continue;
        }

        if out.preview_lines.len() < 120 {
            out.preview_lines.push(line.to_string());
        }

        if in_fence {
            continue;
        }

        // Heading detection
        if let Some((level, text)) = parse_heading(trimmed) {
            out.headings.push((level, text.to_string()));
        } else if excerpt_buf.len() < 160 && !trimmed.is_empty() && !trimmed.starts_with("---") {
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
                    *title = Some(val.trim_matches(['"', '\'']).to_string());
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

fn strip_inline_code(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_code = false;
    for ch in line.chars() {
        if ch == '`' {
            in_code = !in_code;
            out.push(' ');
        } else if !in_code {
            out.push(ch);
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
                prev.is_whitespace() || matches!(prev, '(' | '[' | ',' | ';' | ':')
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
                    let tag = normalize_tag(raw);
                    if !tag.is_empty() {
                        tags.insert(tag);
                    }
                    idx = end;
                    continue;
                }
            }
        }
        idx += 1;
    }
}

fn normalize_tag(raw: &str) -> String {
    raw.trim()
        .trim_matches(['"', '\'', '#'])
        .trim_end_matches('/')
        .to_ascii_lowercase()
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
}
