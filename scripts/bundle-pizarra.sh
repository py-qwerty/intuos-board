#!/bin/sh
# Compila la pizarra en modo release y la empaqueta como Pizarra.app (macOS).
set -e
cd "$(dirname "$0")/.."
cargo build --release -p pizarra
APP=dist/Pizarra.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/pizarra "$APP/Contents/MacOS/pizarra"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Pizarra</string>
  <key>CFBundleDisplayName</key><string>Pizarra</string>
  <key>CFBundleIdentifier</key><string>io.github.py-qwerty.pizarra</string>
  <key>CFBundleExecutable</key><string>pizarra</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
echo "Listo: $APP"

# Copia instalada en ~/Applications (la que está en el Dock). Se actualiza en
# su sitio (rsync --delete) para que el Dock no pierda la referencia.
# Para no instalar: INSTALAR=0 scripts/bundle-pizarra.sh
if [ "${INSTALAR:-1}" != 0 ]; then
  mkdir -p "$HOME/Applications/Pizarra.app"
  rsync -a --delete "$APP/" "$HOME/Applications/Pizarra.app/"
  echo "Instalada: $HOME/Applications/Pizarra.app"
fi
