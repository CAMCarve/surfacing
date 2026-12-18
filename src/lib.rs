//! SolidCraft's "CAMCarve Surfacing" plugin: face a workpiece flat with a surfacing bit. The
//! dialog picks the bit from the design's routing tools (the flat ones), takes the workpiece's
//! length, width and thickness and the total depth of cut, and the run draws the workpiece as a
//! sketch and a model, sets the job's material to it, writes safe surfacing speeds and feeds
//! onto a surfacing bit that holds none (never onto a general tool), and lays out a raster pocket
//! over the whole face — the host's own facing toolpath — reporting the passes it planned and
//! the extent its cutting moves reach.
//!
//! The facing's boundary is the workpiece offset outward by the bit's radius plus a tenth of
//! its diameter, because the host's pocket insets a boundary by the bit's radius: at the
//! workpiece's own edge the corners would stand proud and any zeroing error would leave a lip
//! (review #2's finding 1). The run measures the toolpath's cutting moves and reports how far
//! past the workpiece's edges they reach.
//!
//! A design that already holds a job keeps it: the run leaves the job's corner, thickness and
//! size alone (the workpiece only grows the material when it does not fit) and draws the
//! workpiece at the job's corner, saying what differed (review #2's finding 2). A design with no
//! job gets one at the origin, at the workpiece's size.
//!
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
mod materials;
mod routing;
mod surfacing;
mod tools;

use materials::{Fit, Material};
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
const CALL_BUDGET: usize = 64;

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

/// The last run's sketches and toolpath drawings, newest first: what a re-run
/// deletes. Sketches are named `SF_…`; a toolpath's drawing is named after its toolpath,
/// `SF - … toolpath`. The model isn't listed: SolidCraft deletes it with its sketch (#6).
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

/// A failure's reason as a reading: the variant's own message where it carries one.
fn why(e: &PluginError) -> String {
    match e {
        PluginError::CommandFailed(f) => f.reason.clone(),
        PluginError::InvalidInput(f) | PluginError::InvalidManifest(f) => f.reason.clone(),
        PluginError::PermissionDenied(s) | PluginError::LimitExceeded(s) | PluginError::Trap(s) | PluginError::Unsupported(s) => s.clone(),
        PluginError::Cancelled => "cancelled".into(),
    }
}

/// The bounding box of a `routing.toolpath.paths` reply's cutting moves (its rapids don't cut):
/// the extent the run reports, rounded to microns. An op or pass that holds no moves array is
/// skipped, not fatal — one malformed entry doesn't drop the rest — and the answer is None when
/// no cutting move holds one.
fn measure_extent(paths: &Value) -> Option<Value> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut moves = 0;
    for op in paths["ops"].as_array().into_iter().flatten() {
        for pass in op["passes"].as_array().into_iter().flatten() {
            for m in pass["moves"].as_array().into_iter().flatten() {
                if m["rapid"].as_bool().unwrap_or(false) {
                    continue;
                }
                let Some(to) = m["to"].as_array() else { continue };
                for (i, v) in to.iter().enumerate().take(2) {
                    if let Some(v) = v.as_f64() {
                        lo[i] = lo[i].min(v);
                        hi[i] = hi[i].max(v);
                    }
                }
                moves += 1;
            }
        }
    }
    (moves > 0 && lo[0] <= hi[0]).then(|| {
        json!({
            "min_x": surfacing::round(lo[0], 3),
            "max_x": surfacing::round(hi[0], 3),
            "min_y": surfacing::round(lo[1], 3),
            "max_y": surfacing::round(hi[1], 3),
        })
    })
}

/// The form as the run reads it: the picked tool and the sizes in mm. The tool borrows the
/// design's tool list the run read — nothing is leaked or copied out of it.
struct Spec<'a> {
    tool: &'a DesignTool,
    inches: bool,
    length: f64,
    width: f64,
    thickness: f64,
    depth: f64,
}

