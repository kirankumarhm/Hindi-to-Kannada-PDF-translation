mod backend;
mod settings;

use backend::{JobConfig, JobOutcome, PictureMode, Progress, SourceLanguage};
use eframe::egui;
use rfd::FileDialog;
use settings::AppSettings;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

enum WorkerMessage {
    Progress {
        page: u32,
        total: u32,
        detail: String,
    },
    Finished(Result<JobOutcome, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppView {
    Translate,
    Settings,
}

struct PdfDesktopApp {
    input_path: String,
    output_path: String,
    settings: AppSettings,
    settings_file: Option<PathBuf>,
    settings_notice: Option<String>,
    setup_report: Option<backend::SetupReport>,
    view: AppView,
    overwrite_output: bool,
    source_language: SourceLanguage,
    picture_mode: PictureMode,
    dpi: u32,
    font_size: f32,
    page: u32,
    total_pages: u32,
    status: String,
    logs: VecDeque<String>,
    receiver: Option<Receiver<WorkerMessage>>,
    cancel_flag: Option<Arc<AtomicBool>>,
    running: bool,
}

impl Default for PdfDesktopApp {
    fn default() -> Self {
        let (settings, settings_file, settings_notice) = match settings::config_file() {
            Ok(path) => match settings::load_from(&path) {
                Ok(settings) => (settings, Some(path), None),
                Err(error) => (AppSettings::default(), Some(path), Some(error)),
            },
            Err(error) => (AppSettings::default(), None, Some(error)),
        };
        let source_language = match settings.source_language.as_str() {
            "auto" => SourceLanguage::Auto,
            "en" => SourceLanguage::English,
            "sa" => SourceLanguage::Sanskrit,
            _ => SourceLanguage::Hindi,
        };
        let picture_mode = PictureMode::from_setting(&settings.picture_mode);
        let dpi = settings.ocr_dpi.clamp(150, 600);
        let font_size = settings.pdf_font_size.clamp(7.0, 36.0) as f32;
        let overwrite_output = settings.replace_existing_output;

        Self {
            input_path: String::new(),
            output_path: String::new(),
            settings,
            settings_file,
            settings_notice,
            setup_report: None,
            view: AppView::Translate,
            overwrite_output,
            source_language,
            picture_mode,
            dpi,
            font_size,
            page: 0,
            total_pages: 0,
            status: "Choose a PDF to begin".into(),
            logs: VecDeque::new(),
            receiver: None,
            cancel_flag: None,
            running: false,
        }
    }
}

impl PdfDesktopApp {
    fn sync_preferences(&mut self) {
        self.settings.source_language = match self.source_language {
            SourceLanguage::Auto => "auto",
            SourceLanguage::Hindi => "hi",
            SourceLanguage::English => "en",
            SourceLanguage::Sanskrit => "sa",
        }
        .into();
        self.settings.ocr_dpi = self.dpi;
        self.settings.picture_mode = self.picture_mode.as_setting().into();
        self.settings.pdf_font_size = f64::from(self.font_size);
        self.settings.replace_existing_output = self.overwrite_output;
    }

    fn save_settings(&mut self) {
        self.sync_preferences();
        let path = match self
            .settings_file
            .clone()
            .or_else(|| settings::config_file().ok())
        {
            Some(path) => path,
            None => {
                self.settings_notice = Some("Cannot determine a settings-file location".into());
                return;
            }
        };

        match settings::save_to(&path, &self.settings) {
            Ok(()) => {
                self.settings_file = Some(path.clone());
                self.settings_notice = Some(format!("Settings saved to {}", path.display()));
            }
            Err(error) => self.settings_notice = Some(error),
        }
    }

    fn check_setup(&mut self) {
        let report = backend::check_setup(&self.settings);
        self.status = if report.errors.is_empty() {
            "Local setup is ready".into()
        } else {
            format!("{} setup issue(s) need attention", report.errors.len())
        };
        self.setup_report = Some(report);
    }

    fn add_log(&mut self, line: String) {
        if !line.trim().is_empty() {
            self.logs.push_back(line);
            while self.logs.len() > 160 {
                self.logs.pop_front();
            }
        }
    }

    fn choose_input(&mut self) {
        if let Some(path) = FileDialog::new()
            .add_filter("PDF document", &["pdf"])
            .pick_file()
        {
            self.input_path = path.display().to_string();
            if self.output_path.trim().is_empty() {
                self.output_path = suggested_output_path(&path).display().to_string();
            }
            self.status = "PDF selected".into();
        }
    }

    fn choose_output(&mut self) {
        let suggested_name = PathBuf::from(&self.output_path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("kannada-translation.pdf")
            .to_string();

        if let Some(path) = FileDialog::new()
            .add_filter("PDF document", &["pdf"])
            .set_file_name(suggested_name)
            .save_file()
        {
            self.output_path = path.display().to_string();
        }
    }

    fn start_job(&mut self) {
        self.sync_preferences();
        let input = PathBuf::from(self.input_path.trim());
        let output = PathBuf::from(self.output_path.trim());
        if !input.is_file() {
            self.status = "Select an existing PDF file".into();
            return;
        }
        if output.as_os_str().is_empty()
            || !output
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            self.status = "Choose an output filename ending in .pdf".into();
            return;
        }
        if output.exists() && !self.overwrite_output {
            self.status =
                "Output already exists. Enable replacement or choose another filename.".into();
            return;
        }

        let setup_report = backend::check_setup(&self.settings);
        if !setup_report.errors.is_empty() {
            self.setup_report = Some(setup_report);
            self.view = AppView::Settings;
            self.status = "Setup needs attention before translation".into();
            return;
        }
        self.save_settings();

        let (sender, receiver) = mpsc::channel();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel_flag);
        let config = JobConfig {
            input,
            output,
            settings: self.settings.clone(),
            language: self.source_language,
            fallback_language: if self.settings.auto_fallback_language == "sa" {
                SourceLanguage::Sanskrit
            } else {
                SourceLanguage::Hindi
            },
            picture_mode: self.picture_mode,
            dpi: self.dpi,
            font_size: f64::from(self.font_size),
            overwrite_output: self.overwrite_output,
        };

        self.page = 0;
        self.total_pages = 0;
        self.logs.clear();
        self.status = "Starting local translation".into();
        self.running = true;
        self.cancel_flag = Some(cancel_flag);
        self.receiver = Some(receiver);

        let spawned = thread::Builder::new()
            .name("kannada-pdf-job".into())
            .spawn(move || {
                run_translation(config, sender, worker_cancel);
            });
        if let Err(error) = spawned {
            self.running = false;
            self.cancel_flag = None;
            self.receiver = None;
            self.status = format!("Could not start translation worker: {error}");
        }
    }

    fn poll_worker(&mut self) {
        let messages: Vec<WorkerMessage> = self
            .receiver
            .as_ref()
            .map(|receiver| receiver.try_iter().collect())
            .unwrap_or_default();

        for message in messages {
            match message {
                WorkerMessage::Progress {
                    page,
                    total,
                    detail,
                } => {
                    if detail.starts_with("Completed page ") {
                        self.add_log(detail.clone());
                    }
                    self.page = page;
                    self.total_pages = total;
                    self.status = detail;
                }
                WorkerMessage::Finished(Ok(JobOutcome::Completed)) => {
                    self.running = false;
                    self.cancel_flag = None;
                    self.status = "Translation completed".into();
                    self.add_log("Kannada PDF was created successfully.".into());
                }
                WorkerMessage::Finished(Ok(JobOutcome::Cancelled)) => {
                    self.running = false;
                    self.cancel_flag = None;
                    self.status =
                        "Cancelled. Run again to resume from saved page checkpoints.".into();
                    self.add_log(
                        "Job cancelled; completed page translations were retained.".into(),
                    );
                }
                WorkerMessage::Finished(Err(error)) => {
                    self.running = false;
                    self.cancel_flag = None;
                    self.status = format!("Translation failed: {error}");
                    self.add_log(error);
                }
            }
        }
    }

    fn cancel_job(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
            self.status = "Stopping translation...".into();
        }
    }

