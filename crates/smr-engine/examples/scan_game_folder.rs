//! Scan a real game installation and print the index summary.
//!
//! Usage: `cargo run -p smr-engine --example scan_game_folder -- <game-root> [--bundles]`
//!
//! The game root is the folder that contains `content`, `Mods` and `DLC`.

use smr_engine::game_paths::GamePaths;
use smr_engine::mod_file_categories::category;
use smr_engine::mod_file_index::{ModFileIndex, ScanSettings};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(game_root) = args.next() else {
        eprintln!("usage: scan_game_folder <game-root> [--bundles]");
        std::process::exit(2);
    };
    let check_bundles = args.any(|arg| arg == "--bundles");

    let game = GamePaths::from_parts(Some(&game_root), None, None);
    let settings = ScanSettings {
        check_scripts: true,
        check_bundles,
        ..ScanSettings::default()
    };

    let started = std::time::Instant::now();
    let mut index = ModFileIndex::default();
    index.build(
        &game,
        &settings,
        &[],
        Some(&|progress| {
            eprintln!(
                "[{:>3}%] {}{}",
                progress.percent,
                progress.phase,
                progress
                    .detail
                    .as_deref()
                    .map(|detail| format!(": {detail}"))
                    .unwrap_or_default()
            );
        }),
    );

    let mut by_category: Vec<(String, usize)> = Vec::new();
    for file in &index.files {
        let name = category(file.category()).display_name().to_owned();
        match by_category.iter_mut().find(|(entry, _)| *entry == name) {
            Some((_, count)) => *count += 1,
            None => by_category.push((name, 1)),
        }
    }
    by_category.sort();

    println!("game root: {game_root}");
    println!("elapsed: {:.2?}", started.elapsed());
    println!("mods scanned: {}", index.mod_count);
    println!("script files: {}", index.script_count);
    println!("rsblob files: {}", index.blob_count);
    println!("bundles: {}", index.bundle_count);
    println!("bundled xml resources: {}", index.xml_count);
    println!("parsed xml definitions: {}", index.xml_definition_count);
    println!(
        "xml override warnings: {}",
        index.xml_override_warnings.len()
    );
    println!("indexed records: {}", index.files.len());
    println!("conflicting records: {}", index.conflicts().len());
    println!(
        "cache hits/misses: {}/{}",
        index.bundle_cache_hit_count, index.bundle_cache_miss_count
    );
    println!("blob warnings: {}", index.blob_warnings.len());
    println!(
        "script symbol warnings: {}",
        index.script_symbol_warnings.len()
    );
    println!("loose script symbols: {}", index.loose_script_symbol_count);
    println!("blob symbols: {}", index.blob_symbol_count);
    println!(
        "rsblob cache hits/misses: {}/{}",
        index.rsblob_cache_hit_count, index.rsblob_cache_miss_count
    );
    println!("records by category:");
    for (name, count) in by_category {
        println!("  {name}: {count}");
    }
    for warning in index.blob_warnings.iter().take(5) {
        println!("warning: {warning}");
    }
    for conflict in index.conflicts() {
        let file = &index.files[conflict];
        println!(
            "conflict: {} [{} mods]",
            file.relative_path,
            file.mods.len()
        );
        for provider in file.mods.iter().take(4) {
            println!("  provided by: {}", provider.name);
        }
    }
}
