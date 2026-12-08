use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::localization::{tr, trf};
use eframe::egui;
use smr_engine::CompilerRequest;
use wscompiler_cli::write_output;
use wscompiler_core::{CancellationToken, Diagnostic};

/// Interactive egui screen for the standalone WitcherScript compiler.
///
/// Compilation runs on a worker thread. The UI owns only the cancellation
/// token and receives an immutable result snapshot when the worker finishes.
#[derive(Default)]
pub struct CompilerScreen {
    scripts_directory: String,
    vanilla_directory: String,
    references: String,
    rtti_path: String,
    output_path: String,
    overwrite_existing: bool,
    running: bool,
    status: Option<String>,
    cancellation: Option<CancellationToken>,
    receiver: Option<Receiver<CompilerUiResult>>,
    result: Option<CompilerUiResult>,
}

struct CompilerUiResult {
    check_only: bool,
    success: bool,
    cancelled: bool,
    byte_count: usize,
    elapsed: Duration,
    output_path: Option<PathBuf>,
    output_error: Option<String>,
    diagnostics: Vec<Diagnostic>,
}

impl CompilerScreen {
    pub fn show(&mut self, ui: &mut egui::Ui, context: &egui::Context) {
        self.poll_worker(context);

        egui::ScrollArea::vertical()
            .id_salt("compiler_scroll")
            .show(ui, |ui| {
            ui.heading(tr("Shell", "WitcherScript compiler"));
            ui.label(tr(
                "Compiler",
                "Compile a project scripts folder into a native .rsblob file, or run the same pipeline without writing output.",
            ));
            ui.add_space(12.0);

            self.show_inputs(ui);
            ui.add_space(12.0);
            self.show_actions(ui, context);
            ui.add_space(10.0);
            self.show_status(ui);
            ui.add_space(12.0);
            self.show_result(ui);
        });
    }

    fn show_inputs(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(!self.running, |ui| {
            ui.group(|ui| {
                ui.heading(tr("Compiler", "Compilation inputs"));
                ui.add_space(6.0);
                egui::Grid::new("compiler_input_grid")
                    .num_columns(2)
                    .spacing([12.0, 9.0])
                    .show(ui, |ui| {
                        ui.label(tr("Compiler", "Project scripts directory"));
                        ui.add_sized(
                            [520.0, 28.0],
                            egui::TextEdit::singleline(&mut self.scripts_directory)
                                .hint_text(tr("Compiler", "Path to the mod's uncooked scripts directory")),
                        );
                        ui.end_row();

                        ui.label(tr("Compiler", "Vanilla scripts directory"));
                        ui.add_sized(
                            [520.0, 28.0],
                            egui::TextEdit::singleline(&mut self.vanilla_directory)
                                .hint_text(tr("Compiler", "Path to the game's vanilla scripts directory")),
                        );
                        ui.end_row();

                        ui.label(tr("Compiler", "RTTI file (optional)"));
                        ui.add_sized(
                            [520.0, 28.0],
                            egui::TextEdit::singleline(&mut self.rtti_path)
                                .hint_text(tr(
                                    "Compiler",
                                    "Leave empty to use the embedded native RTTI data",
                                )),
                        );
                        ui.end_row();

                        ui.label(tr("Compiler", "Output .rsblob"));
                        ui.add_sized(
                            [520.0, 28.0],
                            egui::TextEdit::singleline(&mut self.output_path)
                                .hint_text(tr("Compiler", "Required for Compile; not used by Check only")),
                        );
                        ui.end_row();
                    });

                ui.add_space(8.0);
                ui.label(tr(
                    "Compiler",
                    "Additional references (one path per line; folders, .ws files or .rsblob files):",
                ));
                ui.add(
                    egui::TextEdit::multiline(&mut self.references)
                        .desired_rows(3)
                        .desired_width(640.0)
                        .hint_text(tr("Compiler", "Optional dependency paths")),
                );
                ui.checkbox(
                    &mut self.overwrite_existing,
                    tr("Compiler", "Allow replacing an existing output file"),
                );
            });
        });
    }

