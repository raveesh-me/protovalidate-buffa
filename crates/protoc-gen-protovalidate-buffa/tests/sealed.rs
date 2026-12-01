//! `sealed_wrapper` + `sealed_bound`: each validated trait gets a supertrait,
//! in a private module next to it, implemented only for the wrapper around
//! a type implementing the bound. Off by default, and output without it is
//! unchanged.

use std::io::Write as _;
use std::process::{Command, Stdio};

use buffa::Message as _;
use buffa_codegen::generated::{
    compiler::{CodeGeneratorRequest, CodeGeneratorResponse},
    descriptor::{
        DescriptorProto, FileDescriptorProto, MethodDescriptorProto, ServiceDescriptorProto,
    },
};

fn request(parameter: &str) -> CodeGeneratorRequest {
    CodeGeneratorRequest {
        file_to_generate: vec!["greet.proto".into()],
        proto_file: vec![FileDescriptorProto {
            name: Some("greet.proto".into()),
            package: Some("example.v1".into()),
            syntax: Some("proto3".into()),
            message_type: ["HelloRequest", "HelloResponse"]
                .iter()
                .map(|n| DescriptorProto {
                    name: Some((*n).into()),
                    ..Default::default()
                })
                .collect(),
            service: vec![ServiceDescriptorProto {
                name: Some("GreetService".into()),
                method: vec![MethodDescriptorProto {
                    name: Some("Hello".into()),
                    input_type: Some(".example.v1.HelloRequest".into()),
                    output_type: Some(".example.v1.HelloResponse".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }],
        parameter: Some(parameter.into()),
        ..Default::default()
    }
}

fn invoke(request: &CodeGeneratorRequest) -> CodeGeneratorResponse {
    let mut child = Command::new(env!("CARGO_BIN_EXE_protoc-gen-protovalidate-buffa"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start plugin");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&request.encode_to_vec())
        .expect("write request");
    let output = child.wait_with_output().expect("read plugin output");
    assert!(output.status.success(), "{:?}", output.stderr);
    CodeGeneratorResponse::decode_from_slice(&output.stdout).expect("decode response")
}

/// The generated validated file, whitespace removed for token comparison.
fn validated(parameter: &str) -> String {
    let response = invoke(&request(parameter));
    assert!(response.error.is_none(), "{:?}", response.error);
    let file = response
        .file
        .iter()
        .find(|f| {
            f.name
                .as_deref()
                .unwrap_or_default()
                .ends_with(".validated.rs")
        })
        .expect("a validated file");
    file.content
        .as_deref()
        .unwrap()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

const BASE: &str = "packaging=false,validated_services=crate::connect";

#[test]
fn the_seal_is_off_by_default() {
    let out = validated(BASE);
    assert!(!out.contains("Sealed"), "{out}");
    assert!(
        out.contains("pubtraitGreetServiceValidated:Send+Sync+'static{"),
        "{out}"
    );
}

#[test]
fn sealed_traits_name_only_the_wrapper_around_the_bound() {
    let out = validated(&format!(
        "{BASE},sealed_wrapper=::auth::Authorized,sealed_bound=crate::auth::{{package}}::{{service}}Authorized"
    ));
    assert!(
        out.contains("#[doc(hidden)]mod__greet_service_sealed{pubtraitSealed{}impl<S:crate::auth::example::v1::GreetServiceAuthorized>Sealedfor::auth::Authorized<S>{}}"),
        "{out}"
    );
    assert!(
        out.contains(
            "pubtraitGreetServiceValidated:__greet_service_sealed::Sealed+Send+Sync+'static{"
        ),
        "{out}"
    );
}

#[test]
fn a_bound_without_a_package_placeholder_works_too() {
    let out = validated(&format!(
        "{BASE},sealed_wrapper=::auth::Authorized,sealed_bound=crate::{{service}}Authorized"
    ));
    assert!(
        out.contains("impl<S:crate::GreetServiceAuthorized>Sealedfor::auth::Authorized<S>{}"),
        "{out}"
    );
}

#[test]
fn the_two_options_go_together_and_need_validated_services() {
    for (parameter, says) in [
        (
            format!("{BASE},sealed_wrapper=::auth::Authorized"),
            "sealed_wrapper and sealed_bound go together",
        ),
        (
            format!("{BASE},sealed_bound=crate::{{service}}Authorized"),
            "sealed_wrapper and sealed_bound go together",
        ),
        (
            "packaging=false,sealed_wrapper=::auth::Authorized,sealed_bound=crate::{service}Authorized".to_owned(),
            "set validated_services too",
        ),
    ] {
        let response = invoke(&request(&parameter));
        let error = response.error.unwrap_or_default();
        assert!(error.contains(says), "{parameter}: {error}");
    }
}
