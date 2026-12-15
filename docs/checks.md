# Checks

Set any rule below to `allow`, `warn` or `deny` in `[check]`. Allowed findings
are hidden. Warnings are reported. Denied findings fail the check.

| Rule | Default | Finds |
| --- | --- | --- |
| `missing-docs` | warn | A public symbol has no description. |
| `param-mismatch` | warn | A documented parameter disagrees with the code. |
| `return-mismatch` | warn | A documented return disagrees with the code. |
| `redundant-tag` | allow | A tag repeats the declaration. |
| `stale-signature` | warn | An entry has an old signature or review marker. |
| `orphan-doc` | deny | Docs refer to a missing symbol or container. |
| `duplicate-doc` | deny | A symbol has two full doc comments. |
| `conflict` | deny | Source and Markdown both fully document a symbol. |
| `broken-link` | deny | A symbol, page, heading or file link has no target. |
| `unknown-member` | warn | Guide code uses an unexported package member. |
| `example` | warn | A guide code block fails its check. |
| `untyped-export` | allow | A public function has an unannotated parameter. |
| `parse-error` | deny | A source file could not be parsed. |
| `doc-syntax` | warn | A doc comment is malformed. |
| `field-line` | allow | A field is described on a Moonwave `.field` line. |
| `probe-mismatch` | warn | The docs disagree with the computed type. |
| `probe-imprecise` | allow | Docs loosen a type or refine an open type. |
| `probe-param-name` | warn | A parameter name differs at the same position. |
| `probe-missing` | warn | The computed type lacks a documented member. |
| `dts-missing` | warn | A public Luau member, type or field has no TypeScript declaration. |
| `dts-unknown` | warn | A TypeScript declaration has a member or field that Luau lacks. |
| `dts-param-name` | warn | A TypeScript parameter is named differently, unless TypeScript reserves the Luau name, such as `default`. |
| `dts-docs` | warn | A TypeScript doc comment differs from the Luau docs. |

The `probe-` rules run when probes are enabled, and the `dts-` rules when
gloss.toml has a `[dts]` table. See [configuration] for coverage thresholds,
baselines, guide example modes, probe setup and declaration files.

Where the code types a member `any`, or `string` for a set of string literals,
to stay under the type solver's limits, write the real type in the docs. gloss
shows it, and the checks accept it, as long as it agrees with the code
everywhere else.

With `field-line = "warn"`, `gloss fix --rule field-line` moves Moonwave
`.field` descriptions onto the fields as `---` comments, which luau-lsp shows
on hover.

[configuration]: configuration.md
