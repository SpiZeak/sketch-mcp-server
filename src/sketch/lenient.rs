//! Deserializers that accept a value of the wrong type instead of failing.
//!
//! Sketch files are written by Sketch, plugins and scripts, and a single odd value (a string
//! where a number belongs, `null` for a list) must not make a whole page unreadable. Fields
//! decoded eagerly use these: a wrong type becomes the field's default, and list entries
//! that cannot be decoded are skipped. They stream with `deserialize_any`, so large layer
//! trees are not buffered.

use std::fmt;
use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeOwned, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

/// A JSON value reduced to what lenient fields need; lists and objects are skipped.
enum Scalar {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Other,
}

impl<'de> Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(ScalarVisitor)
    }
}

struct ScalarVisitor;

impl<'de> Visitor<'de> for ScalarVisitor {
    type Value = Scalar;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Scalar, E> {
        Ok(Scalar::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Scalar, E> {
        Ok(Scalar::Int(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Scalar, E> {
        Ok(i64::try_from(v).map_or(Scalar::Float(v as f64), Scalar::Int))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Scalar, E> {
        Ok(Scalar::Float(v))
    }

    fn visit_str<E>(self, v: &str) -> Result<Scalar, E> {
        Ok(Scalar::Str(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Scalar, E> {
        Ok(Scalar::Str(v))
    }

    fn visit_none<E>(self) -> Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_unit<E>(self) -> Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Scalar, D::Error> {
        Scalar::deserialize(de)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Scalar, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Scalar::Other)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Scalar, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Scalar::Other)
    }
}

pub fn opt_f64<'de, D: Deserializer<'de>>(de: D) -> Result<Option<f64>, D::Error> {
    Ok(match Scalar::deserialize(de)? {
        Scalar::Int(v) => Some(v as f64),
        Scalar::Float(v) if v.is_finite() => Some(v),
        _ => None,
    })
}

pub fn f64<'de, D: Deserializer<'de>>(de: D) -> Result<f64, D::Error> {
    Ok(opt_f64(de)?.unwrap_or(0.0))
}

pub fn opt_i64<'de, D: Deserializer<'de>>(de: D) -> Result<Option<i64>, D::Error> {
    Ok(match Scalar::deserialize(de)? {
        Scalar::Int(v) => Some(v),
        Scalar::Float(v) if v.fract() == 0.0 && v.abs() < 9.0e15 => Some(v as i64),
        _ => None,
    })
}

pub fn opt_bool<'de, D: Deserializer<'de>>(de: D) -> Result<Option<bool>, D::Error> {
    Ok(match Scalar::deserialize(de)? {
        Scalar::Bool(v) => Some(v),
        Scalar::Int(v) => Some(v != 0),
        _ => None,
    })
}

/// A boolean that defaults to `false`.
pub fn bool<'de, D: Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    Ok(opt_bool(de)?.unwrap_or(false))
}

/// A boolean that defaults to `true` (e.g. `isVisible`).
pub fn bool_true<'de, D: Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    Ok(opt_bool(de)?.unwrap_or(true))
}

pub fn opt_string<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    Ok(match Scalar::deserialize(de)? {
        Scalar::Str(s) => Some(s),
        _ => None,
    })
}

pub fn string<'de, D: Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    Ok(opt_string(de)?.unwrap_or_default())
}

/// An object decoded as `T`; anything else is `None`. `T` should itself be lenient, as an
/// error inside the object still fails.
pub struct Object<T>(pub Option<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(ObjectVisitor(PhantomData))
    }
}

struct ObjectVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
    type Value = Object<T>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Object<T>, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map)).map(|v| Object(Some(v)))
    }

    fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Object<T>, D::Error> {
        Object::deserialize(de)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Object<T>, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Object(None))
    }

    fn visit_bool<E>(self, _: bool) -> Result<Object<T>, E> {
        Ok(Object(None))
    }

    fn visit_i64<E>(self, _: i64) -> Result<Object<T>, E> {
        Ok(Object(None))
    }

    fn visit_u64<E>(self, _: u64) -> Result<Object<T>, E> {
        Ok(Object(None))
    }

    fn visit_f64<E>(self, _: f64) -> Result<Object<T>, E> {
        Ok(Object(None))
    }

    fn visit_str<E>(self, _: &str) -> Result<Object<T>, E> {
        Ok(Object(None))
    }

    fn visit_none<E>(self) -> Result<Object<T>, E> {
        Ok(Object(None))
    }

    fn visit_unit<E>(self) -> Result<Object<T>, E> {
        Ok(Object(None))
    }
}

