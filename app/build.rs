use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("Cargo did not provide CARGO_MANIFEST_DIR"),
    );
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo did not provide OUT_DIR"));
    let build_dir = out_dir.join("native-build");
    let library_dir = build_dir.join("lib");
    let mut configure_args = vec![
        "-S".to_string(),
        manifest_dir.join("native").display().to_string(),
        "-B".to_string(),
        build_dir.display().to_string(),
        "-DCMAKE_BUILD_TYPE=Release".to_string(),
        format!("-DCMAKE_LIBRARY_OUTPUT_DIRECTORY={}", library_dir.display()),
    ];

    let ct2_install = env::var_os("CT2_INSTALL").map(PathBuf::from);
    configure_args.push(format!(
        "-DCT2_INSTALL={}",
        ct2_install
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default()
    ));
    configure_args.push(format!(
        "-DCMAKE_PREFIX_PATH={}",
        ct2_install
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default()
    ));
    if let Some(path) = &ct2_install {
        if !path.is_dir() {
            panic!(
                "CT2_INSTALL does not point to a directory: {}",
                path.display()
            );
        }
        let package_config = path.join("lib/cmake/ctranslate2");
        if package_config.is_dir() {
            configure_args.push(format!("-Dctranslate2_DIR={}", package_config.display()));
        } else {
            configure_args.push("-Dctranslate2_DIR=".into());
        }
    } else {
        configure_args.push("-Dctranslate2_DIR=".into());
    }

    let configured = Command::new("cmake")
        .args(&configure_args)
        .status()
        .expect("Could not execute CMake to configure the native translation bridge");
    assert!(
        configured.success(),
        "Native bridge CMake configuration failed"
    );

    let built = Command::new("cmake")
        .arg("--build")
        .arg(&build_dir)
        .args(["--parallel", "4"])
        .status()
        .expect("Could not execute CMake to build the native translation bridge");
    assert!(built.success(), "Native translation bridge build failed");

    println!("cargo:rustc-link-search=native={}", library_dir.display());
    println!("cargo:rustc-link-lib=dylib=indic_standalone_native");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", library_dir.display());
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/lib");
    if let Some(path) = ct2_install {
        println!(
            "cargo:rustc-link-arg=-Wl,-rpath,{}",
            path.join("lib").display()
        );
    }
    println!("cargo:rerun-if-env-changed=CT2_INSTALL");
    println!("cargo:rerun-if-changed=native/CMakeLists.txt");
    println!("cargo:rerun-if-changed=native/bridge.cpp");
    println!("cargo:rerun-if-changed=native/pdf_writer.cpp");
}