impl<'a> Spec<'a> {
    fn from_form(p: &Value, tools: &'a [DesignTool]) -> Result<Spec<'a>, PluginError> {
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
    let job_read = run("routing.job_setup", &json!({}))?;
    let database = run("routing.material.list", &json!({}))?;
    // The material the form picks; a different one becomes the job's, before anything reads it.
    let held = Material::of_job(&list, &database);
    let changed = materials::picked(p, &held, &database);
    let material = changed.clone().unwrap_or_else(|| held.clone());
    let machine = routing::machine(&list);
    let s = Spec::from_form(p, &owned)?;
    // The safe surfacing defaults for this bit, and the cutting data the toolpath will cut with:
    // the design's own entry when it holds one (never overwritten); when it holds none, the safe
    // defaults written onto a surfacing bit, so the toolpath computes with them — and a general
    // tool left alone, cutting at SolidCraft's own defaults (the owner, 2026-12-16: the defaults
    // are written only onto surfacing bits).
    let safe = surfacing::safe_cutting(s.tool.diameter, s.tool.flutes);
    let edit = routing::cutting_call(s.tool, &material, &safe);
    let mut warnings: Vec<String> = Vec::new();
    if let Some(to) = &changed {
        warnings.extend(materials::change_warning(&held, to, &list, |n| n.starts_with(routing::PREFIX)));
    }
    let (pass_depth, stepover, rpm, feed, plunge_feed, source) = match routing::fit(s.tool, &material, machine) {
        fit @ (Fit::Own(c) | Fit::Like(c)) => {
            // The design's numbers govern: checked, never changed. A depth per pass deeper than
            // the bit is wide is roughing data misapplied to a facing run — refused.
            if !(c.pass_depth.is_finite() && c.pass_depth > 0.0) {
                return Err(bad(
                    "tool",
                    format!("the design holds {} mm/pass for {} on {}: not a depth per pass", c.pass_depth, s.tool.name, material.word()),
                ));
            }
            if c.pass_depth > s.tool.diameter {
                return Err(bad(
                    "tool",
                    format!(
                        "the design holds {} mm/pass for {} on {} — deeper than the {} mm bit is wide: no flat bit faces that deep. Lower the depth per pass in the Tool Database (Routing tab), or pick another tool",
                        surfacing::round(c.pass_depth, 3),
                        s.tool.name,
                        material.word(),
                        surfacing::round(s.tool.diameter, 3)
                    ),
                ));
            }
            // A stepover the host's pocket does not take: refused here, before anything is drawn.
            if let Some(why) = routing::stepover_refusal(&s.tool.name, c.stepover, safe.stepover, material.word()) {
                return Err(bad("tool", why));
            }
            if c.pass_depth > 2.0 * safe.pass_depth {
                warnings.push(format!(
                    "the design holds {} mm/pass for {} on {} — aggressive for surfacing (safe guidance for this bit: {} mm): lower it in the Tool Database if the bit binds or the face chatters",
                    surfacing::round(c.pass_depth, 3), s.tool.name, material.word(), surfacing::round(safe.pass_depth, 3)
                ));
            }
            (
                c.pass_depth,
                c.stepover,
                c.rpm,
                c.feed,
                c.plunge_feed,
                match fit {
                    Fit::Like(_) => format!("the design's {} data, which {} cuts like", c.material, material.word()),
                    _ => format!("the design's data for {}", material.word()),
                },
            )
        }
        _ if edit.is_some() => (safe.pass_depth, safe.stepover, safe.rpm, safe.feed, safe.plunge_feed, "safe surfacing defaults".to_string()),
        Fit::Missing => {
            // No cutting data for this material: the toolpath is drawn with the numbers Routing
            // fills in, and Routing's G-code export refuses it. Nothing is guessed for the bit.
            // The run's closing read of `routing.list` says which tool lacks what.
            let h = s.tool.cutting.first().map_or(routing::HOST_DEFAULTS, |c| surfacing::SafeCutting {
                pass_depth: c.pass_depth,
                stepover: c.stepover,
                rpm: c.rpm,
                feed: c.feed,
                plunge_feed: c.plunge_feed,
            });
            if let Some(why) = routing::stepover_refusal(&s.tool.name, h.stepover, safe.stepover, "another material") {
                return Err(bad("tool", why));
            }
            if routing::suits_wood(&material) {
                warnings.push(format!(
                    "safe surfacing guidance for {} in wood: {} mm a pass, {} rpm, feed {} mm/min",
                    s.tool.name,
                    surfacing::round(safe.pass_depth, 3),
                    surfacing::round(safe.rpm, 0),
                    surfacing::round(safe.feed, 0)
                ));
            }
            let source = format!("none for {}: these are only what the toolpath is drawn with, and G-code export refuses it", material.word());
            (h.pass_depth, h.stepover, h.rpm, h.feed, h.plunge_feed, source)
        }
        Fit::Defaults => {
            // A general tool with no cutting data, on a job that names no material: the run writes
            // nothing onto it, and the toolpath cuts at SolidCraft's own defaults, as any toolpath
            // with this tool does.
            let h = routing::HOST_DEFAULTS;
            warnings.push(format!(
                "{} holds no cutting data and is not a surfacing bit, so the run leaves it alone: the facing cuts at SolidCraft's defaults ({} mm a pass, {} rpm, feed {} mm/min; safe surfacing guidance for this bit: {} mm a pass, {} rpm, feed {} mm/min). Set its cutting data in the Tool Database (Routing tab), or pick a surfacing bit",
                s.tool.name,
                surfacing::round(h.pass_depth, 3),
                surfacing::round(h.rpm, 0),
                surfacing::round(h.feed, 0),
                surfacing::round(safe.pass_depth, 3),
                surfacing::round(safe.rpm, 0),
                surfacing::round(safe.feed, 0)
            ));
            (h.pass_depth, h.stepover, h.rpm, h.feed, h.plunge_feed, "SolidCraft's defaults (the tool holds no cutting data)".to_string())
        }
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
    // Everything the run will ask of SolidCraft, counted before it changes anything: the two
    // sketches (the workpiece and its facing boundary), the job setup's write, the optional tool
    // edit, the model, the toolpath, its regeneration, the extent measurement and
    // the closing read of its cutting data.
    let needed = CALLS.get() + stale.len() + last.len() + 6 + 1 + usize::from(edit.is_some()) + 5;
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
    // A design that holds a job keeps it: its corner, thickness and size are left alone, and the
    // workpiece is drawn at the job's corner. The warnings say what differed from the form.
    warnings.extend(routing::job_warnings(s.length, s.width, s.thickness, &job_read));
    let (anchor_x, anchor_y) = routing::job_corner(&job_read);
    // The workpiece: a rectangle at the job's material corner, the face to surface, at its real
    // size — the model the run draws is the workpiece, not the facing's overhang.
    run("sketch.create", &json!({ "plane": "XY", "name": routing::SKETCH }))?;
    run("sketch.line", &json!({ "points": routing::rect_points(anchor_x, anchor_y, s.length, s.width), "closed": true }))?;
    let done = run("sketch.finish", &json!({}))?;
    if done["sketch"].as_u64().is_none() {
        return Err(bad("sketch.finish", "its reply has no sketch id"));
    }
    // The facing boundary: the workpiece offset outward by the bit's radius plus a tenth of its
    // diameter. The host's pocket insets a boundary by the bit's radius, so a boundary at the
    // workpiece's own edge would leave the corners — and with any zeroing error, the edges —
    // uncut (review #2's finding 1).
    let overhang = routing::facing_overhang(s.tool.diameter);
    run("sketch.create", &json!({ "plane": "XY", "name": routing::FACING_SKETCH }))?;
    run("sketch.line", &json!({ "points": routing::facing_points(anchor_x, anchor_y, s.length, s.width, overhang), "closed": true }))?;
    let done = run("sketch.finish", &json!({}))?;
    let boundary = done["sketch"].as_u64().ok_or_else(|| bad("sketch.finish", "its reply has no sketch id"))?;
    // The job's material: grown to fit the workpiece when it does not fit, and otherwise left
    // alone — and the safe cutting data onto the bit when the run writes it (before the
    // toolpath, which copies the tool's data at creation).
    let mut job_call = routing::job_setup_call(s.length, s.width, s.thickness, &job_read);
    if let Some(to) = &changed {
        job_call.get_or_insert_with(|| json!({}))["material_name"] = json!(to.name);
    }
    if let Some(call) = job_call {
        run("routing.job_setup", &call)?;
    }
    if let Some(edit) = &edit {
        run("routing.tool.edit", edit)?;
    }
    // The workpiece as a model, below the face being surfaced: the job's own thickness when it
    // holds one (the run never changes it), the workpiece's when it does not.
    let thickness = routing::job_thickness(&job_read, s.thickness);
    run(
        "solid.extrude",
        &json!({ "name": routing::BODY, "sketch": routing::SKETCH, "distance": thickness, "direction": "negative", "operation": "new_body", "body_names": [routing::BODY] }),
    )?;
    // The facing toolpath: a raster over the facing boundary, its runs along the long axis.
    let name = routing::depth_name(&format!("{}Facing", routing::PREFIX), s.depth, s.inches);
    let mut params = routing::pocket_params(&name, &s.tool.name, s.depth, s.length, s.width);
    params["sources"] = json!([{ "type": "profiles", "sketch": boundary, "loops": [] }]);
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
    // The extent the facing's cutting moves reach, measured from the toolpath itself: the bit's
    // centres run past the workpiece's edges by a tenth of its diameter, so the bit's cutting
    // edges reach past them by the radius too — corners and edges faced. The G-code export notes
    // a toolpath that goes outside the material: by design, the bit overhangs the workpiece to
    // clean its edges. A measurement that fails is reported, not fatal.
    let extent = match run("routing.toolpath.paths", &json!({ "toolpath": name })) {
        Ok(paths) => measure_extent(&paths),
        Err(e) => {
            warnings.push(format!("the facing's extent could not be measured ({})", why(&e)));
            None
        }
    };
    warnings.extend(materials::cutting_warnings(&run("routing.list", &json!({}))?, |n| n == name));
    let mut cutting = json!({
        "source": if edit.is_some() { format!("{source}, written to {}", s.tool.name) } else { source },
        "written": edit.is_some(),
        "pass_depth": surfacing::round(pass_depth, 3),
        "stepover": surfacing::round(stepover, 3),
        "rpm": surfacing::round(rpm, 0),
        "feed": surfacing::round(feed, 0),
        "plunge_feed": surfacing::round(plunge_feed, 1),
    });
    if edit.is_some() {
        // Review #2's question 5, said in the run's own reply: the defaults a run writes are the
        // tool's cutting data from then on — any toolpath cutting this tool on this material
        // reads them too.
        cutting["note"] = json!(format!(
            "the safe defaults are now {}'s cutting data for {}: any toolpath cutting {} on {} reads them",
            s.tool.name,
            material.word(),
            s.tool.name,
            material.word()
        ));
    }
    let out = json!({
        "toolpaths": [name],
        "material": material.is_named().then_some(&material.name),
        "passes": passes,
        "cutting": cutting,
        "extent": extent,
        "workpiece": {
            "length": surfacing::round(s.length, 3),
            "width": surfacing::round(s.width, 3),
            "thickness": surfacing::round(thickness, 3),
            "depth": surfacing::round(s.depth, 3),
        },
        "sketches": [routing::SKETCH, routing::FACING_SKETCH],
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
        let read = |cmd: &str| run(cmd, &json!({})).unwrap_or_default();
        if let Ok(list) = run("routing.list", &json!({})) {
            let database = read("routing.material.list");
            let job = Material::of_job(&list, &database);
            if let Value::Object(fields) = tools::fields(&values, &list, &job, routing::machine(&list), &database) {
                out.extend(fields);
            }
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
        // Reads (list, job, materials, inspect), the two sketches (6), the job setup's
        // write, the optional tool edit, the model, the toolpath, the regeneration, the extent
        // measurement and the closing list: seventeen of the budget before any of the last run's leftovers, of which
        // the design may hold up to forty-six.
        const RUN_CALLS: usize = 17;
        const { assert!(RUN_CALLS <= CALL_BUDGET) };
        const { assert!(CALL_BUDGET - RUN_CALLS >= 46) };
    }

    #[test]
    fn a_malformed_op_does_not_drop_the_extent() {
        // An op or pass that holds no moves array is skipped: the extent is still measured from
        // the moves that are there, and rapids don't count (re-review of #2's nit).
        let paths = json!({
            "ops": [
                { "passes": "not an array" },
                { "passes": [{ "moves": [{ "rapid": false, "to": [1.0, 2.0, 0.0] }] },
                             { "moves": "not an array" }] },
                { "passes": [{ "moves": [{ "rapid": false, "to": [5.0, 6.0, 0.0] },
                                          { "rapid": true, "to": [99.0, 99.0, 0.0] }] }] }
            ]
        });
        let e = measure_extent(&paths).expect("the well-formed cutting moves still measure");
        assert_eq!(e["min_x"].as_f64(), Some(1.0));
        assert_eq!(e["max_x"].as_f64(), Some(5.0));
        assert_eq!(e["min_y"].as_f64(), Some(2.0));
        assert_eq!(e["max_y"].as_f64(), Some(6.0));
        // Nothing holding a cutting move leaves the extent None.
        assert!(measure_extent(&json!({ "ops": [{ "passes": [] }] })).is_none());
    }
}
