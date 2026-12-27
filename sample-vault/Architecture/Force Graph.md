---
tags: [rust, graph, architecture]
---

# Force Graph

Rustidian auto-generates a force-directed map from real folders, `[[wikilinks]]`, and `#tags` on disk.

## Physics Forces
1. **Repulsion** — Nodes push apart with inverse-square Coulomb repulsion so labels stay readable.
2. **Spring Attraction** — Edges act as Hooke springs tuned by relationship type:
   - Folder containment keeps siblings softly clustered around their directory hub.
   - `[[wikilinks]]` pull conceptually related files across folder boundaries.
   - `#tags` create shared topic hubs when tag nodes are enabled.
3. **Center Gravity & Velocity Damping** — Smooth Verlet integration settles to zero CPU once kinetic energy drops below threshold.

Connected to [[Vault Index]], [[Spatial Memory]], and [[Paper Rules]].
