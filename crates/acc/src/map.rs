//! Ordered string-keyed map for the declared layer (ADR-0021).
//!
//! Insertion order is the order of iteration and encoding; `insert` on an existing key keeps the
//! original position (IndexMap semantics). The wire cell is a count followed by per-entry keys in
//! the per-entry key grammar (ADR-0012) and each value's declared cell.

use std::fmt;

use crate::{Decode, Encode, Error, Reader, Vocab, Writer, decode_map_key, encode_map_key};

/// An insertion-ordered map with string keys and typed values.
#[derive(Clone, PartialEq, Eq)]
pub struct Map<T> {
    entries: Vec<(String, T)>,
}

impl<T> Default for Map<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Map<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.entries.iter().map(|(k, v)| (k, v)))
            .finish()
    }
}

impl<T> Map<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn get(&self, key: &str) -> Option<&T> {
        self.entries
            .iter()
            .find_map(|(k, v)| (k == key).then_some(v))
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut T> {
        self.entries
            .iter_mut()
            .find_map(|(k, v)| (k == key).then_some(v))
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }

    /// Insert a value; an existing key keeps its original position.
    pub fn insert(&mut self, key: impl Into<String>, value: T) -> Option<T> {
        let key = key.into();
        if let Some((_, old)) = self.entries.iter_mut().find(|(k, _)| k == &key) {
            return Some(std::mem::replace(old, value));
        }
        self.entries.push((key, value));
        None
    }

    /// Remove a key, preserving the order of the remaining entries.
    pub fn remove(&mut self, key: &str) -> Option<T> {
        let idx = self.entries.iter().position(|(k, _)| k == key)?;
        Some(self.entries.remove(idx).1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &T)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&str, &mut T)> {
        self.entries.iter_mut().map(|(k, v)| (k.as_str(), v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().map(|(_, v)| v)
    }
}

impl<T: Encode> Map<T> {
    /// Encode using an optional vocabulary scope for keys (ADR-0012); `None` writes all keys inline.
    pub fn encode_with_vocab(&self, w: &mut Writer, vocab: Option<&Vocab>) -> Result<(), Error> {
        w.put_usize(self.entries.len());
        for (k, v) in &self.entries {
            encode_map_key(k, w, vocab);
            v.encode(w)?;
        }
        Ok(())
    }
}

impl<T: Decode> Map<T> {
    pub fn decode_with_vocab(r: &mut Reader<'_>, vocab: Option<&Vocab>) -> Result<Self, Error> {
        let len = r.get_usize()?;
        let cap = len.min(r.remaining());
        let mut out = Map::with_capacity(cap);
        for _ in 0..len {
            let key = decode_map_key(r, vocab)?;
            let value = T::decode(r)?;
            if out.insert(key, value).is_some() {
                // Find the duplicated key for the message without moving it back.
                return Err(Error::Value("declared map: duplicate key".into()));
            }
        }
        Ok(out)
    }
}

impl<T: Encode> Encode for Map<T> {
    fn encode(&self, w: &mut Writer) -> Result<(), Error> {
        self.encode_with_vocab(w, None)
    }
}

impl<T: Decode> Decode for Map<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, Error> {
        Self::decode_with_vocab(r, None)
    }
}

impl<T> FromIterator<(String, T)> for Map<T> {
    fn from_iter<I: IntoIterator<Item = (String, T)>>(iter: I) -> Self {
        let mut map = Map::new();
        for (k, v) in iter {
            map.insert(k, v);
        }
        map
    }
}

impl<T> IntoIterator for Map<T> {
    type Item = (String, T);
    type IntoIter = std::vec::IntoIter<(String, T)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Map<T> {
    type Item = (&'a str, &'a T);
    type IntoIter =
        std::iter::Map<std::slice::Iter<'a, (String, T)>, fn(&'a (String, T)) -> (&'a str, &'a T)>;
    fn into_iter(self) -> Self::IntoIter {
        fn pair<T>((k, v): &(String, T)) -> (&str, &T) {
            (k.as_str(), v)
        }
        self.entries.iter().map(pair::<T>)
    }
}

#[cfg(feature = "serde")]
mod serde_impl {
    use serde::de::{self, MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Map;

    impl<T: Serialize> Serialize for Map<T> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(Some(self.len()))?;
            for (k, v) in self.iter() {
                map.serialize_entry(k, v)?;
            }
            map.end()
        }
    }

    impl<'de, T: Deserialize<'de>> Deserialize<'de> for Map<T> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct MapVisitor<T>(std::marker::PhantomData<T>);
            impl<'de, T: Deserialize<'de>> Visitor<'de> for MapVisitor<T> {
                type Value = Map<T>;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("an ordered map with string keys")
                }
                fn visit_map<A: MapAccess<'de>>(
                    self,
                    mut access: A,
                ) -> Result<Self::Value, A::Error> {
                    let mut out = Map::new();
                    while let Some((key, value)) = access.next_entry::<String, T>()? {
                        if out.insert(key, value).is_some() {
                            return Err(de::Error::custom("declared map: duplicate key"));
                        }
                    }
                    Ok(out)
                }
            }
            deserializer.deserialize_map(MapVisitor(std::marker::PhantomData))
        }
    }
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::Map;

    #[test]
    fn serde_round_trip_keeps_order() {
        let mut m: Map<u32> = Map::new();
        m.insert("b", 2);
        m.insert("a", 1);
        let text = serde_json::to_string(&m).unwrap();
        assert_eq!(text, r#"{"b":2,"a":1}"#);
        let back: Map<u32> = serde_json::from_str(&text).unwrap();
        assert_eq!(back.keys().collect::<Vec<_>>(), vec!["b", "a"]);
        assert_eq!(
            serde_json::from_str::<Map<u32>>(r#"{"a":1,"a":2}"#).is_err(),
            true
        );
    }
}
