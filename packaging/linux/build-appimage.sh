#!/usr/bin/env bash
# Builds a type-2 AppImage of rustyfiles (Linux x86_64) from this tree.
# Usage: packaging/linux/build-appimage.sh
# Output: target/linux-appimage/rustyfiles-<version>-x86_64.AppImage
#
# The AppImage tooling is cached in $APPIMAGE_TOOLS_DIR (or ~/.cache/rustyfiles-appimage).
# If the download needs a proxy, set https_proxy or http_proxy before running.
set -euo pipefail

ROOT="$(cd "$(dirname "$(readlink -f "$0")")/../.." && pwd)"
cd "$ROOT"

VER="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
TOOLS="${APPIMAGE_TOOLS_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/rustyfiles-appimage}"
mkdir -p "$TOOLS"
TOOL="$TOOLS/appimagetool-x86_64.AppImage"
RUNTIME="$TOOLS/runtime-x86_64"

if [ ! -x "$TOOL" ]; then
  curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
  chmod +x "$TOOL"
fi
if [ ! -f "$RUNTIME" ]; then
  curl -fsSL -o "$RUNTIME" "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64"
fi

cargo build --release --locked -p rf-app --bin rustyfiles --bin directlook

OUT_DIR="$ROOT/target/linux-appimage"
APPDIR="$OUT_DIR/RustyFiles.AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" \
         "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
         "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
         "$APPDIR/usr/share/doc/rustyfiles"

install -m 755 target/release/rustyfiles "$APPDIR/usr/bin/rustyfiles"
install -m 755 target/release/directlook "$APPDIR/usr/bin/directlook"
install -m 644 crates/rf-app/assets/rustyfiles.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/rustyfiles.png"
install -m 644 crates/rf-app/assets/rustyfiles.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/rustyfiles.svg"
install -m 644 packaging/linux/copyright "$APPDIR/usr/share/doc/rustyfiles/copyright"
install -m 644 "$APPDIR/usr/share/icons/hicolor/256x256/apps/rustyfiles.png" "$APPDIR/rustyfiles.png"
cp "$APPDIR/rustyfiles.png" "$APPDIR/.DirIcon"

# The root desktop entry is what AppImage integration installs: Exec is the bare program
# name, which AppRun resolves from the bundled usr/bin.
sed 's|^Exec=.*|Exec=rustyfiles|' packaging/linux/rustyfiles.desktop > "$APPDIR/rustyfiles.desktop"
cp "$APPDIR/rustyfiles.desktop" "$APPDIR/usr/share/applications/rustyfiles.desktop"

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
exec "$HERE/usr/bin/rustyfiles" "$@"
EOF
chmod 755 "$APPDIR/AppRun"

# APPIMAGE_EXTRACT_AND_RUN lets appimagetool run without FUSE (default on: safe on CI runners).
APPIMAGE_EXTRACT_AND_RUN="${APPIMAGE_EXTRACT_AND_RUN:-1}" ARCH=x86_64 "$TOOL" \
  --no-appstream --runtime-file "$RUNTIME" "$APPDIR" "$OUT_DIR/rustyfiles-${VER}-x86_64.AppImage"
echo "Built $OUT_DIR/rustyfiles-${VER}-x86_64.AppImage"
