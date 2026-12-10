# Writing docs-folder entries

Use `mode = "split"` under `[docs]` to keep long descriptions in Markdown.
By default, the file for a class named `Server` is `docs/api/Server.md`. With
several packages, use `docs/api/<package>/Server.md`.

````md
# `Server`

The server half of the library.

## Lifecycle

### `Server.Flush`
```luau signature
function Server.Flush(player: Player): boolean
```
Waits for the player's pending changes to save.

@yields
````

Name the class in the top heading and each member in its own heading. Use the
symbol path you would use in a doc link. A plain `##` heading groups members
under a label, like `@tag`. Write the description and any tags below the
signature. Members appear in entry order.

## Moving existing docs

`gloss eject Server` previews the move from source into Markdown. Add
`--write` to apply it. Source can keep a short `---` summary for editor
hovers, along with placement tags such as `@within`. Keep the full
description in one place to avoid a `conflict` finding. To move it back,
run `gloss inline Server --write`.

## Reviewing signature changes

Run `gloss sync` to preview signature updates and stubs for undocumented
symbols in split mode. Apply the changes with `gloss sync --write`. When a
signature changes beside existing prose, gloss leaves a review marker with
the old signature. Reread the entry, update the prose if needed and remove
the marker to clear `stale-signature`.
