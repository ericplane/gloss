# Changelog

## 0.2.1

- `[example] stubs` now stubs modules in a `Packages`, `DevPackages` or `ServerPackages` folder, which it ignored before. A package that is neither mounted nor listed is still reported.
- `gloss emit` now leaves the hidden `--# ` lines of `lua` and `luau` code blocks out of the pages it writes, along with the blank lines they leave at the start or end of a block.

## 0.2.0

- `[output.site]` makes `gloss emit` build a complete docs website with no other tools: a home page, the guides, API pages with source links, search, highlighted code, light and dark themes and a 404 page.
- `gloss init` sets up that site, and turns `moonwave.toml` into its settings when the project has one.
- `gloss serve` previews the site locally, rebuilding it and reloading open pages as you edit.
- `gloss dts` checks hand-written roblox-ts declarations against the Luau API and writes their doc comments from the Luau docs. Set it up under `[dts]`; `gloss check` then reports `dts-missing`, `dts-unknown`, `dts-param-name` and `dts-docs`.
- Links in the summary lines `gloss pack` writes, and in the comments `gloss dts` writes, go to the `[output.site]` address when `[output.starlight]` has none.

## 0.1.1

- A doc comment directly above `return function(...)` or `return { ... }` in an entry module now documents the package.
- A doc on a property that holds a namespace (`M.Helpers = Helpers`) now documents the namespace too, and `missing-docs` points to that property.
- A property that holds a namespace shown on the same page is now always listed, first among the namespace's members, so documenting it no longer changes the API snapshot. Snapshots of packages with such a property gain one line; run `gloss api --write` after updating.

## 0.1.0

First published release.
