#!/bin/sh
# Build 32-bit Android native libraries (armeabi-v7a, x86) for rustudio-android.
#
# Usage:
#   tools/android/build-32bit.sh [armeabi-v7a] [x86]
#
# Optional environment variables:
#   ANDROID_NDK_HOME / ANDROID_NDK_LATEST_HOME / ANDROID_NDK_ROOT
#   ANDROID_API   Android API level for NDK clang wrappers (default: 26)
#   INPUT_APK     If set, injects built .so libraries into this APK via add_abi_libs.py
#   OUTPUT_APK    Destination APK when INPUT_APK is set (default: <input>-32bit.apk)

set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)
cd "$REPO_ROOT"

API="${ANDROID_API:-26}"
OUT_BASE="${REPO_ROOT}/target/android-32bit"

# Locate Android NDK
NDK=""
for candidate in \
    "${ANDROID_NDK_LATEST_HOME:-}" \
    "${ANDROID_NDK_HOME:-}" \
    "${ANDROID_NDK_ROOT:-}" \
    "${NDK_HOME:-}"; do
    if [ -n "$candidate" ] && [ -d "$candidate" ]; then
        NDK="$candidate"
        break
    fi
done

if [ -z "$NDK" ]; then
    echo "error: Android NDK not found. Set ANDROID_NDK_HOME or ANDROID_NDK_LATEST_HOME." >&2
    exit 1
fi

# Determine host prebuilt directory inside NDK LLVM toolchain
UNAME_S=$(uname -s)
UNAME_M=$(uname -m)
case "${UNAME_S}:${UNAME_M}" in
    Linux:x86_64|Linux:amd64)   HOST_TAG="linux-x86_64" ;;
    Darwin:arm64|Darwin:aarch64)
        if [ -d "${NDK}/toolchains/llvm/prebuilt/darwin-arm64/bin" ]; then
            HOST_TAG="darwin-arm64"
        else
            HOST_TAG="darwin-x86_64"
        fi
        ;;
    Darwin:x86_64)              HOST_TAG="darwin-x86_64" ;;
    *)
        echo "error: unsupported host platform ${UNAME_S}/${UNAME_M}" >&2
        exit 1
        ;;
esac

TOOLCHAIN_BIN="${NDK}/toolchains/llvm/prebuilt/${HOST_TAG}/bin"
if [ ! -d "$TOOLCHAIN_BIN" ]; then
    echo "error: NDK LLVM toolchain bin directory not found at ${TOOLCHAIN_BIN}" >&2
    exit 1
fi

AR_BIN="${TOOLCHAIN_BIN}/llvm-ar"
RANLIB_BIN="${TOOLCHAIN_BIN}/llvm-ranlib"
if [ ! -x "$AR_BIN" ]; then
    echo "error: llvm-ar not found at ${AR_BIN}" >&2
    exit 1
fi

if [ "$#" -gt 0 ]; then
    ABIS="$*"
else
    ABIS="armeabi-v7a x86"
fi

INJECT_ARGS=""

for abi in $ABIS; do
    case "$abi" in
        armeabi-v7a)
            TARGET="armv7-linux-androideabi"
            TARGET_UNDERSCORE="armv7_linux_androideabi"
            TARGET_UPPER="ARMV7_LINUX_ANDROIDEABI"
            CLANG_PREFIX="armv7a-linux-androideabi${API}"
            ;;
        x86)
            TARGET="i686-linux-android"
            TARGET_UNDERSCORE="i686_linux_android"
            TARGET_UPPER="I686_LINUX_ANDROID"
            CLANG_PREFIX="i686-linux-android${API}"
            ;;
        *)
            echo "error: unsupported 32-bit Android ABI '${abi}' (expected armeabi-v7a or x86)" >&2
            exit 1
            ;;
    esac

    CC_BIN="${TOOLCHAIN_BIN}/${CLANG_PREFIX}-clang"
    CXX_BIN="${TOOLCHAIN_BIN}/${CLANG_PREFIX}-clang++"
    if [ ! -x "$CC_BIN" ] || [ ! -x "$CXX_BIN" ]; then
        echo "error: missing NDK clang wrappers for ${abi} at ${CC_BIN}" >&2
        exit 1
    fi

    if command -v rustup >/dev/null 2>&1; then
        rustup target add "$TARGET"
    fi

    echo "==> Building rustudio-android for ${abi} (${TARGET}, API ${API})"
    eval "export CC_${TARGET_UNDERSCORE}=\"\$CC_BIN\""
    eval "export CXX_${TARGET_UNDERSCORE}=\"\$CXX_BIN\""
    eval "export AR_${TARGET_UNDERSCORE}=\"\$AR_BIN\""
    eval "export RANLIB_${TARGET_UNDERSCORE}=\"\$RANLIB_BIN\""
    eval "export CXXSTDLIB_${TARGET_UNDERSCORE}=\"c++_static\""
    eval "export CARGO_TARGET_${TARGET_UPPER}_LINKER=\"\$CC_BIN\""

    cargo build -p rustudio-android --target "$TARGET" --release

    BUILT_SO="${REPO_ROOT}/target/${TARGET}/release/librustudio_android.so"
    if [ ! -s "$BUILT_SO" ]; then
        echo "error: expected built library missing or empty: ${BUILT_SO}" >&2
        exit 1
    fi

    DEST_DIR="${OUT_BASE}/${abi}"
    mkdir -p "$DEST_DIR"
    cp "$BUILT_SO" "${DEST_DIR}/librustudio_android.so"
    echo "==> Wrote ${DEST_DIR}/librustudio_android.so"

    INJECT_ARGS="${INJECT_ARGS} ${abi}=${DEST_DIR}/librustudio_android.so"
done

if [ -n "${INPUT_APK:-}" ]; then
    if [ ! -f "$INPUT_APK" ]; then
        echo "error: INPUT_APK does not exist: ${INPUT_APK}" >&2
        exit 1
    fi
    OUT_APK="${OUTPUT_APK:-${INPUT_APK%.apk}-32bit.apk}"
    echo "==> Injecting 32-bit native libraries into ${OUT_APK}"
    # shellcheck disable=SC2086
    python3 "${SCRIPT_DIR}/add_abi_libs.py" "$INPUT_APK" "$OUT_APK" $INJECT_ARGS
fi
