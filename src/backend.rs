use crate::settings::AppSettings;
use sha2::{Digest, Sha256};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

unsafe extern "C" {
    fn standalone_engine_create(model_root: *const c_char, error: *mut *mut c_char) -> *mut c_void;
    fn standalone_translate(
        handle: *mut c_void,
        input: *const c_char,
        source_language: *const c_char,
        error: *mut *mut c_char,
    ) -> *mut c_char;
    fn standalone_engine_destroy(handle: *mut c_void);
    fn standalone_free_string(value: *mut c_char);
    fn standalone_pdf_create(
        path: *const c_char,
        font_size: f64,
        error: *mut *mut c_char,
    ) -> *mut c_void;
    fn standalone_pdf_add_page(
        handle: *mut c_void,
        text: *const c_char,
        error: *mut *mut c_char,
    ) -> c_int;
    fn standalone_pdf_add_image_page(
        handle: *mut c_void,
        png_path: *const c_char,
        error: *mut *mut c_char,
    ) -> c_int;
    fn standalone_pdf_add_page_with_images(
        handle: *mut c_void,
        text: *const c_char,
        image_paths: *const *const c_char,
        image_count: c_int,
        error: *mut *mut c_char,
    ) -> c_int;
    fn standalone_pdf_finish(handle: *mut c_void, error: *mut *mut c_char) -> c_int;
    fn standalone_pdf_destroy(handle: *mut c_void);
    fn standalone_free_error(error: *mut c_char);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceLanguage {
    Auto,
    Hindi,
    English,
    Sanskrit,
}

impl SourceLanguage {
    fn tesseract_code(self) -> &'static str {
        match self {
            Self::Auto => "hin+eng",
            Self::Hindi => "hin+eng",
            Self::English => "eng+hin",
            Self::Sanskrit => "hin+eng",
        }
    }

    fn model_code(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Hindi => Some("hin_Deva"),
            Self::English => Some("eng_Latn"),
            Self::Sanskrit => Some("san_Deva"),
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Hindi => "hi",
            Self::English => "en",
            Self::Sanskrit => "sa",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Hindi => "Hindi",
            Self::English => "English",
            Self::Sanskrit => "Sanskrit",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureMode {
    TextOnly,
    PreserveOriginals,
    EnhanceOriginals,
}

impl PictureMode {
    pub fn from_setting(value: &str) -> Self {
        match value {
            "text_only" => Self::TextOnly,
            "enhance_originals" => Self::EnhanceOriginals,
            _ => Self::PreserveOriginals,
        }
    }

    pub fn as_setting(self) -> &'static str {
        match self {
            Self::TextOnly => "text_only",
            Self::PreserveOriginals => "preserve_originals",
            Self::EnhanceOriginals => "enhance_originals",
        }
    }
}

#[derive(Clone, Debug)]
pub struct JobConfig {
    pub input: PathBuf,
    pub output: PathBuf,
    pub settings: AppSettings,
    pub language: SourceLanguage,
    pub fallback_language: SourceLanguage,
    pub picture_mode: PictureMode,
    pub dpi: u32,
    pub font_size: f64,
    pub overwrite_output: bool,
}

#[derive(Clone, Debug)]
pub struct Progress {
    pub page: u32,
    pub total: u32,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobOutcome {
    Completed,
    Cancelled,
}

#[derive(Clone, Debug, Default)]
pub struct SetupReport {
    pub checks: Vec<String>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn check_setup(settings: &AppSettings) -> SetupReport {
    let mut report = SetupReport::default();
    let model_root = Path::new(&settings.model_root);
    if settings.model_root.trim().is_empty() {
        report
            .errors
            .push("Choose the IndicTrans2 model directory".into());
    } else {
        for required in [
            "indic-en-int8/model.bin",
            "indic-en-int8/vocab/model.SRC",
            "indic-en-int8/source_vocabulary.txt",
            "en-indic-int8/model.bin",
            "en-indic-int8/vocab/model.SRC",
        ] {
            if !model_root.join(required).is_file() {
                report.errors.push(format!(
                    "Missing model asset: {}",
                    model_root.join(required).display()
                ));
            }
        }
        let vocabulary = model_root.join("indic-en-int8/source_vocabulary.txt");
        if vocabulary.is_file() {
            match fs::read_to_string(vocabulary) {
                Ok(tags) if tags.lines().any(|tag| tag.trim() == "san_Deva") => {}
                Ok(_) => report.errors.push(
                    "Indic-to-English vocabulary does not contain Sanskrit tag san_Deva".into(),
                ),
                Err(error) => report.errors.push(format!(
                    "Cannot inspect Indic-to-English language vocabulary: {error}"
                )),
            }
        }
        if report.errors.is_empty() {
            report.checks.push("IndicTrans2 model files found".into());
        }
    }

    let work_root = Path::new(&settings.work_root);
    if settings.work_root.trim().is_empty() {
        report
            .errors
            .push("Choose a work directory for checkpoints".into());
    } else if let Err(error) = check_writable_directory(work_root) {
        report.errors.push(error);
    } else {
        report.checks.push("Work directory is writable".into());
    }

    for (name, path) in [
        ("pdfinfo", &settings.tools.pdfinfo),
        ("pdfimages", &settings.tools.pdfimages),
        ("pdftotext", &settings.tools.pdftotext),
        ("pdftoppm", &settings.tools.pdftoppm),
    ] {
        if let Err(error) = check_program(path, "-v") {
            report.errors.push(format!("{name}: {error}"));
        } else {
            report.checks.push(format!("{name} is available"));
        }
    }

    match Command::new(&settings.tools.tesseract)
        .arg("--list-langs")
        .output()
    {
        Ok(output) if output.status.success() => {
            let languages = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            for language in ["eng", "hin"] {
                if !languages.lines().any(|line| line.trim() == language) {
                    report
                        .errors
                        .push(format!("Tesseract language data is missing: {language}"));
                }
            }
            if !languages.lines().any(|line| line.trim() == "san") {
                report.warnings.push(
                    "Tesseract 'san' data is absent; scanned Sanskrit will use Hindi OCR as a Devanagari fallback.".into(),
                );
            }
            if report.errors.is_empty() {
                report
                    .checks
                    .push("Tesseract and Hindi/English OCR data are available".into());
            }
        }
        Ok(output) => report.errors.push(format!(
            "Tesseract language check failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Err(error) => report
            .errors
            .push(format!("Tesseract is unavailable: {error}")),
    }

    if PictureMode::from_setting(&settings.picture_mode) == PictureMode::EnhanceOriginals
        && settings.image_enhancer.trim().is_empty()
    {
        report.warnings.push(
            "No image enhancer command is configured; extracted pictures will be kept as originals.".into(),
        );
    }

    report
}

fn check_program(program: &str, version_argument: &str) -> Result<(), String> {
    if program.trim().is_empty() {
        return Err("executable path is empty".into());
    }
    let output = Command::new(program)
        .arg(version_argument)
        .output()
        .map_err(|error| format!("cannot run '{program}': {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("'{program}' returned {}", output.status))
    }
}

fn check_writable_directory(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|error| format!("Cannot create work directory {}: {error}", path.display()))?;
    let probe = path.join(format!(".write-check-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|error| format!("Work directory {} is not writable: {error}", path.display()))?;
    use std::io::Write;
    file.write_all(b"ok")
        .map_err(|error| format!("Cannot write to work directory {}: {error}", path.display()))?;
    drop(file);
    fs::remove_file(probe)
        .map_err(|error| format!("Cannot clean work-directory check file: {error}"))
}

struct TranslationEngine {
    handle: *mut c_void,
}

impl TranslationEngine {
    fn new(model_root: &Path) -> Result<Self, String> {
        let model_root = CString::new(
            model_root
                .to_str()
                .ok_or("Model directory path is not valid UTF-8")?,
        )
        .map_err(|_| "Model directory path contains a NUL byte")?;
        let mut error = std::ptr::null_mut();
        let handle = unsafe { standalone_engine_create(model_root.as_ptr(), &mut error) };
        if handle.is_null() {
            return Err(unsafe { take_native_error(error) });
        }
        Ok(Self { handle })
    }

    fn translate(&self, input: &str, language: SourceLanguage) -> Result<String, String> {
        let model_code = language
            .model_code()
            .ok_or("Auto language must be resolved before model translation")?;
        let input = input.trim();
        if input.is_empty() {
            return Err("Translation input is empty".into());
        }
        let input = CString::new(input.replace('\0', " "))
            .map_err(|_| "Translation input contains an invalid NUL byte")?;
        let source_language =
            CString::new(model_code).map_err(|_| "Invalid translation source-language tag")?;
        let mut error = std::ptr::null_mut();
        let output = unsafe {
            standalone_translate(
                self.handle,
                input.as_ptr(),
                source_language.as_ptr(),
                &mut error,
            )
        };
        if output.is_null() {
            return Err(unsafe { take_native_error(error) });
        }
        let value = unsafe { CStr::from_ptr(output).to_string_lossy().into_owned() };
        unsafe { standalone_free_string(output) };
        Ok(value)
    }
}

impl Drop for TranslationEngine {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { standalone_engine_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

struct PdfWriter {
    handle: *mut c_void,
    finished: bool,
}

impl PdfWriter {
    fn create(path: &Path, font_size: f64) -> Result<Self, String> {
        let path = CString::new(path.to_str().ok_or("Output path is not valid UTF-8")?)
            .map_err(|_| "Output path contains a NUL byte")?;
        let mut error = std::ptr::null_mut();
        let handle = unsafe { standalone_pdf_create(path.as_ptr(), font_size, &mut error) };
        if handle.is_null() {
            return Err(unsafe { take_native_error(error) });
        }
        Ok(Self {
            handle,
            finished: false,
        })
    }

    fn add_page(&mut self, text: &str) -> Result<(), String> {
        let text = CString::new(text.replace('\0', " "))
            .map_err(|_| "Translated page contains an invalid NUL byte")?;
        let mut error = std::ptr::null_mut();
        let status = unsafe { standalone_pdf_add_page(self.handle, text.as_ptr(), &mut error) };
        if status != 0 {
            return Err(unsafe { take_native_error(error) });
        }
        Ok(())
    }

    fn add_image_page(&mut self, png_path: &Path) -> Result<(), String> {
        let path = CString::new(
            png_path
                .to_str()
                .ok_or("Image path is not valid UTF-8")?,
        )
        .map_err(|_| "Image path contains a NUL byte")?;
        let mut error = std::ptr::null_mut();
        let status = unsafe { standalone_pdf_add_image_page(self.handle, path.as_ptr(), &mut error) };
        if status != 0 {
            return Err(unsafe { take_native_error(error) });
        }
        Ok(())
    }

    fn add_page_with_images(&mut self, text: &str, image_paths: &[PathBuf]) -> Result<(), String> {
        if image_paths.is_empty() {
            return self.add_page(text);
        }
        let text = CString::new(text.replace('\0', " "))
            .map_err(|_| "Translated page contains an invalid NUL byte")?;
        let c_paths: Vec<CString> = image_paths
            .iter()
            .map(|p| {
                let s = p.to_str().ok_or("Image path is not valid UTF-8")?;
                CString::new(s).map_err(|_| "Image path contains a NUL byte".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let ptrs: Vec<*const c_char> = c_paths.iter().map(|s| s.as_ptr()).collect();
        let mut error = std::ptr::null_mut();
        let status = unsafe {
            standalone_pdf_add_page_with_images(
                self.handle,
                text.as_ptr(),
                ptrs.as_ptr(),
                ptrs.len() as c_int,
                &mut error,
            )
        };
        if status != 0 {
            return Err(unsafe { take_native_error(error) });
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), String> {
        if self.finished {
            return Ok(());
        }
        let mut error = std::ptr::null_mut();
        let status = unsafe { standalone_pdf_finish(self.handle, &mut error) };
        if status != 0 {
            return Err(unsafe { take_native_error(error) });
        }
        self.finished = true;
        Ok(())
    }
}

impl Drop for PdfWriter {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { standalone_pdf_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

unsafe fn take_native_error(error: *mut c_char) -> String {
    if error.is_null() {
        return "Native operation failed without an error message".into();
    }
    let message = CStr::from_ptr(error).to_string_lossy().into_owned();
    standalone_free_error(error);
    message
}

pub fn translate_pdf<F>(
    config: JobConfig,
    cancel: &AtomicBool,
    mut report: F,
) -> Result<JobOutcome, String>
where
    F: FnMut(Progress),
{
    if !(150..=600).contains(&config.dpi) {
        return Err("OCR resolution must be between 150 and 600 DPI".into());
    }
    if !(7.0..=36.0).contains(&config.font_size) {
        return Err("PDF font size must be between 7 and 36 points".into());
    }

    let input = fs::canonicalize(&config.input)
        .map_err(|error| format!("Cannot open source PDF: {error}"))?;
    if !input.is_file() {
        return Err("Source path is not a file".into());
    }
    if config
        .output
        .extension()
        .and_then(|extension| extension.to_str())
        .is_none_or(|extension| !extension.eq_ignore_ascii_case("pdf"))
    {
        return Err("Output filename must end in .pdf".into());
    }

    let output_parent = config
        .output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(output_parent)
        .map_err(|error| format!("Cannot create output directory: {error}"))?;
    let output_parent = fs::canonicalize(output_parent)
        .map_err(|error| format!("Cannot resolve output directory: {error}"))?;
    check_writable_directory(&output_parent).map_err(|error| {
        format!(
            "Output directory is not writable (for example, a read-only or NTFS drive). Choose a writable folder on your Mac. Details: {error}"
        )
    })?;
    let output_name = config
        .output
        .file_name()
        .ok_or("Output path must include a filename")?;
    let output = output_parent.join(output_name);
    if input == output {
        return Err("Input and output paths must be different".into());
    }

    if settings_model_root_empty(&config.settings) {
        return Err("Choose the IndicTrans2 model directory in Settings".into());
    }
    if config.settings.work_root.trim().is_empty() {
        return Err("Choose a checkpoint work directory in Settings".into());
    }
    if output.exists() && !config.overwrite_output {
        return Err(
            "Output already exists. Enable Replace existing output or choose another filename."
                .into(),
        );
    }

    let source_hash = sha256_file(&input)?;
    let descriptor = format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        input.display(),
        source_hash,
        config.settings.model_root,
        config.language.code(),
        config.fallback_language.code(),
        config.dpi,
        config.font_size.to_bits(),
        config.settings.tools.tesseract,
        output.display()
    );
    let job_id = format!("job-{:x}", Sha256::digest(descriptor.as_bytes()));

    let work_root = PathBuf::from(&config.settings.work_root);
    let job_dir = work_root.join(&job_id);
    fs::create_dir_all(&job_dir)
        .map_err(|error| format!("Cannot create work directory: {error}"))?;
    let manifest = job_dir.join("manifest.txt");
    if manifest.is_file() {
        let stored = fs::read_to_string(&manifest)
            .map_err(|error| format!("Cannot read checkpoint manifest: {error}"))?;
        if stored != descriptor {
            return Err("Checkpoint identity collision; choose a different work directory".into());
        }
    } else {
        fs::write(&manifest, descriptor)
            .map_err(|error| format!("Cannot write checkpoint manifest: {error}"))?;
    }

    let (page_count, page_size) = pdf_info(&input, &config.settings.tools.pdfinfo)?;
    let image_meta = pdf_image_list(&input, page_count, &config.settings.tools.pdfimages)?;
    let image_counts = count_images_per_page(&image_meta, page_count);
    let repeated_objects = find_repeated_small_objects(&image_meta, page_size);
    report(Progress {
        page: 0,
        total: page_count,
        detail: "Loading local translation models".into(),
    });
    let engine = TranslationEngine::new(Path::new(&config.settings.model_root))?;

    let output_temp = output_parent.join(format!(".{job_id}.partial.pdf"));
    let _ = fs::remove_file(&output_temp);

    let result = (|| -> Result<JobOutcome, String> {
        let mut writer = PdfWriter::create(&output_temp, config.font_size)?;
        for page in 1..=page_count {
            if cancel.load(Ordering::Relaxed) {
                return Ok(JobOutcome::Cancelled);
            }
            let cache = job_dir.join(format!("page-{page:08}.kn.txt"));
            report(Progress {
                page: page - 1,
                total: page_count,
                detail: format!("Reading page {page} of {page_count}"),
            });

            let has_images = image_counts
                .get((page - 1) as usize)
                .copied()
                .unwrap_or_default()
                > 0;
            let digital_text = if !cache.is_file() || config.picture_mode != PictureMode::TextOnly {
                extract_digital_text(&input, page, &config.settings.tools.pdftotext)?
            } else {
                String::new()
            };
            let has_digital_source = matches_source_language(&digital_text, config.language);

            let (kept_images, is_full_cover_page) = if config.picture_mode != PictureMode::TextOnly
                && has_images
            {
                let page_images = extract_preserved_page_images(
                    &input,
                    page,
                    &image_meta,
                    page_size,
                    &repeated_objects,
                    &job_dir,
                    &config.settings.tools.pdfimages,
                    config.picture_mode,
                    config.settings.image_enhancer.trim(),
                    &mut report,
                    page_count,
                );
                match page_images {
                    Ok(res) => res,
                    Err(error) => {
                        report(Progress {
                            page: page - 1,
                            total: page_count,
                            detail: format!("Page {page}: skipping pictures ({error})"),
                        });
                        (Vec::new(), false)
                    }
                }
            } else {
                (Vec::new(), false)
            };

            if is_full_cover_page && kept_images.len() == 1 && !has_digital_source {
                writer
                    .add_image_page(&kept_images[0])
                    .map_err(|error| format!("Could not write cover page {page}: {error}"))?;
                report(Progress {
                    page,
                    total: page_count,
                    detail: format!("Completed page {page} of {page_count} (preserved cover)"),
                });
                continue;
            }

            let translated = if cache.is_file() {
                fs::read_to_string(&cache)
                    .map_err(|error| format!("Cannot read page {page} checkpoint: {error}"))?
            } else {
                let source_text =
                    if has_images || !has_digital_source {
                        match ocr_page(
                            &input,
                            page,
                            config.dpi,
                            config.language,
                            &job_dir,
                            &config.settings.tools.pdftoppm,
                            &config.settings.tools.tesseract,
                        ) {
                            Ok(text) if matches_source_language(&text, config.language) => text,
                            Ok(_) | Err(_) if has_digital_source => digital_text,
                            Ok(_) => String::new(),
                            Err(error) => return Err(error),
                        }
                    } else {
                        digital_text
                    };

                let value = if source_text.trim().is_empty() {
                    format!("ಈ ಪುಟದಲ್ಲಿ ಓದಲು ಸಾಧ್ಯವಾದ ಪಠ್ಯ ಸಿಗಲಿಲ್ಲ. ಮೂಲ PDF ನ ಪುಟ {page} ಅನ್ನು ಕೈಯಾರೆ ಪರಿಶೀಲಿಸಿ.")
                } else {
                    let detected_language = if config.language == SourceLanguage::Auto {
                        detect_source_language(&source_text, config.fallback_language)
                    } else {
                        config.language
                    };
                    if config.language == SourceLanguage::Auto {
                        report(Progress {
                            page: page - 1,
                            total: page_count,
                            detail: format!("Page {page}: detected {}", detected_language.name()),
                        });
                    }
                    engine
                        .translate(&source_text, detected_language)
                        .map_err(|error| format!("Translation failed on page {page}: {error}"))?
                };
                write_checkpoint(&cache, &value)?;
                value
            };

            let formatted = clean_kannada_spacing(&translated);
            if kept_images.is_empty() {
                writer
                    .add_page(&formatted)
                    .map_err(|error| format!("Could not write translated page {page}: {error}"))?;
            } else {
                writer
                    .add_page_with_images(&formatted, &kept_images)
                    .map_err(|error| format!("Could not write translated page {page}: {error}"))?;
            }
            let image_note = if kept_images.is_empty() {
                String::new()
            } else {
                format!(" ({} picture(s))", kept_images.len())
            };
            report(Progress {
                page,
                total: page_count,
                detail: format!("Completed page {page} of {page_count}{image_note}"),
            });
        }

        if cancel.load(Ordering::Relaxed) {
            return Ok(JobOutcome::Cancelled);
        }
        writer.finish()?;
        drop(writer);
        validate_output_pdf(&output_temp, &config.settings.tools.pdfinfo)?;
        if output.exists() && !config.overwrite_output {
            return Err("Output file appeared during translation; refusing to overwrite it".into());
        }
        fs::rename(&output_temp, &output)
            .map_err(|error| format!("Cannot finalize output PDF: {error}"))?;
        Ok(JobOutcome::Completed)
    })();

    if !matches!(result, Ok(JobOutcome::Completed)) {
        let _ = fs::remove_file(&output_temp);
    }
    result
}

fn write_checkpoint(path: &Path, text: &str) -> Result<(), String> {
    let temporary = path.with_extension("kn.tmp");
    fs::write(&temporary, text)
        .map_err(|error| format!("Cannot write page checkpoint: {error}"))?;
    fs::rename(&temporary, path)
        .map_err(|error| format!("Cannot finalize page checkpoint: {error}"))
}

fn settings_model_root_empty(settings: &AppSettings) -> bool {
    settings.model_root.trim().is_empty()
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path)
        .map_err(|error| format!("Cannot open PDF for checkpoint hashing: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("Cannot hash source PDF: {error}"))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[derive(Clone, Debug)]
struct PdfImageMeta {
    page: u32,
    is_mask: bool,
    width: u32,
    height: u32,
    color: String,
    object_id: Option<u32>,
    x_ppi: f64,
    y_ppi: f64,
}

impl PdfImageMeta {
    fn is_grayscale(&self) -> bool {
        matches!(self.color.as_str(), "gray" | "mono")
    }

    fn area_ratio(&self, page_size: (f64, f64)) -> f64 {
        if self.x_ppi <= 0.0 || self.y_ppi <= 0.0 || page_size.0 <= 0.0 || page_size.1 <= 0.0 {
            return 0.0;
        }
        let img_w_pts = (self.width as f64 / self.x_ppi) * 72.0;
        let img_h_pts = (self.height as f64 / self.y_ppi) * 72.0;
        (img_w_pts * img_h_pts) / (page_size.0 * page_size.1)
    }
}

fn pdf_info(path: &Path, pdfinfo: &str) -> Result<(u32, (f64, f64)), String> {
    let output = Command::new(pdfinfo)
        .arg(path)
        .output()
        .map_err(|error| format!("Cannot run pdfinfo: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "pdfinfo failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let pages = stdout
        .lines()
        .find_map(|line| {
            line.strip_prefix("Pages:")
                .and_then(|value| value.trim().parse().ok())
        })
        .filter(|count: &u32| *count > 0)
        .ok_or_else(|| "Could not determine a nonzero PDF page count".to_string())?;
    let page_size = stdout
        .lines()
        .find_map(|line| {
            let rest = line.strip_prefix("Page size:")?.trim();
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() >= 3 && parts[1] == "x" {
                let w: f64 = parts[0].parse().ok()?;
                let h: f64 = parts[2].parse().ok()?;
                Some((w, h))
            } else {
                None
            }
        })
        .unwrap_or((595.276, 841.890));
    Ok((pages, page_size))
}

fn pdf_page_count(path: &Path, pdfinfo: &str) -> Result<u32, String> {
    pdf_info(path, pdfinfo).map(|(pages, _)| pages)
}

fn pdf_image_list(
    path: &Path,
    page_count: u32,
    pdfimages: &str,
) -> Result<Vec<PdfImageMeta>, String> {
    let mut entries = Vec::new();
    let mut child = Command::new(pdfimages)
        .arg("-list")
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Cannot run pdfimages: {error}"))?;
    let stdout = child.stdout.take().ok_or("Cannot read pdfimages output")?;
    for line in BufReader::new(stdout).lines().flatten() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 14 {
            continue;
        }
        let Ok(page) = fields[0].parse::<u32>() else {
            continue;
        };
        if !(1..=page_count).contains(&page) {
            continue;
        }
        let kind = fields[2];
        if !matches!(kind, "image" | "mask" | "smask" | "stencil") {
            continue;
        }
        let width = fields[3].parse::<u32>().unwrap_or(0);
        let height = fields[4].parse::<u32>().unwrap_or(0);
        let color = fields[5].to_ascii_lowercase();
        let object_id = fields[10].parse::<u32>().ok();
        let x_ppi = fields[12].parse::<f64>().unwrap_or(0.0);
        let y_ppi = fields[13].parse::<f64>().unwrap_or(0.0);
        entries.push(PdfImageMeta {
            page,
            is_mask: kind != "image",
            width,
            height,
            color,
            object_id,
            x_ppi,
            y_ppi,
        });
    }
    let status = child
        .wait()
        .map_err(|error| format!("Cannot wait for pdfimages: {error}"))?;
    if !status.success() {
        return Err("pdfimages could not inspect the source PDF".into());
    }
    Ok(entries)
}

fn count_images_per_page(entries: &[PdfImageMeta], page_count: u32) -> Vec<usize> {
    let mut counts = vec![0; page_count as usize];
    for entry in entries {
        if !entry.is_mask && (1..=page_count).contains(&entry.page) {
            counts[(entry.page - 1) as usize] += 1;
        }
    }
    counts
}

fn find_repeated_small_objects(
    entries: &[PdfImageMeta],
    page_size: (f64, f64),
) -> std::collections::HashSet<u32> {
    let mut page_sets: std::collections::HashMap<u32, std::collections::HashSet<u32>> =
        std::collections::HashMap::new();
    for entry in entries {
        if entry.is_mask || entry.area_ratio(page_size) >= 0.25 {
            continue;
        }
        if let Some(obj_id) = entry.object_id {
            page_sets.entry(obj_id).or_default().insert(entry.page);
        }
    }
    page_sets
        .into_iter()
        .filter(|(_, pages)| pages.len() > 2)
        .map(|(obj_id, _)| obj_id)
        .collect()
}

fn should_preserve_image(
    meta: &PdfImageMeta,
    page_size: (f64, f64),
    repeated_objects: &std::collections::HashSet<u32>,
) -> (bool, bool) {
    if meta.is_mask {
        return (false, false);
    }
    if meta.width < 120 || meta.height < 120 {
        return (false, false);
    }
    if let Some(obj_id) = meta.object_id {
        if repeated_objects.contains(&obj_id) {
            return (false, false);
        }
    }
    let ratio = meta.area_ratio(page_size);
    let is_full_page = ratio >= 0.70;
    if is_full_page {
        return (meta.page == 1 && !meta.is_grayscale(), meta.page == 1 && !meta.is_grayscale());
    }
    (true, false)
}

#[allow(clippy::too_many_arguments)]
fn extract_preserved_page_images<F>(
    pdf: &Path,
    page: u32,
    all_meta: &[PdfImageMeta],
    page_size: (f64, f64),
    repeated_objects: &std::collections::HashSet<u32>,
    job_dir: &Path,
    pdfimages: &str,
    picture_mode: PictureMode,
    enhancer: &str,
    report: &mut F,
    page_count: u32,
) -> Result<(Vec<PathBuf>, bool), String>
where
    F: FnMut(Progress),
{
    let page_meta: Vec<&PdfImageMeta> = all_meta.iter().filter(|m| m.page == page).collect();
    let decisions: Vec<(bool, bool)> = page_meta
        .iter()
        .map(|m| should_preserve_image(m, page_size, repeated_objects))
        .collect();
    if !decisions.iter().any(|(keep, _)| *keep) {
        return Ok((Vec::new(), false));
    }

    let page_img_dir = job_dir.join("images").join(format!("page-{page:08}"));
    fs::create_dir_all(&page_img_dir)
        .map_err(|error| format!("Cannot create image cache directory: {error}"))?;
    let prefix = page_img_dir.join("raw");
    let manifest_path = page_img_dir.join("kept.txt");

    let mut kept_paths: Vec<PathBuf> = if manifest_path.is_file() {
        let cached: Vec<PathBuf> = fs::read_to_string(&manifest_path)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        cached
    } else {
        let page_text = page.to_string();
        let output = Command::new(pdfimages)
            .args(["-png", "-f", &page_text, "-l", &page_text])
            .arg(pdf)
            .arg(&prefix)
            .output()
            .map_err(|error| format!("Cannot extract images on page {page}: {error}"))?;
        if !output.status.success() {
            return Err(format!("pdfimages -png failed on page {page}"));
        }

        let mut extracted: Vec<PathBuf> = fs::read_dir(&page_img_dir)
            .map_err(|error| format!("Cannot read extracted image directory: {error}"))?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("raw-") && n.ends_with(".png"))
            })
            .collect();
        extracted.sort();

        let mut kept = Vec::new();
        for (idx, path) in extracted.into_iter().enumerate() {
            let keep = decisions.get(idx).is_some_and(|(k, _)| *k);
            if keep {
                let target = page_img_dir.join(format!("img-{idx:03}.png"));
                let _ = fs::remove_file(&target);
                fs::rename(&path, &target)
                    .map_err(|error| format!("Cannot store extracted image: {error}"))?;
                kept.push(target);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
        let manifest_content = kept
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let _ = fs::write(&manifest_path, manifest_content);
        kept
    };

    if picture_mode == PictureMode::EnhanceOriginals && !enhancer.is_empty() {
        for path in &mut kept_paths {
            let enhanced = path.with_file_name(format!(
                "{}.enhanced.png",
                path.file_stem().and_then(|s| s.to_str()).unwrap_or("img")
            ));
            if enhanced.is_file() {
                *path = enhanced;
                continue;
            }
            let status = Command::new(enhancer).arg(&*path).arg(&enhanced).status();
            match status {
                Ok(s) if s.success() && enhanced.is_file() => {
                    *path = enhanced;
                }
                Ok(s) => {
                    let _ = fs::remove_file(&enhanced);
                    report(Progress {
                        page: page - 1,
                        total: page_count,
                        detail: format!(
                            "Page {page}: enhancer exited with {s}; keeping original image"
                        ),
                    });
                }
                Err(error) => {
                    let _ = fs::remove_file(&enhanced);
                    report(Progress {
                        page: page - 1,
                        total: page_count,
                        detail: format!(
                            "Page {page}: enhancer failed ({error}); keeping original image"
                        ),
                    });
                }
            }
        }
    }

    let is_cover = kept_paths.len() == 1
        && decisions.iter().any(|(keep, cover)| *keep && *cover)
        && page == 1;
    Ok((kept_paths, is_cover))
}

fn clean_kannada_spacing(text: &str) -> String {
    let mut paragraphs = Vec::new();
    for raw_para in text.replace("\r\n", "\n").split("\n\n") {
        let mut lines = Vec::new();
        for line in raw_para.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let chars: Vec<char> = trimmed.chars().collect();
            let mut out = String::with_capacity(trimmed.len());
            let mut i = 0;
            while i < chars.len() {
                let ch = chars[i];
                if ch == ' ' || ch == '\t' {
                    // Collapse runs of horizontal whitespace.
                    while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
                        i += 1;
                    }
                    let next = chars.get(i).copied();
                    let prev = out.chars().last();
                    if matches!(next, Some(',' | '.' | ';' | ':' | '?' | '!' | ')' | ']')) {
                        continue;
                    }
                    if matches!(prev, Some('(' | '[')) {
                        continue;
                    }
                    if !out.is_empty() && next.is_some() {
                        out.push(' ');
                    }
                    continue;
                }
                out.push(ch);
                i += 1;
            }
            if !out.is_empty() {
                lines.push(out);
            }
        }
        if !lines.is_empty() {
            paragraphs.push(lines.join("\n"));
        }
    }
    paragraphs.join("\n\n")
}

fn extract_digital_text(path: &Path, page: u32, pdftotext: &str) -> Result<String, String> {
    let page_text = page.to_string();
    let output = Command::new(pdftotext)
        .args([
            "-f", &page_text, "-l", &page_text, "-enc", "UTF-8", "-nopgbrk",
        ])
        .arg(path)
        .arg("-")
        .output()
        .map_err(|error| format!("Cannot run pdftotext on page {page}: {error}"))?;
    if !output.status.success() {
        return Err(format!("pdftotext failed on page {page}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn ocr_page(
    pdf: &Path,
    page: u32,
    dpi: u32,
    language: SourceLanguage,
    work_dir: &Path,
    pdftoppm: &str,
    tesseract: &str,
) -> Result<String, String> {
    let prefix = work_dir.join(format!("ocr-{page:08}"));
    let image = prefix.with_extension("png");
    let page_text = page.to_string();
    let render = Command::new(pdftoppm)
        .args(["-f", &page_text, "-l", &page_text, "-png", "-singlefile"])
        .arg("-r")
        .arg(dpi.to_string())
        .arg(pdf)
        .arg(&prefix)
        .output()
        .map_err(|error| format!("Cannot render PDF page {page}: {error}"))?;
    if !render.status.success() || !image.is_file() {
        return Err(format!("Could not render PDF page {page} for OCR"));
    }

    let ocr = Command::new(tesseract)
        .arg(&image)
        .arg("stdout")
        .arg("-l")
        .arg(language.tesseract_code())
        .args(["--oem", "1", "--psm", "3"])
        .output()
        .map_err(|error| format!("Cannot run Tesseract on page {page}: {error}"));
    let _ = fs::remove_file(image);
    let ocr = ocr?;
    if !ocr.status.success() {
        return Err(format!(
            "Tesseract failed on page {page}: {}",
            String::from_utf8_lossy(&ocr.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&ocr.stdout).into_owned())
}

fn matches_source_language(text: &str, language: SourceLanguage) -> bool {
    let alphabetic = text
        .chars()
        .filter(|character| character.is_alphabetic())
        .count();
    if alphabetic < 4 {
        return false;
    }
    let matching = match language {
        SourceLanguage::Auto => text
            .chars()
            .filter(|character| {
                character.is_alphabetic()
                    && (character.is_ascii_alphabetic()
                        || ('\u{0900}'..='\u{097f}').contains(character))
            })
            .count(),
        SourceLanguage::Hindi | SourceLanguage::Sanskrit => text
            .chars()
            .filter(|character| {
                character.is_alphabetic() && ('\u{0900}'..='\u{097f}').contains(character)
            })
            .count(),
        SourceLanguage::English => text
            .chars()
            .filter(|character| character.is_ascii_alphabetic())
            .count(),
    };
    matching * 2 >= alphabetic
}

fn detect_source_language(text: &str, fallback: SourceLanguage) -> SourceLanguage {
    let alphabetic = text
        .chars()
        .filter(|character| character.is_alphabetic())
        .count();
    if alphabetic == 0 {
        return fallback;
    }

    let latin = text
        .chars()
        .filter(|character| character.is_ascii_alphabetic())
        .count();
    let devanagari = text
        .chars()
        .filter(|character| ('\u{0900}'..='\u{097f}').contains(character))
        .count();
    if latin * 100 >= alphabetic * 65 {
        return SourceLanguage::English;
    }
    if devanagari * 100 < alphabetic * 60 {
        return fallback;
    }

    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|character| character.is_alphabetic())
                .collect()
        })
        .collect();
    let sanskrit_cues = [
        "अस्ति",
        "भवति",
        "करोति",
        "गच्छति",
        "नमः",
        "तस्मात्",
        "सर्वे",
        "सर्वं",
        "रक्षति",
        "धर्मो",
        "रक्षितः",
        "यथा",
        "तथा",
        "वेदः",
        "श्लोकः",
    ];
    let hindi_cues = [
        "है",
        "हैं",
        "था",
        "थे",
        "और",
        "को",
        "से",
        "में",
        "पर",
        "नहीं",
        "यह",
        "वह",
        "क्या",
        "लिए",
        "किया",
        "जाता",
        "करते",
    ];
    let sanskrit_score = sanskrit_cues
        .iter()
        .filter(|cue| text.contains(**cue))
        .count()
        + usize::from(text.contains('ः'));
    let hindi_score = words
        .iter()
        .filter(|word| hindi_cues.contains(&word.as_str()))
        .count();

    if sanskrit_score >= 2 && sanskrit_score > hindi_score {
        SourceLanguage::Sanskrit
    } else if hindi_score > 0 && hindi_score >= sanskrit_score {
        SourceLanguage::Hindi
    } else {
        fallback
    }
}

fn validate_output_pdf(path: &Path, pdfinfo: &str) -> Result<(), String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("Cannot inspect generated PDF: {error}"))?;
    if metadata.len() == 0 {
        return Err("Generated output PDF is empty".into());
    }
    pdf_page_count(path, pdfinfo).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{
        check_setup, detect_source_language, matches_source_language, ocr_page,
        should_preserve_image, validate_output_pdf, PdfImageMeta, PdfWriter, SourceLanguage,
        TranslationEngine,
    };
    use crate::settings::AppSettings;
    use std::path::Path;

    #[test]
    fn detects_hindi_and_english_source_text() {
        assert!(matches_source_language(
            "यह एक हिंदी वाक्य है",
            SourceLanguage::Hindi
        ));
        assert!(matches_source_language(
            "This is an English sentence",
            SourceLanguage::English
        ));
        assert!(!matches_source_language("1234 ---", SourceLanguage::Hindi));
    }

    #[test]
    fn auto_detection_handles_scripts_and_ambiguous_fallback() {
        assert_eq!(
            detect_source_language(
                "This English paragraph has Latin words",
                SourceLanguage::Hindi
            ),
            SourceLanguage::English
        );
        assert_eq!(
            detect_source_language("यह हिंदी भाषा है", SourceLanguage::Sanskrit),
            SourceLanguage::Hindi
        );
        assert_eq!(
            detect_source_language("धर्मो रक्षति रक्षितः", SourceLanguage::Hindi),
            SourceLanguage::Sanskrit
        );
        assert_eq!(
            detect_source_language("देवनागरी पाठ", SourceLanguage::Sanskrit),
            SourceLanguage::Sanskrit
        );
    }

    #[test]
    fn setup_report_explains_missing_assets_and_tools() {
        let root = std::env::temp_dir().join(format!("missing-models-{}", std::process::id()));
        let work = std::env::temp_dir().join(format!("setup-work-{}", std::process::id()));
        let settings = AppSettings {
            model_root: root.display().to_string(),
            work_root: work.display().to_string(),
            ..AppSettings::default()
        };
        let mut settings = settings;
        settings.tools.pdfinfo.clear();
        settings.tools.tesseract.clear();

        let report = check_setup(&settings);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("Missing model asset")));
        assert!(report
            .errors
            .iter()
            .any(|error| error.starts_with("pdfinfo:")));
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("Tesseract is unavailable")));
        std::fs::remove_dir_all(work).unwrap();
    }

    #[test]
    #[ignore = "checks the machine's configured models and OCR tools"]
    fn validates_current_local_setup() {
        let report = check_setup(&AppSettings::default());
        assert!(
            report.errors.is_empty(),
            "setup errors: {:?}",
            report.errors
        );
    }

    #[test]
    fn writes_a_valid_pdf_incrementally() {
        let output = std::env::temp_dir().join(format!(
            "indic-kannada-standalone-{}.pdf",
            std::process::id()
        ));
        let mut writer = PdfWriter::create(&output, 12.0).unwrap();
        writer.add_page("ಕನ್ನಡ ಪಠ್ಯ ಪರೀಕ್ಷೆ").unwrap();
        writer.add_page("ಎರಡನೇ ಪುಟ").unwrap();
        writer.finish().unwrap();
        drop(writer);

        validate_output_pdf(&output, "pdfinfo").unwrap();
        assert_eq!(super::pdf_page_count(&output, "pdfinfo").unwrap(), 2);
        std::fs::remove_file(output).unwrap();
    }

    #[test]
    #[ignore = "requires Poppler and Tesseract installed"]
    fn local_ocr_reads_one_sample_pdf_page() {
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("input/yoga.pdf");
        let work =
            std::env::temp_dir().join(format!("indic-kannada-ocr-smoke-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        let text = ocr_page(
            &input,
            1,
            150,
            SourceLanguage::Hindi,
            &work,
            "pdftoppm",
            "tesseract",
        )
        .unwrap();
        assert!(!text.trim().is_empty());
        std::fs::remove_dir_all(work).unwrap();
    }

    #[test]
    fn preserves_covers_and_inline_art_skips_scans_masks_and_icons() {
        let a4 = (595.0, 842.0);
        let empty_repeated = std::collections::HashSet::new();

        let cover = PdfImageMeta {
            page: 1,
            is_mask: false,
            width: 1200,
            height: 1920,
            color: "rgb".into(),
            object_id: Some(1),
            x_ppi: 141.0,
            y_ppi: 175.0,
        };
        assert_eq!(should_preserve_image(&cover, a4, &empty_repeated), (true, true));

        let scanned_body = PdfImageMeta {
            page: 5,
            is_mask: false,
            width: 1200,
            height: 1920,
            color: "gray".into(),
            object_id: Some(2),
            x_ppi: 141.0,
            y_ppi: 175.0,
        };
        assert_eq!(
            should_preserve_image(&scanned_body, a4, &empty_repeated),
            (false, false)
        );

        let inline = PdfImageMeta {
            page: 3,
            is_mask: false,
            width: 400,
            height: 300,
            color: "rgb".into(),
            object_id: Some(3),
            x_ppi: 150.0,
            y_ppi: 150.0,
        };
        assert_eq!(should_preserve_image(&inline, a4, &empty_repeated), (true, false));

        let tiny = PdfImageMeta {
            width: 48,
            height: 48,
            ..inline.clone()
        };
        assert_eq!(should_preserve_image(&tiny, a4, &empty_repeated), (false, false));

        let mask = PdfImageMeta {
            is_mask: true,
            ..inline.clone()
        };
        assert_eq!(should_preserve_image(&mask, a4, &empty_repeated), (false, false));

        let repeated = std::collections::HashSet::from([3]);
        assert_eq!(should_preserve_image(&inline, a4, &repeated), (false, false));
    }

    #[test]
    fn cleans_indic_pretokenized_punctuation_spacing() {
        let input = "ದರ್ಶನ ಯೋಗ ಕಾಲೇಜು , ಆರ್ಯ ವನ ( ಗುಜರಾತ್ ) .\n\nಮತ್ತು   ವಿನಾಶ !";
        let expected = "ದರ್ಶನ ಯೋಗ ಕಾಲೇಜು, ಆರ್ಯ ವನ (ಗುಜರಾತ್).\n\nಮತ್ತು ವಿನಾಶ!";
        assert_eq!(super::clean_kannada_spacing(input), expected);
    }

    #[test]
    #[ignore = "requires local IndicTrans2 model files"]
    fn local_models_translate_hindi_english_and_sanskrit_into_kannada_script() {
        let model_root = Path::new(&AppSettings::default().model_root).to_path_buf();
        let engine = TranslationEngine::new(&model_root).expect("load local translation models");

        for (text, language) in [
            ("नमस्ते, आप कैसे हैं?", SourceLanguage::Hindi),
            ("Hello, how are you?", SourceLanguage::English),
            ("धर्मो रक्षति रक्षितः", SourceLanguage::Sanskrit),
        ] {
            let output = engine
                .translate(text, language)
                .expect("translate sample text");
            assert!(
                output
                    .chars()
                    .any(|character| ('\u{0c80}'..='\u{0cff}').contains(&character)),
                "expected Kannada script, got: {output}"
            );
        }
    }
}
