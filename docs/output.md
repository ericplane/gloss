# Site output and publishing

Configure one or more output tables in `gloss.toml`, then run `gloss emit`.
Give each output its own directory outside the API entries and guide sources.
Use `clean = true` only when gloss owns the directory. It deletes files there
that are absent from the generated output.

## Docs website

`[output.site]` builds a complete static website: a home page, the guides, the
API pages, search and a 404 page. It needs no Node or other tools.

```toml
[output.site]
dir = "site"
title = "MyLib"
description = "Networking for Roblox."
logo = "docs/assets/logo.svg"
accent = "#2563eb"
repo = "https://github.com/me/mylib"
site = "https://me.github.io/mylib"
edit-url = "https://github.com/me/mylib/edit/main/"
source-url = "https://github.com/me/mylib/blob/main/"
last-updated = true
nav = [{ label = "Discord", link = "https://discord.gg/abc" }]
footer = "Released under the MIT license."
clean = true

[output.site.home]
tagline = "Fast, typed networking."
features = [{ title = "Typed", text = "Every remote has a type." }]
```

Each page is a `<route>/index.html` file with relative links, so the site
works from any folder, including a GitHub Pages project path. Set `site` when
the site is served under a path, so the 404 page links work too. `site` also
adds canonical links and `sitemap.xml`. Search runs in the browser: press
Ctrl+K or `/`. Preview the site with `gloss serve`.

The home page is `index.md` from the guides folder. Without one, the README
follows a hero with the title, `tagline`, `actions` buttons and `features`
cards. Set `readme = false` under `home` to leave the README out.

The sidebar lists the guides by `sidebar_position` (or `sidebar.order`) front
matter, then by title. Each subfolder is a group, and the API pages come last.
To choose the order, add a `sidebar` list to `[output.site]`:

```toml
sidebar = [
  "index.md",
  { group = "Guides", items = ["install.md", "events.md"] },
  { group = "Reference", items = ["...api"], collapsed = true },
  { label = "Discord", link = "https://discord.gg/abc" },
]
```

Name a page by its path in the site or by its source file. `"...api"` places
the API pages. Guides you leave out follow in the default order.

`accent` colors links and highlights. gloss adjusts it to keep text readable in
light and dark mode. The theme follows the system setting and has a toggle. To
restyle more, list stylesheets in `css` and set `--gloss-*` custom properties
in them, such as `--gloss-font` or `--gloss-content-width`. `head` names an
HTML file added to every page's `<head>`. `credit = false` removes the gloss
link from the footer. `llms = true` writes `llms.txt`. `order`, `pages`,
`copy` and `packages` work as they do for Starlight.

Guides use GitHub Markdown with tables, task lists and footnotes. Headings take
custom ids, as in `## Setup {#setup}`. Asides can be `:::tip` blocks, GitHub
alerts or MkDocs `!!! note` blocks. Code blocks take a `title="..."` and get
highlighting and a copy button. Front matter is removed, and its `title` names
the page. Images and files that guides link to are copied into the site.

## Previewing the site

```sh
gloss serve --open
```

`gloss serve` builds `[output.site]`, serves it at `http://127.0.0.1:4000/`
and rebuilds when you save a file the site reads: `gloss.toml`, the package
sources, the docs and guides folders, and the pages, stylesheets, images and
folders `[output.site]` names. Open pages reload after each rebuild. When a
rebuild fails, gloss prints the error and keeps serving the last good build.

The reload script is added to pages as they are served. The files on disk stay
as `gloss emit` writes them. If port 4000 is busy, gloss tries the next 10;
choose another with `--port`. `--host 0.0.0.0` also serves other devices on
your network. Press Ctrl+C to stop.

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
