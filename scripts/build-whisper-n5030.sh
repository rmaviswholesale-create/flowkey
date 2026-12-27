#!/usr/bin/env bash
set -euo pipefail

# Cross-compile whisper.cpp v1.9.6 whisper-server.exe for Windows x86_64
# constrained strictly to Intel Pentium Silver N5030 (Gemini Lake Refresh, SSE4.2 max).
# Zero AVX, AVX2, FMA, F16C, BMI1, BMI2, AVX-512, or dynamic MinGW runtime DLLs.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

WHISPER_TAG="v1.9.6"
WHISPER_REPO="https://github.com/ggml-org/whisper.cpp.git"
WORK_DIR="/tmp/whisper-cpp-build"
SRC="$WORK_DIR/src"
BUILD="$WORK_DIR/build-n5030"
OUT_DIR="$REPO_ROOT/dist/bin"
OUT_EXE="$OUT_DIR/whisper-server.exe"

mkdir -p "$WORK_DIR" "$OUT_DIR"

if [[ -d "$SRC/.git" ]]; then
  echo "[build-whisper-n5030] Using existing whisper.cpp checkout at $SRC"
  CURRENT_TAG="$(git -C "$SRC" describe --tags --exact-match 2>/dev/null || true)"
  if [[ "$CURRENT_TAG" != "$WHISPER_TAG" ]]; then
    echo "[build-whisper-n5030] Switching checkout to tag $WHISPER_TAG..."
    git -C "$SRC" fetch --depth 1 origin "refs/tags/$WHISPER_TAG:refs/tags/$WHISPER_TAG"
    git -C "$SRC" checkout --force "$WHISPER_TAG"
  fi
else
  echo "[build-whisper-n5030] Cloning whisper.cpp ($WHISPER_TAG) into $SRC..."
  rm -rf "$SRC"
  git clone --depth 1 --branch "$WHISPER_TAG" "$WHISPER_REPO" "$SRC"
fi

# Fresh configure to guarantee no stale CMake cache leaks native/AVX flags
rm -rf "$BUILD"

ISA_FLAGS="-O3 -msse4.2 -mno-avx -mno-avx2 -mno-fma -mno-f16c -mno-bmi -mno-bmi2"

# MinGW-w64 <= 11 defines PROCESS_POWER_THROTTLING_STATE & ThreadPowerThrottling,
# but lacks the THREAD_POWER_THROTTLING_* aliases used by ggml-cpu.c.
# Probe headers so newer MinGW-w64 toolchains that already define them are unaffected.
COMPAT_DEFS=""
if ! printf '#include <windows.h>\nTHREAD_POWER_THROTTLING_STATE t;\n' \
  | x86_64-w64-mingw32-gcc-posix -x c -c - -o /dev/null 2>/dev/null; then
  COMPAT_DEFS="-DTHREAD_POWER_THROTTLING_STATE=PROCESS_POWER_THROTTLING_STATE -DTHREAD_POWER_THROTTLING_CURRENT_VERSION=PROCESS_POWER_THROTTLING_CURRENT_VERSION -DTHREAD_POWER_THROTTLING_EXECUTION_SPEED=PROCESS_POWER_THROTTLING_EXECUTION_SPEED"
fi

# Ubuntu's prebuilt libmingwex.a (gdtoa: strtodg.o / misc.o) was compiled with
# -mtune=generic and emits `rep bsf` (0xf3 0x0f 0xbc), which objdump decodes as
# `tzcnt`. Route __mingw_strtod* to msvcrt.dll and __mingw_v*printf to ucrtbase.dll
# (with msvcrt fallback) so libmingwex.a's gdtoa objects are never linked.
SHIM_C="$WORK_DIR/mingw_n5030_shim.c"
SHIM_OBJ="$WORK_DIR/mingw_n5030_shim.o"
cat > "$SHIM_C" << 'EOF'
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>

extern double __cdecl (*__MINGW_IMP_SYMBOL(strtod))(const char *, char **);

typedef int (__cdecl *stdio_common_vsprintf_fn)(
    unsigned __int64 options,
    char *buffer,
    size_t bufferCount,
    const char *format,
    void *locale,
    va_list argList
);

static stdio_common_vsprintf_fn get_ucrt_vsprintf(void) {
    static stdio_common_vsprintf_fn cached = NULL;
    stdio_common_vsprintf_fn fn = __atomic_load_n(&cached, __ATOMIC_ACQUIRE);
    if (!fn) {
        HMODULE h = GetModuleHandleA("ucrtbase.dll");
        if (!h) {
            h = LoadLibraryA("ucrtbase.dll");
        }
        if (h) {
            fn = (stdio_common_vsprintf_fn)(void *)GetProcAddress(h, "__stdio_common_vsprintf");
            if (fn) {
                __atomic_store_n(&cached, fn, __ATOMIC_RELEASE);
            }
        }
    }
    return fn;
}

int __mingw_vsnprintf(char *buf, size_t n, const char *fmt, va_list ap) {
    stdio_common_vsprintf_fn fn = get_ucrt_vsprintf();
    if (fn) {
        /* _CRT_INTERNAL_PRINTF_STANDARD_SNPRINTF_BEHAVIOR = 0x0002ULL */
        return fn(0x0002ULL, buf, n, fmt, NULL, ap);
    }
    return _vsnprintf(buf, n, fmt, ap);
}

int __mingw_vsprintf(char *buf, const char *fmt, va_list ap) {
    stdio_common_vsprintf_fn fn = get_ucrt_vsprintf();
    if (fn) {
        return fn(0x0002ULL, buf, (size_t)-1, fmt, NULL, ap);
    }
    return vsprintf(buf, fmt, ap);
}