    fn show_translate(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("job-config")
            .resizable(false)
            .default_size(370.0)
            .show(ui, |ui| {
                ui.add_space(12.0);
                ui.heading("Translation job");
                ui.add_space(12.0);

                ui.add_enabled_ui(!self.running, |ui| {
                    ui.label("SOURCE LANGUAGE");
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut self.source_language,
                            SourceLanguage::Auto,
                            "Auto",
                        );
                        ui.selectable_value(&mut self.source_language, SourceLanguage::Hindi, "Hindi");
                        ui.selectable_value(&mut self.source_language, SourceLanguage::English, "English");
                        ui.selectable_value(&mut self.source_language, SourceLanguage::Sanskrit, "Sanskrit");
                    });
                    if self.source_language == SourceLanguage::Auto {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Ambiguous Devanagari fallback");
                            ui.selectable_value(
                                &mut self.settings.auto_fallback_language,
                                "hi".into(),
                                "Hindi",
                            );
                            ui.selectable_value(
                                &mut self.settings.auto_fallback_language,
                                "sa".into(),
                                "Sanskrit",
                            );
                        });
                    }

                    ui.add_space(12.0);
                    ui.label("PICTURES");
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut self.picture_mode,
                            PictureMode::TextOnly,
                            "Text only",
                        );
                        ui.selectable_value(
                            &mut self.picture_mode,
                            PictureMode::PreserveOriginals,
                            "Keep originals",
                        );
                        ui.selectable_value(
                            &mut self.picture_mode,
                            PictureMode::EnhanceOriginals,
                            "Enhance / replace",
                        );
                        ui.selectable_value(
                            &mut self.picture_mode,
                            PictureMode::ComicOverlay,
                            "Comic bubbles",
                        );
                    });

                    ui.add_space(12.0);
                    ui.label(format!("OCR resolution · {} DPI", self.dpi));
                    ui.add(egui::Slider::new(&mut self.dpi, 150..=600).step_by(50.0));
                    ui.label(format!("PDF text size · {:.0} pt", self.font_size));
                    ui.add(egui::Slider::new(&mut self.font_size, 7.0..=36.0).step_by(1.0));

                    ui.add_space(12.0);
                    ui.label("SOURCE PDF");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.input_path).hint_text("PDF file path"));
                        if ui.button("Select").clicked() {
                            self.choose_input();
                        }
                    });

                    ui.add_space(8.0);
                    ui.label("KANNADA OUTPUT");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.output_path).hint_text("Output PDF path"));
                        if ui.button("Save as").clicked() {
                            self.choose_output();
                        }
                    });

                    ui.checkbox(&mut self.overwrite_output, "Replace existing output");
                });

                ui.add_space(12.0);
                let picture_hint = match self.picture_mode {
                    PictureMode::TextOnly => {
                        "Scanned and image-heavy pages use local OCR. Output is a clean Kannada text PDF; source artwork is not preserved."
                    }
                    PictureMode::PreserveOriginals => {
                        "Preserves book covers and inline illustrations alongside Kannada text. Full-page scanned text pages are still OCR'd and translated."
                    }
                    PictureMode::EnhanceOriginals => {
                        "Preserves covers and inline illustrations and runs the configured enhancer CLI/script (falling back to originals if unset or failing)."
                    }
                    PictureMode::ComicOverlay => {
                        "Keeps full comic artwork intact, erases speech-bubble/caption text, and overlays Kannada. Uses the optional Vision LLM from Setup (or local Tesseract TSV + IndicTrans2 offline)."
                    }
                };
                ui.label(picture_hint);
                ui.add_space(14.0);
                if self.running {
                    if ui.button("Cancel job").clicked() {
                        self.cancel_job();
                    }
                } else if ui
                    .add_enabled(!self.input_path.trim().is_empty(), egui::Button::new("Translate PDF"))
                    .clicked()
                {
                    self.start_job();
                }
            });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.heading("Job status");
                ui.separator();
                ui.label(&self.status);
            });

            if self.total_pages > 0 {
                let fraction = self.page as f32 / self.total_pages as f32;
                ui.add_space(8.0);
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
                ui.label(format!("Page {} of {}", self.page, self.total_pages));
            } else if self.running {
                ui.add_space(8.0);
                ui.add(egui::ProgressBar::new(0.0).animate(true));
            }

            ui.add_space(18.0);
            ui.horizontal(|ui| {
                ui.heading("Recent events");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("{} entries", self.logs.len()));
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if self.logs.is_empty() {
                        ui.weak("No job events yet");
                    }
                    for line in &self.logs {
                        ui.monospace(line);
                    }
                });
        });
    }

    fn show_settings(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(10.0);
                    ui.heading("Application setup");
                    ui.label("Configure local models, working storage, and document tools.");
                    if let Some(path) = &self.settings_file {
                        ui.weak(format!("Settings file · {}", path.display()));
                    }
                    if let Some(notice) = &self.settings_notice {
                        ui.colored_label(egui::Color32::from_rgb(155, 95, 25), notice);
                    }

                    ui.add_space(18.0);
                    ui.heading("Models and storage");
                    ui.separator();
                    ui.add_enabled_ui(!self.running, |ui| {
                        ui.label("IndicTrans2 model directory");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.settings.model_root).desired_width(520.0));
                            if ui.button("Browse").clicked() {
                                if let Some(path) = FileDialog::new().pick_folder() {
                                    self.settings.model_root = path.display().to_string();
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.label("Checkpoint and temporary work directory");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.settings.work_root).desired_width(520.0));
                            if ui.button("Browse").clicked() {
                                if let Some(path) = FileDialog::new().pick_folder() {
                                    self.settings.work_root = path.display().to_string();
                                }
                            }
                        });
                    });

                    ui.add_space(18.0);
                    ui.heading("Local tools");
                    ui.separator();
                    ui.add_enabled_ui(!self.running, |ui| {
                        tool_setting_row(ui, "PDF info", &mut self.settings.tools.pdfinfo);
                        tool_setting_row(ui, "PDF images", &mut self.settings.tools.pdfimages);
                        tool_setting_row(ui, "PDF text", &mut self.settings.tools.pdftotext);
                        tool_setting_row(ui, "PDF render", &mut self.settings.tools.pdftoppm);
                        tool_setting_row(ui, "Tesseract OCR", &mut self.settings.tools.tesseract);
                        tool_setting_row(
                            ui,
                            "Image enhancer",
                            &mut self.settings.image_enhancer,
                        );
                    });
                    ui.weak("Use an executable name from PATH or browse to its full path. Hindi and English Tesseract data are checked too. Optional Image enhancer is called as: <enhancer> <input.png> <output.png>.");

                    ui.add_space(14.0);
                    ui.heading("Comic Vision LLM (optional)");
                    ui.separator();
                    ui.add_enabled_ui(!self.running, |ui| {
                        ui.label("Vision API URL (leave empty for Gemini)");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.vision_api_url)
                                .desired_width(520.0)
                                .hint_text("https://generativelanguage.googleapis.com/... or http://localhost:11434/v1/chat/completions"),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("Model");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.settings.vision_model)
                                    .desired_width(240.0),
                            );
                            ui.add_space(10.0);
                            ui.label("API key env var");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.settings.vision_api_key_env)
                                    .desired_width(180.0),
                            );
                        });
                    });
                    ui.weak("Stores only the environment variable name (never the secret key). When unset and URL is empty, Comic bubbles mode falls back to offline Tesseract TSV + IndicTrans2.");

                    ui.add_space(14.0);
                    ui.label("CTranslate2 is linked when this app is built. Set CT2_INSTALL for a non-standard native install, or let CMake find a system install.");

                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!self.running, egui::Button::new("Check setup")).clicked() {
                            self.check_setup();
                        }
                        if ui.add_enabled(!self.running, egui::Button::new("Save settings")).clicked() {
                            self.save_settings();
                        }
                    });

                    if let Some(report) = &self.setup_report {
                        ui.add_space(14.0);
                        if report.errors.is_empty() {
                            ui.colored_label(egui::Color32::from_rgb(28, 125, 92), "Setup ready");
                        } else {
                            ui.colored_label(egui::Color32::from_rgb(170, 63, 48), "Setup needs attention");
                        }
                        for check in &report.checks {
                            ui.colored_label(egui::Color32::from_rgb(28, 125, 92), format!("✓  {check}"));
                        }
                        for error in &report.errors {
                            ui.colored_label(egui::Color32::from_rgb(170, 63, 48), format!("!  {error}"));
                        }
                        for warning in &report.warnings {
                            ui.colored_label(egui::Color32::from_rgb(155, 95, 25), format!("△  {warning}"));
                        }
                    }
                });
        });
    }
}

