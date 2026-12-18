//! The dialog hook: the Surfacing bit field lists only the design's routing tools that can face
//! flat — end mills and bull noses — each titled with its number, name and size in the form's
//! units, and the line under it shows the picked tool's data (its kind, size, and the speeds and
//! feeds the design holds for it), or with no pick the tools there are to pick from. The field
//! defaults to the design's widest flat tool while it is untouched: surfacing wants the fewest
//! passes a bit gives, and the widest is that bit.
//! SolidCraft's dropdowns keep the manifest's titles; the hint is where the data shows.
//! Nothing here calls SolidCraft: `fields` takes the design's `routing.list` reply.

use crate::materials::{self, Fit, Material};
use crate::routing::{DesignTool, FLAT, design_tools, widest_flat};
use crate::surfacing::INCH;
use serde_json::{Map, Value, json};

/// Lengths and feeds in the form's units.
struct Units {
    inches: bool,
}

impl Units {
    fn len(&self, mm: f64) -> String {
        if self.inches { format!("{} in", trim(mm / INCH, 4)) } else { format!("{} mm", trim(mm, 2)) }
    }
    fn feed(&self, mm_min: f64) -> String {
        if self.inches { format!("{} in/min", trim(mm_min / INCH, 1)) } else { format!("{} mm/min", trim(mm_min, 0)) }
    }
}

/// `v` to at most `places` decimals, without trailing zeros.
fn trim(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

fn kind_words(kind: &str) -> String {
    match kind {
        "v_bit" => "V-bit".into(),
        other => other.replace('_', " "),
    }
}

/// "Ø 1 in" — every flat tool's size on one line.
fn size(t: &DesignTool, u: &Units) -> String {
    format!("Ø {}", u.len(t.diameter))
}

/// The tool as the dropdown titles it: its number when it has one, then its name.
fn label(t: &DesignTool) -> String {
    match t.numbers.first() {
        Some(n) => format!("T{n} – {}", t.name),
        None => t.name.clone(),
    }
}

/// The picked tool's line: "T1 – 1 in surfacing bit · end mill Ø 1 in · MDF: 14000 rpm, feed
/// 2400 mm/min, plunge 700 mm/min, pass 0.6 mm".
fn describe(t: &DesignTool, u: &Units, material: &Material, machine: &str) -> String {
    let mut s = format!("{} · {} {}", label(t), kind_words(&t.kind), size(t, u));
    match crate::routing::fit(t, material, machine) {
        fit @ (Fit::Own(c) | Fit::Like(c)) => {
            let material = match fit {
                _ if c.material.is_empty() => "any material".to_string(),
                Fit::Like(_) => format!("{}, which {} cuts like", c.material, material.word()),
                _ => c.material.clone(),
            };
            s.push_str(&format!(
                " · {}: {} rpm, feed {}, plunge {}, pass {}",
                material,
                trim(c.rpm, 0),
                u.feed(c.feed),
                u.feed(c.plunge_feed),
                u.len(c.pass_depth)
            ));
        }
        // The run writes its safe defaults onto a bare surfacing bit, for wood.
        _ if t.cutting.is_empty() && crate::routing::is_surfacing_bit(t) && crate::routing::suits_wood(material) => {
            s.push_str(" · no speeds and feeds in the design: the run writes safe surfacing defaults for the job's material")
        }
        Fit::Missing => s.push_str(&format!(" · no cutting data for {}: G-code export refuses it until the Tool Database has some", material.word())),
        Fit::Defaults => {
            s.push_str(" · no speeds and feeds in the design, and not a surfacing bit: the run leaves it alone, and it cuts at SolidCraft's defaults")
        }
    }
    s
}

/// The hint's limit, bytes.
const HINT_MAX: usize = 1024;

/// The tools there are to pick, short: "1 in surfacing bit (Ø 1 in), 1/8 in end mill (Ø 3.17 mm)".
fn listing(tools: &[&DesignTool], u: &Units, room: usize) -> String {
    let mut s = String::new();
    for t in tools {
        let item = format!("{} ({})", t.name, size(t, u));
        if s.len() + item.len() + 2 > room {
            s.push_str(", …");
            break;
        }
        if !s.is_empty() {
            s.push_str(", ");
        }
        s.push_str(&item);
    }
    s
}

/// The most choices SolidCraft takes from a hook for one field, and the longest title it shows;
/// a list that breaks either is ignored whole, and the field becomes a text box.
const MAX_CHOICES: usize = 256;
const TITLE_MAX: usize = 256;

/// The None choice for a design with no flat tool: the run refuses it, saying where to go.
fn none_choice() -> Value {
    json!({ "const": "none", "title": "None: add a flat end mill in the Routing tab" })
}

/// A tool's choice: its name as the value, titled "T1 – 1 in surfacing bit · Ø 1 in" on one line.
fn tool_choice(t: &DesignTool, u: &Units) -> Value {
    let name: String = t.name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let head = match t.numbers.first() {
        Some(n) => format!("T{n} – "),
        None => String::new(),
    };
    let mut title = format!("{head}{} · {}", name.trim(), size(t, u));
    if title.chars().count() > TITLE_MAX {
        title = title.chars().take(TITLE_MAX - 1).collect::<String>() + "…";
    }
    json!({ "const": t.name, "title": title })
}

/// The picked tool: by its name (the dialog's value, any casing), then by its number on a
/// machine, as a hand-picked form may hold.
fn picked<'a>(tools: &'a [DesignTool], value: &Value) -> Option<&'a DesignTool> {
    let key = value.get("tool")?.as_str()?;
    tools
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(key))
        .or_else(|| tools.iter().find(|t| t.numbers.first().is_some_and(|n| format!("T{n}").eq_ignore_ascii_case(key))))
}

