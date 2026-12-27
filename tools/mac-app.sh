#!/bin/sh
# 把两种芯片的程序合成一个通用 ShibaWow.app，再压成 zip。只能在 macOS 上运行。
set -e
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=out/ShibaWow.app/Contents
rm -rf out && mkdir -p $app/MacOS $app/Resources icon.iconset
lipo -create target/aarch64-apple-darwin/release/shibawow target/x86_64-apple-darwin/release/shibawow -output $app/MacOS/ShibaWow
for s in 16 32 128 256 512; do cp assets/icon/$s.png icon.iconset/icon_${s}x$s.png; done
for s in 16 128 256 512; do cp assets/icon/$((s * 2)).png icon.iconset/icon_${s}x$s@2x.png; done
iconutil -c icns icon.iconset -o $app/Resources/icon.icns
rm -r icon.iconset
cat > $app/Info.plist <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>ShibaWow</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundleIdentifier</key><string>com.wonvy.shibawow</string>
<key>CFBundleName</key><string>ShibaWow</string>
<key>CFBundleDisplayName</key><string>ShibaWow</string>
<key>CFBundleDevelopmentRegion</key><string>en</string>
<key>LSHasLocalizedDisplayName</key><true/>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
# 中文系统的访达、程序坞和菜单栏里叫“小柴窝”
for l in en=ShibaWow zh-Hans=小柴窝 zh-Hant=小柴窩; do
  mkdir $app/Resources/${l%%=*}.lproj
  printf 'CFBundleName = "%s";\nCFBundleDisplayName = "%s";\n' "${l#*=}" "${l#*=}" > $app/Resources/${l%%=*}.lproj/InfoPlist.strings
done
codesign --force --sign - out/ShibaWow.app
ditto -c -k --keepParent out/ShibaWow.app out/ShibaWow-mac.zip
ls -l out
