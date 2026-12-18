use serde_json::{Map, Value};

pub(super) fn merge(settings: &mut Value, patch: &Value) {
    for (section, value) in patch.as_object().into_iter().flatten() {
        if let (Some(target), Some(fields)) = (settings[section].as_object_mut(), value.as_object())
        {
            target.extend(fields.clone());
        } else {
            settings[section] = value.clone();
        }
    }
}

pub(super) fn changes(before: &Value, requested: &Value) -> Value {
    let mut patch = Map::new();
    for (section, value) in requested.as_object().into_iter().flatten() {
        if let Some(fields) = value.as_object() {
            let changed: Map<_, _> = fields
                .iter()
                .filter(|(key, value)| before[section].get(*key) != Some(*value))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            if !changed.is_empty() {
                patch.insert(section.clone(), Value::Object(changed));
            }
        } else if before.get(section) != Some(value) {
            patch.insert(section.clone(), value.clone());
        }
    }
    Value::Object(patch)
}
