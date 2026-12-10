use std::{env, path::PathBuf};

fn main() {
    let assets =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"))
            .join("../../assets");
    let resource = assets.join("apollo.rc");
    println!("cargo:rerun-if-changed={}", resource.display());
    println!(
        "cargo:rerun-if-changed={}",
        assets.join("apollo.ico").display()
    );

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version =
            env::var("CARGO_PKG_VERSION").expect("Cargo package version must be available");
        let macros = [
            format!(
                "APOLLO_VERSION_MAJOR={}",
                env::var("CARGO_PKG_VERSION_MAJOR")
                    .expect("Cargo package major version must be available")
            ),
            format!(
                "APOLLO_VERSION_MINOR={}",
                env::var("CARGO_PKG_VERSION_MINOR")
                    .expect("Cargo package minor version must be available")
            ),
            format!(
                "APOLLO_VERSION_PATCH={}",
                env::var("CARGO_PKG_VERSION_PATCH")
                    .expect("Cargo package patch version must be available")
            ),
            format!("APOLLO_VERSION_STRING=\"{version}\""),
        ];

        // RC runs from the member directory. Supply the shared asset directory.
        embed_resource::compile(
            resource,
            embed_resource::ParamsMacrosAndIncludeDirs(&macros, [&assets]),
        )
        .manifest_optional()
        .expect("Apollo's Windows resources must compile");
    }
}
