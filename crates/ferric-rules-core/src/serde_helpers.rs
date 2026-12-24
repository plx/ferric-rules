//! Serde helpers for types without native serde support.
//!
//! Provides `serialize` / `deserialize` function pairs for use with
//! `#[serde(with = "...")]` on fields whose types lack `Serialize`/`Deserialize`
//! impls (e.g. `FxHashMap`, `FxHashSet` from `rustc-hash`).

/// Serialize/deserialize ASCII bytes as text, one byte for each character.
///
/// A derived `Box<[u8]>` is a sequence of numbers. Both directions reject bytes
/// that are not ASCII.
pub mod ascii_text {
    use serde::de::{Deserialize, Deserializer, Error as _};
    use serde::ser::{Error as _, Serialize, Serializer};

    const NOT_ASCII: &str = "non-ASCII text in an ASCII string";

    struct AsciiText<B>(B);

    impl<B: AsRef<[u8]>> Serialize for AsciiText<B> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serialize(self.0.as_ref(), serializer)
        }
    }

    impl<'de> Deserialize<'de> for AsciiText<Box<[u8]>> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserialize(deserializer).map(Self)
        }
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        match std::str::from_utf8(bytes) {
            Ok(text) if text.is_ascii() => serializer.serialize_str(text),
            _ => Err(S::Error::custom(NOT_ASCII)),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Box<[u8]>, D::Error> {
        let text = Box::<str>::deserialize(deserializer)?;
        if !text.is_ascii() {
            return Err(D::Error::custom(NOT_ASCII));
        }
        Ok(text.into_boxed_bytes())
    }

    /// Serialize/deserialize `Vec<Box<[u8]>>` as `Vec<str>`.
    pub mod vec {
        use super::{AsciiText, Deserialize, Deserializer, Serializer};

        pub fn serialize<S: Serializer>(
            strings: &[Box<[u8]>],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serializer.collect_seq(strings.iter().map(AsciiText))
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Vec<Box<[u8]>>, D::Error> {
            let strings: Vec<AsciiText<Box<[u8]>>> = Vec::deserialize(deserializer)?;
            Ok(strings.into_iter().map(|text| text.0).collect())
        }
    }

    /// Serialize/deserialize `FxHashMap<Box<[u8]>, V>` as `Vec<(str, V)>`.
    pub mod fx_hash_map {
        use super::{AsciiText, Deserialize, Deserializer, Serialize, Serializer};
        use rustc_hash::FxHashMap;

        #[allow(clippy::implicit_hasher)]
        pub fn serialize<V: Serialize, S: Serializer>(
            map: &FxHashMap<Box<[u8]>, V>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serializer.collect_seq(map.iter().map(|(key, value)| (AsciiText(key), value)))
        }

        pub fn deserialize<'de, V: Deserialize<'de>, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<FxHashMap<Box<[u8]>, V>, D::Error> {
            let entries: Vec<(AsciiText<Box<[u8]>>, V)> = Vec::deserialize(deserializer)?;
            let count = entries.len();
            let map: FxHashMap<_, _> = entries
                .into_iter()
                .map(|(key, value)| (key.0, value))
                .collect();
            super::super::check_unique::<D::Error>(count, map.len())?;
            Ok(map)
        }
    }
}

/// Serialize/deserialize `FxHashMap<K, V>` as `Vec<(K, V)>`.
pub mod fx_hash_map {
    use rustc_hash::FxHashMap;
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};

    #[allow(clippy::implicit_hasher)]
    pub fn serialize<K, V, S>(map: &FxHashMap<K, V>, serializer: S) -> Result<S::Ok, S::Error>
    where
        K: Serialize,
        V: Serialize,
        S: Serializer,
    {
        let entries: Vec<(&K, &V)> = map.iter().collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, K, V, D>(deserializer: D) -> Result<FxHashMap<K, V>, D::Error>
    where
        K: Deserialize<'de> + Eq + std::hash::Hash,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        let entries: Vec<(K, V)> = Vec::deserialize(deserializer)?;
        let count = entries.len();
        let map: FxHashMap<K, V> = entries.into_iter().collect();
        super::check_unique::<D::Error>(count, map.len())?;
        Ok(map)
    }
}

