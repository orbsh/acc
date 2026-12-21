//! Schema references through a caller-owned schema vocabulary (ADR-0007).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{
    Decode, Encode, Field, Reader, SchemaVocab, SchemaVocabs, Spec, TypedRecords, VocabId, Writer,
};
use serde_json::{Value, json};

fn field(name: &str, ty: Spec) -> Field {
    Field {
        name: name.to_string(),
        ty,
        optional: false,
    }
}

fn opt_field(name: &str, ty: Spec) -> Field {
    Field {
        name: name.to_string(),
        ty,
        optional: true,
    }
}

fn encode<T: Encode>(value: &T) -> Vec<u8> {
    let mut w = Writer::new();
    value.encode(&mut w).expect("encode");
    w.into_vec()
}

fn inner() -> Spec {
    Spec::Struct(vec![field("x", Spec::Str), field("n", Spec::Uint)])
}

#[test]
fn nested_compound_schemas_reference_the_declared_vocabulary() {
    let inner = inner();
    let root = Spec::Struct(vec![
        field("a", inner.clone()),
        opt_field("b", inner.clone()),
        field("c", Spec::List(Box::new(inner.clone()))),
    ]);
    let mut schemas = SchemaVocabs::new();
    let mut table = SchemaVocab::new(VocabId(3));
    assert_eq!(table.intern(&inner).expect("intern"), 1);
    assert_eq!(table.intern(&inner).expect("intern again"), 1);
    schemas.insert(table);

    let rows = vec![
        json!({"a": {"x": "hi", "n": 1}, "b": {"x": "b", "n": 2}, "c": [{"x": "c", "n": 3}]}),
        json!({"a": {"x": "", "n": 0}, "c": []}),
    ];
    let batch = TypedRecords {
        schema: root.clone(),
        rows: rows.clone(),
    };
    let plain = encode(&batch);
    let mut w = Writer::new();
    batch
        .encode_with_schema_vocab(&mut w, &schemas, VocabId(3))
        .expect("encode with schema vocab");
    let compressed = w.into_vec();
    assert!(compressed.len() < plain.len(), "{} vs {}", compressed.len(), plain.len());

    // Root stays inline: TAG_SCHEMA 0 then struct kind 9. Field a and optional b are refs 1,
    // and the list's inner struct is also a ref.
    assert_eq!(compressed[0], 0x00);
    assert_eq!(compressed[1], 0x09);
    assert!(compressed.windows(2).any(|w| w == [0x0a, 0x01]));
    assert!(compressed.windows(2).any(|w| w == [0x8a, 0x01]));

    let mut r = Reader::new(&compressed);
    let back = TypedRecords::decode_with_schema_vocab(&mut r, &schemas, VocabId(3))
        .expect("decode with schema vocab");
    r.finish().expect("no trailing bytes");
    assert_eq!(back.schema, root);
    assert_eq!(back.rows, rows);

    // Kind 10 is refused without a schema vocabulary scope.
    let mut r = Reader::new(&compressed);
    assert!(TypedRecords::decode(&mut r).is_err());
    let mut w = Writer::new();
    assert!(
        batch
            .encode_with_schema_vocab(&mut w, &schemas, VocabId(99))
            .is_err()
    );
}

#[test]
fn scalars_stay_inline_and_unmatched_schemas_are_inline() {
    let spec = Spec::Struct(vec![field("s", Spec::Str), field("u", Spec::Uint)]);
    let mut schemas = SchemaVocabs::new();
    let mut table = SchemaVocab::new(VocabId(1));
    assert_eq!(table.intern(&Spec::Str).expect("intern scalar"), 1);
    schemas.insert(table);

    let batch = TypedRecords {
        schema: spec,
        rows: vec![json!({"s": "a", "u": 1})],
    };
    let plain = encode(&batch);
    let mut w = Writer::new();
    batch
        .encode_with_schema_vocab(&mut w, &schemas, VocabId(1))
        .expect("encode");
    assert_eq!(w.into_vec(), plain, "scalars are never referenced");
}

#[test]
fn static_tables_and_append_only_tables_agree_on_ids() {
    let inner = inner();
    let other = Spec::List(Box::new(Spec::Str));
    let static_table =
        SchemaVocab::from_specs(VocabId(1), [inner.clone(), other.clone()]).expect("static");
    assert_eq!(static_table.id_of(&inner), Some(1));
    assert_eq!(static_table.id_of(&other), Some(2));
    assert_eq!(static_table.get(1), Some(&inner));
    assert_eq!(static_table.get(0), None);
    assert_eq!(static_table.get(3), None);

    let mut dynamic = SchemaVocab::new(VocabId(1));
    assert_eq!(dynamic.intern(&inner).expect("intern"), 1);
    assert_eq!(dynamic.intern(&other).expect("intern"), 2);
    assert_eq!(dynamic.intern(&inner).expect("dedup"), 1);

    // Duplicate static entries are refused (id lookup by schema equality would be ambiguous).
    assert!(SchemaVocab::from_specs(VocabId(1), [inner.clone(), inner]).is_err());
    // Invalid schemas are validated at registration.
    let dup = Spec::Struct(vec![field("a", Spec::Str), field("a", Spec::Int)]);
    assert!(SchemaVocab::new(VocabId(1)).intern(&dup).is_err());
}

