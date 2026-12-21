//! Vocabulary scopes (ADR-0003): scoped id tables, consumer-declared scope ids, id-keyed maps.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{Decode, Field, Spec, TypedRecords, Vocab, VocabId, Vocabs, Writer};
use serde_json::json;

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
fn maps_encode_keys_as_ids_and_never_write_the_names() {
    let mut vocabs = Vocabs::new();
    vocabs.insert(Vocab::new(VocabId(7)));
    let value = json!({
        "slot": "xmh.price.card.1",
        "attrs": {"class": ["card"], "type": "text"}
    });
    let bytes = acc::encode_value_bytes_with_vocab(&value, &mut vocabs, VocabId(7))
        .expect("encode with vocab");
    for name in ["slot", "attrs", "type", "class"] {
        assert!(
            !bytes.windows(name.len()).any(|w| w == name.as_bytes()),
            "key {name:?} must not appear in vocab-encoded bytes"
        );
    }
    // Plain decoding refuses a vocabulary-keyed map.
    assert!(acc::decode_value_bytes(&bytes).is_err());

    let back = acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(7)).expect("decode");
    assert_eq!(back, value);
    let table = vocabs.get(VocabId(7)).expect("scope 7");
    assert_eq!(table.len(), 4);
    assert!(table.id_of("slot").is_some());
    assert!(table.id_of("attrs").is_some());
}

#[test]
fn scopes_are_separate_id_spaces() {
    let mut vocabs = Vocabs::new();
    vocabs.insert(Vocab::new(VocabId(1)));
    let value = json!({"slot": 1});
    let bytes = acc::encode_value_bytes_with_vocab(&value, &mut vocabs, VocabId(1))
        .expect("encode scope 1");

    // A second scope with a different first name resolves the same bytes to different names.
    let other = Vocab::from_names(VocabId(2), ["other"]).expect("scope 2");
    vocabs.insert(other);
    let misread = acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(2))
        .expect("scope 2 knows id 1");
    assert_eq!(misread, json!({"other": 1}));

    // A scope that does not know the id fails the decode.
    let short = Vocab::new(VocabId(3));
    vocabs.insert(short);
    assert!(acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(3)).is_err());

    // The consumer declares the scope; an unknown scope id is an error on both sides.
    assert!(acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(99)).is_err());
    assert!(acc::encode_value_bytes_with_vocab(&value, &mut vocabs, VocabId(99)).is_err());
}

#[test]
fn nested_maps_and_arrays_use_the_same_scope() {
    let mut vocabs = Vocabs::new();
    vocabs.insert(Vocab::new(VocabId(5)));
    let value = json!([
        {"a": [{"b": {"c": 1}}], "d": null},
        {"a": [], "d": true}
    ]);
    let bytes =
        acc::encode_value_bytes_with_vocab(&value, &mut vocabs, VocabId(5)).expect("encode");
    assert_eq!(
        acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(5)).expect("decode"),
        value
    );
    let table = vocabs.get(VocabId(5)).expect("scope");
    assert_eq!(table.len(), 4, "a, b, c, d are interned once each");
}

#[test]
fn a_duplicate_key_id_in_one_map_is_refused() {
    let mut vocabs = Vocabs::new();
    vocabs.insert(Vocab::from_names(VocabId(1), ["k"]).expect("scope 1"));
    // TAG_MAP_VOCAB, count 2, then (id 1, int 1) twice: 10 02 01 03 02 01 03 02.
    let bytes = [10u8, 2, 1, 3, 2, 1, 3, 2];
    assert!(acc::decode_value_bytes_with_vocab(&bytes, &vocabs, VocabId(1)).is_err());
}

#[test]
fn typed_records_use_vocab_only_for_dynamic_maps() {
    let spec = Spec::Struct(vec![
        Field {
            name: "slot".into(),
            ty: Spec::Str,
            optional: false,
        },
        Field {
            name: "attrs".into(),
            ty: Spec::Dynamic,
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
    vocabs.insert(Vocab::new(VocabId(11)));

    let mut w = Writer::new();
    batch
        .encode_with_vocab(&mut w, &mut vocabs, VocabId(11))
        .expect("encode with vocab");
    let bytes = w.into_vec();
    // The struct field names are schema, not vocabulary; only dynamic map keys intern.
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

    // Without the scope declaration, a dynamic map's vocab tag is refused.
    let mut r = acc::Reader::new(&bytes);
    assert!(TypedRecords::decode(&mut r).is_err());
}
