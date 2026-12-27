---
tags: [rust, files, architecture]
---

# Vault Index

Every open directory is walked recursively and indexed into a live in-memory graph.

## What Gets Indexed
- All files and subdirectories (ignoring hidden `.git`, `node_modules`, and `target` folders).
- Markdown `[[wikilinks]]` (including `[[Target|Alias]]` and `[[Target#Heading]]`).
- Inline `#tags` and YAML frontmatter `tags: [...]`.
- Unresolved `[[links]]` become **ghost nodes** with dashed strokes until created.

See [[File Watcher]], [[Wiki Links]], and [[Force Graph]].
