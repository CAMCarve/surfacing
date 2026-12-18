//! Reading the dialog form: its values as numbers in mm, leniently — a JSON number, a
//! decimal, a fraction or mixed number ("3/4", "1 1/2"), or text with its own unit
//! ("19 mm", "3/4 in", `3/4"`), which then wins over the form's units. Nothing here calls
//! SolidCraft, so it is unit-tested natively (`cargo test`).

use crate::{bad, craft::plugin::types::PluginError};
use serde_json::Value;

/// A length field in mm: `default_mm` when missing or blank; else the value read in the
/// form's units (`k` mm each), unless it carries its own unit, which then wins.
pub fn length_mm(p: &Value, key: &str, default_mm: f64, k: f64) -> Result<f64, PluginError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default_mm),
        Some(Value::String(t)) if t.trim().is_empty() => Ok(default_mm),
        Some(Value::String(t)) => match parse_amount(t) {
            Some((v, Some(u))) => Ok(v * u),
            Some((v, None)) => Ok(v * k),
            None => Err(bad(key, format!("can't read \"{}\": type a number, a fraction such as 3/4, or add a unit (19 mm, 3/4 in)", t.trim()))),
        },
        Some(v) => v.as_f64().filter(|x| x.is_finite()).map(|x| x * k).ok_or_else(|| bad(key, "must be a number")),
    }
}

pub fn text<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// "3/4 in", "1 1/2", "19 mm", `3/4"` → (value, the unit in mm when one is written).
/// Units: mm; in, inch, inches or a closing quote. Whitespace-separated parts add up, so
/// "1 1/2" is 1.5.
pub fn parse_amount(text: &str) -> Option<(f64, Option<f64>)> {
    const IN: f64 = 25.4;
    let t = text.trim().to_lowercase().replace(',', ".");
    let (num, unit) = if let Some(n) = t.strip_suffix("mm") {
        (n, Some(1.0))
    } else if let Some(n) =
        t.strip_suffix("inches").or_else(|| t.strip_suffix("inch")).or_else(|| t.strip_suffix("in")).or_else(|| t.strip_suffix('"'))
    {
        (n, Some(IN))
    } else {
        (t.as_str(), None)
    };
    let mut total = 0.0;
    let mut any = false;
    for part in num.split_whitespace() {
        let v = match part.split_once('/') {
            Some((a, b)) => {
                let (a, b) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?);
                if b == 0.0 {
                    return None;
                }
                a / b
            }
            None => part.trim().parse::<f64>().ok()?,
        };
        total += v;
        any = true;
    }
    (any && total.is_finite()).then_some((total, unit))
}

/// The dialog's length fields shown in the units picked: each field whose manifest default is a
/// length with its unit ("300 mm"), as a hook `default`: as written in its own units, converted
/// in the other ("11.811 in"). SolidCraft changes only the fields still showing their default, so
/// switching Units converts those and leaves what the user typed as typed.
pub fn length_defaults(manifest: &Value, entry: &str, inches: bool) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let entries = manifest["runtime"]["entries"].as_array().map(Vec::as_slice).unwrap_or_default();
    let Some(props) = entries.iter().find(|e| e["name"].as_str() == Some(entry)).and_then(|e| e["input_schema"]["properties"].as_object()) else {
        return out;
    };
    for (key, prop) in props {
        let Some(text) = prop["default"].as_str() else { continue };
        let Some((v, Some(unit))) = parse_amount(text) else { continue };
        let shown = if (inches && unit == 25.4) || (!inches && unit == 1.0) {
            text.to_string()
        } else if inches {
            format!("{} in", trim(v * unit / 25.4, 4))
        } else {
            format!("{} mm", trim(v * unit, 2))
        };
        out.insert(key.clone(), serde_json::json!({ "default": shown }));
    }
    out
}

/// `v` to at most `places` decimals, without trailing zeros.
fn trim(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Value {
        serde_json::from_str(include_str!("../plugin.json")).unwrap()
    }

    #[test]
    fn lengths_follow_the_units_picked() {
        let m = manifest();
        let inch = length_defaults(&m, crate::ENTRY, true);
        assert_eq!(inch["work_length"]["default"], "11.811 in");
        assert_eq!(inch["total_depth"]["default"], "0.0394 in");
        let mm = length_defaults(&m, crate::ENTRY, false);
        assert_eq!(mm["work_length"]["default"], "300 mm", "mm show the manifest's own text");
        for key in ["units", "tool"] {
            assert!(!mm.contains_key(key), "{key} has no length default");
        }
        // Every length the dialog has is converted, and each reads back as the same size.
        for (key, v) in &mm {
            let (a, ua) = parse_amount(v["default"].as_str().unwrap()).unwrap();
            let (b, ub) = parse_amount(inch[key]["default"].as_str().unwrap()).unwrap();
            assert!((a * ua.unwrap() - b * ub.unwrap()).abs() < 0.006, "{key}");
        }
        assert_eq!(mm.len(), 4, "the four lengths");
        assert!(length_defaults(&m, "no-such-entry", false).is_empty());
    }
    use serde_json::json;

    #[test]
    fn lengths_take_fractions_and_units() {
        let p = json!({"a": "3/4", "b": "1 1/2", "c": "19 mm", "d": "3/4 in", "e": 0.75, "f": "", "g": "3/4x", "h": null});
        let mm = |key: &str| length_mm(&p, key, 5.0, 25.4).unwrap();
        assert!((mm("a") - 19.05).abs() < 1e-9);
        assert!((mm("b") - 38.1).abs() < 1e-9);
        assert!((mm("c") - 19.0).abs() < 1e-9, "a written unit wins over the form's");
        assert!((mm("d") - 19.05).abs() < 1e-9);
        assert!((mm("e") - 19.05).abs() < 1e-9);
        assert_eq!(mm("f"), 5.0, "empty keeps the default");
        assert_eq!(mm("h"), 5.0);
        assert!(length_mm(&p, "g", 5.0, 25.4).is_err());
        assert_eq!(length_mm(&p, "missing", 7.0, 1.0).unwrap(), 7.0);
    }

    #[test]
    fn inches_form_scales_plain_numbers() {
        let p = json!({"w": 24, "k": "1/2"});
        assert!((length_mm(&p, "w", 0.0, 25.4).unwrap() - 609.6).abs() < 1e-9);
        assert!((length_mm(&p, "k", 0.0, 25.4).unwrap() - 12.7).abs() < 1e-9);
    }
}
