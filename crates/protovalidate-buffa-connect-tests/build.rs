//! Generates the echo service with `connectrpc-build`, then its validators
//! and the `validated_services` wrapper with this workspace's plugin.

use std::path::PathBuf;

use buffa::Message as _;
use buffa_codegen::generated::{compiler::CodeGeneratorRequest, descriptor::FileDescriptorSet};

#[expect(clippy::expect_used, reason = "build script: fail loudly")]
fn main() {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let generated = out_dir.join("gen");
    std::fs::create_dir_all(&generated).expect("create gen dir");
    connectrpc_build::Config::new()
        .files(&["proto/echo/v1/echo.proto"])
        .includes(&["proto", "../protovalidate-buffa-protos/proto"])
        .out_dir(&generated)
        .include_file("mod.rs")
        .emit_descriptor_set("descriptors.bin")
        .compile()
        .expect("connectrpc-build");

    let bytes = std::fs::read(generated.join("descriptors.bin")).expect("descriptor set");
    let set = FileDescriptorSet::decode_from_slice(&bytes).expect("decode descriptor set");
    let request = CodeGeneratorRequest {
        file_to_generate: vec!["echo/v1/echo.proto".into()],
        proto_file: set.file,
        ..Default::default()
    };
    let scanned = protoc_gen_protovalidate_buffa::scan::gather(&request).expect("scan");
    let options = protoc_gen_protovalidate_buffa::emit::Options {
        proto_module: "crate::generated".into(),
        validated_services: Some("crate::generated".into()),
        strict: true,
        ..Default::default()
    };
    let validators = out_dir.join("pv");
    std::fs::create_dir_all(&validators).expect("create pv dir");
    for file in protoc_gen_protovalidate_buffa::emit::render_request(&request, &scanned, &options)
        .expect("render validators")
    {
        std::fs::write(
            validators.join(file.name.expect("file name")),
            file.content.expect("file content"),
        )
        .expect("write validator");
    }
    let mounts = format!(
        "#[path = {:?}]\npub mod generated;\n#[path = {:?}]\npub mod pv;\n",
        generated.join("mod.rs").to_str().expect("UTF-8 path"),
        validators.join("mod.rs").to_str().expect("UTF-8 path"),
    );
    std::fs::write(out_dir.join("mounts.rs"), mounts).expect("write mounts");
    println!("cargo:rerun-if-changed=proto");
}