impl Drop for PdfDesktopApp {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl eframe::App for PdfDesktopApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_worker();
        let ctx = ui.ctx().clone();
        if self.running {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        egui::Panel::top("header").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.heading("Kannada PDF Studio");
                    ui.label("ON-DEVICE PDF WORKSPACE");
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.colored_label(egui::Color32::from_rgb(28, 125, 92), "●  LOCAL");
                    ui.separator();
                    ui.selectable_value(&mut self.view, AppView::Settings, "Setup");
                    ui.selectable_value(&mut self.view, AppView::Translate, "Translate");
                });
            });
        });

        match self.view {
            AppView::Translate => self.show_translate(ui),
            AppView::Settings => self.show_settings(ui),
        }

        let dropped_file = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .first()
                .map(|file| file.path().to_path_buf())
        });
        if let Some(path) = dropped_file {
            if !self.running
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                self.input_path = path.display().to_string();
                if self.output_path.trim().is_empty() {
                    self.output_path = suggested_output_path(&path).display().to_string();
                }
                self.status = "PDF selected".into();
            }
        }
    }
}

fn tool_setting_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([105.0, 24.0], egui::Label::new(label));
        ui.add(egui::TextEdit::singleline(value).desired_width(440.0));
        if ui.button("Browse").clicked() {
            if let Some(path) = FileDialog::new().pick_file() {
                *value = path.display().to_string();
            }
        }
    });
}

