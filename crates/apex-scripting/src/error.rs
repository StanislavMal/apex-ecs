//! The error type of the scripting engine.

use thiserror::Error;

/// An error of loading or compiling a Lua script, or of choosing the active one.
///
/// Errors raised while a script runs are logged rather than returned: a failing Lua system does not
/// stop the frame.
#[derive(Debug, Error)]
pub enum ScriptError {
    /// A script does not compile (a Lua syntax error), or its sandbox environment could not be
    /// created.
    #[error("Failed to compile script '{name}': {source}")]
    Compile {
        /// The script's name: its file stem, or the name given to `load_script_str`.
        name:   String,
        /// The Lua error.
        #[source]
        source: mlua::Error,
    },

    /// The Lua VM failed to store or fetch a compiled script or its environment while the script was
    /// loaded.
    #[error("Failed to run script '{name}': {source}")]
    Runtime {
        /// The script's name.
        name:   String,
        /// The Lua error.
        #[source]
        source: mlua::Error,
    },

    /// `set_active` named a script that is not loaded. Holds the name.
    #[error("Script '{0}' not found")]
    NotFound(String),

    /// The scripts directory could not be listed, or a script file could not be read.
    #[error("Failed to read file '{path}': {source}")]
    Io {
        /// The path that could not be read.
        path:   String,
        /// The I/O error.
        #[source]
        source: std::io::Error,
    },

    /// A file watcher error. No function of this crate returns it at present: a watcher that cannot
    /// be set up is logged as a warning.
    #[error("File watcher error: {0}")]
    Watcher(String),

    /// `load_scripts` was called on an engine made without a scripts directory
    /// (`ScriptEngine::new` rather than `ScriptEngine::with_dir`).
    #[error("Scripts directory is not set")]
    NoScriptDir,
}

impl ScriptError {
    /// A [`ScriptError::Compile`] for the script `name`.
    pub fn compile(name: impl Into<String>, e: mlua::Error) -> Self {
        Self::Compile { name: name.into(), source: e }
    }

    /// A [`ScriptError::Runtime`] for the script `name`.
    pub fn runtime(name: impl Into<String>, e: mlua::Error) -> Self {
        Self::Runtime { name: name.into(), source: e }
    }

    /// A [`ScriptError::Io`] for `path`.
    pub fn io(path: impl Into<String>, e: std::io::Error) -> Self {
        Self::Io { path: path.into(), source: e }
    }
}
