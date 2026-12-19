# Kannada PDF Studio

Standalone Rust desktop app for local Hindi, English, or Sanskrit-to-Kannada PDF translation. Auto mode detects English from Latin script and uses Devanagari lexical cues to distinguish Hindi and Sanskrit, with a configurable fallback for ambiguous pages. Its Rust backend, C++ bridge, and PDF writer are built from this project; it does not launch or link the previous application.

## Requirements

- Rust and Cargo
- CMake 3.20+, a C++17 compiler, and `pkg-config`
- Native C++ libraries: **CTranslate2**, **Abseil** (`absl`), **SentencePiece**, **ICU** (`i18n`, `uc`), and **Pango/Cairo** (`pangocairo`)
- Poppler CLI tools (`pdfinfo`, `pdfimages`, `pdftotext`, `pdftoppm`)
- Tesseract OCR with `eng` and `hin` traineddata (`san` recommended for scanned Sanskrit)
- **IndicTrans2** CPU INT8 `indic-en-int8` and `en-indic-int8` model directories (see exact layout below)
- **Noto Sans Kannada** font (used when rendering Kannada text into the output PDF)

## Platform setup

### macOS (Apple Silicon)

1. **Install build libraries and runtime tools via Homebrew:**

   ```bash
   brew install cmake pkg-config abseil sentencepiece icu4c pango cairo poppler tesseract
   ```

   > **Note:** `icu4c` is keg-only in Homebrew. `build.rs` automatically adds `/opt/homebrew/opt/icu4c` (or `/usr/local/opt/icu4c`) to `CMAKE_PREFIX_PATH` on macOS.

