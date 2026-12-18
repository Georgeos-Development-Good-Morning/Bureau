//! Typed reading of what a web service sends, as forgiving as the walk over a JSON value it
//! replaces (and as Python's `dict.get` chains were).
//!
//! A reply is read straight into small structs (`#[derive(Deserialize)]`, each with only the
//! fields that are used, unknown fields skipped), never into a `serde_json::Value` tree: nothing
//! is kept of what isn't used. What a service gets wrong must not stop the rest being read, so:
//!
//! - `Loose` is a scalar of any type (a number where text was expected, a list where a number
//!   was): the code asks it for the type it wants and gets `None` for any other;
//! - `Obj<T>` is a `T` when the JSON there is an object, and nothing for any other kind of value;
//! - `list` is the elements of a JSON array (nothing when it isn't one), each an `Obj`, in order,
//!   a non-object element being kept as `None` (its place counts, as it did in the array);
//! - `Root<T>` is the top-level value: an object is read, anything else is an empty `T`.
//!
//! Wrong JSON (a truncated or non-JSON body) is still an error: `from_slice`.

use std::fmt;
use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Number, Value};

/// A JSON scalar of whichever type it came as; an array or object keeps only whether it is empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Loose {
    /// The key was not there.
    #[default]
    Absent,
    Null,
    Bool(bool),
    Num(Number),
    Str(String),
    /// An array or an object: whether it has anything in it.
    Compound {
        empty: bool,
    },
}

impl Loose {
    /// The key was there (even as `null`).
    pub fn is_present(&self) -> bool {
        !matches!(self, Loose::Absent)
    }

    /// Text, only if it is text.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Loose::Str(s) => Some(s),
            _ => None,
        }
    }

    /// A number as a float (an integer too), only if it is a number.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Loose::Num(n) => n.as_f64(),
            _ => None,
        }
    }

    /// A whole number of at least 0, only if it is written as one (`5`, not `5.0`).
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Loose::Num(n) => n.as_u64(),
            _ => None,
        }
    }

    /// Python's `int(x)` of a number (0 for anything else): whole numbers as they are, the
    /// others cut towards zero.
    pub fn int(&self) -> i64 {
        match self {
            Loose::Num(n) => n
                .as_i64()
                .unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
            _ => 0,
        }
    }

    /// Python's `str(x)` for the ids and names a service gives as text: a number reads as
    /// itself, anything else as nothing.
    pub fn text(&self) -> String {
        match self {
            Loose::Str(s) => s.clone(),
            Loose::Num(n) => n.to_string(),
            _ => String::new(),
        }
    }

    /// Python's truth of the value: not null, false, 0, "" or empty.
    pub fn truthy(&self) -> bool {
        match self {
            Loose::Absent | Loose::Null => false,
            Loose::Bool(b) => *b,
            Loose::Num(n) => n.as_f64().is_some_and(|f| f != 0.0),
            Loose::Str(s) => !s.is_empty(),
            Loose::Compound { empty } => !empty,
        }
    }
}

