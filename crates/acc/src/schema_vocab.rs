//! Caller-owned schema vocabularies (ADR-0007).
//!
//! A schema vocabulary is a scoped table mapping numeric ids to compound `Spec` trees, the
//! schema counterpart of the map-key vocabulary in `vocab.rs`. It never travels on the wire:
//! the consuming site names the scope by its [`VocabId`] and the codec reads or resolves a
//! reference kind (schema kind 10) as a varint id. This registry is a separate namespace from
//! the map-key vocabulary, so key names and schema ids cannot collide under one scope id.

use std::collections::HashMap;

use super::Error;
use super::typed::{Spec, validate_spec};
use super::vocab::VocabId;

/// A schema table under one scope. Static tables fix ids as position + 1; append-only tables
/// start empty and `intern` adds a schema the first time a writer registers it (ids never reused
/// or renumbered). Ids start at 1; 0 is never a valid reference id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaVocab {
    id: VocabId,
    entries: Vec<Spec>,
}

impl SchemaVocab {
    /// An empty append-only table under `id`.
    pub fn new(id: VocabId) -> Self {
        Self {
            id,
            entries: Vec::new(),
        }
    }

    /// A static table: schema `i` gets id `i + 1`. Every entry is validated (depth 64, duplicate
    /// field names, at most 64 optional fields) and duplicate schemas are rejected because an id
    /// lookup by schema equality would be ambiguous.
    pub fn from_specs<I>(id: VocabId, specs: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = Spec>,
    {
        let mut vocab = Self::new(id);
        for spec in specs {
            validate_spec(&spec)?;
            if vocab.id_of(&spec).is_some() {
                return Err(Error::Value(format!(
                    "schema vocabulary {}: duplicate schema entry",
                    vocab.id
                )));
            }
            vocab.entries.push(spec);
        }
        Ok(vocab)
    }

    /// The scope this table belongs to.
    pub fn id(&self) -> VocabId {
        self.id
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Return the id of `spec`, appending it with the next id if it is new. The append-only
    /// shape is for schemas the caller registers ahead of encoding; ids never change afterwards.
    pub fn intern(&mut self, spec: &Spec) -> Result<u64, Error> {
        validate_spec(spec)?;
        if let Some(id) = self.id_of(spec) {
            return Ok(id);
        }
        self.entries.push(spec.clone());
        Ok(self.entries.len() as u64)
    }

    /// The id of `spec` without allocating, if this table carries it.
    pub fn id_of(&self, spec: &Spec) -> Option<u64> {
        self.entries
            .iter()
            .position(|entry| entry == spec)
            .map(|index| index as u64 + 1)
    }

    /// The schema of `id`, if the scope knows it. Id 0 is always unknown.
    pub fn get(&self, id: u64) -> Option<&Spec> {
        let index = id.checked_sub(1)?;
        self.entries.get(usize::try_from(index).ok()?)
    }
}

/// Out-of-band schema-vocabulary registry: the consumer declares a [`VocabId`] at the
/// encode/decode site and the schema codec looks the table up here. Kept separate from
/// `Vocabs` (map-key names) so the two id spaces cannot collide.
#[derive(Debug, Clone, Default)]
pub struct SchemaVocabs {
    tables: HashMap<VocabId, SchemaVocab>,
}

impl SchemaVocabs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a table; returns the table previously registered under the same id, if any.
    pub fn insert(&mut self, vocab: SchemaVocab) -> Option<SchemaVocab> {
        self.tables.insert(vocab.id, vocab)
    }

    pub fn get(&self, id: VocabId) -> Option<&SchemaVocab> {
        self.tables.get(&id)
    }

    pub fn get_mut(&mut self, id: VocabId) -> Option<&mut SchemaVocab> {
        self.tables.get_mut(&id)
    }

    pub fn len(&self) -> usize {
        self.tables.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }
}
