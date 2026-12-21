//! Caller-owned vocabularies (ADR-0003).
//!
//! A vocabulary is a scoped table mapping names to numeric ids. It is never written into the
//! encoded value: the consuming site names the scope by its [`VocabId`], and the table itself
//! travels out of band. Ids are local to their scope, start at 1 and never change once assigned.

use std::collections::HashMap;
use std::fmt;

use super::Error;

/// The identifier of a vocabulary scope. The consumer declares it at the encode/decode site;
/// ids are local to the scope and mean nothing under another id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VocabId(pub u64);

impl fmt::Display for VocabId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A name↔id table. Two shapes share the type:
///
/// - static: `Vocab::from_names` fixes the ids (position + 1);
/// - dynamic: `Vocab::new` starts empty and `intern` appends — the first writer to see a name
///   assigns the next id, ids are never reused or renumbered, and allocation order is the
///   single writer's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vocab {
    id: VocabId,
    names: Vec<String>,
    index: HashMap<String, u64>,
}

impl Vocab {
    /// An empty append-only table under `id`.
    pub fn new(id: VocabId) -> Self {
        Self {
            id,
            names: Vec::new(),
            index: HashMap::new(),
        }
    }

    /// A static table: name `i` gets id `i + 1`. Duplicate names are rejected.
    pub fn from_names<I, S>(id: VocabId, names: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut vocab = Self::new(id);
        for name in names {
            let name = name.into();
            if vocab.index.contains_key(&name) {
                return Err(Error::Value(format!(
                    "vocabulary {}: duplicate name {name:?}",
                    vocab.id
                )));
            }
            vocab.intern(&name);
        }
        Ok(vocab)
    }

    /// The scope this table belongs to.
    pub fn id(&self) -> VocabId {
        self.id
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Return the id of `name`, allocating the next id if the name is new.
    pub fn intern(&mut self, name: &str) -> u64 {
        if let Some(&id) = self.index.get(name) {
            return id;
        }
        let id = self.names.len() as u64 + 1;
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), id);
        id
    }

    /// The id of `name` without allocating.
    pub fn id_of(&self, name: &str) -> Option<u64> {
        self.index.get(name).copied()
    }

    /// The name of `id`, if the scope knows it. Id 0 is always unknown.
    pub fn name(&self, id: u64) -> Option<&str> {
        let idx = id.checked_sub(1)?;
        self.names
            .get(usize::try_from(idx).ok()?)
            .map(String::as_str)
    }
}

/// Out-of-band vocabulary registry: the consumer declares a [`VocabId`] at the encode/decode
/// site and the codec looks the table up here.
#[derive(Debug, Clone, Default)]
pub struct Vocabs {
    tables: HashMap<VocabId, Vocab>,
}

impl Vocabs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a table; returns the table previously registered under the same id, if any.
    pub fn insert(&mut self, vocab: Vocab) -> Option<Vocab> {
        self.tables.insert(vocab.id, vocab)
    }

    pub fn get(&self, id: VocabId) -> Option<&Vocab> {
        self.tables.get(&id)
    }

    pub fn get_mut(&mut self, id: VocabId) -> Option<&mut Vocab> {
        self.tables.get_mut(&id)
    }

    pub fn len(&self) -> usize {
        self.tables.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }
}

/// Look up the scope for a decode path; a missing scope is a caller error reported as a value
/// error with the id in it.
pub(crate) fn scope_error(id: VocabId) -> Error {
    Error::Value(format!("vocabulary {id}: no such scope"))
}
