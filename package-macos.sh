#!/usr/bin/env bash
set -euo pipefail

APP_NAME="Kannada PDF Studio"
BIN_NAME="indic-kannada-desktop"
BUNDLE_ID="local.kannadapdfstudio.desktop"
APP_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
TARGET_DIR="$APP_ROOT/target/release"
DIST_DIR="$APP_ROOT/dist"
APP_BUNDLE="$DIST_DIR/${APP_NAME}.app"
CONTENTS_DIR="$APP_BUNDLE/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
FRAMEWORKS_DIR="$CONTENTS_DIR/Frameworks"
RESOURCES_DIR="$CONTENTS_DIR/Resources"

echo "==> Building release binary..."
if [[ -z "${CT2_INSTALL:-}" && -d "$APP_ROOT/../ctranslate2/install/lib/cmake/ctranslate2" ]]; then
    export CT2_INSTALL="$APP_ROOT/../ctranslate2/install"
    echo "    Auto-detected CT2_INSTALL=$CT2_INSTALL"
fi
cargo build --release --manifest-path "$APP_ROOT/Cargo.toml"

NATIVE_LIB="$(find "$TARGET_DIR/build" -type f -name 'libindic_standalone_native.dylib' -print -quit)"
if [[ ! -x "$TARGET_DIR/$BIN_NAME" || -z "$NATIVE_LIB" ]]; then
    echo "Release binary or libindic_standalone_native.dylib is missing." >&2
    exit 1
fi

echo "==> Creating app bundle at $APP_BUNDLE..."
rm -rf "$APP_BUNDLE"
mkdir -p "$MACOS_DIR" "$FRAMEWORKS_DIR" "$RESOURCES_DIR"

cp "$TARGET_DIR/$BIN_NAME" "$MACOS_DIR/$BIN_NAME"
cp "$NATIVE_LIB" "$FRAMEWORKS_DIR/libindic_standalone_native.dylib"
cp "$APP_ROOT/README.md" "$RESOURCES_DIR/README.md"

cat > "$CONTENTS_DIR/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleExecutable</key>
    <string>${BIN_NAME}</string>
    <key>CFBundleIdentifier</key>
    <string>${BUNDLE_ID}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

echo "==> Bundling dynamic libraries and rewriting install names..."
python3 - "$MACOS_DIR/$BIN_NAME" "$FRAMEWORKS_DIR" "${CT2_INSTALL:-}" "$(dirname "$NATIVE_LIB")" <<'PYEOF'
import os
import re
import shutil
import subprocess
import sys

main_bin = sys.argv[1]
frameworks_dir = sys.argv[2]
ct2_install = sys.argv[3]
native_lib_dir = sys.argv[4]

search_dirs = [native_lib_dir]
if ct2_install:
    search_dirs.append(os.path.join(ct2_install, "lib"))
search_dirs.extend(["/opt/homebrew/lib", "/usr/local/lib"])

SYSTEM_PREFIXES = ("/usr/lib/", "/System/Library/")

def otool_parse(path):
    out = subprocess.check_output(["otool", "-l", path], text=True)
    deps = []
    rpaths = []
    cur_cmd = None
    for line in out.splitlines():
        s = line.strip()
        if s.startswith("cmd "):
            cur_cmd = s.split()[1]
        elif s.startswith("name ") and cur_cmd in ("LC_LOAD_DYLIB", "LC_LOAD_WEAK_DYLIB"):
            deps.append(s.split("name ", 1)[1].split(" (offset", 1)[0])
        elif s.startswith("path ") and cur_cmd == "LC_RPATH":
            rpaths.append(s.split("path ", 1)[1].split(" (offset", 1)[0])
    return deps, rpaths

def is_system(dep):
    return dep.startswith(SYSTEM_PREFIXES)

def resolve_dep(dep, owner_dir, owner_rpaths):
    if dep.startswith("@loader_path/"):
        rel = dep[len("@loader_path/"):]
        cand = os.path.join(owner_dir, rel)
        if os.path.exists(cand):
            return os.path.realpath(cand)
    elif dep.startswith("@rpath/"):
        rel = dep[len("@rpath/"):]
        for rp in owner_rpaths + search_dirs:
            if rp.startswith("@"):
                continue
            cand = os.path.join(rp, rel)
            if os.path.exists(cand):
                return os.path.realpath(cand)
        for rp in search_dirs:
            cand = os.path.join(rp, rel)
            if os.path.exists(cand):
                return os.path.realpath(cand)
    elif os.path.isabs(dep) and os.path.exists(dep):
        return os.path.realpath(dep)
    return None

# Map canonical source path -> bundled basename
bundled = {}
# Map original basename -> bundled basename (handles symlinks / versioned names)
seen_names = set()
queue = []

