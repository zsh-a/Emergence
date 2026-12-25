#!/usr/bin/env bash
# 在 WSL 里编译 Windows 版微缩小岛，用 C 盘上 Visual Studio 与 Windows SDK 的库链接。
#
#   scripts/build-windows.sh
#
# 需要：Windows 装有 Visual Studio 的 C++ 工具与 Windows SDK；WSL 装有 clang 与 llvm。
# 库不在默认位置时，用 MSVC_DIR 与 WINSDK_DIR 指定。
set -euo pipefail
shopt -s nullglob
cd "$(dirname "$0")/.."

target=x86_64-pc-windows-msvc

# 从若干目录里取版本号最大的一个；目录名的最后一段是版本号
newest() {
  local dir
  for dir in "$@"; do printf '%s\t%s\n' "$(basename "$dir")" "$dir"; done | sort -V | tail -n 1 | cut -f 2
}
fail() {
  echo "错误：$1" >&2
  exit 1
}

vc=${MSVC_DIR:-$(newest /mnt/c/Program\ Files*/Microsoft\ Visual\ Studio/*/*/VC/Tools/MSVC/*)}
sdk=${WINSDK_DIR:-"/mnt/c/Program Files (x86)/Windows Kits/10"}
[[ -f $vc/lib/x64/libcmt.lib ]] || fail "找不到 Visual Studio 的 C++ 库，可用 MSVC_DIR 指定"
lib=$(newest "$sdk"/Lib/10.*)
include=$(newest "$sdk"/Include/10.*)
[[ -f $lib/um/x64/kernel32.lib || -f $lib/um/x64/kernel32.Lib ]] || fail "找不到 Windows SDK，可用 WINSDK_DIR 指定"
for tool in clang-cl llvm-lib; do
  [[ -x /usr/bin/$tool ]] || fail "缺少 /usr/bin/$tool，请安装 clang 与 llvm"
done

rustup target add "$target"

export LIB="$vc/lib/x64;$lib/um/x64;$lib/ucrt/x64"
export INCLUDE="$vc/include;$include/ucrt;$include/um;$include/shared"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld
# 静态链接 C 运行库，目标机器不必装 VC 运行库
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-Ctarget-feature=+crt-static"
export CC_x86_64_pc_windows_msvc=/usr/bin/clang-cl
export AR_x86_64_pc_windows_msvc=/usr/bin/llvm-lib
# blake3 改用纯 Rust 实现，省去微软汇编器 ml64
export CARGO_FEATURE_PURE=1

cargo build --release --locked --target "$target" -p emergence-viewer --bin isle
echo "已生成 ${CARGO_TARGET_DIR:-target}/$target/release/isle.exe"
