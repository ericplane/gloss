//! The docs folder: Markdown files under `docs/api` holding the long form of a package's docs.
//! [`parse`] and [`load_package`] read them into [`Entry`]s; the `render_*` functions and
//! [`TextEdit`]s write new entries and update existing files.

use std::ops::Range;

pub use gloss_doc::DocBlock;
pub use gloss_edit::TextEdit;

mod read;
mod write;

pub use read::{load_package, load_package_with, parse};
pub use write::{
    NewEntry, insert_block, insert_entry, remove_entries, remove_entry, render_entry, render_file, render_group, set_signature,
};

/// The info string of the block `sync` writes under a symbol heading: ```` ```luau signature ````.
pub const SIGNATURE_INFO: &str = "luau signature";

/// The group `sync` puts new stubs under; unlike other groups, it adds no tag to its entries.
pub const UNSORTED: &str = "Unsorted";

/// One Markdown file of the docs folder.
#[derive(Debug, Clone, Default)]
pub struct DocFile {
    /// Relative to the project root, `/` separators.
    pub path: String,
    /// Symbol entries, in file order.
    pub entries: Vec<Entry>,
    /// Headings that are not symbol headings (groups and plain sections), in file order.
    pub headings: Vec<Heading>,
    /// Problems with the file's structure, such as an unclosed code fence.
    pub problems: Vec<FileProblem>,
    /// The file's line break: `"\r\n"` when its first line break is CRLF, else `"\n"`.
    pub newline: &'static str,
}

/// A symbol heading (a heading whose whole text is one code span) and the text under it.
#[derive(Debug, Clone, Default)]
pub struct Entry {
    /// The code span's text, trimmed (`Signal:Connect`); resolved against the model like a doc link.
    pub symbol: String,
    /// Heading level, 1 to 6.
    pub level: u8,
    /// 1-based line of the heading.
    pub line: u32,
    /// 1-based last line of the entry, not counting blank lines at its end.
    pub end_line: u32,
    /// Bytes from the heading line through the line break ending `end_line`: what removal deletes.
    pub range: Range<usize>,
    /// The entry's group: the nearest preceding non-symbol heading of a lower level.
    pub group: Option<String>,
    /// The ```` ```luau signature ```` block under the heading, maybe after blank lines.
    pub signature: Option<SignatureBlock>,
    /// The review marker `sync` leaves under the signature block when the code changed.
    pub review: Option<ReviewMarker>,
    /// The prose and tag lines after the heading, signature and review marker, trimmed of blank
    /// lines: exactly `text[body_range]`, so it keeps the file's line breaks.
    pub body: String,
    /// 1-based line of the first line of `body`, or where it would start when it is empty.
    pub body_line: u32,
    /// Bytes of `body` in the file; when `body` is empty, an empty range where it would go.
    pub body_range: Range<usize>,
    /// `body` parsed with [`gloss_doc::parse_entry`], with file line numbers; a kind tag with no
    /// name (`@function`) takes the last segment of `symbol`.
    pub block: DocBlock,
}

impl Entry {
    /// True when the entry has no prose and no tags: a stub `sync` added, or one emptied.
    pub fn is_stub(&self) -> bool {
        self.block.description.trim().is_empty() && self.block.tags.is_empty()
    }
}

/// A ```` ```luau signature ```` block.
#[derive(Debug, Clone, Default)]
pub struct SignatureBlock {
    /// The code between the fences, without its final line break.
    pub text: String,
    /// 1-based line of the opening fence.
    pub line: u32,
    /// Bytes from the opening fence's line through the line break after the closing fence.
    pub range: Range<usize>,
}

/// `<!-- gloss: signature changed, was: OLD -->`, which `sync` leaves above an entry's prose.
#[derive(Debug, Clone, Default)]
pub struct ReviewMarker {
    /// The signature before the change.
    pub was: String,
    /// 1-based line of the marker.
    pub line: u32,
    /// Bytes of the marker's line(s), including the final line break.
    pub range: Range<usize>,
}

/// A heading that is not a symbol heading.
#[derive(Debug, Clone, Default)]
pub struct Heading {
    pub level: u8,
    /// The heading's text, trimmed, without the `#`s.
    pub text: String,
    /// 1-based line.
    pub line: u32,
    /// Bytes of the heading line, including its line break.
    pub range: Range<usize>,
}

/// A structural problem in a docs-folder file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileProblem {
    pub line: u32,
    pub message: String,
}

/// Where a project's docs folder is and how it is divided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The docs folder, relative to the project root, `/` separators: `docs/api`.
    pub api: String,
    /// True for a project of several packages, each with a subfolder of `api` named after it.
    pub per_package: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Layout { api: "docs/api".into(), per_package: false }
    }
}

impl Layout {
    /// The folder of one package's files, relative to the project root.
    pub fn package_dir(&self, package_short_name: &str) -> String {
        let api = self.api.trim_end_matches('/');
        if self.per_package { format!("{api}/{}", file_stem(package_short_name)) } else { api.to_owned() }
    }

    /// The file a container's entries go in when it has none yet: `<package dir>/<Container>.md`.
    pub fn container_file(&self, package_short_name: &str, container_id: &str) -> String {
        format!("{}/{}.md", self.package_dir(package_short_name), file_stem(container_id))
    }
}

/// A name made safe for a file name: `Server#2` is `Server-2`.
fn file_stem(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '#' => '-',
            c if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') => c,
            _ => '_',
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Layout;

    #[test]
    fn layout_paths() {
        let single = Layout::default();
        assert_eq!(single.container_file("signet", "Server"), "docs/api/Server.md");
        let multi = Layout { api: "docs/api/".into(), per_package: true };
        assert_eq!(multi.container_file("signet-guards", "Guards"), "docs/api/signet-guards/Guards.md");
        assert_eq!(multi.container_file("signet", "Server#2"), "docs/api/signet/Server-2.md");
    }
}
