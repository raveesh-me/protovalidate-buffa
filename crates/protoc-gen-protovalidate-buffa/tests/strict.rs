//! `strict`: a CEL rule the transpiler can't handle fails code generation
//! instead of becoming a runtime error on every `validate()`.

use protoc_gen_protovalidate_buffa::emit::{Options, render_with_options};
use protoc_gen_protovalidate_buffa::scan::{
    CelRule, FieldKind, FieldValidator, Ignore, MessageValidators, StandardRules, StringStandard,
};

/// Constructs the transpiler doesn't handle.
const UNSUPPORTED: [(&str, &str); 5] = [
    ("get_field_dynamic", "getField(this, this.name) == ''"),
    ("type_of_mixed_item", "type([1, 'a'][0]) == int"),
    ("order_mixed_item", "[1, 'a'][0] < 2"),
    ("mixed_non_scalars", "[[1], 'a'].size() == 2"),
    (
        "struct_literal",
        "google.protobuf.Duration{seconds: 1} == duration('1s')",
    ),
];

/// Constructs that are transpiled (and so pass `strict`).
const SUPPORTED: [(&str, &str); 6] = [
    ("is_inf_sign", "!(1.0).isInf(1)"),
    ("unique", "[1, 2].unique()"),
    ("get_field", "getField(this, 'name') == ''"),
    ("dyn", "dyn(1) == 1"),
    ("dyn_message", "dyn(this).name == ''"),
    ("mixed_list", "[1, 'a'].size() == 2"),
];

fn rule(id: &str, expression: &str) -> CelRule {
    CelRule {
        id: id.to_string(),
        message: String::new(),
        expression: expression.to_string(),
        is_cel_expression: false,
    }
}

fn message(message_cel: Vec<CelRule>, field_cel: Vec<CelRule>) -> MessageValidators {
    MessageValidators {
        proto_name: "test.v1.M".to_string(),
        package: "test.v1".to_string(),
        source_file: "test.proto".to_string(),
        message_cel,
        message_oneofs: Vec::new(),
        field_rules: vec![FieldValidator {
            field_number: 1,
            field_name: "name".to_string(),
            rust_name: "name".to_string(),
            field_type: FieldKind::String,
            required: false,
            ignore: Ignore::Unspecified,
            standard: StandardRules::default(),
            cel: field_cel,
            oneof_index: None,
            oneof_name: None,
            is_legacy_required: false,
            is_group: false,
        }],
        oneof_rules: Vec::new(),
        compile_error: None,
    }
}

fn options(strict: bool) -> Options {
    Options {
        strict,
        ..Options::default()
    }
}

#[test]
fn strict_names_every_unsupported_rule_and_its_expression() {
    let rules = UNSUPPORTED.iter().map(|(id, e)| rule(id, e)).collect();
    let field = vec![rule("field_get_field", "getField(this, 'x') == ''")];
    let err = render_with_options(&[message(rules, field)], &options(true))
        .expect_err("strict must fail")
        .to_string();
    assert!(
        err.contains("strict: 6 rule(s) can't be generated"),
        "{err}"
    );
    for (id, expression) in UNSUPPORTED {
        assert!(
            err.contains(&format!("`test.v1.M`: message rule `{id}`: `{expression}`")),
            "{err}"
        );
    }
    assert!(
        err.contains("`test.v1.M`: field rule `field_get_field`: `getField(this, 'x') == ''`"),
        "{err}"
    );
}

#[test]
fn without_strict_each_becomes_a_runtime_error_as_before() {
    for (id, expression) in UNSUPPORTED {
        let files = render_with_options(
            &[message(vec![rule(id, expression)], Vec::new())],
            &options(false),
        )
        .expect("non-strict generation succeeds");
        let src: String = files.into_iter().filter_map(|f| f.content).collect();
        assert!(
            src.contains(&format!("unsupported CEL: {expression}")),
            "{id}: {src}"
        );
    }
}

#[test]
fn strict_accepts_protovalidates_extensions_and_dyn() {
    let rules = SUPPORTED.iter().map(|(id, e)| rule(id, e)).collect();
    render_with_options(&[message(rules, Vec::new())], &options(true))
        .expect("transpiled rules pass strict");
}

#[test]
fn strict_accepts_rules_the_transpiler_handles() {
    let rules = vec![
        rule("size", "size(this.name) <= 3"),
        rule("prefix", "this.name.startsWith('a') || this.name == ''"),
    ];
    render_with_options(&[message(rules, Vec::new())], &options(true))
        .expect("supported rules pass strict");
}

#[test]
fn the_default_is_not_strict() {
    assert!(!Options::default().strict);
}

fn with_pattern(pattern: &str) -> MessageValidators {
    let mut m = message(Vec::new(), Vec::new());
    m.field_rules[0].standard = StandardRules {
        string: Some(StringStandard {
            pattern: Some(pattern.to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    m
}

#[test]
fn strict_rejects_a_pattern_that_isnt_re2() {
    let err = render_with_options(&[with_pattern("^a{1001}$")], &options(true))
        .expect_err("strict must fail")
        .to_string();
    assert!(
        err.contains("`test.v1.M`: pattern `^a{1001}$`: repetition count over 1000"),
        "{err}"
    );
}

#[test]
fn without_strict_an_invalid_pattern_is_a_compile_error_not_a_panic() {
    let files = render_with_options(&[with_pattern("^a{1001}$")], &options(false))
        .expect("non-strict generation succeeds");
    let src: String = files.into_iter().filter_map(|f| f.content).collect();
    assert!(src.contains("__compile_error__"), "{src}");
    assert!(!src.contains(".expect("), "{src}");
}
