//! How a model suggests what follows at the cursor.

use serde::{Deserialize, Serialize};

/// The longest text before the cursor and after it that a model gets, in UTF-8 bytes.
pub const BEFORE_BYTES: usize = 6 * 1024;
pub const AFTER_BYTES: usize = 2 * 1024;

/// The model for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SuggestionSettings {
    pub enabled: bool,
    /// The ID of its provider.
    pub provider: String,
    pub model: String,
    pub way: SuggestionWay,
}

/// How the model is asked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionWay {
    /// By the name of the model.
    #[default]
    Auto,
    /// It gets the text on both sides of the cursor and writes what is between them.
    Middle,
    /// It gets a message that asks for that.
    Chat,
}

/// Suggestions are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggesting {
    /// Nano uses the same server. While it works there, a frontend asks for no suggestions: they
    /// would hold up each other.
    pub shares_server: bool,
}

/// What a model made of a short example.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriedSuggestion {
    pub text: String,
    pub millis: u64,
    /// Never [`SuggestionWay::Auto`].
    pub way: SuggestionWay,
}
