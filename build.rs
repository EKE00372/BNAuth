use std::{env, fs, path::PathBuf, process::Command};

fn read_asset(path: &str) -> Vec<u8> {
    println!("cargo:rerun-if-changed={path}");
    fs::read(path).unwrap_or_else(|error| panic!("cannot read {path}: {error}"))
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let font = read_asset("assets/fonts/NowarSansTW-Regular.ttf");
    let mut licenses = read_asset("LICENSE");
    licenses.extend_from_slice(b"\n\n");
    licenses.extend(read_asset("THIRD_PARTY_NOTICES.txt"));
    for (name, bytes) in [("font.zlib", font), ("licenses.zlib", licenses)] {
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 9);
        fs::write(out.join(name), compressed)
            .unwrap_or_else(|error| panic!("cannot write {name}: {error}"));
    }

    println!("cargo:rerun-if-changed=assets/icon/BNAuth.rc");
    println!("cargo:rerun-if-changed=assets/icon/BNAuth.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let resource = out.join("BNAuth.res");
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
