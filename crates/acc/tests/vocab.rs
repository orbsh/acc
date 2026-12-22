//! Vocabulary scopes (ADR-0003, ADR-0012): scoped id tables, per-entry map keys, read-only codec.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{Decode, Field, Spec, TypedRecords, Vocab, VocabId, Vocabs, Writer};
use serde_json::json;

fn st(fields: Vec<Field>) -> Spec {
    Spec::Struct {
        fields,
        open: false,
    }
}

#[test]
fn a_vocab_interns_once_and_never_renumbers() {
    let mut vocab = Vocab::new(VocabId(1));
    assert_eq!(vocab.id(), VocabId(1));
    assert!(vocab.is_empty());
    assert_eq!(vocab.intern("type"), 1);
    assert_eq!(vocab.intern("slot"), 2);
    assert_eq!(vocab.intern("type"), 1);
    assert_eq!(vocab.len(), 2);
    assert_eq!(vocab.name(1), Some("type"));
    assert_eq!(vocab.name(2), Some("slot"));
    assert_eq!(vocab.name(0), None);
    assert_eq!(vocab.name(3), None);
    assert_eq!(vocab.id_of("slot"), Some(2));
    assert_eq!(vocab.id_of("missing"), None);

    let statik = Vocab::from_names(VocabId(2), ["a", "b"]).expect("from names");
    assert_eq!(statik.name(1), Some("a"));
    assert_eq!(statik.name(2), Some("b"));
    assert!(Vocab::from_names(VocabId(3), ["a", "a"]).is_err());
}

#[test]
fn maps_encode_known_keys_as_ids_and_unknown_keys_inline() {
    let mut vocabs = Vocabs::new();
    let mut v = Vocab::new(VocabId(7));
    for name in ["slot", "attrs", "type", "class"] {
        v.intern(name);
    }
    vocabs.insert(v);
    let value = json!({
        "slot": "xmh.price.card.1",
        "attrs": {"class": ["card"], "type": "text"},
        "cold": 3
    });
    let bytes = acc::encode_value_bytes_with_vocab(&value, &vocabs, VocabId(7))
        .expect("encode with vocab");
    for name in ["slot", "attrs", "type", "class"] {
        assert!(
            !bytes.windows(name.len()).any(|w| w == name.as_bytes()),
            "known key {name:?} must appear as an id, not inline"
        );
    }
    assert!(bytes.windows(4).any(|w| w == b"cold"));
    // The codec is a read-only resolver: encoding does not allocate ids.
    assert_eq!(vocabs.get(VocabId(7)).expect("scope").len(), 4);
    // Plain decoding refuses an id key when no scope is supplied.
    assert!(acc::decode_value_bytes(&bytes).is_err());

    let back =
        acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(7)).expect("decode");
    assert_eq!(back, value);
}

#[test]
fn scopes_are_separate_id_spaces() {
    let mut vocabs = Vocabs::new();
    let mut one = Vocab::new(VocabId(1));
    one.intern("slot");
    vocabs.insert(one);
    let value = json!({"slot": 1});
    let bytes = acc::encode_value_bytes_with_vocab(&value, &vocabs, VocabId(1))
        .expect("encode scope 1");

    let other = Vocab::from_names(VocabId(2), ["other"]).expect("scope 2");
    vocabs.insert(other);
    let misread = acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(2))
        .expect("scope 2 knows id 1");
    assert_eq!(misread, json!({"other": 1}));

    let short = Vocab::new(VocabId(3));
    vocabs.insert(short);
    assert!(acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(3)).is_err());

    assert!(acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(99)).is_err());
    assert!(acc::encode_value_bytes_with_vocab(&value, &vocabs, VocabId(99)).is_err());
}

#[test]
fn nested_maps_and_arrays_use_the_same_scope() {
    let mut vocabs = Vocabs::new();
    let mut v = Vocab::new(VocabId(5));
    for name in ["a", "b", "c", "d"] {
        v.intern(name);
    }
    vocabs.insert(v);
    let value = json!([
        {"a": [{"b": {"c": 1}}], "d": null},
        {"a": [], "d": true}
    ]);
    let bytes =
        acc::encode_value_bytes_with_vocab(&value, &vocabs, VocabId(5)).expect("encode");
    assert_eq!(
        acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(5)).expect("decode"),
        value
    );
}

#[test]
fn a_duplicate_key_across_forms_is_refused() {
    let mut vocabs = Vocabs::new();
    vocabs.insert(Vocab::from_names(VocabId(1), ["k"]).expect("scope 1"));
    // Variant map, payload len 8: (id 1, int 1) then (inline "k", int 1).
    // 89: len 8 << 4 | type Map(9); entries: 01 12 02, 00 01 6b 12 02.
    let bytes = [0x89u8, 0x01, 0x12, 0x02, 0x00, 0x01, 0x6b, 0x12, 0x02];
    assert!(acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(1)).is_err());
}

#[test]
fn typed_records_use_vocab_only_for_variant_maps() {
    let spec = st(vec![
        Field {
            name: "slot".into(),
            ty: Spec::Str,
            optional: false,
        },
        Field {
            name: "attrs".into(),
            ty: Spec::Variant,
            optional: false,
        },
    ]);
    let rows = vec![json!({
        "slot": "xmh.price.card.1",
        "attrs": {"class": ["card"], "type": "text"}
    })];
    let batch = TypedRecords {
        schema: spec,
        rows: rows.clone(),
    };
    let mut vocabs = Vocabs::new();
    let mut v = Vocab::new(VocabId(11));
    v.intern("class");
    v.intern("type");
    vocabs.insert(v);

    let mut w = Writer::new();
    batch
        .encode_with_vocab(&mut w, &vocabs, VocabId(11))
        .expect("encode with vocab");
    let bytes = w.into_vec();
    let table = vocabs.get(VocabId(11)).expect("scope");
    assert_eq!(table.id_of("slot"), None);
    assert_eq!(table.id_of("attrs"), None);
    assert_eq!(table.id_of("class"), Some(1));
    assert_eq!(table.id_of("type"), Some(2));

    let mut r = acc::Reader::new(&bytes);
    let back =
        TypedRecords::decode_with_vocab(&mut r, &vocabs, VocabId(11)).expect("decode with vocab");
    r.finish().expect("no trailing bytes");
    assert_eq!(back.rows, rows);

    // Without the scope declaration, id-keyed variant map keys are refused.
    let mut r = acc::Reader::new(&bytes);
    assert!(TypedRecords::decode(&mut r).is_err());
}
