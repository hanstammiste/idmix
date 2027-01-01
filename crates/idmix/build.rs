use std::{env, path::PathBuf, process::Command};

fn pkg_config(flag: &str) -> String {
    let output = Command::new(env::var_os("PKG_CONFIG").unwrap_or_else(|| "pkg-config".into()))
        .args([flag, "libpipewire-0.3 >= 1.0"])
        .output()
        .expect("run pkg-config for PipeWire");
    assert!(
        output.status.success(),
        "PipeWire development files (>= 1.0) required: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("UTF-8 PipeWire build flags")
}

fn run(command: &mut Command) {
    assert!(
        command.status().expect("run C build tool").success(),
        "{command:?} failed"
    );
}

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let source = "src/analysis/capture.c";
    println!("cargo:rerun-if-changed={source}");
    for key in [
        "CC",
        "AR",
        "CFLAGS",
        "PKG_CONFIG",
        "PKG_CONFIG_PATH",
        "PKG_CONFIG_LIBDIR",
        "PKG_CONFIG_SYSROOT_DIR",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join("capture.o");
    run(
        Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .args(["-std=gnu11", "-O2", "-fPIC"])
            .args(pkg_config("--cflags").split_whitespace())
            .args(env::var("CFLAGS").unwrap_or_default().split_whitespace())
            .args(["-c", source, "-o"])
            .arg(&object),
    );
    run(
        Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()))
            .arg("crs")
            .arg(out.join("libidmix_capture.a"))
            .arg(object),
    );

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=idmix_capture");
    for flag in pkg_config("--libs").split_whitespace() {
        if let Some(path) = flag.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={path}");
        } else if let Some(lib) = flag.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={lib}");
        } else {
            println!("cargo:rustc-link-arg={flag}");
        }
    }
}
