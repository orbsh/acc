//! The `AccWire` derive against the format crate: declared structs round trip through a frame.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use acc::{Decode, Encode, Fields, Reader, Schema, Writer};

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize, acc_derive::AccWire)]
struct Row {
    pub slot: String,
    pub price: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[test]
fn a_derived_struct_round_trips_through_a_frame() {
    assert_eq!(Row::OPTIONALS, 1);
    assert_eq!(Row::desc().name, "Row");

    let row = Row {
        slot: "xmh.price.card.20".to_string(),
        price: 1964,
        note: Some("water".to_string()),
    };
    let bytes = acc::encode_frame(&row).expect("encode frame");
    assert_eq!(bytes[0], acc::VERSION);
    let back: Row = acc::decode_frame(&bytes).expect("decode frame");
    assert_eq!(back, row);

    let sparse = Row {
        slot: "xmh.price.card.21".to_string(),
        price: 1,
        note: None,
    };
    let bytes = acc::encode_frame(&sparse).expect("encode frame");
    let back: Row = acc::decode_frame(&bytes).expect("decode frame");
    assert_eq!(back, sparse);

    let mut w = Writer::new();
    sparse.encode(&mut w).expect("encode");
    let bytes = w.into_vec();
    let mut r = Reader::new(&bytes);
    let back = Row::decode(&mut r).expect("decode");
    assert_eq!(back, sparse);
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize, acc_derive::AccWire, Default)]
struct Node {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[acc(children)]
    pub children: Option<Vec<String>>,
}

#[test]
fn a_children_marked_field_sets_the_descriptor_flag() {
    assert!(
        Node::desc().children,
        "the declared-layer dump flags the children block"
    );
    assert!(!Row::desc().children);
    let node = Node {
        label: "root".into(),
        children: Some(vec!["kid".to_string()]),
    };
    let bytes = acc::encode_frame(&node).expect("encode");
    let back: Node = acc::decode_frame(&bytes).expect("decode");
    assert_eq!(back, node);
}
