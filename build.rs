use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/icon/BNAuth.rc");
    println!("cargo:rerun-if-changed=assets/icon/BNAuth.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let resource = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("BNAuth.res");
    let output = Command::new("rc.exe")
        .current_dir(manifest.join("assets/icon"))
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg("BNAuth.rc")
        .output()
        .expect("Windows Resource Compiler (rc.exe) is required; run build.cmd");

    assert!(
        output.status.success(),
        "Windows icon resource compilation failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("cargo:rustc-link-arg-bin=BNAuth={}", resource.display());
}
