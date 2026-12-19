#!/usr/bin/env bash

main() {
    local app_root target_dir bundle_dir native_library

    app_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)" || {
        printf 'Cannot resolve application directory.\n' >&2
        return 1
    }
    target_dir="$app_root/target/release"
    bundle_dir="$app_root/dist/kannada-pdf-studio"

    if ! cargo build --release --manifest-path "$app_root/Cargo.toml"; then
        printf 'Release build failed. Set CT2_INSTALL if CTranslate2 is outside CMake search paths.\n' >&2
        return 1
    fi

    native_library="$(find "$target_dir/build" -type f -name libindic_standalone_native.so -print -quit)"
    if [[ ! -x "$target_dir/indic-kannada-desktop" || -z "$native_library" ]]; then
        printf 'The release executable or its native bridge is missing.\n' >&2
        return 1
    fi

    if ! mkdir -p "$bundle_dir/lib"; then
        printf 'Cannot create bundle directory: %s\n' "$bundle_dir" >&2
        return 1
    fi
    if ! cp "$target_dir/indic-kannada-desktop" "$bundle_dir/" ||
        ! cp "$native_library" "$bundle_dir/lib/" ||
        ! cp "$app_root/README.md" "$bundle_dir/"; then
        printf 'Could not stage all application files.\n' >&2
        return 1
    fi

    printf 'Bundle created at %s\n' "$bundle_dir"
    printf 'Models and local PDF/OCR tools remain user-configured prerequisites.\n'
}

main "$@"