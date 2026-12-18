# Kannada PDF Studio

Standalone Rust desktop app for local Hindi, English, or Sanskrit-to-Kannada PDF translation. Auto mode detects English from Latin script and uses Devanagari lexical cues to distinguish Hindi and Sanskrit, with a configurable fallback for ambiguous pages. Its Rust backend, C++ bridge, and PDF writer are built from this project; it does not launch or link the previous application.

## Requirements

- Rust and Cargo
- CMake 3.20+, a C++17 compiler, and pkg-config
- CTranslate2, SentencePiece, ICU, Pango/Cairo development libraries
- Poppler tools (`pdfinfo`, `pdfimages`, `pdftotext`, `pdftoppm`)
- Tesseract with Hindi and English trained data
- IndicTrans2 CPU INT8 Indic→English and English→Indic model directories; the Indic→English source vocabulary must include `san_Deva`
- Noto Sans Kannada font

Choose the model directory, checkpoint directory, and executable paths in the app's **Setup** view. Settings are saved under `$XDG_CONFIG_HOME/kannada-pdf-studio/settings.json`, or `$HOME/.config/kannada-pdf-studio/settings.json` when XDG is unset. The default work directory follows `$XDG_DATA_HOME` or `$HOME/.local/share`.

CMake discovers a system CTranslate2 install automatically. If it is installed outside standard search paths, provide the install directory while building:

```bash
CT2_INSTALL=/path/to/ctranslate2/install cargo run --manifest-path app/Cargo.toml
```

## Build and run

```bash
cargo run --manifest-path app/Cargo.toml
```

Cargo builds this app's native bridge into its own target directory. After dependencies are cached, subsequent builds can use `--offline`.

To stage a Linux app folder with the executable, its native bridge, and this setup guide, run:

```bash
CT2_INSTALL=/path/to/ctranslate2/install bash package-linux.sh
```

The staged folder is `dist/kannada-pdf-studio`. IndicTrans2 weights and system PDF/OCR tools are intentionally selected or installed separately; their paths are configurable from the Setup view.

PDFs are handled page by page. Image-heavy pages are rendered and OCR'd locally; completed Kannada pages are checkpointed in the configured work directory. Sanskrit digital text is translated using the `san_Deva` model tag. If Tesseract lacks `san` data, scanned Sanskrit uses Hindi Devanagari OCR and Setup displays that warning. Cancelling or interrupting a job retains completed pages for a later resume with the same source and settings.

The current output is a clean Kannada text PDF. It does not preserve source photos, diagrams, or cartoon page layout.