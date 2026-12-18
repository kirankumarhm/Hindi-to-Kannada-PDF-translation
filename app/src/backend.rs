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

#[derive(Clone, Debug)]
pub struct JobConfig {
    pub input: PathBuf,
    pub output: PathBuf,
    pub settings: AppSettings,
    pub language: SourceLanguage,
    pub fallback_language: SourceLanguage,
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

    let page_count = pdf_page_count(&input, &config.settings.tools.pdfinfo)?;
    let image_counts = pdf_image_counts(&input, page_count, &config.settings.tools.pdfimages)?;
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

            let translated = if cache.is_file() {
                fs::read_to_string(&cache)
                    .map_err(|error| format!("Cannot read page {page} checkpoint: {error}"))?
            } else {
                let digital_text =
                    extract_digital_text(&input, page, &config.settings.tools.pdftotext)?;
                let has_images = image_counts
                    .get((page - 1) as usize)
                    .copied()
                    .unwrap_or_default()
                    > 0;
                let source_text =
                    if has_images || !matches_source_language(&digital_text, config.language) {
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
                            Ok(_) | Err(_)
                                if matches_source_language(&digital_text, config.language) =>
                            {
                                digital_text
                            }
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

            writer
                .add_page(&translated)
                .map_err(|error| format!("Could not write translated page {page}: {error}"))?;
            report(Progress {
                page,
                total: page_count,
                detail: format!("Completed page {page} of {page_count}"),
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

fn pdf_page_count(path: &Path, pdfinfo: &str) -> Result<u32, String> {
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
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| {
            line.strip_prefix("Pages:")
                .and_then(|value| value.trim().parse().ok())
        })
        .filter(|count: &u32| *count > 0)
        .ok_or_else(|| "Could not determine a nonzero PDF page count".into())
}

fn pdf_image_counts(path: &Path, page_count: u32, pdfimages: &str) -> Result<Vec<usize>, String> {
    let mut counts = vec![0; page_count as usize];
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
        if fields.len() < 3 || fields[2] != "image" {
            continue;
        }
        if let Ok(page) = fields[0].parse::<usize>() {
            if (1..=counts.len()).contains(&page) {
                counts[page - 1] += 1;
            }
        }
    }
    let status = child
        .wait()
        .map_err(|error| format!("Cannot wait for pdfimages: {error}"))?;
    if !status.success() {
        return Err("pdfimages could not inspect the source PDF".into());
    }
    Ok(counts)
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
        validate_output_pdf, PdfWriter, SourceLanguage, TranslationEngine,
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
