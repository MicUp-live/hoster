fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUBBERBAND_LIB_DIR");

    if let Ok(lib_dir) = std::env::var("RUBBERBAND_LIB_DIR") {
        let trimmed = lib_dir.trim();
        if !trimmed.is_empty() {
            println!("cargo:rustc-link-search=native={trimmed}");
            println!("cargo:rustc-link-lib=rubberband");
            return;
        }
    }

    if pkg_config::Config::new()
        .atleast_version("3.0")
        .probe("rubberband")
        .is_err()
    {
        // Fallback for environments where librubberband is installed without pkg-config metadata.
        println!("cargo:rustc-link-lib=rubberband");
    }
}
