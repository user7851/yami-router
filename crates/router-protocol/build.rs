fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../../development/protocol/router_module.proto");
    println!("cargo:rerun-if-changed=../../development/protocol/router_link.proto");
    println!("cargo:rerun-if-changed=../../development/protocol/router_link_next.proto");
    let protoc = protoc_bin_vendored::protoc_bin_path()?;
    let mut prost = prost_build::Config::new();
    prost.protoc_executable(&protoc);
    prost.file_descriptor_set_path(
        std::path::PathBuf::from(std::env::var("OUT_DIR")?).join("file_descriptor_set.bin"),
    );
    tonic_prost_build::configure()
        .build_transport(false)
        .compile_with_config(
            prost,
            &["../../development/protocol/router_module.proto"],
            &["../../development/protocol"],
        )?;

    let mut link = prost_build::Config::new();
    link.protoc_executable(protoc);
    tonic_prost_build::configure()
        .build_transport(false)
        .compile_with_config(
            link,
            &[
                "../../development/protocol/router_link.proto",
                "../../development/protocol/router_link_next.proto",
            ],
            &["../../development/protocol"],
        )?;

    Ok(())
}
