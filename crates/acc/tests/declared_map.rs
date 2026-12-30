#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use acc::{Decode, Encode, Map, Reader, Vocab, VocabId, Writer};

#[test]
fn map_keeps_insertion_order_and_replace_keeps_position() {
    let mut m: Map<u32> = Map::new();
    m.insert("b", 2);
    m.insert("a", 1);
    m.insert("c", 3);
    assert_eq!(m.keys().collect::<Vec<_>>(), vec!["b", "a", "c"]);
    assert_eq!(m.insert("b", 20), Some(2));
    assert_eq!(m.keys().collect::<Vec<_>>(), vec!["b", "a", "c"]);
    assert_eq!(m.get("b"), Some(&20));
    assert_eq!(m.remove("a"), Some(1));
    assert_eq!(m.keys().collect::<Vec<_>>(), vec!["b", "c"]);
    assert!(m.contains_key("c"));
    assert!(!m.contains_key("a"));
}

#[test]
fn declared_map_wire_cell_round_trips_inline_keys() {
    let mut m: Map<u32> = Map::new();
    m.insert("first", 1);
    m.insert("second", 2);
    let mut w = Writer::new();
    m.encode(&mut w).unwrap();
    let bytes = w.into_vec();
    // count (2), key "first" inline (0, len 5, bytes), value 1, key "second", value 2
    assert_eq!(bytes[0], 2);
    assert_eq!(bytes[1], 0);
    assert_eq!(bytes[2], 5);
    assert_eq!(&bytes[3..8], b"first");
    let mut r = Reader::new(&bytes);
    let back = Map::<u32>::decode(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!(back, m);
    assert_eq!(back.keys().collect::<Vec<_>>(), vec!["first", "second"]);
}

#[test]
fn map_with_vocab_spells_keys_as_ids_and_trait_decode_refuses_them() {
    let mut vocab = Vocab::new(VocabId(1));
    let first = vocab.intern("first");
    let second = vocab.intern("second");
    let mut m: Map<u32> = Map::new();
    m.insert("first", 1);
    m.insert("second", 2);
    let mut w = Writer::new();
    m.encode_with_vocab(&mut w, Some(&vocab)).unwrap();
    let bytes = w.into_vec();
    assert_eq!(bytes[0], 2);
    assert_eq!(u64::from(bytes[1]), first);
    assert_eq!(u64::from(bytes[3]), second);
    let mut r = Reader::new(&bytes);
    let back = Map::<u32>::decode_with_vocab(&mut r, Some(&vocab)).unwrap();
    r.finish().unwrap();
    assert_eq!(back, m);
    // The trait path has no vocab scope and must refuse id keys.
    let mut r = Reader::new(&bytes);
    assert!(Map::<u32>::decode(&mut r).is_err());
    // The inline key bytes decode with no vocabulary scope.
    let mut w = Writer::new();
    m.encode(&mut w).unwrap();
    let inline = w.into_vec();
    let mut r = Reader::new(&inline);
    assert_eq!(Map::<u32>::decode(&mut r).unwrap(), m);
}

#[test]
fn duplicate_wire_keys_are_refused() {
    let mut w = Writer::new();
    w.put_usize(2);
    w.put_varint(0);
    w.put_str("same");
    1u32.encode(&mut w).unwrap();
    w.put_varint(0);
    w.put_str("same");
    2u32.encode(&mut w).unwrap();
    let bytes = w.into_vec();
    let mut r = Reader::new(&bytes);
    assert!(Map::<u32>::decode(&mut r).is_err());
}

#[derive(Debug, PartialEq, acc_derive::AccWire)]
struct Bind {
    name: String,
}

#[derive(Debug, PartialEq, acc_derive::AccWire)]
struct Holder {
    slots: Map<Bind>,
    n: u32,
}

#[test]
fn accwire_struct_with_map_field_round_trips_and_exposes_child_descriptor() {
    let mut slots = Map::new();
    slots.insert(
        "value",
        Bind {
            name: "draft".into(),
        },
    );
    slots.insert(
        "options",
        Bind {
            name: "menu.rows".into(),
        },
    );
    let h = Holder { slots, n: 7 };
    let mut w = Writer::new();
    h.encode(&mut w).unwrap();
    let bytes = w.into_vec();
    let mut r = Reader::new(&bytes);
    let back = Holder::decode(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!(back, h);
    assert_eq!(
        back.slots.keys().collect::<Vec<_>>(),
        vec!["value", "options"]
    );
    let desc = <Holder as acc::Schema>::desc();
    let field = desc.fields.iter().find(|f| f.name == "slots").unwrap();
    assert!(
        field.child.is_some(),
        "Map<T> must link the nested declared type"
    );
    assert_eq!(field.child.unwrap()().name, "Bind");
}