/// The dialog's patches: the Surfacing bit field's choices and hint, and its default pick — the
/// design's widest flat tool while the field is untouched. The host applies a `value` patch only
/// to a field the user has not edited (`craft-plugin`'s dialog patching protects edited fields),
/// so an explicit pick — including None — is never overwritten. Then the Material field's, from the
/// material `database`. `values`: the form as filled in; `job`: the job's material.
pub fn fields(values: &Value, list: &Value, job: &Material, machine: &str, database: &Value) -> Value {
    let material = materials::picked(values, job, database).unwrap_or_else(|| job.clone());
    let tools = design_tools(list);
    let flat: Vec<&DesignTool> = tools.iter().filter(|t| FLAT.contains(&t.kind.as_str())).collect();
    let u = Units { inches: values["units"].as_str().unwrap_or("mm") == "in" };
    let mut out = Map::new();
    if flat.is_empty() {
        let hint = format!(
            "No tool in the design can face flat ({} are offered): add an end mill or bull nose in the Routing tab",
            FLAT.iter().map(|k| kind_words(k)).collect::<Vec<_>>().join(", ")
        );
        out.insert("tool".to_string(), json!({ "choices": [none_choice()], "hint": cap(hint) }));
        out.insert("material".to_string(), materials::field(job, &material, &[], database));
        return Value::Object(out);
    }
    let choices: Vec<Value> = flat.iter().take(MAX_CHOICES).map(|t| tool_choice(t, &u)).collect();
    // A design whose every flat tool is already listed keeps its order; nothing else to add.
    // The default pick while the field is unset, blank or at None: the widest flat tool (the
    // host applies it only while the field is untouched).
    let unset = match values.get("tool").and_then(Value::as_str) {
        None | Some("") => true,
        Some(v) => v.eq_ignore_ascii_case("none"),
    };
    // The bit the run would take: the pick, else the default this same reply fills in.
    let bit = picked(&tools, values).or_else(|| widest_flat(&tools).filter(|_| unset));
    let hint = match bit {
        Some(t) => describe(t, &u, &material, machine),
        None => {
            let head = "Pick a surfacing bit. Or one of ";
            format!("{head}{}", listing(&flat, &u, HINT_MAX - head.len()))
        }
    };
    let mut patch = json!({ "choices": choices, "hint": cap(hint) });
    if unset && let Some(t) = widest_flat(&tools) {
        patch["value"] = json!(t.name);
    }
    out.insert("tool".to_string(), patch);
    let bit = bit.filter(|t| {
        matches!(crate::routing::fit(t, &material, machine), Fit::Missing)
            && !(t.cutting.is_empty() && crate::routing::is_surfacing_bit(t) && crate::routing::suits_wood(&material))
    });
    let lacking: Vec<String> = bit.map(|t| t.name.clone()).into_iter().collect();
    out.insert("material".to_string(), materials::field(job, &material, &lacking, database));
    Value::Object(out)
}

