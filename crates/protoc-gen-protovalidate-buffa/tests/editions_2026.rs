//! Edition 2026 files: buffa's bundled `descriptor.proto` doesn't know
//! `EDITION_2026` yet, so the edition arrives as an unknown field. The plugin
//! must still treat the file as an editions file (explicit presence by
//! default) and declare that it supports it.

use std::{
    io::Write as _,
    process::{Command, Stdio},
};

use buffa::{ExtensionSet as _, Message as _};
use buffa_codegen::generated::{
    compiler::{CodeGeneratorRequest, CodeGeneratorResponse},
    descriptor::{
        DescriptorProto, Edition, FieldDescriptorProto, FieldOptions, FileDescriptorProto,
        field_descriptor_proto::{Label, Type},
    },
};
use protoc_gen_protovalidate_buffa::editions::{
    EDITION_2026, MAXIMUM_EDITION, edition_from_unknown_fields, file_edition,
};
use protoc_gen_protovalidate_buffa::scan::{FieldKind, gather};

/// A file whose one message has a `string name = 1` with a `required` rule.
fn file(syntax: &str, edition: Option<Edition>) -> FileDescriptorProto {
    let mut options = FieldOptions::default();
    options.set_extension(
        &protovalidate_buffa_protos::buf::validate::__buffa::ext::FIELD,
        protovalidate_buffa_protos::buf::validate::FieldRules {
            required: Some(true),
            ..Default::default()
        },
    );
    FileDescriptorProto {
        name: Some("e.proto".into()),
        package: Some("e.v1".into()),
        syntax: Some(syntax.into()),
        edition,
        message_type: vec![DescriptorProto {
            name: Some("M".into()),
            field: vec![FieldDescriptorProto {
                name: Some("name".into()),
                number: Some(1),
                label: Some(Label::LABEL_OPTIONAL),
                r#type: Some(Type::TYPE_STRING),
                json_name: Some("name".into()),
                options: options.into(),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
}

/// An editions file declaring `edition = "2026"`, decoded the way the plugin
/// receives it: field 14 (`edition`) is 1002, which buffa can't name.
fn file_2026() -> FileDescriptorProto {
    let mut bytes = file("editions", None).encode_to_vec();
    // Tag 14, wire type varint (0x70), then 1002 as a varint.
    bytes.extend_from_slice(&[0x70, 0xEA, 0x07]);
    FileDescriptorProto::decode_from_slice(&bytes).expect("decode")
}

fn field_kind(file: FileDescriptorProto) -> FieldKind {
    let request = CodeGeneratorRequest {
        file_to_generate: vec!["e.proto".into()],
        proto_file: vec![file],
        ..Default::default()
    };
    gather(&request)
        .expect("gather")
        .remove(0)
        .field_rules
        .remove(0)
        .field_type
}

#[test]
fn buffa_still_needs_the_edition_2026_workaround() {
    let f = file_2026();
    assert!(
        f.edition.is_none(),
        "buffa decodes EDITION_2026 now: delete `edition_from_unknown_fields` \
         and read `file.edition` directly"
    );
    assert_eq!(edition_from_unknown_fields(&f), Some(EDITION_2026));
}

#[test]
fn a_2026_file_is_an_editions_file_with_explicit_presence() {
    assert_eq!(file_edition(&file_2026()), Some(EDITION_2026));
    let explicit = |k: FieldKind| matches!(k, FieldKind::Optional(inner) if matches!(*inner, FieldKind::String));
    // Edition 2026 defaults to explicit presence, as 2023 does.
    assert!(explicit(field_kind(file_2026())));
    assert!(explicit(field_kind(file(
        "editions",
        Some(Edition::EDITION_2023)
    ))));
    // proto3's implicit presence is a plain value.
    assert!(matches!(
        field_kind(file("proto3", None)),
        FieldKind::String
    ));
}

#[test]
fn the_plugin_declares_edition_2026() {
    let request = CodeGeneratorRequest {
        file_to_generate: vec!["e.proto".into()],
        proto_file: vec![file_2026()],
        ..Default::default()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_protoc-gen-protovalidate-buffa"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start plugin");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&request.encode_to_vec())
        .expect("write request");
    let output = child.wait_with_output().expect("plugin output");
    let response = CodeGeneratorResponse::decode_from_slice(&output.stdout).expect("decode");
    assert!(response.error.is_none(), "{:?}", response.error);
    assert_eq!(response.maximum_edition, Some(MAXIMUM_EDITION));
    assert_eq!(MAXIMUM_EDITION, EDITION_2026);
    assert_ne!(response.file.len(), 0);
}
