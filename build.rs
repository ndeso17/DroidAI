// Build script: compile the llama.cpp shim and tell cargo where llama lives.
//
// Env
//   LLAMA_SRC      llama.cpp checkout (default /tmp/llama.cpp) - for llama.h
//   LLAMA_LIB_DIR  dir with libllama.so + libggml*.so
//                  default: /tmp/llama-android-arm64/bin for android targets,
//                           /tmp/llama.cpp/build/bin for host
//   ANDROID_NDK_ROOT  needed to pick the NDK clang for the shim on Android
//
// Note: llama.cpp is a *shared* library here. That is deliberate - the Android
// .so stays small and the same .so files can be pushed to the device or kept in
// jniLibs. Linking `llama` statically would make one 80 MB .so and take minutes
// to link on a phone-class machine.

use std::path::PathBuf;

fn main() {
    let src = PathBuf::from(std::env::var("LLAMA_SRC").unwrap_or_else(|_| "/tmp/llama.cpp".into()));
    let inc = src.join("include");
    if !inc.join("llama.h").exists() {
        panic!(
            "llama.h not found in {} -- set LLAMA_SRC to your llama.cpp checkout",
            inc.display()
        );
    }

    let target = std::env::var("TARGET").unwrap();
    let android = target.contains("android");
    let lib_dir = PathBuf::from(std::env::var("LLAMA_LIB_DIR").unwrap_or_else(|_| {
        if android {
            "/tmp/llama-android-arm64/bin".to_string()
        } else {
            "/tmp/llama.cpp/build/bin".to_string()
        }
    }));
    if !lib_dir.join("libllama.so").exists() {
        panic!(
            "libllama.so not found in {} -- set LLAMA_LIB_DIR",
            lib_dir.display()
        );
    }

    let mut cc = cc::Build::new();
    cc.file("csrc/ai_engine.c")
        .include(&inc)
        .warnings(false)
        .opt_level(2);
    // llama.h pulls ggml.h (ggml/include) and, for a few macros, ggml-cpu.
    for extra in ["ggml/include", "ggml/src", "ggml/src/ggml-cpu"] {
        let p = src.join(extra);
        if p.exists() {
            cc.include(p);
        }
    }

    if android {
        // cc crate honours CC_<target>; point it at the NDK clang for this ABI.
        let abi = if target.starts_with("aarch64") {
            "aarch64-linux-android"
        } else if target.starts_with("armv7") {
            "armv7a-linux-androideabi"
        } else if target.starts_with("x86_64") {
            "x86_64-linux-android"
        } else {
            "i686-linux-android"
        };
        let api = std::env::var("AI_ANDROID_API").unwrap_or_else(|_| "26".into());
        if let Ok(ndk) = std::env::var("ANDROID_NDK_ROOT") {
            let bindir = PathBuf::from(&ndk).join("toolchains/llvm/prebuilt/linux-x86_64/bin");
            let clang = bindir.join(format!("{abi}{api}-clang"));
            if clang.exists() {
                let cc_var = format!("CC_{}", target.replace('-', "_"));
                let ar_var = format!("AR_{}", target.replace('-', "_"));
                if std::env::var_os(&cc_var).is_none() {
                    std::env::set_var(&cc_var, &clang);
                }
                if std::env::var_os(&ar_var).is_none() {
                    std::env::set_var(&ar_var, bindir.join("llvm-ar"));
                }
            }
        }
    }

    cc.compile("ai_engine");

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=dylib=llama");
    if !android {
        // Host: make the shared libs findable at runtime without LD_LIBRARY_PATH.
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib_dir.display());
    } else {
        // Android: the .so files are shipped in the APK's lib/<abi>/ and the
        // loader resolves them there; only the link-time path matters.
        println!("cargo:rustc-link-arg=-Wl,-soname,libandroid_ai.so");
    }
    println!("cargo:rerun-if-changed=csrc/ai_engine.c");
    println!("cargo:rerun-if-env-changed=LLAMA_SRC");
    println!("cargo:rerun-if-env-changed=LLAMA_LIB_DIR");
    println!("cargo:rerun-if-env-changed=ANDROID_NDK_ROOT");
}