/// An optional object; any other value is `None`.
pub fn opt_object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(de: D) -> Result<Option<T>, D::Error> {
    Ok(Object::<T>::deserialize(de)?.0)
}

/// A list of objects, streamed: entries that are not objects are skipped, and anything but a
/// list is an empty list. For large lists such as a layer's children.
pub fn objects<'de, D: Deserializer<'de>, T: Deserialize<'de>>(de: D) -> Result<Vec<T>, D::Error> {
    de.deserialize_any(ObjectsVisitor(PhantomData))
}

struct ObjectsVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectsVisitor<T> {
    type Value = Vec<T>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a list of objects")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
        let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(Object(item)) = seq.next_element::<Object<T>>()? {
            out.extend(item);
        }
        Ok(out)
    }

    fn visit_some<D: Deserializer<'de>>(self, de: D) -> Result<Vec<T>, D::Error> {
        objects(de)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Vec<T>, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Vec::new())
    }

    fn visit_bool<E>(self, _: bool) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }

    fn visit_i64<E>(self, _: i64) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }

    fn visit_u64<E>(self, _: u64) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }

    fn visit_f64<E>(self, _: f64) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }

    fn visit_str<E>(self, _: &str) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }

    fn visit_none<E>(self) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }

    fn visit_unit<E>(self) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }
}

/// A list whose entries are decoded one by one, dropping any that fail, even inside the
/// entry. Entries are buffered as JSON values first, so use it for small lists only (those
/// in `document.json`).
pub fn entries<'de, D: Deserializer<'de>, T: DeserializeOwned>(de: D) -> Result<Vec<T>, D::Error> {
    let values: Vec<Value> = objects(de)?;
    Ok(values
        .into_iter()
        .filter_map(|v| match serde_json::from_value(v) {
            Ok(item) => Some(item),
            Err(e) => {
                tracing::debug!("skipping a malformed entry: {e}");
                None
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Deserialize, PartialEq)]
    struct T {
        #[serde(default, deserialize_with = "f64")]
        x: f64,
        #[serde(default, deserialize_with = "opt_i64")]
        n: Option<i64>,
        #[serde(default = "yes", deserialize_with = "bool_true")]
        visible: bool,
        #[serde(default, deserialize_with = "opt_string")]
        name: Option<String>,
        #[serde(default, deserialize_with = "objects")]
        kids: Vec<T>,
    }

    fn yes() -> bool {
        true
    }

    #[test]
    fn wrong_types_become_defaults() {
        let t: T = serde_json::from_str(
            r#"{"x": "12", "n": 2.0, "visible": [1, {"a": 2}], "name": 5,
                "kids": [{"x": 1.5, "n": "z"}, "nonsense", 7, null, {"kids": {"not": "a list"}}]}"#,
        )
        .unwrap();
        assert_eq!(t.x, 0.0);
        assert_eq!(t.n, Some(2));
        assert!(t.visible);
        assert_eq!(t.name, None);
        assert_eq!(t.kids.len(), 2, "non-objects are skipped");
        assert_eq!(t.kids[0].x, 1.5);
        assert_eq!(t.kids[0].n, None);
        assert!(t.kids[1].kids.is_empty());
    }

    #[test]
    fn entries_drop_what_fails_inside() {
        #[derive(Debug, Deserialize)]
        struct Strict {
            #[allow(dead_code)]
            required: u8,
        }
        #[derive(Debug, Deserialize)]
        struct Holder {
            #[serde(deserialize_with = "entries")]
            list: Vec<Strict>,
        }
        let h: Holder = serde_json::from_str(r#"{"list": [{"required": 1}, {"required": "x"}, {}, 3]}"#).unwrap();
        assert_eq!(h.list.len(), 1);
    }
}