init_lib = os.path.join(frameworks_dir, "libindic_standalone_native.dylib")
seen_names.add("libindic_standalone_native.dylib")
queue.append((main_bin, None))
queue.append((init_lib, os.path.realpath(os.path.join(native_lib_dir, "libindic_standalone_native.dylib"))))

# Track dep -> bundled filename for rewriting each file
rewrite_map = {}

def copy_dep(resolved, requested_name):
    base = os.path.basename(requested_name)
    if resolved in bundled:
        return bundled[resolved]
    dest = os.path.join(frameworks_dir, base)
    if base in seen_names:
        # Already copied under same filename
        bundled[resolved] = base
        return base
    shutil.copy2(resolved, dest)
    os.chmod(dest, 0o644)
    seen_names.add(base)
    bundled[resolved] = base
    queue.append((dest, resolved))
    return base

while queue:
    target_path, orig_path = queue.pop(0)
    owner_dir = os.path.dirname(orig_path) if orig_path else os.path.dirname(target_path)
    deps, rpaths = otool_parse(target_path)
    if orig_path:
        _, orig_rpaths = otool_parse(orig_path)
        for r in orig_rpaths:
            if r not in rpaths:
                rpaths.append(r)

    mapping = {}
    for dep in deps:
        if is_system(dep):
            continue
        if dep.startswith("@executable_path/../Frameworks/"):
            continue
        req_name = os.path.basename(dep)
        if req_name in seen_names:
            mapping[dep] = req_name
            continue
        resolved = resolve_dep(dep, owner_dir, rpaths)
        if not resolved:
            print(f"WARNING: could not resolve {dep} referenced by {target_path}", file=sys.stderr)
            continue
        if is_system(resolved):
            continue
        dest_name = copy_dep(resolved, dep)
        mapping[dep] = dest_name
    rewrite_map[target_path] = (mapping, rpaths)

# Rewrite main binary
main_map, main_rpaths = rewrite_map.get(main_bin, ({}, []))
for old_dep, new_name in main_map.items():
    new_ref = f"@executable_path/../Frameworks/{new_name}"
    subprocess.check_call(["install_name_tool", "-change", old_dep, new_ref, main_bin])
for rp in main_rpaths:
    subprocess.call(["install_name_tool", "-delete_rpath", rp, main_bin],
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
subprocess.check_call(["install_name_tool", "-add_rpath", "@executable_path/../Frameworks", main_bin])

# Rewrite all bundled dylibs
for fn in sorted(os.listdir(frameworks_dir)):
    if not fn.endswith(".dylib"):
        continue
    fpath = os.path.join(frameworks_dir, fn)
    subprocess.check_call(["install_name_tool", "-id", f"@loader_path/{fn}", fpath])
    dmap, drpaths = rewrite_map.get(fpath, ({}, []))
    for old_dep, new_name in dmap.items():
        new_ref = f"@loader_path/{new_name}"
        if old_dep != new_ref:
            subprocess.check_call(["install_name_tool", "-change", old_dep, new_ref, fpath])
    for rp in drpaths:
        if rp.startswith("@loader_path") or rp.startswith("@executable_path"):
            continue
        subprocess.call(["install_name_tool", "-delete_rpath", rp, fpath],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

print(f"Bundled {len(seen_names)} dynamic libraries.")
PYEOF

echo "==> Ad-hoc codesigning bundle..."
while IFS= read -r -d '' dylib; do
    codesign --force --sign - --timestamp=none "$dylib"
done < <(find "$FRAMEWORKS_DIR" -type f -name '*.dylib' -print0)
codesign --force --sign - --timestamp=none "$MACOS_DIR/$BIN_NAME"
codesign --force --sign - --timestamp=none "$APP_BUNDLE"

echo "==> Checking for leftover non-system library paths..."
LEFTOVERS="$(python3 - "$MACOS_DIR/$BIN_NAME" "$FRAMEWORKS_DIR" <<'PYEOF'
import os, subprocess, sys
paths = [sys.argv[1]] + [
    os.path.join(sys.argv[2], f)
    for f in sorted(os.listdir(sys.argv[2]))
    if f.endswith(".dylib")
]
bad = []
for p in paths:
    out = subprocess.check_output(["otool", "-L", p], text=True)
    for line in out.splitlines()[1:]:
        dep = line.strip().split(" (compatibility", 1)[0]
        if dep.startswith(("/usr/lib/", "/System/Library/", "@loader_path/", "@executable_path/")):
            continue
        bad.append(f"{os.path.basename(p)} -> {dep}")
if bad:
    print("\n".join(bad))
PYEOF
)"
if [[ -n "$LEFTOVERS" ]]; then
    echo "WARNING: non-bundled dependencies remain:" >&2
    echo "$LEFTOVERS" >&2
else
    echo "All dynamic library dependencies are self-contained."
fi

echo "==> Standalone app bundle ready:"
echo "    $APP_BUNDLE"
