#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeMap;

use lsdocs_plugin_sdk::Shape;
use lsdocs_plugin_sdk::shape::{File, Inline, OutputPath, Shaped, Source, Target};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize, Deserialize, Shape)]
struct Icon {
    name: String,
    file: File,
    license: Option<String>,
}

#[derive(Serialize, Deserialize, Shape)]
#[serde(rename_all = "snake_case")]
enum AssetKind {
    Css,
    Js,
}

#[derive(Serialize, Deserialize, Shape)]
#[serde(rename_all = "camelCase")]
struct Everything {
    path: OutputPath,
    source: Source,
    target: Target,
    title: Inline,
    kind: AssetKind,
    #[serde(rename = "n")]
    count: u32,
    weights: Vec<f64>,
    extra: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    order: i64,
    #[serde(skip)]
    _cache: (),
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tags_list: Vec<String>,
}

#[derive(Serialize, Deserialize, Shape)]
struct Wrapper(Vec<String>);

#[derive(Serialize, Deserialize, Shape)]
#[serde(rename_all = "kebab-case")]
enum Phase {
    EarlyBird,
    #[serde(rename = "late")]
    Late,
}

#[test]
fn derived_record_shape() {
    assert_eq!(
        serde_json::to_value(Icon::shape()).unwrap(),
        json!({"record": {"name": "string", "file": "file", "license": {"optional": "string"}}})
    );
}

#[test]
fn derived_enum_shape() {
    assert_eq!(
        serde_json::to_value(AssetKind::shape()).unwrap(),
        json!({"enum": ["css", "js"]})
    );
    assert_eq!(
        serde_json::to_value(Phase::shape()).unwrap(),
        json!({"enum": ["early-bird", "late"]})
    );
}

#[test]
fn derived_shapes_cover_the_generic_types_and_serde_renames() {
    assert_eq!(
        serde_json::to_value(Everything::shape()).unwrap(),
        json!({"record": {
            "path": "output-path",
            "source": "source",
            "target": "target",
            "title": "inline",
            "kind": {"enum": ["css", "js"]},
            "n": "integer",
            "weights": {"list": "float"},
            "extra": {"map": "any"},
            "order": {"optional": "integer"},
            "tagsList": {"optional": {"list": "string"}},
        }})
    );
    assert_eq!(
        serde_json::to_value(Wrapper::shape()).unwrap(),
        json!({"list": "string"})
    );
}

#[test]
fn values_fit_their_derived_shape() {
    let icon = Icon {
        name: "fa:github".into(),
        file: File(lsdocs_plugin_sdk::protocol::FileContent::Stash(
            "a.svg".into(),
        )),
        license: None,
    };
    let value = serde_json::to_value(&icon).unwrap();
    assert!(lsdocs_plugin_sdk::protocol::shape::check(&value, &Icon::shape()).is_ok());
}
