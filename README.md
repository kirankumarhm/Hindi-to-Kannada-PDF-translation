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

Click **Check setup** to verify all assets and tools, then **Save settings**. Settings are saved under `$XDG_CONFIG_HOME/kannada-pdf-studio/settings.json`, or `$HOME/.config/kannada-pdf-studio/settings.json` when `XDG_CONFIG_HOME` is unset.

## Packaging (Linux)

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
- **Stale CMake cache after moving the repo**: `build.rs` automatically clears `native-build` if `CMakeCache.txt` references an old `CMAKE_HOME_DIRECTORY`.

## Behavior and limitations

PDFs are handled page by page. Image-heavy pages are rendered and OCR'd locally; completed Kannada pages are checkpointed in the configured work directory. Sanskrit digital text is translated using the `san_Deva` model tag. If Tesseract lacks `san` data, scanned Sanskrit uses Hindi Devanagari OCR and Setup displays a warning. Cancelling or interrupting a job retains completed pages for a later resume with the same source and settings.

The current output is a clean Kannada text PDF. It does not preserve source photos, diagrams, or cartoon page layout.