    fn show_actions(&mut self, ui: &mut egui::Ui, context: &egui::Context) {
        let mut compile_clicked = false;
        let mut check_clicked = false;
        let mut cancel_clicked = false;

        ui.horizontal_wrapped(|ui| {
            compile_clicked = ui
                .add_enabled(
                    !self.running,
                    egui::Button::new(tr("Compiler", "Compile to .rsblob")),
                )
                .clicked();
            check_clicked = ui
                .add_enabled(
                    !self.running,
                    egui::Button::new(tr("Compiler", "Check only")),
                )
                .clicked();
            cancel_clicked = ui
                .add_enabled(self.running, egui::Button::new(tr("Compiler", "Cancel")))
                .clicked();
        });

        if compile_clicked {
            self.start(false);
        } else if check_clicked {
            self.start(true);
        } else if cancel_clicked {
            self.cancel();
        }

        if self.running {
            context.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn show_status(&self, ui: &mut egui::Ui) {
        if self.running {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr(
                    "Compiler",
                    "Compiler running in the background. The window remains responsive.",
                ));
            });
        }
        if let Some(status) = &self.status {
            ui.label(status.as_str());
        }
    }

    fn show_result(&self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else {
            return;
        };

        ui.group(|ui| {
            ui.heading(tr("Compiler", "Last run"));
            let (label, color) = if result.cancelled {
                (tr("Compiler", "Cancelled"), egui::Color32::YELLOW)
            } else if result.output_error.is_some() {
                (
                    tr("Compiler", "Output write failed"),
                    egui::Color32::LIGHT_RED,
                )
            } else if result.success {
                (
                    if result.check_only {
                        tr("Compiler", "Check passed")
                    } else {
                        tr("Compiler", "Compilation succeeded")
                    },
                    egui::Color32::LIGHT_GREEN,
                )
            } else {
                (
                    tr("Compiler", "Compilation failed"),
                    egui::Color32::LIGHT_RED,
                )
            };
            ui.colored_label(color, egui::RichText::new(label).strong());
            ui.label(trf(
                "Compiler",
                "Elapsed: {0}s",
                &[format!("{:.3}", result.elapsed.as_secs_f64())],
            ));
            if result.byte_count > 0 {
                ui.label(trf(
                    "Compiler",
                    "Generated blob size: {0} bytes",
                    &[result.byte_count.to_string()],
                ));
            }
            if let Some(path) = &result.output_path {
                ui.label(trf(
                    "Compiler",
                    "Output: {0}",
                    &[path.display().to_string()],
                ));
            }
            if let Some(error) = &result.output_error {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!("{}: {error}", tr("Compiler", "Output write failed")),
                );
            }

            let errors = result
                .diagnostics
                .iter()
                .filter(|item| item.severity == "error")
                .count();
            let warnings = result
                .diagnostics
                .iter()
                .filter(|item| item.severity == "warning")
                .count();
            ui.label(trf(
                "Compiler",
                "{0} error(s), {1} warning(s)",
                &[errors.to_string(), warnings.to_string()],
            ));

            ui.add_space(6.0);
            if result.diagnostics.is_empty() {
                ui.label(tr("Compiler", "No diagnostics."));
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("compiler_diagnostics")
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for diagnostic in &result.diagnostics {
                            let color = match diagnostic.severity.as_str() {
                                "error" => egui::Color32::LIGHT_RED,
                                "warning" => egui::Color32::YELLOW,
                                _ => ui.visuals().text_color(),
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.colored_label(color, diagnostic.severity.to_uppercase());
                                ui.label(egui::RichText::new(diagnostic.code.as_str()).strong());
                                if let Some(file) = &diagnostic.file {
                                    let location = if diagnostic.line > 0 {
                                        format!("{file}:{}", diagnostic.line)
                                    } else {
                                        file.clone()
                                    };
                                    ui.label(egui::RichText::new(location).weak());
                                }
                            });
                            ui.label(diagnostic.message.as_str());
                            ui.separator();
                        }
                    });
            }
        });
    }

    fn start(&mut self, check_only: bool) {
        self.result = None;
        let scripts_directory =
            match required_directory(&self.scripts_directory, &tr("Compiler", "Project scripts")) {
                Ok(path) => path,
                Err(message) => return self.set_validation_error(message),
            };
        let vanilla_directory =
            match required_directory(&self.vanilla_directory, &tr("Compiler", "Vanilla scripts")) {
                Ok(path) => path,
                Err(message) => return self.set_validation_error(message),
            };

        let references = self
            .references
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| PathBuf::from(line.trim_matches('"')))
            .collect::<Vec<_>>();
        if let Some(path) = references.iter().find(|path| !path.exists()) {
            return self.set_validation_error(trf(
                "Compiler",
                "Reference path does not exist: {0}",
                &[path.display().to_string()],
            ));
        }

        let rtti_path = if self.rtti_path.trim().is_empty() {
            None
        } else {
            let path = PathBuf::from(self.rtti_path.trim().trim_matches('"'));
            if !path.is_file() {
                return self.set_validation_error(trf(
                    "Compiler",
                    "RTTI file does not exist: {0}",
                    &[path.display().to_string()],
                ));
            }
            Some(path)
        };

        let output_path = if check_only {
            None
        } else {
            if self.output_path.trim().is_empty() {
                return self.set_validation_error(tr(
                    "Compiler",
                    "Specify an output .rsblob path before compiling.",
                ));
            }
            let path = PathBuf::from(self.output_path.trim().trim_matches('"'));
            if path.is_dir() {
                return self.set_validation_error(trf(
                    "Compiler",
                    "Output path is a directory: {0}",
                    &[path.display().to_string()],
                ));
            }
            if path.exists() && !self.overwrite_existing {
                return self.set_validation_error(trf(
                    "Compiler",
                    "Output already exists: {0}. Enable overwrite to replace it.",
                    &[path.display().to_string()],
                ));
            }
            Some(path)
        };

        let request = CompilerRequest {
            scripts_directory,
            vanilla_directory,
            references,
            rtti_path,
        };
        let cancellation = CancellationToken::new();
        let worker_cancellation = cancellation.clone();
        let overwrite = self.overwrite_existing;
        let (sender, receiver) = mpsc::channel();

        self.running = true;
        self.status = Some(if check_only {
            tr("Compiler", "Checking project scripts…")
        } else {
            tr("Compiler", "Compiling project scripts…")
        });
        self.result = None;
        self.cancellation = Some(cancellation);
        self.receiver = Some(receiver);

        thread::spawn(move || {
            let started = Instant::now();
            let compilation = request.compile(&worker_cancellation);
            let byte_count = compilation.blob.as_ref().map_or(0, Vec::len);
            let mut output_path_written = None;
            let mut output_error = None;

            let cancelled = worker_cancellation.is_cancelled()
                || compilation
                    .diagnostics
                    .iter()
                    .any(|item| item.code == "CANCEL");
            if compilation.success() && !check_only && !cancelled {
                match (output_path, compilation.blob.as_deref()) {
                    (Some(path), Some(bytes)) => match write_output(&path, bytes, overwrite) {
                        Ok(()) => output_path_written = Some(path),
                        Err(error) => output_error = Some(error.to_string()),
                    },
                    _ => {
                        output_error =
                            Some("Compiler succeeded without an output path or blob.".to_owned())
                    }
                }
            }

            let success = compilation.success() && output_error.is_none() && !cancelled;
            let message = CompilerUiResult {
                check_only,
                success,
                cancelled,
                byte_count,
                elapsed: started.elapsed(),
                output_path: output_path_written,
                output_error,
                diagnostics: compilation.diagnostics,
            };
            let _ = sender.send(message);
        });
    }

    fn cancel(&mut self) {
        if let Some(cancellation) = &self.cancellation {
            cancellation.cancel();
            self.status = Some(
                "Cancellation requested; waiting for the current compiler stage to stop…"
                    .to_owned(),
            );
        }
    }

    fn poll_worker(&mut self, context: &egui::Context) {
        let received = self.receiver.as_ref().map(|receiver| receiver.try_recv());
        match received {
            Some(Ok(result)) => {
                self.result = Some(result);
                self.running = false;
                self.cancellation = None;
                self.receiver = None;
                self.status = Some("Compiler run finished.".to_owned());
            }
            Some(Err(TryRecvError::Empty)) => {
                context.request_repaint_after(Duration::from_millis(100));
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.running = false;
                self.cancellation = None;
                self.receiver = None;
                self.status =
                    Some("Compiler worker stopped without returning a result.".to_owned());
            }
            None => {}
        }
    }

    fn set_validation_error(&mut self, message: String) {
        self.status = Some(message);
    }
}

fn required_directory(value: &str, label: &str) -> Result<PathBuf, String> {
    if value.trim().is_empty() {
        return Err(format!("Specify the {label} directory."));
    }
    let path = PathBuf::from(value.trim().trim_matches('"'));
    if !path.is_dir() {
        return Err(format!(
            "{label} directory does not exist: {}",
            path.display()
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_directory_rejects_blank_and_missing_paths() {
        assert!(required_directory("  ", "Project scripts").is_err());
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let missing = std::env::temp_dir().join(format!(
            "smr-missing-scripts-{}-{nonce}",
            std::process::id(),
        ));
        assert!(required_directory(&missing.to_string_lossy(), "Project scripts").is_err());
    }

    #[test]
    fn default_compiler_screen_is_idle() {
        let screen = CompilerScreen::default();
        assert!(!screen.running);
        assert!(screen.receiver.is_none());
        assert!(screen.cancellation.is_none());
        assert!(screen.result.is_none());
    }
}