impl<'de> Deserialize<'de> for Loose {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Loose;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Loose, E> {
                Ok(Loose::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Loose, E> {
                Ok(Loose::Num(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Loose, E> {
                Ok(Loose::Num(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Loose, E> {
                Ok(Number::from_f64(v).map_or(Loose::Null, Loose::Num))
            }
            fn visit_str<E>(self, v: &str) -> Result<Loose, E> {
                Ok(Loose::Str(v.to_owned()))
            }
            fn visit_string<E>(self, v: String) -> Result<Loose, E> {
                Ok(Loose::Str(v))
            }
            fn visit_unit<E>(self) -> Result<Loose, E> {
                Ok(Loose::Null)
            }
            fn visit_none<E>(self) -> Result<Loose, E> {
                Ok(Loose::Null)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Loose, A::Error> {
                let empty = seq.next_element::<IgnoredAny>()?.is_none();
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Loose::Compound { empty })
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Loose, A::Error> {
                let empty = map.next_entry::<IgnoredAny, IgnoredAny>()?.is_none();
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Loose::Compound { empty })
            }
        }
        d.deserialize_any(V)
    }
}

/// A `T` if the JSON here is an object, else nothing (the value is skipped).
#[derive(Debug, Clone, PartialEq)]
pub struct Obj<T>(pub Option<T>);

impl<T> Default for Obj<T> {
    fn default() -> Self {
        Obj(None)
    }
}

impl<T> Obj<T> {
    pub fn get(&self) -> Option<&T> {
        self.0.as_ref()
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Obj<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
            type Value = Obj<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Obj<T>, A::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(map)).map(|t| Obj(Some(t)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Obj<T>, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Obj(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Obj<T>, E> {
                Ok(Obj(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Obj<T>, E> {
                Ok(Obj(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Obj<T>, E> {
                Ok(Obj(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Obj<T>, E> {
                Ok(Obj(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Obj<T>, E> {
                Ok(Obj(None))
            }
            fn visit_unit<E>(self) -> Result<Obj<T>, E> {
                Ok(Obj(None))
            }
        }
        d.deserialize_any(V(PhantomData))
    }
}

/// The most elements of an array `list` keeps; the rest are read and dropped, so a huge reply
/// can't make a huge `Vec`.
pub const MAX_LIST: usize = 10_000;

/// The elements of a JSON array (the first `MAX_LIST`), each an object (`Some`) or something
/// else (`None`); nothing at all when the value is not an array. For a field: `#[serde(default, deserialize_with =
/// "lenient::list")]`.
pub fn list<'de, D, T>(d: D) -> Result<Vec<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct V<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
        type Value = Vec<Option<T>>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("any JSON value")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while out.len() < MAX_LIST {
                let Some(Obj(item)) = seq.next_element::<Obj<T>>()? else {
                    return Ok(out);
                };
                out.push(item);
            }
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(out)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok(Vec::new())
        }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(Vec::new())
        }
    }
    d.deserialize_any(V(PhantomData))
}

/// The top-level value of a reply: an object is read as a `T`; anything else (an array, a
/// number...) is an empty `T`, as an object without the keys would be.
#[derive(Debug, Clone, PartialEq)]
pub struct Root<T>(pub T);

impl<'de, T: Deserialize<'de> + Default> Deserialize<'de> for Root<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Obj::<T>::deserialize(d).map(|o| Root(o.0.unwrap_or_default()))
    }
}

/// A reply body read as a `T`; an error only if it is not JSON.
pub fn from_slice<T: DeserializeOwned + Default>(body: &[u8]) -> Result<T, serde_json::Error> {
    serde_json::from_slice::<Root<T>>(body).map(|r| r.0)
}

/// A recorded reply (as a `Value`, which is how fixtures and tests write them) read as a `T`.
pub fn from_value<T: DeserializeOwned + Default>(value: &Value) -> T {
    Root::<T>::deserialize(value).map_or_else(|_| T::default(), |r| r.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Debug, Default, Deserialize, PartialEq)]
    struct Inner {
        #[serde(default)]
        n: Loose,
    }

    #[derive(Debug, Default, Deserialize, PartialEq)]
    struct Outer {
        #[serde(default)]
        name: Loose,
        #[serde(default)]
        inner: Obj<Inner>,
        #[serde(default, deserialize_with = "list")]
        items: Vec<Option<Inner>>,
    }

    fn read(v: Value) -> Outer {
        from_slice(v.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn a_scalar_is_asked_for_the_type_it_is_wanted_as() {
        let o = read(json!({"name": "x"}));
        assert_eq!(o.name.as_str(), Some("x"));
        assert_eq!(o.name.text(), "x");
        let o = read(json!({"name": 7}));
        assert_eq!((o.name.as_str(), o.name.text()), (None, "7".to_string()));
        assert_eq!(
            (o.name.as_u64(), o.name.as_f64(), o.name.int()),
            (Some(7), Some(7.0), 7)
        );
        let o = read(json!({"name": 2.9}));
        assert_eq!(
            (o.name.as_u64(), o.name.int(), o.name.text()),
            (None, 2, "2.9".into())
        );
        for odd in [json!(null), json!(true), json!([1]), json!({"a": 1})] {
            let o = read(json!({ "name": odd }));
            assert_eq!(o.name.as_str(), None);
            assert_eq!(o.name.as_f64(), None);
            assert_eq!(o.name.text(), "");
            assert!(o.name.is_present());
        }
        assert!(!read(json!({})).name.is_present());
    }

    #[test]
    fn truth_is_pythons() {
        let t = |v: Value| read(json!({ "name": v })).name.truthy();
        for yes in [
            json!(true),
            json!(1),
            json!(-0.5),
            json!("x"),
            json!([0]),
            json!({"a": 0}),
        ] {
            assert!(t(yes.clone()), "{yes}");
        }
        for no in [
            json!(null),
            json!(false),
            json!(0),
            json!(0.0),
            json!(""),
            json!([]),
            json!({}),
        ] {
            assert!(!t(no.clone()), "{no}");
        }
        assert!(!read(json!({})).name.truthy());
    }

    #[test]
    fn an_object_is_read_and_anything_else_is_skipped() {
        let o = read(json!({"inner": {"n": 3}}));
        assert_eq!(o.inner.get().unwrap().n.as_u64(), Some(3));
        for odd in [
            json!(1),
            json!("s"),
            json!(true),
            json!(null),
            json!([{"n": 1}]),
            json!(1.5),
        ] {
            let o = read(json!({ "inner": odd, "name": "after" }));
            assert!(o.inner.get().is_none());
            assert_eq!(o.name.as_str(), Some("after"), "what follows is still read");
        }
    }

    #[test]
    fn a_list_stops_at_its_cap_and_skips_the_rest() {
        let count = |n: usize| {
            let items: Vec<Value> = (0..n).map(|i| json!({ "n": i })).collect();
            read(json!({"items": items, "name": "after"}))
        };
        let at_cap = count(MAX_LIST);
        assert_eq!(at_cap.items.len(), MAX_LIST);
        let over = count(MAX_LIST + 5_000);
        assert_eq!(over.items.len(), MAX_LIST, "nothing past the cap is kept");
        // The first elements are the ones kept, in order, and what follows the array still reads.
        assert_eq!(over.items[0].as_ref().unwrap().n.as_u64(), Some(0));
        assert_eq!(
            over.items[MAX_LIST - 1].as_ref().unwrap().n.as_u64(),
            Some(MAX_LIST as u64 - 1)
        );
        assert_eq!(over.name.as_str(), Some("after"));
        // Junk beyond the cap is skipped too, whatever it is.
        let mut items: Vec<Value> = vec![json!({"n": 1}); MAX_LIST];
        items.extend([
            json!(null),
            json!("x"),
            json!([1, [2]]),
            json!({"deep": {"a": [1]}}),
        ]);
        assert_eq!(read(json!({ "items": items })).items.len(), MAX_LIST);
    }

    #[test]
    fn a_list_keeps_the_place_of_what_is_not_an_object() {
        let o = read(json!({"items": [{"n": 1}, 5, null, "x", [1], {"n": 2}], "name": "after"}));
        let shape: Vec<Option<u64>> = o
            .items
            .iter()
            .map(|i| i.as_ref().map(|i| i.n.as_u64().unwrap()))
            .collect();
        assert_eq!(shape, [Some(1), None, None, None, None, Some(2)]);
        assert_eq!(o.name.as_str(), Some("after"));
        for not_a_list in [
            json!({"a": [1]}),
            json!("s"),
            json!(3),
            json!(null),
            json!(true),
        ] {
            let o = read(json!({ "items": not_a_list }));
            assert!(o.items.is_empty());
        }
    }

    #[test]
    fn unknown_fields_and_nesting_are_skipped_whole() {
        let o = read(json!({"zzz": {"a": [1, {"b": [[]]}]}, "name": "x", "also": [null]}));
        assert_eq!(o.name.as_str(), Some("x"));
    }

    #[test]
    fn a_root_that_is_not_an_object_is_an_empty_one() {
        for body in ["[1,2]", "5", "\"x\"", "null", "true"] {
            assert_eq!(
                from_slice::<Outer>(body.as_bytes()).unwrap(),
                Outer::default(),
                "{body}"
            );
        }
        assert!(from_slice::<Outer>(b"").is_err());
        assert!(from_slice::<Outer>(b"{\"name\": ").is_err());
        assert!(from_slice::<Outer>(b"not json").is_err());
    }

    #[test]
    fn a_value_reads_the_same_as_its_text() {
        let v = json!({"name": 1, "inner": {"n": "q"}, "items": [{"n": 9}, 3]});
        assert_eq!(from_value::<Outer>(&v), read(v.clone()));
        assert_eq!(from_value::<Outer>(&json!([1])), Outer::default());
    }
}
