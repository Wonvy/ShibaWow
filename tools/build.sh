#!/bin/sh
# 最小体积的发布版：sh tools/build.sh <target>
# 重新编译标准库，去掉崩溃回溯等用不到的部分。需要先 rustup component add rust-src
set -e
cd "$(dirname "$0")/.."
target=${1:-$(rustc -vV | sed -n 's/host: //p')}
export RUSTC_BOOTSTRAP=1
export RUSTFLAGS="-Zunstable-options -Cpanic=immediate-abort -Zlocation-detail=none -Zfmt-debug=none"
cargo build --release --locked --target "$target" -Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size
ls -l "target/$target/release/"shibawowo*
