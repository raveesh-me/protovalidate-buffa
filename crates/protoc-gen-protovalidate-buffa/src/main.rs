//! Reads a `CodeGeneratorRequest` on stdin, emits a `CodeGeneratorResponse`
//! on stdout.

use std::io::{self, Read, Write};

use buffa::Message;
use buffa_codegen::generated::{
    compiler::{CodeGeneratorRequest, CodeGeneratorResponse},
    descriptor::Edition,
};
use protoc_gen_protovalidate_buffa::{emit, scan};

fn main() -> anyhow::Result<()> {
    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input)?;
    let request = CodeGeneratorRequest::decode_from_slice(&input)?;

    let response = match run(&request) {
        Ok(files) => CodeGeneratorResponse {
            supported_features: Some(1 | 2), // PROTO3_OPTIONAL | SUPPORTS_EDITIONS
            minimum_edition: Some(Edition::EDITION_PROTO2 as i32),
            maximum_edition: Some(protoc_gen_protovalidate_buffa::editions::MAXIMUM_EDITION),
            file: files,
            error: None,
            ..Default::default()
        },
        Err(e) => CodeGeneratorResponse {
            error: Some(e.to_string()),
            ..Default::default()
        },
    };

    let mut out = Vec::new();
    response.encode(&mut out);
    io::stdout().write_all(&out)?;
    Ok(())
}

fn run(
    request: &CodeGeneratorRequest,
) -> anyhow::Result<Vec<buffa_codegen::generated::compiler::code_generator_response::File>> {
    let opts = parse_opts(request.parameter.as_deref().unwrap_or(""))?;
    let validators = scan::gather(request)?;
    emit::render_request(request, &validators, &opts)
}

/// Parse the `opt: [...]` parameters passed via `buf.gen.yaml`. Accepts a
/// comma-separated `key=value,flag,...` list (the format protoc / buf use
/// to invoke plugins). Unknown keys are ignored so callers can pass
/// forward-compatible options.
fn parse_opts(parameter: &str) -> anyhow::Result<emit::Options> {
    let mut opts = emit::Options::default();
    for part in parameter.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (key, value) = part.split_once('=').unwrap_or((part, "true"));
        match key.trim() {
            "validated_services" if part.contains('=') => {
                let path = value.trim();
                if path.is_empty() {
                    anyhow::bail!(
                        "validated_services needs the path protoc-gen-connect-rust's output is mounted at, e.g. validated_services=crate::connect"
                    );
                }
                opts.validated_services = Some(path.to_string());
            }
            "sealed_wrapper" if part.contains('=') => {
                let seal = opts.sealed.get_or_insert_with(|| emit::Seal {
                    wrapper: String::new(),
                    bound: String::new(),
                });
                seal.wrapper = value.trim().to_string();
            }
            "sealed_bound" if part.contains('=') => {
                let seal = opts.sealed.get_or_insert_with(|| emit::Seal {
                    wrapper: String::new(),
                    bound: String::new(),
                });
                seal.bound = value.trim().to_string();
            }
            "proto_module" if part.contains('=') => {
                opts.proto_module = value.trim().to_string();
            }
            key @ ("packaging" | "file_per_package" | "strict") => {
                let enabled = match value.trim() {
                    "true" => true,
                    "false" => false,
                    value => anyhow::bail!("{key} must be true or false, got {value:?}"),
                };
                match key {
                    "packaging" => opts.packaging = enabled,
                    "strict" => opts.strict = enabled,
                    _ => opts.file_per_package = enabled,
                }
            }
            _ => {}
        }
    }
    if let Some(seal) = &opts.sealed {
        if seal.wrapper.is_empty() || seal.bound.is_empty() {
            anyhow::bail!(
                "sealed_wrapper and sealed_bound go together, e.g. sealed_wrapper=::auth::Authorized,sealed_bound=crate::auth::{{package}}::{{service}}Authorized"
            );
        }
        if opts.validated_services.is_none() {
            anyhow::bail!(
                "sealed_wrapper and sealed_bound seal validated_services' traits; set validated_services too"
            );
        }
    }
    Ok(opts)
}
