//! Fehler der Ausgabe (Renderer, DeckLink).

/// Fehler der Ausgabe – Programme wandeln ihn in ihren eigenen Fehlertyp um (`From`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputError {
    /// Ausgabe/Gerät/Renderer meldet einen Fehler (Text für Anwender und Log).
    Engine(String),
}

impl std::fmt::Display for OutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OutputError::Engine(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for OutputError {}

/// Ergebnis mit [`OutputError`].
pub type OutputResult<T> = Result<T, OutputError>;