/// Serialize/deserialize `FxHashSet<T>` as `Vec<T>`.
pub mod fx_hash_set {
    use rustc_hash::FxHashSet;
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};

    #[allow(clippy::implicit_hasher)]
    pub fn serialize<T, S>(set: &FxHashSet<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: Serialize,
        S: Serializer,
    {
        let items: Vec<&T> = set.iter().collect();
        items.serialize(serializer)
    }

    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<FxHashSet<T>, D::Error>
    where
        T: Deserialize<'de> + Eq + std::hash::Hash,
        D: Deserializer<'de>,
    {
        let items: Vec<T> = Vec::deserialize(deserializer)?;
        let count = items.len();
        let set: FxHashSet<T> = items.into_iter().collect();
        super::check_unique::<D::Error>(count, set.len())?;
        Ok(set)
    }
}

/// Serialize/deserialize `FxHashMap<K, FxHashSet<V>>` as `Vec<(K, Vec<V>)>`.
pub mod fx_hash_map_of_fx_hash_set {
    use rustc_hash::{FxHashMap, FxHashSet};
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};

    #[allow(clippy::implicit_hasher)]
    pub fn serialize<K, V, S>(
        map: &FxHashMap<K, FxHashSet<V>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        K: Serialize,
        V: Serialize,
        S: Serializer,
    {
        let entries: Vec<(&K, Vec<&V>)> =
            map.iter().map(|(k, vs)| (k, vs.iter().collect())).collect();
        entries.serialize(serializer)
    }

    #[allow(clippy::implicit_hasher)]
    pub fn deserialize<'de, K, V, D>(
        deserializer: D,
    ) -> Result<FxHashMap<K, FxHashSet<V>>, D::Error>
    where
        K: Deserialize<'de> + Eq + std::hash::Hash,
        V: Deserialize<'de> + Eq + std::hash::Hash,
        D: Deserializer<'de>,
    {
        let entries: Vec<(K, Vec<V>)> = Vec::deserialize(deserializer)?;
        let count = entries.len();
        let mut result = FxHashMap::default();
        for (key, items) in entries {
            let item_count = items.len();
            let set: FxHashSet<V> = items.into_iter().collect();
            super::check_unique::<D::Error>(item_count, set.len())?;
            result.insert(key, set);
        }
        super::check_unique::<D::Error>(count, result.len())?;
        Ok(result)
    }
}

/// Serialize/deserialize `FxHashMap<K, FxHashMap<K2, V>>` as `Vec<(K, Vec<(K2, V)>)>`.
pub mod fx_hash_map_of_fx_hash_map {
    use rustc_hash::FxHashMap;
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};

    #[allow(clippy::implicit_hasher, clippy::type_complexity)]
    pub fn serialize<K, K2, V, S>(
        map: &FxHashMap<K, FxHashMap<K2, V>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        K: Serialize,
        K2: Serialize,
        V: Serialize,
        S: Serializer,
    {
        let entries: Vec<(&K, Vec<(&K2, &V)>)> = map
            .iter()
            .map(|(k, inner)| (k, inner.iter().collect()))
            .collect();
        entries.serialize(serializer)
    }

    #[allow(clippy::implicit_hasher, clippy::type_complexity)]
    pub fn deserialize<'de, K, K2, V, D>(
        deserializer: D,
    ) -> Result<FxHashMap<K, FxHashMap<K2, V>>, D::Error>
    where
        K: Deserialize<'de> + Eq + std::hash::Hash,
        K2: Deserialize<'de> + Eq + std::hash::Hash,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        let entries: Vec<(K, Vec<(K2, V)>)> = Vec::deserialize(deserializer)?;
        let count = entries.len();
        let mut result = FxHashMap::default();
        for (key, entries) in entries {
            let inner_count = entries.len();
            let inner: FxHashMap<K2, V> = entries.into_iter().collect();
            super::check_unique::<D::Error>(inner_count, inner.len())?;
            result.insert(key, inner);
        }
        super::check_unique::<D::Error>(count, result.len())?;
        Ok(result)
    }
}

