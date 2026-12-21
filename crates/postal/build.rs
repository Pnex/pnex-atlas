//! With the feature `c-oracle` only: static link of `libpostal.a`, the reference of the differential tests.
//! `PNEX_ATLAS_LIBPOSTAL_DIR` holds `lib/libpostal.a` (default: `/usr/local`).
fn main() {
    println!("cargo:rerun-if-env-changed=PNEX_ATLAS_LIBPOSTAL_DIR");
    if std::env::var_os("CARGO_FEATURE_C_ORACLE").is_none() {
        return;
    }
    let dir = std::env::var("PNEX_ATLAS_LIBPOSTAL_DIR").unwrap_or_else(|_| "/usr/local".into());
    assert!(
        std::path::Path::new(&format!("{dir}/lib/libpostal.a")).exists(),
        "feature c-oracle: no {dir}/lib/libpostal.a"
    );
    println!("cargo:rustc-link-search=native={dir}/lib");
    println!("cargo:rustc-link-lib=static=postal");
    println!("cargo:rustc-link-lib=m");
}