fn suggested_output_path(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("document");
    input.with_file_name(format!("{stem}-kannada.pdf"))
}

fn run_translation(config: JobConfig, sender: Sender<WorkerMessage>, cancel_flag: Arc<AtomicBool>) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        backend::translate_pdf(config, &cancel_flag, |progress: Progress| {
            let _ = sender.send(WorkerMessage::Progress {
                page: progress.page,
                total: progress.total,
                detail: progress.detail,
            });
        })
    }))
    .unwrap_or_else(|_| {
        Err(
            "Translation worker stopped unexpectedly; completed page checkpoints are preserved"
                .into(),
        )
    });
    let _ = sender.send(WorkerMessage::Finished(result));
}

fn configure_runtime_env() {
    #[cfg(target_os = "macos")]
    {
        if std::env::var_os("PANGOCAIRO_BACKEND").is_none() {
            std::env::set_var("PANGOCAIRO_BACKEND", "fc");
        }
        let current = std::env::var("PATH").unwrap_or_default();
        let mut parts: Vec<&str> = current.split(':').filter(|s| !s.is_empty()).collect();
        for extra in ["/opt/homebrew/bin", "/usr/local/bin"] {
            if !parts.contains(&extra) && Path::new(extra).is_dir() {
                parts.push(extra);
            }
        }
        std::env::set_var("PATH", parts.join(":"));
    }
}

fn main() -> eframe::Result {
    configure_runtime_env();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([900.0, 640.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Kannada PDF Studio",
        options,
        Box::new(|creation_context| {
            let mut visuals = egui::Visuals::light();
            visuals.selection.bg_fill = egui::Color32::from_rgb(31, 116, 92);
            visuals.selection.stroke.color = egui::Color32::WHITE;
            visuals.widgets.active.bg_fill = egui::Color32::from_rgb(35, 122, 96);
            visuals.hyperlink_color = egui::Color32::from_rgb(26, 108, 86);
            creation_context.egui_ctx.set_visuals(visuals);
            Ok(Box::<PdfDesktopApp>::default())
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::suggested_output_path;
    use std::path::Path;

    #[test]
    fn suggests_kannada_output_next_to_source() {
        assert_eq!(
            suggested_output_path(Path::new("/tmp/book.pdf")),
            Path::new("/tmp/book-kannada.pdf")
        );
    }
}