2. **Install Tesseract language data (`hin` required, `san` recommended):**

   Download just the Hindi and Sanskrit LSTM models from `tessdata_fast` (compatible with the app's `--oem 1` flag):

   ```bash
   curl -fsSL -o /opt/homebrew/share/tessdata/hin.traineddata \
     https://github.com/tesseract-ocr/tessdata_fast/raw/main/hin.traineddata && \
   curl -fsSL -o /opt/homebrew/share/tessdata/san.traineddata \
     https://github.com/tesseract-ocr/tessdata_fast/raw/main/san.traineddata
   ```

   *(Alternatively, `brew install tesseract-lang` installs all Tesseract language packs, though the download is much larger.)*

   Verify with:

   ```bash
   tesseract --list-langs
   ```

3. **Build and install CTranslate2 from source:**

   CTranslate2 is not available in Homebrew. Clone and build it with Apple Accelerate/Ruy/MPS support (note `-DCMAKE_POLICY_VERSION_MINIMUM=3.5` is required with CMake 4+ because `cpuinfo`'s bundled `clog` declares an older minimum):

   ```bash
   CT2_DIR=/path/to/ctranslate2
   git clone --recursive https://github.com/OpenNMT/CTranslate2.git "$CT2_DIR/src" && \
   cmake -S "$CT2_DIR/src" \
     -B "$CT2_DIR/build" \
     -DCMAKE_BUILD_TYPE=Release \
     -DCMAKE_INSTALL_PREFIX="$CT2_DIR/install" \
     -DCMAKE_OSX_ARCHITECTURES=arm64 \
     -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
     -DWITH_ACCELERATE=ON \
     -DWITH_MKL=OFF \
     -DWITH_RUY=ON \
     -DWITH_MPS=ON \
     -DOPENMP_RUNTIME=NONE \
     -DBUILD_CLI=OFF && \
   cmake --build "$CT2_DIR/build" --parallel && \
   cmake --install "$CT2_DIR/build"
   ```

   *(On Intel Macs, omit `-DCMAKE_OSX_ARCHITECTURES=arm64` and `-DWITH_MPS=ON` as appropriate.)*

4. **Install the Noto Sans Kannada font** so generated PDFs render Kannada glyphs properly.

### Linux

Install CMake 3.20+, a C++17 compiler, `pkg-config`, development headers for Abseil, SentencePiece, ICU, Pango/Cairo, Poppler utilities, Tesseract with `eng` + `hin` (and optionally `san`) traineddata, Noto Sans Kannada font, and either a system CTranslate2 install or a source build passed via `CT2_INSTALL`.

## IndicTrans2 model directory layout

> **Important:** The **IndicTrans2 model directory** in the app's **Setup** view is **not** your CTranslate2 library install directory (`CT2_INSTALL`). It must point to your converted IndicTrans2 INT8 model weights with this exact structure:

```text
<model-root>/
├── indic-en-int8/
│   ├── model.bin
│   ├── source_vocabulary.txt   # must include san_Deva
│   └── vocab/
│       └── model.SRC           # SentencePiece source tokenizer
└── en-indic-int8/
    ├── model.bin
    └── vocab/
        └── model.SRC           # SentencePiece source tokenizer
```

## Build and run

If CTranslate2 is installed in a standard system path, run:

```bash
cargo run --manifest-path Cargo.toml
```

Otherwise, point `CT2_INSTALL` to the CTranslate2 install prefix (the directory containing `lib/` and `lib/cmake/ctranslate2`):

```bash
CT2_INSTALL=/path/to/ctranslate2/install cargo run --manifest-path Cargo.toml
```

Cargo builds the native C++ bridge into its own `target/` directory. On macOS, the binary uses `@loader_path/lib` for relative rpath; on Linux, it uses `$ORIGIN/lib`. After Rust dependencies are cached, subsequent builds can use `--offline`.

## First-run configuration

Open the app's **Setup** view to choose:
- **IndicTrans2 model directory** (`<model-root>` above; defaults to `$CT2_HOME` if set)
- **Checkpoint and temporary work directory** (defaults to `$XDG_DATA_HOME/kannada-pdf-studio/work` or `$HOME/.local/share/kannada-pdf-studio/work`)
- Executable paths for `pdfinfo`, `pdfimages`, `pdftotext`, `pdftoppm`, and `tesseract` (uses `PATH` by default)
- Optional **Image enhancer** CLI/script invoked as `<enhancer> <input.png> <output.png>` when **Enhance / replace** picture mode is selected (for example, Real-ESRGAN, ImageMagick, or a custom replacement script)

Click **Check setup** to verify all assets and tools, then **Save settings**. Settings are saved under `$XDG_CONFIG_HOME/kannada-pdf-studio/settings.json`, or `$HOME/.config/kannada-pdf-studio/settings.json` when `XDG_CONFIG_HOME` is unset.

## Picture handling

In the **Translate** view, choose how embedded pictures are handled:
- **Text only:** Emits a clean Kannada text PDF without source pictures.
- **Keep originals** *(default)*: Extracts page-1 color covers and inline non-mask illustrations (≥ 120×120 px) as PNG, skips tiny icons, masks, repeated headers/logos, and full-page scanned text pages (which are still OCR'd and translated), and embeds kept pictures alongside Kannada text.
- **Enhance / replace:** Same extraction/filtering rules as **Keep originals**, plus runs your configured **Image enhancer** command on each extracted PNG (cached as `*.enhanced.png`), falling back to the original if unset or failing.
- **Comic bubbles:** Keeps full comic artwork intact (e.g., *Amar Chitra Katha*), detects speech bubbles and caption boxes, erases the original text using color-matched bubble fill, and overlays auto-fitted Kannada text via Pango/Cairo's Fontconfig/FreeType backend. Uses an optional **Vision LLM** configured in **Setup** (Gemini REST API when `Vision API URL` is empty, or any OpenAI-compatible `/v1/chat/completions` vision endpoint such as Ollama/LM Studio/OpenAI); only the API key's **environment variable name** (default `GEMINI_API_KEY`) is stored in `settings.json`. When no Vision LLM is configured (or if a request fails), it falls back automatically to offline **Tesseract TSV (`--psm 11`) + IndicTrans2**.

Extracted image caches live under `images/page-XXXXXXXX/` and comic page caches/boxes live under `comic/page-XXXXXXXX.{png,boxes.json}` inside the job's checkpoint directory so existing checkpoints are reused across reruns.

## Packaging

### Standalone macOS app (`.app`)

To build a self-contained macOS app bundle with all non-system dynamic libraries (`libindic_standalone_native.dylib`, `libctranslate2`, and Homebrew dependencies) bundled, relocated, and ad-hoc signed:

```bash
CT2_INSTALL=/path/to/ctranslate2/install bash package-macos.sh
```

The standalone bundle is created at `dist/Kannada PDF Studio.app` (~69 MB). Launch it by double-clicking it (or dragging it to `/Applications`) or running:

```bash
open "dist/Kannada PDF Studio.app"
```

When launched from Finder, the app automatically appends `/opt/homebrew/bin` and `/usr/local/bin` to `PATH` and uses Pango's Fontconfig/FreeType backend (`CAIRO_FONT_TYPE_FT` / `PANGOCAIRO_BACKEND=fc`) for clean Kannada shaping and spacing. IndicTrans2 model weights, Poppler, Tesseract, and the Noto Sans Kannada font remain external prerequisites.

### Linux app folder

To stage a Linux app folder with the executable, its native bridge, and this README:

```bash
CT2_INSTALL=/path/to/ctranslate2/install bash package-linux.sh
```

The staged folder is `dist/kannada-pdf-studio`. IndicTrans2 weights and system PDF/OCR tools remain user-configured prerequisites.

## Troubleshooting

- **`CT2_INSTALL does not point to a directory`**: Replace the placeholder path with the actual directory created by `cmake --install` for CTranslate2 (containing `lib/cmake/ctranslate2`).
- **`Compatibility with CMake < 3.5 has been removed` while building CTranslate2**: Pass `-DCMAKE_POLICY_VERSION_MINIMUM=3.5` when configuring CTranslate2 with CMake 4+.
- **Missing model asset errors in Setup**: Ensure **IndicTrans2 model directory** points to your `<model-root>` weights folder (not the CTranslate2 C++ library folder) and that `indic-en-int8/source_vocabulary.txt` contains `san_Deva`.
- **`Tesseract language data is missing: hin`**: Download `hin.traineddata` (and optionally `san.traineddata`) into Tesseract's `tessdata` directory (e.g., `/opt/homebrew/share/tessdata/` on Apple Silicon) or install `tesseract-lang`.
- **`Output directory is not writable` / `error while writing to output stream`**: On macOS, external NTFS drives are mounted read-only. Click **Save as** next to **KANNADA OUTPUT** and select a writable folder on your Mac (for example, `~/Documents`).
- **Stale CMake cache after moving the repo**: `build.rs` automatically clears `native-build` if `CMakeCache.txt` references an old `CMAKE_HOME_DIRECTORY`.

## Behavior and limitations

PDFs are handled page by page. Image-heavy pages are rendered and OCR'd locally; completed Kannada pages are checkpointed in the configured work directory. Sanskrit digital text is translated using the `san_Deva` model tag. If Tesseract lacks `san` data, scanned Sanskrit uses Hindi Devanagari OCR and Setup displays a warning. Cancelling or interrupting a job retains completed pages for a later resume with the same source and settings.

PDF output uses Pango's Fontconfig/FreeType backend with word wrapping (`PANGO_WRAP_WORD`) and extra vertical line spacing so Kannada conjuncts and word spaces render cleanly. **Keep originals** and **Enhance / replace** preserve book covers and inline illustrations; **Comic bubbles** keeps full-page comic artwork and overlays translated Kannada inside detected speech bubbles and captions (best accuracy requires a configured Vision LLM; offline Tesseract TSV fallback may misread stylized hand-lettered fonts).