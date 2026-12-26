fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if pkg_config::Config::new()
        .atleast_version("3.0")
        .probe("rubberband")
        .is_err()
    {
        // Fallback for environments where librubberband is installed without pkg-config metadata.
        println!("cargo:rustc-link-lib=rubberband");
    }
}
