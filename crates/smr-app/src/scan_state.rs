//! Shared scan state between the Mods and Conflicts screens: the scanned
//! `ModFileIndex` produced once on the Mods screen and reused everywhere.

use smr_engine::mod_file_index::{ModFileIndex, ScanProgress};

#[derive(Debug, Clone)]
pub struct ScanSummary {
    pub mod_count: usize,
    pub file_count: usize,
    pub conflict_count: usize,
    pub scripts_scanned: bool,
}

#[derive(Default)]
pub struct ScanState {
    pub index: Option<ModFileIndex>,
    pub summary: Option<ScanSummary>,
    pub progress: Option<ScanProgress>,
    pub error: Option<String>,
}

impl ScanState {
    pub fn conflict_files(&self) -> Vec<usize> {
        self.index
            .as_ref()
            .map(|index| index.conflicts())
            .unwrap_or_default()
    }
}
