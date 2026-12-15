# Source this before building web/core for wasm32-wasip1.
# Point WASI_SDK at an unpacked wasi-sdk (https://github.com/WebAssembly/wasi-sdk/releases, tested with 25.0).
: "${WASI_SDK:?set WASI_SDK to the wasi-sdk directory}"
export CC_wasm32_wasip1=$WASI_SDK/bin/clang AR_wasm32_wasip1=$WASI_SDK/bin/ar
export CFLAGS_wasm32_wasip1="--sysroot=$WASI_SDK/share/wasi-sysroot -D_WASI_EMULATED_SIGNAL -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_MMAN -D_WASI_EMULATED_GETPID"
export LIBSQLITE3_FLAGS="-DSQLITE_THREADSAFE=0 -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_OMIT_WAL"
