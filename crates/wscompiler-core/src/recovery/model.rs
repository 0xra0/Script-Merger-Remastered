//! Recovered source/module records ported from `Recovery/RecoveredModule.cs`.

use crate::ast::{Item, SourceFile};
use crate::script_blob::ScriptBlob;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecoveryRequirement {
    None,
    CompiledOutput,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryIssue {
    pub symbol: String,
    pub requirement: RecoveryRequirement,
    pub message: String,
}

impl RecoveryIssue {
    pub fn new(
        symbol: impl Into<String>,
        requirement: RecoveryRequirement,
        message: impl Into<String>,
    ) -> Self {
        Self {
            symbol: symbol.into(),
            requirement,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveredFile {
    pub path: String,
    pub text: String,
    pub declarations: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveredModule {
    pub identity: String,
    pub blob: ScriptBlob,
    pub files: Vec<RecoveredFile>,
    pub issues: Vec<RecoveryIssue>,
}

impl RecoveredModule {
    /// Unsupported content prevents safe merge adoption; compiled-output
    /// requirements alone do not make the source representation unsafe.
    pub fn can_merge(&self) -> bool {
        self.issues
            .iter()
            .all(|issue| issue.requirement != RecoveryRequirement::Unsupported)
    }

    pub fn requires_compilation(&self) -> bool {
        self.issues
            .iter()
            .any(|issue| issue.requirement == RecoveryRequirement::CompiledOutput)
    }

    pub fn sources(&self) -> Vec<SourceFile> {
        self.files
            .iter()
            .map(|file| SourceFile::new(file.path.clone(), file.declarations.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_issues_prevent_merge_but_compiled_defaults_do_not() {
        let mut module = RecoveredModule {
            identity: "test".into(),
            blob: ScriptBlob::default(),
            files: vec![],
            issues: vec![RecoveryIssue::new(
                "C.x",
                RecoveryRequirement::CompiledOutput,
                "binary default",
            )],
        };
        assert!(module.can_merge());
        assert!(module.requires_compilation());
        module.issues.push(RecoveryIssue::new(
            "C.y",
            RecoveryRequirement::Unsupported,
            "unsupported opcode",
        ));
        assert!(!module.can_merge());
    }
}
