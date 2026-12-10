//! Errors that stop the `example` check.

use std::fmt;
use std::path::PathBuf;

/// Why the `example` check could not run.
#[derive(Debug)]
#[non_exhaustive]
pub enum ExampleError {
    /// `ExampleMode::Run` is not implemented yet.
    RunNotImplemented,
    /// A setting in `[example]` cannot be used.
    Config {
        /// What is wrong.
        message: String,
        /// What to do about it.
        help: Option<String>,
    },
    /// A file or directory could not be read or written.
    Io {
        /// The file or directory.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The prelude does not parse.
    Prelude {
        /// The prelude file.
        path: PathBuf,
        /// The 1-based line of the first syntax error.
        line: usize,
        /// The parser's message.
        message: String,
    },
    /// The overlay file is not valid.
    Overlay {
        /// The overlay file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// An external tool could not be found.
    ToolNotFound {
        /// `luau-lsp` or `rojo`.
        tool: &'static str,
        /// The places that were searched, in order.
        searched: Vec<String>,
        /// What to do about it.
        help: String,
    },
    /// The Roblox definitions file could not be found.
    DefinitionsNotFound {
        /// The paths that were tried, in order.
        searched: Vec<PathBuf>,
    },
    /// The DataModel sourcemap could not be built.
    Sourcemap {
        /// What went wrong.
        message: String,
    },
    /// `luau-lsp analyze` could not be run, or failed without reporting diagnostics.
    Analyze {
        /// What went wrong.
        message: String,
    },
    /// The check itself failed: a bug in gloss, not in the guides.
    Internal {
        /// What went wrong.
        message: String,
    },
}

impl ExampleError {
    pub(crate) fn config(message: impl Into<String>, help: Option<String>) -> Self {
        ExampleError::Config {
            message: message.into(),
            help,
        }
    }

    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        ExampleError::Io {
            path: path.into(),
            source,
        }
    }
}

impl fmt::Display for ExampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExampleError::RunNotImplemented => write!(
                f,
                "example mode `run` is not implemented yet\n  help: use `typecheck` or `names`"
            ),
            ExampleError::Config { message, help } => {
                write!(f, "[example]: {message}")?;
                if let Some(help) = help {
                    write!(f, "\n  help: {help}")?;
                }
                Ok(())
            }
            ExampleError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            ExampleError::Prelude {
                path,
                line,
                message,
            } => write!(
                f,
                "{}:{line}: the example prelude does not parse: {message}",
                path.display()
            ),
            ExampleError::Overlay { path, message } => {
                write!(f, "{}: invalid example overlay: {message}", path.display())
            }
            ExampleError::ToolNotFound {
                tool,
                searched,
                help,
            } => {
                write!(
                    f,
                    "could not find `{tool}`; looked for {}",
                    searched.join(", ")
                )?;
                write!(f, "\n  help: {help}")
            }
            ExampleError::DefinitionsNotFound { searched } => {
                let list: Vec<String> = searched.iter().map(|p| p.display().to_string()).collect();
                write!(
                    f,
                    "could not find the Roblox definitions file; looked for {}",
                    list.join(", ")
                )?;
                write!(
                    f,
                    "\n  help: download the file for your luau-lsp version, for example \
                     `curl -L -o .cache/globalTypes.d.luau \
                     https://raw.githubusercontent.com/JohnnyMorganz/luau-lsp/1.70.1/scripts/globalTypes.d.luau`, \
                     or set `definitions` in [example]"
                )
            }
            ExampleError::Sourcemap { message } => {
                write!(f, "could not build the example sourcemap: {message}")
            }
            ExampleError::Analyze { message } => write!(f, "luau-lsp analyze failed: {message}"),
            ExampleError::Internal { message } => {
                write!(
                    f,
                    "the example check failed: {message} (this is a bug in gloss)"
                )
            }
        }
    }
}

impl std::error::Error for ExampleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ExampleError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
