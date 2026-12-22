fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../../development/protocol/router_link_next.proto");
    let mut link = prost_build::Config::new();
    link.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);
    tonic_prost_build::configure()
        .build_transport(false)
        .compile_with_config(
            link,
            &["../../development/protocol/router_link_next.proto"],
            &["../../development/protocol"],
        )?;

    Ok(())
}