/// Serialize/deserialize `FxHashMap<K, FxHashMap<K2, FxHashSet<V>>>` as
/// `Vec<(K, Vec<(K2, Vec<V>)>)>`.
pub mod fx_hash_map_of_fx_hash_map_of_fx_hash_set {
    use rustc_hash::{FxHashMap, FxHashSet};
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};

    #[allow(clippy::implicit_hasher, clippy::type_complexity)]
    pub fn serialize<K, K2, V, S>(
        map: &FxHashMap<K, FxHashMap<K2, FxHashSet<V>>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        K: Serialize,
        K2: Serialize,
        V: Serialize,
        S: Serializer,
    {
        let entries: Vec<(&K, Vec<(&K2, Vec<&V>)>)> = map
            .iter()
            .map(|(k, inner)| {
                (
                    k,
                    inner
                        .iter()
                        .map(|(k2, vs)| (k2, vs.iter().collect()))
                        .collect(),
                )
            })
            .collect();
        entries.serialize(serializer)
    }

    #[allow(clippy::implicit_hasher, clippy::type_complexity)]
    pub fn deserialize<'de, K, K2, V, D>(
        deserializer: D,
    ) -> Result<FxHashMap<K, FxHashMap<K2, FxHashSet<V>>>, D::Error>
    where
        K: Deserialize<'de> + Eq + std::hash::Hash,
        K2: Deserialize<'de> + Eq + std::hash::Hash,
        V: Deserialize<'de> + Eq + std::hash::Hash,
        D: Deserializer<'de>,
    {
        let entries: Vec<(K, Vec<(K2, Vec<V>)>)> = Vec::deserialize(deserializer)?;
        let count = entries.len();
        let mut result = FxHashMap::default();
        for (key, entries) in entries {
            let inner_count = entries.len();
            let mut inner = FxHashMap::default();
            for (key, items) in entries {
                let item_count = items.len();
                let set: FxHashSet<V> = items.into_iter().collect();
                super::check_unique::<D::Error>(item_count, set.len())?;
                inner.insert(key, set);
            }
            super::check_unique::<D::Error>(inner_count, inner.len())?;
            result.insert(key, inner);
        }
        super::check_unique::<D::Error>(count, result.len())?;
        Ok(result)
    }
}

/// Serialize/deserialize `BTreeMap<K, V>` as `Vec<(K, V)>`.
///
/// `BTreeMap` has native serde support, but its default serialization uses
/// the key as a JSON object key — which only works when `K` serializes to a
/// string. This helper sidesteps that limitation by converting to a list of
/// pairs, allowing arbitrary key types with all formats including JSON.
pub mod btree_map {
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;

    pub fn serialize<K, V, S>(map: &BTreeMap<K, V>, serializer: S) -> Result<S::Ok, S::Error>
    where
        K: Serialize,
        V: Serialize,
        S: Serializer,
    {
        let entries: Vec<(&K, &V)> = map.iter().collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, K, V, D>(deserializer: D) -> Result<BTreeMap<K, V>, D::Error>
    where
        K: Deserialize<'de> + Ord,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        let entries: Vec<(K, V)> = Vec::deserialize(deserializer)?;
        let count = entries.len();
        let map: BTreeMap<K, V> = entries.into_iter().collect();
        super::check_unique::<D::Error>(count, map.len())?;
        Ok(map)
    }
}

/// Serialize/deserialize `std::collections::HashSet<T>` as `Vec<T>`.
///
/// std `HashSet` has native serde support, but this helper is provided
/// for cases where it's used alongside `FxHash` types and consistency is desired.
pub mod std_hash_set {
    use serde::de::Deserializer;
    use serde::ser::Serializer;
    use serde::{Deserialize, Serialize};
    use std::collections::HashSet;

    #[allow(clippy::implicit_hasher)]
    pub fn serialize<T, S>(set: &HashSet<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: Serialize,
        S: Serializer,
    {
        let items: Vec<&T> = set.iter().collect();
        items.serialize(serializer)
    }

    #[allow(clippy::implicit_hasher)]
    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<HashSet<T>, D::Error>
    where
        T: Deserialize<'de> + Eq + std::hash::Hash,
        D: Deserializer<'de>,
    {
        let items: Vec<T> = Vec::deserialize(deserializer)?;
        let count = items.len();
        let set: HashSet<T> = items.into_iter().collect();
        super::check_unique::<D::Error>(count, set.len())?;
        Ok(set)
    }
}

// Serde's map/set collections otherwise silently discard duplicate entries.
// Persisted engine identities and memberships must be unambiguous.
fn check_unique<E: serde::de::Error>(entries: usize, collected: usize) -> Result<(), E> {
    if entries != collected {
        return Err(E::custom("duplicate persisted map/set entry"));
    }
    Ok(())
}
