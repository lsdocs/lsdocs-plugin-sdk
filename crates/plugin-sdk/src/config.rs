//! Reading a plugin's settings from the site's `.config/` directory.
//!
//! The host says where `.config/` is ([`ConfigInfo`]); what a plugin keeps
//! there, and in what format, is its own business. The recommended layout
//! is `<vendor>/<name>/`, `name` being the plugin's name in the site
//! config, so that two instances of a plugin keep separate settings:
//! [`recommended`] builds such a path for lsdocs' own plugins, and
//! [`toml_file`] reads one TOML file. A plugin registers a loader with
//! [`Plugin::settings`](crate::Plugin::settings); it runs once, at
//! `initialize`.

use std::path::Path;

use lsdocs_protocol::ConfigInfo;
use serde_json::Value;

/// A plugin's settings, as its loader read them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loaded {
    /// The settings, as the plugin wants them (null for none).
    pub settings: Value,
    /// The files read (relative to `.config/`, or absolute), including
    /// ones looked for and not found: the host's cache keys cover them.
    pub files: Vec<String>,
}

/// `lsdocs/<name>/<file>`: where lsdocs' own plugins keep `file`.
pub fn recommended(config: &ConfigInfo, file: &str) -> String {
    format!("lsdocs/{}/{file}", config.name)
}

/// Reads `<.config>/<relative>` as TOML. A missing file is no settings
/// (null), still listed in [`Loaded::files`]; a file that is not TOML is
/// an error naming it.
pub fn toml_file(config: &ConfigInfo, relative: &str) -> Result<Loaded, String> {
    toml_file_ordered(config, relative, &[])
}

/// lsdocs' own plugins' loader: `lsdocs/<name>/settings.toml`, as TOML.
pub fn settings_toml(config: &ConfigInfo) -> Result<Loaded, String> {
    toml_file(config, &recommended(config, "settings.toml"))
}

/// [`settings_toml`], checked against `T` (unknown or bad keys are an
/// error naming the file): a loader for plugins with a settings type.
pub fn settings_toml_as<T: serde::de::DeserializeOwned + Default>(
    config: &ConfigInfo,
) -> Result<Loaded, String> {
    let loaded = settings_toml(config)?;
    parse::<T>(&loaded.settings, &shown(config, &loaded))?;
    Ok(loaded)
}

/// A settings table whose entries keep the order they are written in, as
/// `(key, value)` pairs.
///
/// TOML tables reach plugins through sorted maps, so read the file with
/// [`toml_file_ordered`] or [`settings_toml_ordered_as`], naming the
/// table: it then arrives as a list of `[key, value]` pairs, which this
/// reads (and writes). Read from a table, it takes the order it is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ordered<V>(pub Vec<(String, V)>);

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<V: serde::Serialize> serde::Serialize for Ordered<V> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de, V: serde::Deserialize<'de>> serde::Deserialize<'de> for Ordered<V> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::{MapAccess, SeqAccess, Visitor};

        struct Pairs<V>(std::marker::PhantomData<V>);

        impl<'de, V: serde::Deserialize<'de>> Visitor<'de> for Pairs<V> {
            type Value = Ordered<V>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a table, or a list of [key, value] pairs")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut pairs = Vec::new();
                while let Some(pair) = map.next_entry::<String, V>()? {
                    pairs.push(pair);
                }
                Ok(Ordered(pairs))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut pairs = Vec::new();
                while let Some(pair) = seq.next_element::<(String, V)>()? {
                    pairs.push(pair);
                }
                Ok(Ordered(pairs))
            }
        }

        d.deserialize_any(Pairs(std::marker::PhantomData))
    }
}

