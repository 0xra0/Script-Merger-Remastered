//! Compiler problem record shared by parser and compiler stages.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileProblem {
    pub file: Option<String>,
    pub line: i32,
    pub text: String,
}

impl CompileProblem {
    pub fn new(file: Option<String>, line: i32, text: impl Into<String>) -> Self {
        Self {
            file,
            line,
            text: text.into(),
        }
    }
}

/// Compiler diagnostic record shared with the top-level compilation pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: String,
    pub code: String,
    pub file: Option<String>,
    pub line: i32,
    pub message: String,
}
