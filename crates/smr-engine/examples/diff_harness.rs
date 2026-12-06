//! Differential-validation harness for comparing the Rust engine with the C#
//! reference implementation.
//!
//! Build the C# reference first (`dotnet build -c Release`) and use
//! `scripts/diff-csharp-harness/Harness.cs` to produce reference outputs, then
//! run matching modes here:
//!
//! ```text
//! cargo run -p smr-engine --example diff_harness -- inventory-xml <in.xml> <out.xml>
//! cargo run -p smr-engine --example diff_harness -- discovery <modsDir> <configured> <inventory.xml>
//! cargo run -p smr-engine --example diff_harness -- baseline-entries <vanillaRoot>
//! ```
//!
//! Each mode prints one SHA-256 per line (or one relative path per line for
//! `discovery`) so outputs can be compared with the C# harness byte-for-byte.

use smr_engine::{
    describe_vanilla_baseline, find_unregistered_merge_outputs, merge_hash_file, MergeInputFile,
    MergeInventorySnapshot, VanillaBaseline,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02X}"));
    }
    text
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or_default();
    match mode {
        "inventory-xml" => {
            let bytes = std::fs::read(&args[2]).expect("read inventory");
            let snapshot = MergeInventorySnapshot::from_xml(&bytes).expect("parse inventory");
            let serialized = snapshot.to_xml().expect("serialize inventory");
            std::fs::write(&args[3], &serialized).expect("write inventory");
            println!("{}", sha256(&serialized));
        }
        "discovery" => {
            let mods = Path::new(&args[2]);
            let inventory = MergeInventorySnapshot::read(Path::new(&args[4]));
            let found =
                find_unregistered_merge_outputs(mods, &args[3], &inventory, None).expect("discovery");
            for output in found {
                let relative = output.path.strip_prefix(mods).expect("relative path");
                println!("{}", relative.to_string_lossy().replace('\\', "/"));
            }
        }
        "baseline-entries" => {
            let root = Path::new(&args[2]);
            let mods = root.parent().expect("parent").join("mods");
            let inputs = collect_scripts(root);
            let baseline = describe_vanilla_baseline(root, &inputs, &mods)
                .expect("describe")
                .expect("baseline");
            let VanillaBaseline {
                count, fingerprint, ..
            } = baseline;
            println!("{count}");
            println!("{fingerprint}");
        }
        other => {
            eprintln!("unknown mode: {other}");
            std::process::exit(2);
        }
    }
}

fn collect_scripts(root: &Path) -> Vec<MergeInputFile> {
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    let mut inputs = Vec::new();
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).expect("read dir") {
            let entry = entry.expect("entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|value| value.eq_ignore_ascii_case("ws")) {
                let hash = merge_hash_file(&path).expect("hash");
                inputs.push(MergeInputFile::new(
                    path.to_string_lossy().into_owned(),
                    hash,
                ));
            }
        }
    }
    inputs
}
