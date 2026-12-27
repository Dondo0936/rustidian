---
tags: [rust, os, files]
---

# File Watcher

Rustidian watches the active directory with native OS notifications (`FSEvents` on macOS, `ReadDirectoryChangesW` on Windows).

When you edit, add, rename, or remove files in another editor, Finder, or Explorer, the [[Vault Index]] refreshes automatically and smoothly updates the [[Force Graph]] while preserving existing node positions.
