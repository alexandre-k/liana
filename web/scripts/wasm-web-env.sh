# Source before building C dependencies for wasm32-unknown-unknown (browser UI target).
# Uses wasi-sdk's clang and libc headers only for compiling; code that would need libc at
# link time must not be reachable from the browser build.
: "${WASI_SDK:?set WASI_SDK to the wasi-sdk directory}"
export CC_wasm32_unknown_unknown="$WASI_SDK/bin/clang"
export AR_wasm32_unknown_unknown="$WASI_SDK/bin/llvm-ar"
export CFLAGS_wasm32_unknown_unknown="--sysroot=$WASI_SDK/share/wasi-sysroot -isystem $WASI_SDK/share/wasi-sysroot/include/wasm32-wasip1 -D_WASI_EMULATED_SIGNAL -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_MMAN -D__wasi__"
export LIBSQLITE3_FLAGS="-DSQLITE_THREADSAFE=0 -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_OMIT_WAL"
