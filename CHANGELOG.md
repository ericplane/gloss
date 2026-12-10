# Changelog

## 0.1.1

- A doc comment directly above `return function(...)` or `return { ... }` in an entry module now documents the package.
- A doc on a property that holds a namespace (`M.Helpers = Helpers`) now documents the namespace too, and `missing-docs` points to that property.
- A property that holds a namespace shown on the same page is now always listed, first among the namespace's members, so documenting it no longer changes the API snapshot. Snapshots of packages with such a property gain one line; run `gloss api --write` after updating.

## 0.1.0

First published release.
