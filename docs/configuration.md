# Project settings

Paths in `gloss.toml` are relative to the project root. If gloss cannot detect
the package, set `entry` under `[package]` to its public entry module.

## Checks and guide examples

```toml
[check]
missing-docs = "deny"
coverage = 90                     # Minimum percent documented per package
baseline = "gloss-baseline.json"
ignore = ["src/vendor", "*.spec.luau"]
deny_warnings = true
example = { mode = "typecheck", level = "warn" }
```

See the [rule table](checks.md) for all default levels. To adopt a baseline,
set `baseline` and run `gloss check --update-baseline`. Commit the file so CI
can distinguish existing findings from new ones.

The default example mode, `names`, checks member names without external tools.
Choose `off` to skip examples or `typecheck` to check types with luau-lsp.
Use `[example]` to describe the environment the guide assumes.

```toml
[example]
guides = ["docs/guide/**/*.md"]       # Files with lua or luau fences to check
prelude = "docs/examples/prelude.luau"
stubs = ["ServerScriptService/Services/Shop"]

[example.mount]
"ReplicatedStorage/Packages/MyLib" = "default.project.json"
```

The prelude supplies names that examples use without defining. Mount a Rojo
project, directory or file at the path the example requires. List modules
supplied by the reader in `stubs` to check them as `any`; a package that isn't
mounted is checked that way only when listed.

Annotations in guide code blocks change how they are checked:

| Annotation | Meaning |
| --- | --- |
| ```` ```lua no-check ```` | Skip this block |
| ```` ```lua fails ```` | The block must produce an error |
| ```` ```lua path=ReplicatedStorage/Shared/Shop ```` | Check the block as that module; add `class=Script` for a script |
| `x = "s" --! error` | This line must produce an error |
| `--# local Data = require(script.Data)` | Checked as if `--# ` were not there, and left out of the pages `gloss emit` writes |

A comment such as `-- ReplicatedStorage/Shared/Shop.luau` in a block's first
lines also places it. For Markdown you can't edit, put the same annotations in
a JSON file named by `overlay` under `[example]`, keyed by
`"<file>:<fence line>"`:

```json
{
  "docs/intro.md:42": { "path": "ReplicatedStorage/Shared/GameData" },
  "docs/limits.md:62": { "flags": ["no-check"] },
  "docs/limits.md:86": { "expect-lines": [87, 89] },
  "docs/shop.md:20": { "hidden": ["local Data = require(script.Data)"] }
}
```

## Docs folders

```toml
[docs]
mode = "split"
api = "docs/api"
guides = "docs/guide"
```

`mode` defaults to `inline` for source comments. In `split` mode, write long
docs under `api` (default `docs/api`). `guides` is the folder of Markdown
pages for site output. See the [entry format](entries.md).

## Type probes

Use a typed fixture to show luau-lsp how to reach members through a real
instance. Configure the package mount as above. The fixture returns the
objects named in `roots`. The prelude binds the package and fixture modules.

```toml
[check]
probe = "on"

[probe]
fixture = "docs/probe.luau"
prelude = [
  'local RS = game:GetService("ReplicatedStorage")',
  "local MyLib = require(RS.Packages.MyLib)",
  "local Fixture = require(RS.Shared.ProbeFixture)",
]

[probe.roots]
Store = "Fixture.store"
```

Run `gloss probe` to inspect the computed types. Setting `[check] probe` to
`"on"` also compares them with the docs during `gloss check`.

- `fixture_path` changes the default `ReplicatedStorage/Shared/ProbeFixture`.
- `[probe.roots]` also accepts a list of expressions to probe several variants.
- `[probe.expr]` overrides the expression for one member.
- `[probe.display]` maps a readable type name to a fixture expression.
- `[probe.placeholders]` supplies type names used in docs. For example,
  `Store = { T = "typeof($root.Get())" }` binds `T` for members of `Store`.
- `summaries` under `[probe]` lists members whose docs summarize several real
  signatures. Their types are probed, but the summaries skip comparison.

## TypeScript declarations

List each package's hand-written roblox-ts declarations under `[dts]`. Then
`gloss check` compares their names and parameters with the Luau API, and
`gloss dts` writes their doc comments from the Luau docs.

```toml
[dts]
docs = "sync"

[[dts.packages]]
package = "mylib"
files = ["types/index.d.ts", "types/api.d.ts"]
names = { Store = "StoreApi" }
skip = ["Signal:Fire"]
```

- `package` names the package. Leave it out when the project has one.
- `files` are the declaration files, relative to the project root.
- A Luau container maps to the declaration with its name. The package root
  maps to what `export =` names, and a public path such as `MyLib.new().Store`
  is followed through the declared types. `names` maps the rest.
- `skip` leaves Luau names, and declarations such as `StoreApi.Extra`, out of
  every check.
- `docs = "sync"` makes each comment match the Luau summary. `"fill"` only
  adds comments where there are none. A package can set its own `docs`.

`gloss dts` prints the comment changes; `--write` applies them and `--check`
fails while any are due. It changes only comments and line breaks: a new
comment goes on its own line, other tags such as `@example` stay, and gloss
writes `@deprecated` from the Luau docs. When a member that needs a comment
shares its line with code before it, as in a one-line interface, its object
type is laid out one member per line, indented like the rest of the file.
Other declarations with code before them on their line, such as a second
`type` on one line, are skipped and listed. Members named `__` or tagged
`@hidden` or `@internal` are TypeScript-only and never reported.
