# Site output and publishing

Configure one or more output tables in `gloss.toml`, then run `gloss emit`.
Give each output its own directory outside the API entries and guide sources.
Use `clean = true` only when gloss owns the directory. It deletes files there
that are absent from the generated output.

## Starlight

```toml
[output.starlight]
dir = "docs-site/src/content/docs"
sidebar = "docs-site/src/generated/sidebar.json"
llms = "docs-site/public/llms.txt"
site = "https://example.org"
edit-url = "https://github.com/me/mylib/edit/main/"
source-url = "https://github.com/me/mylib/blob/main/"
last-updated = true
order = ["Server", { section = "Signals", classes = ["Signal"] }]

[output.starlight.pages]
"changelog.md" = { source = "CHANGELOG.md", toc = 2 }

[output.starlight.copy]
"docs-site/public/assets" = "docgen/assets"
```

Guides go directly under `dir`. API pages go under `api/` by default. Import
the sidebar JSON in your Astro config and use its `api` array as the items
for your API group. `site` makes links in `llms.txt` absolute. `last-updated`
uses the last Git commit that touched each page's source.

Use `pages` for extra pages or renamed guides. Each `copy` key is a
destination and its value is the source. When committing copied assets,
include the `.gloss-copied` file so gloss can track stale copies.

## GitHub Markdown and pesde

```toml
[output.markdown]
dir = "reference"

[output.pesde]
dir = "dist/pesde-docs"
packages = ["mylib"]
intro = "index.md"
guides = ["getting-started.md", "concepts.md"]
```

Markdown output includes an index and linked API pages. All three targets
accept `packages` to select packages by name. The default is every package.

For pesde, `intro` and `guides` are relative to `[docs] guides`. Guides appear
in the order listed. Omit `intro` to generate an introduction. Copy the
generated package docs into `docs/` in the published package and add `docs` to
`includes` in `pesde.toml`. Set `source-url` for links to repository files, or
inherit it from `[output.starlight]`.

## API snapshots and release copies

```toml
[api]
dir = "api"
packages = ["mylib"]

[pack]
out = "dist/pack"
docs = "summary"
hover-lines = true
```

`gloss api --write` writes one `<short name>.api` snapshot per package under
`dir` (default `api`). Commit the snapshots and run `gloss api --check` in CI
to catch changes to public signatures. Omit `packages` to include all packages.

`gloss pack` writes a source copy under `out`. Choose `summary` (default) for
one-line editor docs, `strip` to remove doc comments or `full` to include the
long docs. In summary mode, `hover-lines` uses an existing hover comment
below a doc block as the summary. It defaults to false.
