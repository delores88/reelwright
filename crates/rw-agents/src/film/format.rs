use crate::templates;
use anyhow::Result;
use serde_json::{Value, json};

/// Expand the versioned relative references once, so SDK clients can resolve
/// every property of a draft without network or filesystem access.
pub fn composition_schema() -> Result<Value> {
    let mut schema: Value = serde_json::from_str(include_str!("../script.schema.json"))?;
    let mut film: Value = serde_json::from_str(include_str!("../scene-v2.schema.json"))?;
    fn localize(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                if let Some(Value::String(reference)) = fields.get_mut("$ref") {
                    if reference == "scene-v2.schema.json" {
                        *reference = "#/$defs/filmComposition".into();
                    } else if let Some(pointer) = reference.strip_prefix("scene-v2.schema.json#") {
                        *reference = format!("#{pointer}");
                    }
                }
                fields.values_mut().for_each(localize);
            }
            Value::Array(items) => items.iter_mut().for_each(localize),
            _ => {}
        }
    }
    localize(&mut schema);
    let defs = schema["$defs"]
        .as_object_mut()
        .expect("embedded draft definitions");
    let film_root = film.as_object_mut().expect("embedded scene schema");
    film_root.remove("$schema");
    let scene_defs = film_root
        .remove("$defs")
        .expect("embedded scene definitions");
    for (name, definition) in scene_defs.as_object().unwrap() {
        anyhow::ensure!(
            !defs.contains_key(name),
            "Conflicting embedded schema name {name}."
        );
        defs.insert(name.clone(), definition.clone());
    }
    defs.insert("filmComposition".into(), film);
    Ok(schema)
}

/// The host validates resource identity and design definitions in the actual
/// project. Reject a malformed provider envelope before dispatching to it.
pub fn validate_envelope_shape(value: &Value) -> Result<()> {
    let keys = ["script", "style", "brand", "aspect_ratio"];
    anyhow::ensure!(
        value
            .as_object()
            .is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k))),
        "Supply exactly script, aspect_ratio, style and brand."
    );
    anyhow::ensure!(
        matches!(
            value["aspect_ratio"].as_str(),
            Some("16:9" | "9:16" | "1:1" | "4:5")
        ),
        "/aspect_ratio: Choose 16:9, 9:16, 1:1 or 4:5."
    );
    for key in ["style", "brand"] {
        anyhow::ensure!(
            value[key].is_null() || value[key].is_object(),
            "/{key}: Supply a complete definition or null."
        );
    }
    if let Some(error) = crate::scene_schema::check(&value["script"]).first() {
        anyhow::bail!("/script{}: {}", error.path, error.message);
    }
    Ok(())
}

/// The writer prompt and the interactive MCP endpoint publish the same shape.
/// Each template's parameter contract comes from rw-motion's embedded schema.
pub fn writer_schema() -> Result<Value> {
    let mut variants = Vec::new();
    for template in &templates::TEMPLATES {
        let params: Value = serde_json::from_str(template.schema)?;
        variants.push(json!({
            "properties": {"template": {"const": template.name}, "params": params}
        }));
    }
    let scene = json!({
        "type":"object", "additionalProperties":false,
        "required":["id","template","params","narration"],
        "properties":{
            "id":{"type":"string","minLength":1,"maxLength":64,"pattern":"^[A-Za-z0-9_-]+$",
                  "description":"Unique, file-safe scene identifier, for example s01. Avoid reserved Windows device names."},
            "template":{"type":"string","enum":templates::names()},
            "params":{"type":"object"},
            "narration":{"type":"array","minItems":1,
                "items":{"type":"string","minLength":1,
                    "description":"One whole spoken sentence. End with punctuation and spell out numbers."},
                "examples":[["Every store sells differently."]]},
            "sentence_ids":{"type":"array","uniqueItems":true,"items":{"type":"string","minLength":1},
                            "description":"When present, one stable ID for each narration sentence."},
            "element_ids":{"type":"object","additionalProperties":{"type":"string","minLength":1},
                           "description":"Stable IDs for existing template elements."}
        },
        "oneOf":variants
    });
    Ok(json!({
        "$schema":"https://json-schema.org/draft/2020-12/schema",
        "title":"Film script","type":"object","additionalProperties":false,"required":["title","scenes"],
        "properties":{
            "title":{"type":"string","minLength":1},
            "scenes":{"type":"array","minItems":1,"items":scene}
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_provider_schema_resolves_every_reference_and_keeps_legacy_contracts() -> Result<()>
    {
        let schema = composition_schema()?;
        fn check_refs(root: &Value, node: &Value) {
            if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
                assert!(
                    root.pointer(reference.strip_prefix('#').expect("offline reference"))
                        .is_some(),
                    "missing {reference}"
                );
            }
            match node {
                Value::Object(fields) => fields.values().for_each(|v| check_refs(root, v)),
                Value::Array(items) => items.iter().for_each(|v| check_refs(root, v)),
                _ => {}
            }
        }
        check_refs(&schema, &schema);
        assert_eq!(
            schema["properties"]["script"]["$ref"],
            "#/$defs/filmComposition"
        );
        assert_eq!(
            schema["$defs"]["filmComposition"]["properties"]["version"]["const"],
            2
        );
        assert!(writer_schema()?["properties"].get("scenes").is_some());
        assert!(
            serde_json::from_str::<Value>(crate::SCRIPT_SCHEMA)?["properties"]
                .get("lines")
                .is_some()
        );
        Ok(())
    }
}
