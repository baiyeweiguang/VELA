use crate::scene::{CancelToken, Error, Result, Scene};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc};

pub type Expectation = BTreeMap<String, Value>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectQuery {
    pub id: Arc<str>,
    pub expect: Option<Arc<Expectation>>,
}

impl ObjectQuery {
    pub(super) fn validate(&self) -> Result<()> {
        let bad = |message: String| Error::new("E_INPUT", message, 0);
        if self.id.trim_start_matches('@').trim().is_empty() || self.id.len() > 4096 {
            return Err(bad("Expected an object ID of 1..4096 bytes".into()));
        }
        let Some(fields) = &self.expect else {
            return Ok(());
        };
        if fields.is_empty() {
            return Err(bad("Provide at least one expected object field".into()));
        }
        for (key, value) in fields.iter() {
            let numbers = |n| {
                value
                    .as_array()
                    .is_some_and(|a| a.len() == n && a.iter().all(Value::is_number))
            };
            let valid = match key.as_str() {
                "kind" => matches!(
                    value.as_str(),
                    Some("circle" | "ellipse" | "rect" | "path" | "group" | "vector")
                ),
                "opacity" => value.is_number(),
                "transform" => numbers(6),
                "center" => numbers(2),
                "bounds" => numbers(4),
                "fill" => {
                    value == "none"
                        || (numbers(4)
                            && value
                                .as_array()
                                .unwrap()
                                .iter()
                                .all(|v| v.as_u64().is_some_and(|x| x <= 255)))
                }
                _ => false,
            };
            if !valid {
                return Err(bad(format!("Invalid object expectation for {key}. Use kind, opacity, transform, center, bounds or fill")));
            }
        }
        Ok(())
    }

    pub(super) fn observe(&self, scene: &Scene, cancel: &CancelToken) -> Result<Value> {
        let object = scene.object(&self.id, cancel)?;
        let mut result = json!({"method":"scene-object","object":object});
        if let Some(fields) = &self.expect {
            let mut failure = None;
            for (key, expected) in fields.iter() {
                let actual = object.get(key).ok_or_else(|| {
                    Error::new(
                        "E_UNSUPPORTED",
                        format!("Object {} has no measurable {key} field", self.id),
                        object["origin"].as_u64().unwrap_or(0) as usize,
                    )
                })?;
                if failure.is_none() && !equal(actual, expected) {
                    failure = Some(json!({"field":key,"actual":actual,"expected":expected}));
                }
            }
            result["proved"] = json!(failure.is_none());
            result["verification"] = json!(if failure.is_none() {
                "proved"
            } else {
                "counterexample"
            });
            result["counterexample"] = json!(failure);
        }
        Ok(result)
    }
}

// JSON integer and floating literals denote the same VELA Number.
fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| equal(x, y))
        }
        _ => a == b,
    }
}