#[test]
fn unknown_ids_and_bad_refs_are_refused() {
    let inner = inner();
    let mut schemas = SchemaVocabs::new();
    schemas.insert(SchemaVocab::from_specs(VocabId(2), [inner.clone()]).expect("table"));

    // Unknown id 9 and id 0 in a schema value.
    for raw in [
        vec![0x00, 0x0a, 0x09],
        vec![0x00, 0x0a, 0x00],
    ] {
        let mut r = Reader::new(&raw);
        assert!(
            Spec::decode_with_schema_vocab(&mut r, &schemas, VocabId(2)).is_err(),
            "must refuse {raw:?}"
        );
    }

    // A root reference is accepted from a foreign producer and resolves to the table entry.
    let mut r = Reader::new(&[0x00, 0x0a, 0x01]);
    assert_eq!(
        Spec::decode_with_schema_vocab(&mut r, &schemas, VocabId(2)).expect("root ref"),
        inner
    );

    // Missing scope for a kind-10 schema is an error.
    let mut r = Reader::new(&[0x00, 0x0a, 0x01]);
    assert!(Spec::decode(&mut r).is_err());
}

#[test]
fn a_reference_may_not_push_the_expanded_schema_past_the_depth_cap() {
    let mut deep = Spec::Str;
    for _ in 0..63 {
        deep = Spec::List(Box::new(deep));
    }
    assert_eq!(acc_depth(&deep), 64);
    let mut schemas = SchemaVocabs::new();
    schemas.insert(SchemaVocab::from_specs(VocabId(5), [deep.clone()]).expect("table"));

    // Root struct, field `a` references a depth-64 schema at depth 2: 2 + 64 - 1 = 65 > 64.
    let root = Spec::Struct(vec![field("a", deep)]);
    let batch = TypedRecords {
        schema: root,
        rows: vec![],
    };
    let mut w = Writer::new();
    assert!(
        batch
            .encode_with_schema_vocab(&mut w, &schemas, VocabId(5))
            .is_err()
    );
    // Decoding the same reference at depth 2 is refused too.
    let raw = [0x00, 0x09, 0x01, 0x01, b'a', 0x0a, 0x01, 0x00];
    let mut r = Reader::new(&raw);
    assert!(TypedRecords::decode_with_schema_vocab(&mut r, &schemas, VocabId(5)).is_err());
}

fn acc_depth(spec: &Spec) -> usize {
    match spec {
        Spec::List(inner) | Spec::Map(inner) => 1 + acc_depth(inner),
        Spec::Struct(fields) => 1 + fields.iter().map(|f| acc_depth(&f.ty)).max().unwrap_or(0),
        _ => 1,
    }
}

#[test]
fn optional_and_required_refs_round_trip_all_kinds() {
    let inner = Spec::List(Box::new(Spec::Map(Box::new(Spec::Uint))));
    let root = Spec::Struct(vec![field("rows", inner.clone()), opt_field("maybe", inner.clone())]);
    let mut schemas = SchemaVocabs::new();
    let mut table = SchemaVocab::new(VocabId(7));
    table.intern(&inner).expect("intern");
    schemas.insert(table);
    let rows = vec![
        json!({"rows": [{"a": 1}], "maybe": [{"b": 2}]}),
        json!({"rows": []}),
    ];
    let batch = TypedRecords {
        schema: root,
        rows: rows.clone(),
    };
    let mut w = Writer::new();
    batch
        .encode_with_schema_vocab(&mut w, &schemas, VocabId(7))
        .expect("encode");
    let bytes = w.into_vec();
    assert!(bytes.windows(2).any(|w| w == [0x0a, 0x01]));
    assert!(bytes.windows(2).any(|w| w == [0x8a, 0x01]));
    let mut r = Reader::new(&bytes);
    let back = TypedRecords::decode_with_schema_vocab(&mut r, &schemas, VocabId(7))
        .expect("decode");
    r.finish().expect("no trailing bytes");
    assert_eq!(back.rows, rows);
    let _: Vec<Value> = rows;
}
