//! Reads the first YAML document of a text into an order-preserving [`Json`] value.

use anyhow::{Result, anyhow};
use yaml_rust2::{Yaml, YamlLoader};

use crate::json::Json;

pub fn parse(text: &str) -> Result<Option<Json>> {
    let documents = YamlLoader::load_from_str(text).map_err(|e| anyhow!("invalid YAML: {e}"))?;
    Ok(documents.first().map(convert))
}

fn convert(yaml: &Yaml) -> Json {
    match yaml {
        Yaml::Null | Yaml::BadValue | Yaml::Alias(_) => Json::Null,
        Yaml::Boolean(b) => Json::Bool(*b),
        Yaml::Integer(i) => Json::Int(*i),
        Yaml::Real(text) => text
            .parse::<f64>()
            .map(Json::Float)
            .unwrap_or_else(|_| Json::str(text.clone())),
        Yaml::String(text) => Json::str(text.clone()),
        Yaml::Array(items) => Json::Arr(items.iter().map(convert).collect()),
        Yaml::Hash(map) => Json::Obj(map.iter().map(|(k, v)| (key_text(k), convert(v))).collect()),
    }
}

fn key_text(key: &Yaml) -> String {
    match key {
        Yaml::String(s) | Yaml::Real(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Boolean(b) => if *b { "True" } else { "False" }.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mappings_keep_their_order_and_scalars_their_type() {
        let doc = parse("b: 1\na: [x, true]\nc: ''\n").unwrap().unwrap();
        assert_eq!(doc.compact(), r#"{"b":1,"a":["x",true],"c":""}"#);
    }

    #[test]
    fn broken_yaml_is_an_error_and_an_empty_text_has_no_document() {
        assert!(parse("id: [\n").is_err());
        assert!(parse("").unwrap().is_none());
    }
}