/// [`toml_file`], with the tables at `ordered` (dotted key paths, such as
/// `"links"` or `"a.b"`) handed on as lists of `[key, value]` pairs in the
/// order they are written, for [`Ordered`] fields. A path that is not a
/// table in the file is left as it is.
pub fn toml_file_ordered(
    config: &ConfigInfo,
    relative: &str,
    ordered: &[&str],
) -> Result<Loaded, String> {
    let path = Path::new(&config.dir).join(relative);
    let shown = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let settings = match std::fs::read_to_string(&path) {
        Ok(text) => {
            let table: toml::Table = toml::from_str(&text).map_err(|e| shown(&e))?;
            let mut settings = serde_json::to_value(table).map_err(|e| shown(&e))?;
            if !ordered.is_empty() {
                let doc = toml::de::DeTable::parse(&text).map_err(|e| shown(&e))?;
                for dotted in ordered {
                    keep_order(&mut settings, doc.get_ref(), dotted);
                }
            }
            settings
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    Ok(Loaded {
        settings,
        files: vec![relative.to_owned()],
    })
}

/// Turns the table at `dotted` in `settings` into a list of `[key, value]`
/// pairs, in the order its keys are written in `doc`.
fn keep_order(settings: &mut Value, doc: &toml::de::DeTable<'_>, dotted: &str) {
    let mut table = doc;
    let mut slot = settings;
    for key in dotted.split('.') {
        let found = table.iter().find(|(k, _)| k.get_ref().as_ref() == key);
        let (Some((_, toml::de::DeValue::Table(inner))), Some(next)) = (
            found.map(|(k, v)| (k, v.get_ref())),
            slot.as_object_mut().and_then(|o| o.get_mut(key)),
        ) else {
            return;
        };
        table = inner;
        slot = next;
    }
    let Value::Object(map) = slot else { return };
    let mut keys: Vec<_> = table.keys().collect();
    keys.sort_by_key(|k| k.span().start);
    let mut map = std::mem::take(map);
    let pairs = keys
        .into_iter()
        .filter_map(|k| {
            let k = k.get_ref().as_ref();
            map.remove(k)
                .map(|v| Value::Array(vec![Value::String(k.to_owned()), v]))
        })
        .collect();
    *slot = Value::Array(pairs);
}

/// [`settings_toml_as`], with the tables at `ordered` kept in the order
/// written (see [`toml_file_ordered`]).
pub fn settings_toml_ordered_as<T: serde::de::DeserializeOwned + Default>(
    config: &ConfigInfo,
    ordered: &[&str],
) -> Result<Loaded, String> {
    let loaded = toml_file_ordered(config, &recommended(config, "settings.toml"), ordered)?;
    parse::<T>(&loaded.settings, &shown(config, &loaded))?;
    Ok(loaded)
}

/// What a setting's value must be (see [`settings_toml_keys`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `true` or `false`.
    Bool,
    /// A whole number.
    Integer,
    /// A string.
    String,
    /// An array.
    Array,
    /// A table.
    Table,
    /// Anything.
    Any,
}

impl Kind {
    fn accepts(self, value: &Value) -> bool {
        match self {
            Kind::Bool => value.is_boolean(),
            Kind::Integer => value.is_i64() || value.is_u64(),
            Kind::String => value.is_string(),
            Kind::Array => value.is_array(),
            Kind::Table => value.is_object(),
            Kind::Any => true,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Bool => "a boolean",
            Kind::Integer => "an integer",
            Kind::String => "a string",
            Kind::Array => "an array",
            Kind::Table => "a table",
            Kind::Any => "a value",
        }
    }
}

/// [`settings_toml`], with only `keys` allowed, each of its kind (any
/// other key, or a value of another kind, is an error naming the file): a
/// loader for plugins reading a few keys.
pub fn settings_toml_keys(config: &ConfigInfo, keys: &[(&str, Kind)]) -> Result<Loaded, String> {
    let loaded = settings_toml(config)?;
    if let Value::Object(table) = &loaded.settings {
        for (name, value) in table {
            match keys.iter().find(|(k, _)| k == name) {
                None => {
                    let known: Vec<&str> = keys.iter().map(|(k, _)| *k).collect();
                    return Err(format!(
                        "{}: unknown setting `{name}` (known: {})",
                        shown(config, &loaded),
                        known.join(", ")
                    ));
                }
                Some((_, kind)) if !kind.accepts(value) => {
                    return Err(format!(
                        "{}: `{name}` must be {}",
                        shown(config, &loaded),
                        kind.name()
                    ));
                }
                Some(_) => {}
            }
        }
    }
    Ok(loaded)
}

/// The settings file's path, for messages.
fn shown(config: &ConfigInfo, loaded: &Loaded) -> String {
    let file = loaded.files.first().map(String::as_str).unwrap_or_default();
    Path::new(&config.dir).join(file).display().to_string()
}

/// Reads `settings` (as a loader returned them) into a type, null being
/// its default; an unknown or bad key is an error naming `file`.
pub fn parse<T: serde::de::DeserializeOwned + Default>(
    settings: &Value,
    file: &str,
) -> Result<T, String> {
    if settings.is_null() {
        return Ok(T::default());
    }
    serde_json::from_value(settings.clone()).map_err(|e| format!("{file}: {e}"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
    struct Link {
        url: String,
    }

    #[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
    #[serde(default, deny_unknown_fields)]
    struct Linked {
        depth: u32,
        links: Ordered<Link>,
        nested: Nested,
        plain: std::collections::BTreeMap<String, u32>,
    }

    #[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
    #[serde(default, deny_unknown_fields)]
    struct Nested {
        inner: Ordered<u32>,
    }

    fn keys<V>(o: &Ordered<V>) -> Vec<&str> {
        o.0.iter().map(|(k, _)| k.as_str()).collect()
    }

    /// `config` for a settings.toml holding `text`, in a fresh directory.
    fn settings_file(tag: &str, text: &str) -> (ConfigInfo, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("lsdocs-config-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lsdocs/o")).unwrap();
        std::fs::write(dir.join("lsdocs/o/settings.toml"), text).unwrap();
        let config = ConfigInfo {
            dir: dir.to_string_lossy().into_owned(),
            name: "o".into(),
        };
        (config, dir)
    }

    #[test]
    fn ordered_tables_keep_the_order_written() {
        let text = "depth = 1
                    [links.zeta]
url = \"z\"
                    [plain]
b = 2
a = 1
                    [links.alpha]
url = \"a\"
                    [links.mid]
url = \"m\"
                    [nested]
inner = { y = 1, x = 2 }
";
        let (config, dir) = settings_file("ordered", text);
        let loaded =
            settings_toml_ordered_as::<Linked>(&config, &["links", "nested.inner"]).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(loaded.files, ["lsdocs/o/settings.toml"]);
        assert_eq!(
            loaded.settings["links"],
            serde_json::json!([["zeta", {"url": "z"}], ["alpha", {"url": "a"}], ["mid", {"url": "m"}]])
        );
        // Tables not named stay tables.
        assert_eq!(
            loaded.settings["plain"],
            serde_json::json!({"a": 1, "b": 2})
        );
        let s: Linked = serde_json::from_value(loaded.settings).unwrap();
        assert_eq!(keys(&s.links), ["zeta", "alpha", "mid"]);
        assert_eq!(s.links.0[1].1, Link { url: "a".into() });
        assert_eq!(keys(&s.nested.inner), ["y", "x"]);
        assert_eq!(s.depth, 1);
    }

    #[test]
    fn ordered_paths_that_are_not_tables_are_left_alone() {
        let (config, dir) = settings_file(
            "absent",
            "depth = 3
",
        );
        let loaded = toml_file_ordered(
            &config,
            "lsdocs/o/settings.toml",
            &["links", "depth.x", "depth"],
        );
        let missing = toml_file_ordered(&config, "lsdocs/o/none.toml", &["links"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(loaded.unwrap().settings, serde_json::json!({"depth": 3}));
        assert_eq!(missing.unwrap().settings, Value::Null);
    }

    #[test]
    fn ordered_round_trips_through_json() {
        let o = Ordered(vec![("b".to_owned(), 2u32), ("a".to_owned(), 1)]);
        let json = serde_json::to_value(&o).unwrap();
        assert_eq!(json, serde_json::json!([["b", 2], ["a", 1]]));
        assert_eq!(serde_json::from_value::<Ordered<u32>>(json).unwrap(), o);
        // From a table, it takes the order given.
        let from_table: Ordered<u32> = serde_json::from_value(serde_json::json!({"a": 1})).unwrap();
        assert_eq!(keys(&from_table), ["a"]);
    }

    #[test]
    fn ordered_settings_errors_name_the_file() {
        let (config, dir) = settings_file(
            "bad",
            "[links.a]
url = 1
",
        );
        let err = settings_toml_ordered_as::<Linked>(&config, &["links"]).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.contains("settings.toml"), "{err}");
    }

    #[test]
    fn reads_toml_and_lists_missing_files() {
        let dir = std::env::temp_dir().join(format!("lsdocs-config-{}", std::process::id()));
        let config = ConfigInfo {
            dir: dir.to_string_lossy().into_owned(),
            name: "x".into(),
        };
        let file = recommended(&config, "settings.toml");
        assert_eq!(file, "lsdocs/x/settings.toml");
        let missing = toml_file(&config, &file).unwrap();
        assert_eq!(missing.settings, Value::Null);
        assert_eq!(missing.files, ["lsdocs/x/settings.toml"]);
        std::fs::create_dir_all(dir.join("lsdocs/x")).unwrap();
        std::fs::write(dir.join(&file), "depth = 2\n").unwrap();
        assert_eq!(
            toml_file(&config, &file).unwrap().settings,
            serde_json::json!({"depth": 2})
        );
        std::fs::write(dir.join(&file), "depth = \n").unwrap();
        let err = toml_file(&config, &file).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.contains("settings.toml"), "{err}");
    }

    #[test]
    fn unknown_keys_name_the_file() {
        let dir = std::env::temp_dir().join(format!("lsdocs-config-k-{}", std::process::id()));
        let config = ConfigInfo {
            dir: dir.to_string_lossy().into_owned(),
            name: "y".into(),
        };
        std::fs::create_dir_all(dir.join("lsdocs/y")).unwrap();
        std::fs::write(dir.join("lsdocs/y/settings.toml"), "depht = 2\n").unwrap();
        let err = settings_toml_keys(&config, &[("depth", Kind::Integer)]).unwrap_err();
        #[derive(serde::Deserialize, Default)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct S {
            depth: Option<u32>,
        }
        let typed = settings_toml_as::<S>(&config).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            err.contains("settings.toml") && err.contains("`depht`"),
            "{err}"
        );
        assert!(
            typed.contains("settings.toml") && typed.contains("depht"),
            "{typed}"
        );
    }

    #[test]
    fn wrong_types_name_the_file() {
        let dir = std::env::temp_dir().join(format!("lsdocs-config-t-{}", std::process::id()));
        let config = ConfigInfo {
            dir: dir.to_string_lossy().into_owned(),
            name: "z".into(),
        };
        std::fs::create_dir_all(dir.join("lsdocs/z")).unwrap();
        let file = dir.join("lsdocs/z/settings.toml");
        let keys = [("anchors", Kind::Bool), ("depth", Kind::Integer)];
        std::fs::write(&file, "anchors = \"no\"\n").unwrap();
        let err = settings_toml_keys(&config, &keys).unwrap_err();
        std::fs::write(&file, "anchors = false\ndepth = 2\n").unwrap();
        let ok = settings_toml_keys(&config, &keys);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            err.contains("settings.toml") && err.contains("`anchors`") && err.contains("a boolean"),
            "{err}"
        );
        assert!(ok.is_ok(), "{ok:?}");
    }
}
