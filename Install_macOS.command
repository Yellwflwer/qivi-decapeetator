#!/bin/bash
set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SRC_DIR="$SCRIPT_DIR"

if [ ! -d "$SRC_DIR/qivi_decapeetator.vst3" ] && [ -d "$SCRIPT_DIR/target/bundled/qivi_decapeetator.vst3" ]; then
    SRC_DIR="$SCRIPT_DIR/target/bundled"
fi

VST3_DEST="$HOME/Library/Audio/Plug-Ins/VST3"
CLAP_DEST="$HOME/Library/Audio/Plug-Ins/CLAP"
INSTALLED=0

echo "============================================"
echo "  Installing QIVI DecaPEEtator (macOS)"
echo "============================================"
echo ""

if [ -d "$SRC_DIR/qivi_decapeetator.vst3" ]; then
    mkdir -p "$VST3_DEST"
    echo "[1/2] Installing VST3 to $VST3_DEST..."
    rm -rf "$VST3_DEST/qivi_decapeetator.vst3"
    cp -R "$SRC_DIR/qivi_decapeetator.vst3" "$VST3_DEST/"
    xattr -cr "$VST3_DEST/qivi_decapeetator.vst3" 2>/dev/null || true
    codesign --force --deep --sign - "$VST3_DEST/qivi_decapeetator.vst3" 2>/dev/null || true
    echo "      VST3 installed successfully."
    INSTALLED=1
else
    echo "[!] qivi_decapeetator.vst3 not found."
fi

if [ -d "$SRC_DIR/qivi_decapeetator.clap" ]; then
    mkdir -p "$CLAP_DEST"
    echo "[2/2] Installing CLAP to $CLAP_DEST..."
    rm -rf "$CLAP_DEST/qivi_decapeetator.clap"
    cp -R "$SRC_DIR/qivi_decapeetator.clap" "$CLAP_DEST/"
    xattr -cr "$CLAP_DEST/qivi_decapeetator.clap" 2>/dev/null || true
    codesign --force --deep --sign - "$CLAP_DEST/qivi_decapeetator.clap" 2>/dev/null || true
    echo "      CLAP installed successfully."
    INSTALLED=1
else
    echo "[!] qivi_decapeetator.clap not found."
fi

echo ""
if [ "$INSTALLED" -eq 1 ]; then
    echo "Done! Restart or rescan plugins in your DAW."
else
    echo "ERROR: No plugin bundles found in script folder or target/bundled/."
    echo "Run: cargo xtask bundle qivi_decapeetator --release"
fi
echo ""
read -p "Press Enter to close..."
