#!/bin/sh
# 把两种芯片的程序合成一个通用 ShibaWowo.app，再压成 zip。只能在 macOS 上运行。
set -e
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=out/ShibaWowo.app/Contents
rm -rf out && mkdir -p $app/MacOS $app/Resources icon.iconset
lipo -create target/aarch64-apple-darwin/release/shibawowo target/x86_64-apple-darwin/release/shibawowo -output $app/MacOS/ShibaWowo
for s in 16 32 128 256 512; do cp assets/icon/$s.png icon.iconset/icon_${s}x$s.png; done
for s in 16 128 256 512; do cp assets/icon/$((s * 2)).png icon.iconset/icon_${s}x$s@2x.png; done
iconutil -c icns icon.iconset -o $app/Resources/icon.icns
rm -r icon.iconset
cat > $app/Info.plist <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>ShibaWowo</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundleIdentifier</key><string>com.wonvy.shibawow</string>
<key>CFBundleName</key><string>ShibaWowo</string>
<key>CFBundleDisplayName</key><string>ShibaWowo</string>
<key>CFBundleDevelopmentRegion</key><string>en</string>
<key>LSHasLocalizedDisplayName</key><true/>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
# 中文系统的访达、程序坞和菜单栏里叫“小柴窝窝”
for l in en=ShibaWowo zh-Hans=小柴窝窝 zh-Hant=小柴窩窩; do
  mkdir $app/Resources/${l%%=*}.lproj
  printf 'CFBundleName = "%s";\nCFBundleDisplayName = "%s";\n' "${l#*=}" "${l#*=}" > $app/Resources/${l%%=*}.lproj/InfoPlist.strings
done
codesign --force --sign - out/ShibaWowo.app
ditto -c -k --keepParent out/ShibaWowo.app out/ShibaWowo-mac.zip
ls -l out