int __mingw_vfprintf(FILE *stream, const char *fmt, va_list ap) {
    char stack_buf[2048];
    va_list ap_copy;
    va_copy(ap_copy, ap);
    int len = __mingw_vsnprintf(stack_buf, sizeof(stack_buf), fmt, ap_copy);
    va_end(ap_copy);
    if (len < 0) {
        return vfprintf(stream, fmt, ap);
    }
    if ((size_t)len < sizeof(stack_buf)) {
        size_t written = fwrite(stack_buf, 1, (size_t)len, stream);
        return written == (size_t)len ? len : -1;
    }
    char *heap_buf = (char *)malloc((size_t)len + 1);
    if (!heap_buf) {
        return vfprintf(stream, fmt, ap);
    }
    int len2 = __mingw_vsnprintf(heap_buf, (size_t)len + 1, fmt, ap);
    int ret = -1;
    if (len2 >= 0) {
        size_t written = fwrite(heap_buf, 1, (size_t)len2, stream);
        ret = (written == (size_t)len2) ? len2 : -1;
    }
    free(heap_buf);
    return ret;
}

double __strtod(const char * __restrict__ nptr, char ** __restrict__ endptr) {
    return (*__MINGW_IMP_SYMBOL(strtod))(nptr, endptr);
}

double __mingw_strtod(const char * __restrict__ nptr, char ** __restrict__ endptr) {
    return (*__MINGW_IMP_SYMBOL(strtod))(nptr, endptr);
}

float __strtof(const char * __restrict__ nptr, char ** __restrict__ endptr) {
    return (float)(*__MINGW_IMP_SYMBOL(strtod))(nptr, endptr);
}

float __mingw_strtof(const char * __restrict__ nptr, char ** __restrict__ endptr) {
    return (float)(*__MINGW_IMP_SYMBOL(strtod))(nptr, endptr);
}

long double __strtold(const char * __restrict__ nptr, char ** __restrict__ endptr) {
    return (long double)(*__MINGW_IMP_SYMBOL(strtod))(nptr, endptr);
}

long double __mingw_strtold(const char * __restrict__ nptr, char ** __restrict__ endptr) {
    return (long double)(*__MINGW_IMP_SYMBOL(strtod))(nptr, endptr);
}

long double strtold(const char * __restrict__ nptr, char ** __restrict__ endptr) {
    return (long double)(*__MINGW_IMP_SYMBOL(strtod))(nptr, endptr);
}
EOF
x86_64-w64-mingw32-gcc-posix -O3 -march=silvermont -mno-avx -mno-avx2 -mno-fma -mno-f16c -mno-bmi -mno-bmi2 \
  -c "$SHIM_C" -o "$SHIM_OBJ"

echo "[build-whisper-n5030] Configuring CMake (MinGW-w64 POSIX, SSE4.2 static)..."
cmake -S "$SRC" -B "$BUILD" -G Ninja \
  -DCMAKE_SYSTEM_NAME=Windows \
  -DCMAKE_SYSTEM_PROCESSOR=x86_64 \
  -DCMAKE_C_COMPILER=x86_64-w64-mingw32-gcc-posix \
  -DCMAKE_CXX_COMPILER=x86_64-w64-mingw32-g++-posix \
  -DCMAKE_RC_COMPILER=x86_64-w64-mingw32-windres \
  -DCMAKE_BUILD_TYPE=Release \
  -DBUILD_SHARED_LIBS=OFF \
  -DGGML_NATIVE=OFF \
  -DGGML_BACKEND_DL=OFF \
  -DGGML_CPU_ALL_VARIANTS=OFF \
  -DGGML_SSE42=ON \
  -DGGML_AVX=OFF \
  -DGGML_AVX2=OFF \
  -DGGML_FMA=OFF \
  -DGGML_F16C=OFF \
  -DGGML_BMI2=OFF \
  -DGGML_AVX512=OFF \
  -DGGML_OPENMP=OFF \
  -DWHISPER_BUILD_EXAMPLES=ON \
  -DWHISPER_BUILD_SERVER=ON \
  -DWHISPER_BUILD_TESTS=OFF \
  -DCMAKE_C_FLAGS="$ISA_FLAGS $COMPAT_DEFS" \
  -DCMAKE_CXX_FLAGS="$ISA_FLAGS $COMPAT_DEFS" \
  -DCMAKE_EXE_LINKER_FLAGS="$SHIM_OBJ -static -static-libgcc -static-libstdc++"

echo "[build-whisper-n5030] Verifying CMakeCache.txt ISA flags..."
for flag in GGML_NATIVE GGML_AVX GGML_AVX2 GGML_FMA GGML_F16C GGML_BMI2 GGML_AVX512 GGML_OPENMP; do
  if grep -Eq "^${flag}:BOOL=ON$" "$BUILD/CMakeCache.txt"; then
    echo "ERROR: $flag unexpectedly enabled in $BUILD/CMakeCache.txt" >&2
    exit 1
  fi
done

echo "[build-whisper-n5030] Building whisper-server..."
cmake --build "$BUILD" --target whisper-server -j"$(nproc)"

EXE="$(find "$BUILD" -type f -name 'whisper-server.exe' | head -n 1)"
if [[ -z "$EXE" || ! -f "$EXE" ]]; then
  echo "ERROR: whisper-server.exe not found under $BUILD" >&2
  exit 1
fi

echo "[build-whisper-n5030] Stripping debug symbols from $EXE..."
x86_64-w64-mingw32-strip "$EXE"

cp "$EXE" "$OUT_EXE"
echo "[build-whisper-n5030] Built $OUT_EXE ($(stat -c%s "$OUT_EXE") bytes)"
