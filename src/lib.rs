//! SolidCraft's "CAMCarve Surfacing" plugin: face a workpiece flat with a surfacing bit. The
//! dialog picks the bit from the design's routing tools (the flat ones), takes the workpiece's
//! length, width and thickness and the total depth of cut, and the run draws the workpiece as a
//! sketch and a model, sets the job's material to it, writes safe surfacing speeds and feeds
//! onto the bit when the design holds none for the job's material, and lays out a raster pocket
//! over the whole face — the host's own facing toolpath — reporting the passes it planned.
//! Everything it draws is named `SF_…`, every toolpath `SF - …`; a re-run deletes the last run's
//! first. A bit that already holds cutting data keeps it: the run never overwrites the design's
//! numbers (the owner's rule from CAMCarve/lightbox#3).
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]

wit_bindgen::generate!({ world: "surfacing", path: "wit/plugin.wit" });

use craft::plugin::commands;
use craft::plugin::types::{CommandFailure, FieldFailure, PluginError};
use serde_json::{Value, json};
use std::cell::Cell;

mod form;
mod routing;
mod surfacing;
mod tools;

use routing::DesignTool;

struct Plugin;

/// The manifest, for the dialog's length defaults.
const MANIFEST: &str = include_str!("../plugin.json");

const ENTRY: &str = "surfacing";

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.into() })
}

