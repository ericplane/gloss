# gloss

**Check and generate docs for Luau packages from the public API in your code.**

gloss reads the entry module, exported types and annotations. Moonwave comments
work as they are, or you can keep a one-line `---` summary in the source and
write the longer docs in Markdown.

- **Find gaps.** See which public functions and types need a description,
  which tags disagree with the code and which links lead nowhere.
- **Check guide examples.** Catch a guide that calls a missing member, or use
  luau-lsp to type-check its Luau code blocks.
- **Publish where readers are.** Generate API pages for Astro Starlight,
  GitHub Markdown or the pesde registry.
- **Review API changes.** Commit a snapshot of public names and signatures to
  see what changed in a pull request.

## Install

With [Rokit](https://github.com/rojo-rbx/rokit):

```sh
rokit add ericplane/gloss
```

Download a Windows, macOS or Linux zip from the
[releases](https://github.com/ericplane/gloss/releases), or build with Cargo:

```sh
cargo install --locked --git https://github.com/ericplane/gloss gloss-cli
```

## Quick start

From the root of your Luau package, write a starter `gloss.toml` and check the
docs:

```sh
gloss init
gloss check
```

`gloss init` lists the packages it finds in your manifests. If it finds none,
set `entry` under `[package]` to the module your users require. To write the
API as Markdown pages, add an output and run `gloss emit`:

```toml
[output.markdown]
dir = "reference"
```

In CI, `gloss emit --check` fails while the pages are out of date.

## Commands

```sh
gloss init                 # Create a starter gloss.toml.
gloss check                # Report missing docs, mismatched tags and bad links.
gloss emit                 # Write pages for the configured outputs.
gloss build                # Print the docs model as JSON.
gloss probe                # Ask luau-lsp for the types of API members.
gloss api                  # Compare public signatures with the saved snapshot.
gloss pack --out dist/pack # Write a publishable source copy with short docs.
gloss slim                 # Preview removal of tags that repeat the code.
gloss fix                  # Preview fixes for findings from check.
gloss sync                 # Update signature blocks and add missing entries.
gloss eject Server         # Move a class's long docs into Markdown.
gloss inline Server        # Move its Markdown entries back into source.
```

`slim`, `fix`, `sync`, `eject`, `inline` and `api` show a diff by default.
Add `--write` to apply it.

## Coming from Moonwave

Keep your `--[=[ ]=]` blocks and `---` comments. Run `gloss check` to find
undocumented exports, then `gloss slim` to see which tags the code already
supplies. To use a Starlight site, point `[output.starlight]` at its content
directory and run `gloss emit` before the site build.

## Reference

- [Checks and default levels](docs/checks.md)
- [Project settings, guide examples and type probes](docs/configuration.md)
- [Site output and publishing](docs/output.md)
- [Writing docs-folder entries](docs/entries.md)

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

CI runs both on every pull request with the lockfile enforced. Pushing a
`vX.Y.Z` tag drafts a release. The steps are at the top of the
[release workflow](.github/workflows/release.yml).

## License

[Apache-2.0](LICENSE)
