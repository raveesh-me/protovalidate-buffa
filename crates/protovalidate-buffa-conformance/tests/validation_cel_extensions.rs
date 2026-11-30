//! protovalidate's CEL extensions and `dyn`, through generated validators
//! (owned messages and views): `unique()`, `isInf(sign)`, `getField()`,
//! `dyn()` and mixed-type list literals.

use buffa::{HasMessageView, Message};
use protovalidate_buffa::{Validate, ValidationError};

#[allow(
    clippy::all,
    clippy::pedantic,
    clippy::nursery,
    dead_code,
    elided_lifetimes_in_paths,
    missing_debug_implementations,
    missing_docs,
    non_camel_case_types,
    unreachable_pub,
    unused_imports,
    rustdoc::broken_intra_doc_links,
    rustdoc::invalid_html_tags,
    reason = "buffa-build generated code"
)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/_include.rs"));
}

use generated::validation::cel_extensions::{
    Dyn, DynMissing, GetField, GetFieldMissing, InfSign, MixedLists, UniqueScalars,
};

/// Validates the owned message and its view; both must agree.
fn results<M>(message: &M) -> Vec<Result<(), ValidationError>>
where
    M: Message + Validate + HasMessageView,
    for<'a> M::View<'a>: Validate,
{
    let bytes = message.encode_to_vec();
    let view = M::decode_view(&bytes).expect("decode view");
    vec![message.validate(), view.validate()]
}

fn violated<M>(message: &M) -> Vec<String>
where
    M: Message + Validate + HasMessageView,
    for<'a> M::View<'a>: Validate,
{
    let mut out: Option<Vec<String>> = None;
    for result in results(message) {
        let ids = result.err().map_or_else(Vec::new, |e| {
            assert!(e.compile_error.is_none(), "{e:?}");
            assert!(e.runtime_error.is_none(), "{e:?}");
            e.violations
                .into_iter()
                .map(|v| v.rule_id.into_owned())
                .collect()
        });
        if let Some(prev) = &out {
            assert_eq!(prev, &ids, "owned and view disagree");
        }
        out = Some(ids);
    }
    out.unwrap_or_default()
}

fn runtime_error<M>(message: &M) -> String
where
    M: Message + Validate + HasMessageView,
    for<'a> M::View<'a>: Validate,
{
    let mut reason = String::new();
    for result in results(message) {
        reason = result
            .expect_err("runtime error")
            .runtime_error
            .expect("runtime error");
    }
    reason
}

#[test]
fn unique_follows_cel_equality() {
    assert_eq!(violated(&UniqueScalars::default()), Vec::<String>::new());
    let distinct = UniqueScalars {
        ints: vec![1, 2, 3],
        uints: vec![1, 2],
        doubles: vec![f64::NAN, f64::NAN, 1.0],
        bools: vec![true, false],
        strings: vec!["a".into(), "b".into()],
        blobs: vec![b"a".to_vec(), b"b".to_vec()],
        ..Default::default()
    };
    // NaN equals nothing, so two NaNs are distinct.
    assert_eq!(violated(&distinct), Vec::<String>::new());
    let repeated = UniqueScalars {
        ints: vec![1, 2, 1],
        uints: vec![7, 7],
        // -0.0 == 0.0
        doubles: vec![0.0, -0.0],
        bools: vec![true, true],
        strings: vec!["a".into(), "a".into()],
        blobs: vec![b"a".to_vec(), b"a".to_vec()],
        ..Default::default()
    };
    assert_eq!(
        violated(&repeated),
        [
            "unique.ints",
            "unique.uints",
            "unique.doubles",
            "unique.bools",
            "unique.strings",
            "unique.blobs"
        ]
    );
}

#[test]
fn is_inf_takes_a_sign() {
    let inf = |positive, negative, either| InfSign {
        positive,
        negative,
        either,
        ..Default::default()
    };
    assert_eq!(violated(&inf(1.0, 1.0, 1.0)), Vec::<String>::new());
    // Negative infinity isn't isInf(1); positive isn't isInf(-1).
    assert_eq!(
        violated(&inf(f64::NEG_INFINITY, f64::INFINITY, 0.0)),
        Vec::<String>::new()
    );
    assert_eq!(
        violated(&inf(f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY)),
        ["inf.positive", "inf.negative", "inf.either"]
    );
    assert_eq!(violated(&inf(0.0, 0.0, f64::INFINITY)), ["inf.either"]);
    assert_eq!(
        violated(&inf(f64::NAN, f64::NAN, f64::NAN)),
        Vec::<String>::new()
    );
}

#[test]
fn get_field_reads_the_named_field() {
    assert_eq!(violated(&GetField::default()), Vec::<String>::new());
    let ok = GetField {
        name: "ok".into(),
        count: 10,
        ..Default::default()
    };
    assert_eq!(violated(&ok), Vec::<String>::new());
    let bad = GetField {
        name: "no".into(),
        count: 11,
        ..Default::default()
    };
    assert_eq!(violated(&bad), ["get_field", "get_field.dyn"]);
}

#[test]
fn get_field_on_a_missing_field_is_a_runtime_error() {
    let reason = runtime_error(&GetFieldMissing::default());
    assert!(reason.contains("no such field: nope"), "{reason}");
}

#[test]
fn dyn_keeps_scalars_and_defers_message_fields_to_run_time() {
    assert_eq!(violated(&Dyn::default()), Vec::<String>::new());
    let bad = Dyn {
        name: "bad".into(),
        count: 11,
        ..Default::default()
    };
    assert_eq!(violated(&bad), ["dyn.scalar", "dyn.message_field"]);
    let reason = runtime_error(&DynMissing::default());
    assert!(reason.contains("no such field: nope"), "{reason}");
}

#[test]
fn mixed_lists_compare_under_cel_equality() {
    let none = MixedLists::default();
    // count 0 and name "" are in neither list.
    assert_eq!(violated(&none), ["mixed.in"]);
    for (name, count) in [("a", 0), ("", 1)] {
        let m = MixedLists {
            name: name.into(),
            count,
            ..Default::default()
        };
        assert_eq!(violated(&m), Vec::<String>::new(), "{name:?} {count}");
    }
}