thread_local! {
    /// Host commands this run has made so far. The guard below keeps a run inside a budget
    /// even if the design holds leftovers from elsewhere.
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

/// The most host commands a run makes: the count is checked against this before anything is
/// drawn, so a run that doesn't fit never starts.
const CALL_BUDGET: usize = 60;

fn run(cmd: &str, params: &Value) -> Result<Value, PluginError> {
    if CALLS.get() >= CALL_BUDGET {
        return Err(PluginError::LimitExceeded(format!(
            "this run has made {CALL_BUDGET} host commands: the design holds too many leftovers to face"
        )));
    }
    CALLS.set(CALLS.get() + 1);
    let reply = commands::run(cmd, &params.to_string())?;
    serde_json::from_str(&reply)
        .map_err(|e| PluginError::CommandFailed(CommandFailure { command: cmd.into(), reason: format!("reply is not JSON: {e}") }))
}

/// The last run's sketches, model feature and toolpath drawings, newest first: what a re-run
/// deletes. Sketches and model features are named `SF_…`; a toolpath's drawing is named after its
/// toolpath, `SF - … toolpath`.
fn last_run() -> Result<Vec<String>, PluginError> {
    let doc = run("document.inspect", &json!({ "timeline": "summary", "bodies": false }))?;
    Ok(doc["timeline"]
        .as_array()
        .map(|tl| {
            tl.iter()
                .rev()
                .filter_map(|f| f["name"].as_str())
                .filter(|n| n.starts_with("SF_") || n.starts_with(routing::PREFIX))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default())
}

/// The form as the run reads it: the picked tool and the sizes in mm.
struct Spec {
    tool: &'static DesignTool,
    inches: bool,
    length: f64,
    width: f64,
    thickness: f64,
    depth: f64,
}

impl Spec {
    fn from_form(p: &Value, tools: &'static [DesignTool]) -> Result<Spec, PluginError> {
        let inches = form::text(p, "units").unwrap_or("mm") == "in";
        let k = if inches { 25.4 } else { 1.0 };
        // The picked tool must exist and be flat. With the field missing or blank — a run without
        // the dialog, which patches the default in — the widest flat tool, as the dialog's own
        // default; a "none" (the choice a tool-less design offers) refuses with the guidance.
        let tool = match form::text(p, "tool") {
            None => routing::widest_flat(tools)
                .ok_or_else(|| bad("tool", "the design has no tool to cut with: add a flat end mill or bull nose in the Routing tab"))?,
            Some(key) => routing::picked(tools, key)?,
        };
        let mut s = Spec { tool, inches, length: 0.0, width: 0.0, thickness: 0.0, depth: 0.0 };
        s.length = form::length_mm(p, "work_length", 300.0, k)?;
        s.width = form::length_mm(p, "work_width", 200.0, k)?;
        s.thickness = form::length_mm(p, "work_thickness", 18.0, k)?;
        s.depth = form::length_mm(p, "total_depth", 1.0, k)?;
        if !(s.length.is_finite() && s.length > 0.0) {
            return Err(bad("work_length", "must be more than 0"));
        }
        if !(s.width.is_finite() && s.width > 0.0) {
            return Err(bad("work_width", "must be more than 0"));
        }
        if !(s.thickness.is_finite() && s.thickness > 0.0) {
            return Err(bad("work_thickness", "must be more than 0"));
        }
        if !(s.depth.is_finite() && s.depth > 0.0) {
            return Err(bad("total_depth", "must be more than 0"));
        }
        Ok(s)
    }
}

fn build(p: &Value) -> Result<Value, PluginError> {
    // The design, read once: its tools, and the job's material and machine names the cutting
    // data is resolved and written by.
    let list = run("routing.list", &json!({}))?;
    let owned: Vec<DesignTool> = routing::design_tools(&list);
    // The tools live as long as the design does; the spec borrows one.
    let tools: &'static [DesignTool] = Box::leak(owned.into_boxed_slice());
    let job_read = run("routing.job_setup", &json!({}))?;
    let machine_read = run("routing.machine_setup", &json!({}))?;
    let pair = routing::job_pair(&job_read, &machine_read);
    let s = Spec::from_form(p, tools)?;
    // The safe surfacing defaults for this bit, and the cutting data the toolpath will cut with:
    // the design's own entry when it holds one (never overwritten), the safe defaults when it
    // holds none — and then written onto the tool, so the toolpath computes with them.
    let safe = surfacing::safe_cutting(s.tool.diameter, s.tool.flutes);
    let edit = routing::cutting_call(s.tool, &safe);
    let mut warnings: Vec<String> = Vec::new();
    let (pass_depth, stepover, rpm, feed, plunge_feed, source) = match routing::resolved_cutting(s.tool, &pair) {
        Some(c) => {
            // The design's numbers govern: checked, never changed. A depth per pass deeper than
            // the bit is wide is roughing data misapplied to a facing run — refused.
            if !(c.pass_depth.is_finite() && c.pass_depth > 0.0) {
                return Err(bad(
                    "tool",
                    format!(
                        "the design holds {} mm/pass for {} on {}: not a depth per pass",
                        c.pass_depth,
                        s.tool.name,
                        routing::material_word(&pair)
                    ),
                ));
            }
            if c.pass_depth > s.tool.diameter {
                return Err(bad(
                    "tool",
                    format!(
                        "the design holds {} mm/pass for {} on {} — deeper than the {} mm bit is wide: no flat bit faces that deep. Lower the depth per pass in the Tool Database (Routing tab), or pick another tool",
                        surfacing::round(c.pass_depth, 3),
                        s.tool.name,
                        routing::material_word(&pair),
                        surfacing::round(s.tool.diameter, 3)
                    ),
                ));
            }
            if c.pass_depth > 2.0 * safe.pass_depth {
                warnings.push(format!(
                    "the design holds {} mm/pass for {} on {} — aggressive for surfacing (safe guidance for this bit: {} mm): lower it in the Tool Database if the bit binds or the face chatters",
                    surfacing::round(c.pass_depth, 3), s.tool.name, routing::material_word(&pair), surfacing::round(safe.pass_depth, 3)
                ));
            }
            (c.pass_depth, c.stepover, c.rpm, c.feed, c.plunge_feed, format!("the design's data for {}", routing::material_word(&pair)))
        }
        None => (safe.pass_depth, safe.stepover, safe.rpm, safe.feed, safe.plunge_feed, "safe surfacing defaults".to_string()),
    };
    // The passes the facing takes: the depth split by the depth per pass, as the host splits it.
    let passes = surfacing::pass_count(s.depth, pass_depth).ok_or_else(|| {
        bad(
            "total_depth",
            format!(
                "{} mm at {} mm per pass needs more than {} passes, which a toolpath does not take: lower the depth per pass in the Tool Database, or surface in two jobs",
                surfacing::round(s.depth, 3), surfacing::round(pass_depth, 3), surfacing::MAX_PASSES
            ),
        )
    })?;
    // This plugin's toolpaths from an earlier run, removed by name before this run's are made,
    // and the last run's drawings with them: a re-run makes them all again, and a create refuses
    // a name the job already holds.
    let stale: Vec<String> = list["toolpaths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str())
        .filter(|n| n.starts_with(routing::PREFIX))
        .map(String::from)
        .collect();
    let last = last_run()?;
    // Everything the run will ask of SolidCraft, counted before it changes anything.
    let needed = CALLS.get() + stale.len() + last.len() + 3 + 1 + usize::from(edit.is_some()) + 3;
    if needed > CALL_BUDGET {
        return Err(bad(
            "total_depth",
            format!("this run takes {needed} host commands, more than a run can make ({CALL_BUDGET}): the design holds too many leftovers to face"),
        ));
    }
    for name in &stale {
        run("routing.toolpath.delete", &json!({ "toolpath": name }))?;
    }
    for name in &last {
        run("timeline.delete", &json!({ "feature": name }))?;
    }
    // The workpiece: a rectangle at the job's material corner, the face to surface.
    run("sketch.create", &json!({ "plane": "XY", "name": routing::SKETCH }))?;
    run("sketch.line", &json!({ "points": routing::rect_points(s.length, s.width), "closed": true }))?;
    let done = run("sketch.finish", &json!({}))?;
    let sketch = done["sketch"].as_u64().ok_or_else(|| bad("sketch.finish", "its reply has no sketch id"))?;
    // The job's material to the workpiece — or the job's own size when that's bigger — and the
    // safe cutting data onto the bit when the run writes it (before the toolpath, which copies
    // the tool's data at creation).
    run("routing.job_setup", &routing::job_setup_call(s.length, s.width, s.thickness, &job_read))?;
    if let Some(edit) = &edit {
        run("routing.tool.edit", edit)?;
    }
    // The workpiece as a model, below the face being surfaced.
    run(
        "solid.extrude",
        &json!({ "name": routing::BODY, "sketch": routing::SKETCH, "distance": s.thickness, "direction": "negative", "operation": "new_body", "body_names": [routing::BODY] }),
    )?;
    // The facing toolpath: a raster over the whole workpiece, its runs along the long axis.
    let name = routing::depth_name(&format!("{}Facing", routing::PREFIX), s.depth, s.inches);
    let mut params = routing::pocket_params(&name, &s.tool.name, s.depth, s.length, s.width);
    params["sources"] = json!([{ "type": "profiles", "sketch": sketch, "loops": [] }]);
    run("routing.toolpath.pocket", &params)?;
    // Compute it in place: a toolpath that fails to compute is reported, not fatal.
    let regen = run("routing.toolpath.regenerate", &json!({ "wait": true }))?;
    if regen["running"].as_bool().unwrap_or(false) {
        warnings.push("a regeneration was already under way: the toolpath is computed when it finishes".into());
    }
    for why in ["failed", "skipped"] {
        if let Some(entries) = regen[why].as_array() {
            for e in entries {
                let name = e["name"].as_str().unwrap_or("a toolpath");
                let why = e["why"].as_str().unwrap_or("no reason given");
                warnings.push(format!("the toolpath {name} was not computed ({why})"));
            }
        }
    }
    let out = json!({
        "toolpaths": [name],
        "passes": passes,
        "cutting": {
            "source": if edit.is_some() { format!("{source}, written to {}", s.tool.name) } else { source },
            "written": edit.is_some(),
            "pass_depth": surfacing::round(pass_depth, 3),
            "stepover": surfacing::round(stepover, 3),
            "rpm": surfacing::round(rpm, 0),
            "feed": surfacing::round(feed, 0),
            "plunge_feed": surfacing::round(plunge_feed, 1),
        },
        "workpiece": {
            "length": surfacing::round(s.length, 3),
            "width": surfacing::round(s.width, 3),
            "thickness": surfacing::round(s.thickness, 3),
            "depth": surfacing::round(s.depth, 3),
        },
        "sketches": [routing::SKETCH],
        "bodies": [routing::BODY],
        "warnings": warnings,
    });
    Ok(out)
}

impl exports::craft::plugin::entry::Guest for Plugin {
    fn execute(entry: String, params: String) -> Result<String, PluginError> {
        let p: Value =
            if params.trim().is_empty() { json!({}) } else { serde_json::from_str(&params).map_err(|e| bad("params", format!("not JSON: {e}")))? };
        if !p.is_object() {
            return Err(bad("params", "must be a JSON object"));
        }
        match entry.as_str() {
            ENTRY => build(&p).map(|v| v.to_string()),
            other => Err(PluginError::Unsupported(format!("unknown entry {other}"))),
        }
    }
}

/// The dialog's patches that need no design: the lengths in the units picked.
fn form_patches(values: &Value) -> serde_json::Map<String, Value> {
    let inches = form::text(values, "units").unwrap_or("mm") == "in";
    let manifest: Value = serde_json::from_str(MANIFEST).unwrap_or_else(|_| json!({}));
    form::length_defaults(&manifest, ENTRY, inches)
}

impl exports::craft::plugin::dialog_provider::Guest for Plugin {
    /// The dialog's lengths in the units picked, and the Surfacing bit field: the design's flat
    /// tools to pick from, the widest as the default pick while the field is untouched, and the
    /// picked one's data. It only reads the design.
    fn update_fields(entry: String, values: String) -> Result<String, PluginError> {
        if entry != ENTRY {
            return Ok("{}".into());
        }
        let values: Value = serde_json::from_str(&values).unwrap_or_else(|_| json!({}));
        let mut out = form_patches(&values);
        // The hook runs as a read entry: `routing.list` never fails (a design with no job lists
        // nothing), and the field stays as the manifest has it when it cannot be read.
        if let Ok(list) = run("routing.list", &json!({}))
            && let Value::Object(tool_fields) = tools::fields(&values, &list)
        {
            out.extend(tool_fields);
        }
        Ok(Value::Object(out).to_string())
    }
}

export!(Plugin);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_fits_a_run_with_leftovers() {
        // Reads (list, job, machine, inspect), the sketch (3), the job setup, the optional tool
        // edit, the model, the toolpath and the regeneration: twelve of the budget before any
        // of the last run's leftovers, of which the design may hold up to forty-eight.
        const RUN_CALLS: usize = 12;
        const { assert!(RUN_CALLS <= CALL_BUDGET) };
        const { assert!(CALL_BUDGET - RUN_CALLS >= 48) };
    }
}