/// A hint within SolidCraft's limit, cut at a character boundary.
fn cap(mut s: String) -> String {
    if s.len() > HINT_MAX {
        let mut end = HINT_MAX - "…".len();
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The form on a job that names no material, with no database.
    fn fields(values: &Value, list: &Value) -> Value {
        super::fields(values, list, &Material::default(), "", &Value::Null)
    }

    #[test]
    fn both_fields_say_when_the_material_has_no_data() {
        let db = json!({ "materials": [
            { "id": "mdf", "name": "MDF", "category": "wood", "other_names": [], "cuts_like": null },
            { "id": "al", "name": "Aluminium", "category": "metal", "other_names": [], "cuts_like": null },
        ]});
        let job = Material::find("MDF", &db);
        let hints = |values: Value, design: &Value| {
            let out = super::fields(&values, design, &job, "", &db);
            (out["tool"]["hint"].as_str().unwrap().to_string(), out["material"]["hint"].as_str().unwrap().to_string())
        };
        let (tool, material) = hints(json!({"tool": "1 in surfacing bit"}), &design());
        assert!(tool.contains("MDF: 14000 rpm"), "{tool}");
        assert_eq!(material, "The job's material");
        let (tool, material) = hints(json!({"tool": "1 in surfacing bit", "material": "Aluminium"}), &design());
        assert!(tool.contains("no cutting data for Aluminium") && !tool.contains("14000"), "{tool}");
        assert!(material.contains("No cutting data for Aluminium: 1 in surfacing bit"), "{material}");
        // A bare surfacing bit gets the safe defaults in wood, and none in metal.
        let mut bare = design();
        bare["tools"][0]["cutting"] = json!([]);
        let (tool, material) = hints(json!({"tool": "1 in surfacing bit"}), &bare);
        assert!(tool.contains("the run writes safe surfacing defaults") && material == "The job's material", "{tool} / {material}");
        assert!(hints(json!({"tool": "1 in surfacing bit", "material": "Aluminium"}), &bare).1.contains("No cutting data"));
    }

    /// A design's routing list: the 1" surfacing bit (T1, MDF data), a 1/8" end mill (T2, no
    /// data), a V-bit that can't surface, and a bull nose.
    fn design() -> Value {
        let cut = |mat: &str, rpm: f64, feed: f64| json!({"material": mat, "machine": "My router", "pass_depth": 0.6, "stepover": 0.5, "rpm": rpm, "feed": feed, "plunge_feed": feed / 3.0, "power_pct": 0.0, "passes": 0, "air_assist": false});
        let tool = |name: &str, kind: &str, d: f64, a: f64, n: u32, cutting: Value| json!({"id": format!("id-{name}"), "name": name, "notes": "", "kind": kind, "units": "mm", "diameter": d, "angle_deg": a, "tip_diameter": 0.0, "tip_radius": 0.0, "corner_radius": 0.0, "flutes": 3, "flute_length": 0.0, "numbers": [{"machine": "My router", "number": n}], "cutting": cutting});
        json!({
            "toolpaths": [],
            "library": null,
            "tools": [
                tool("1 in surfacing bit", "end_mill", 25.4, 90.0, 1, json!([cut("MDF", 14000.0, 2400.0)])),
                tool("1/8 in end mill", "end_mill", 3.175, 90.0, 2, json!([])),
                tool("60 deg V-bit", "v_bit", 12.7, 60.0, 3, json!([])),
                tool("1/2 in bull nose", "bull_nose", 12.7, 90.0, 4, json!([])),
            ]
        })
    }

    #[test]
    fn the_field_offers_only_the_flat_tools() {
        let out = fields(&json!({"units": "in"}), &design());
        let sent = out["tool"]["choices"].as_array().unwrap().iter().map(|c| c["const"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(sent, ["1 in surfacing bit", "1/8 in end mill", "1/2 in bull nose"], "the V-bit is not offered");
        assert_eq!(
            out["tool"]["choices"][0],
            json!({"const": "1 in surfacing bit", "title": "T1 – 1 in surfacing bit · Ø 1 in"}),
            "titled by its number, name and size in the form's units"
        );
        let mm = fields(&json!({"units": "mm"}), &design());
        assert_eq!(mm["tool"]["choices"][1]["title"], "T2 – 1/8 in end mill · Ø 3.17 mm");
    }

    #[test]
    fn the_default_pick_is_the_widest_flat_tool_while_the_field_is_untouched() {
        for values in [json!({}), json!({"tool": "none"}), json!({"tool": ""})] {
            let out = fields(&values, &design());
            assert_eq!(out["tool"]["value"], "1 in surfacing bit", "{values}");
            // The line under it is that bit's, as once it is picked (#9).
            assert_eq!(out["tool"]["hint"], fields(&json!({"tool": "1 in surfacing bit"}), &design())["tool"]["hint"], "{values}");
        }
        // A pick — even one a later design change would make the wrong size — is the user's.
        let out = fields(&json!({"tool": "1/2 in bull nose"}), &design());
        assert!(out["tool"].get("value").is_none(), "never overwritten");
        // No flat tool in the design: nothing to default to, and None says where to go.
        let out = fields(&json!({}), &json!({"tools": []}));
        assert!(out["tool"].get("value").is_none());
        assert_eq!(out["tool"]["choices"], json!([{"const": "none", "title": "None: add a flat end mill in the Routing tab"}]));
        assert!(out["tool"]["hint"].as_str().unwrap().contains("add an end mill or bull nose in the Routing tab"));
    }

    #[test]
    fn the_picked_tool_shows_its_data_in_the_forms_units() {
        let inch = fields(&json!({"units": "in", "tool": "1 in surfacing bit"}), &design());
        assert_eq!(
            inch["tool"]["hint"],
            "T1 – 1 in surfacing bit · end mill Ø 1 in · MDF: 14000 rpm, feed 94.5 in/min, plunge 31.5 in/min, pass 0.0236 in"
        );
        let mm = fields(&json!({"units": "mm", "tool": "T1"}), &design());
        assert_eq!(
            mm["tool"]["hint"], "T1 – 1 in surfacing bit · end mill Ø 25.4 mm · MDF: 14000 rpm, feed 2400 mm/min, plunge 800 mm/min, pass 0.6 mm",
            "a hand-written T1 picks the tool too"
        );
        // A tool with no cutting data says what the run will do: a general tool is left alone,
        // a surfacing bit gets the safe defaults.
        let bare = fields(&json!({"tool": "1/8 in end mill"}), &design());
        assert!(bare["tool"]["hint"].as_str().unwrap().ends_with("the run leaves it alone, and it cuts at SolidCraft's defaults"));
        let mut d = design();
        d["tools"][0]["cutting"] = json!([]);
        let bare = fields(&json!({"tool": "1 in surfacing bit"}), &d);
        assert!(bare["tool"]["hint"].as_str().unwrap().ends_with("the run writes safe surfacing defaults for the job's material"));
        // A bit the design doesn't hold, which the run refuses: no other bit is described for it.
        let unknown = fields(&json!({"tool": "gone"}), &design());
        assert!(unknown["tool"]["hint"].as_str().unwrap().starts_with("Pick a surfacing bit"));
    }

    #[test]
    fn the_tool_field_takes_its_choices_from_the_hook() {
        // SolidCraft refuses the annotation beside `oneOf` or `enum` at install.
        let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
        let tool = &manifest["$defs"]["tool"];
        assert_eq!(tool["x-solidcraft-choices"], "hook");
        assert!(tool.get("oneOf").is_none() && tool.get("enum").is_none());
        assert_eq!(tool["default"], "none", "a run with no tool picked refuses, saying where to add one");
        assert_eq!(
            manifest["min_host_version"], "0.65.0",
            "the routing build's own version: no release carries the routing commands yet, so the minimum is pinned to the routing release's version when it ships (review #2's finding 3)"
        );
    }

    #[test]
    fn a_choice_title_is_one_line_within_the_limit() {
        let u = Units { inches: true };
        let t = |name: &str| DesignTool {
            id: "i".into(),
            name: name.into(),
            kind: "end_mill".into(),
            diameter: 12.7,
            flutes: 2,
            angle_deg: 90.0,
            numbers: vec![150],
            cutting: vec![],
        };
        assert_eq!(tool_choice(&t(" two\nlines "), &u)["title"], "T150 – two lines · Ø 0.5 in");
        let long = tool_choice(&t(&"é".repeat(400)), &u);
        let title = long["title"].as_str().unwrap();
        assert!(title.chars().count() == TITLE_MAX && title.ends_with('…'), "{title}");
        assert_eq!(long["const"], "é".repeat(400), "the value is the tool's name, whole");
    }

    #[test]
    fn long_hints_are_cut_to_the_limit() {
        let s = cap("é".repeat(800));
        assert!(s.len() <= HINT_MAX && s.ends_with('…'));
    }
}
