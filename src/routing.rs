//! The run's reading of the design: its tools with the cutting data each holds, the job's
//! material and machine names, the cutting entry a toolpath will read, and the toolpaths'
//! parameters. Nothing here calls SolidCraft, so it is unit-tested natively.
//!
//! The cutting-data rules mirror the engine's exactly, so what the run says it will cut with is
//! what the toolpath computes with:
//!
//! - `routing.toolpath.pocket` copies the picked tool into the toolpath at creation, with the
//!   cutting data for the job's material and machine (`tool_for` → `LibTool::cutting_for`: the
//!   pair's own entry, else that material on any machine, else the tool's first entry, else the
//!   host's defaults). So `routing.tool.edit` comes before the toolpath is made.
//! - `routing.tool.edit` writes the cutting entry for the job's material and machine, making one
//!   from the values the tool reads for them when it has none. With no entries at all — the only
//!   case this run edits in — that call creates the entry; there is nothing to overwrite.

use crate::bad;
use crate::craft::plugin::types::PluginError;
use crate::surfacing::{INCH, SafeCutting, cutting_edit};
use serde_json::{Value, json};

/// Every toolpath and sketch this plugin makes is named starting with these: a re-run replaces
/// them all.
pub const PREFIX: &str = "SF - ";
pub const SKETCH: &str = "SF_Workpiece";
pub const BODY: &str = "SF Workpiece";
/// The facing boundary's sketch: the workpiece offset outward, not the workpiece itself (the
/// host's pocket insets a boundary by the bit's radius — see [`facing_overhang`]).
pub const FACING_SKETCH: &str = "SF_Facing";

/// The tool kinds that can face a workpiece flat: the flat-bottomed cutters. A ball nose, V-bit,
/// drill or laser cannot surface; a bull nose can (its flats cut).
pub const FLAT: &[&str] = &["end_mill", "bull_nose"];

/// One cutting-data entry a design tool holds, as `routing.list` spells it.
#[derive(Debug, Clone, PartialEq)]
pub struct CuttingEntry {
    pub material: String,
    pub machine: String,
    pub pass_depth: f64,
    pub stepover: f64,
    pub rpm: f64,
    pub feed: f64,
    pub plunge_feed: f64,
}

/// A tool of the design, as the run sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignTool {
    pub id: String,
    pub name: String,
    /// The kind in the routing commands' words: end_mill, bull_nose…
    pub kind: String,
    /// mm.
    pub diameter: f64,
    /// Its flutes, 0 when the design holds none.
    pub flutes: u32,
    pub angle_deg: f64,
    /// Its numbers on the machines the design names.
    pub numbers: Vec<u32>,
    /// Its cutting data, in the design's order.
    pub cutting: Vec<CuttingEntry>,
}

/// The design's tools, as `routing.list` holds them (empty when the design has none: the list
/// never fails).
pub fn design_tools(list: &Value) -> Vec<DesignTool> {
    list["tools"]
        .as_array()
        .map(|ts| {
            ts.iter()
                .map(|t| DesignTool {
                    id: t["id"].as_str().unwrap_or_default().to_string(),
                    name: t["name"].as_str().unwrap_or_default().to_string(),
                    kind: t["kind"].as_str().unwrap_or_default().to_string(),
                    diameter: t["diameter"].as_f64().unwrap_or_default(),
                    flutes: t["flutes"].as_u64().unwrap_or_default() as u32,
                    angle_deg: t["angle_deg"].as_f64().unwrap_or_default(),
                    numbers: t["numbers"]
                        .as_array()
                        .map(|ns| ns.iter().filter_map(|n| n["number"].as_u64()).map(|n| n as u32).collect())
                        .unwrap_or_default(),
                    cutting: t["cutting"]
                        .as_array()
                        .map(|cs| {
                            cs.iter()
                                .map(|c| CuttingEntry {
                                    material: c["material"].as_str().unwrap_or_default().to_string(),
                                    machine: c["machine"].as_str().unwrap_or_default().to_string(),
                                    pass_depth: c["pass_depth"].as_f64().unwrap_or_default(),
                                    stepover: c["stepover"].as_f64().unwrap_or_default(),
                                    rpm: c["rpm"].as_f64().unwrap_or_default(),
                                    feed: c["feed"].as_f64().unwrap_or_default(),
                                    plunge_feed: c["plunge_feed"].as_f64().unwrap_or_default(),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The job's material and machine names, as the setups beside the Job Setup hold them: None when
/// the design names none. `job` and `machine` are `routing.job_setup`'s and
/// `routing.machine_setup`'s read replies.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JobPair {
    pub material: Option<String>,
    pub machine: Option<String>,
}

pub fn job_pair(job: &Value, machine: &Value) -> JobPair {
    let name = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    JobPair { material: name(&job["material_name"]), machine: name(&machine["machine_name"]) }
}

/// The cutting entry a toolpath made now reads for this pair, mirroring `LibTool::cutting_for`
/// with the pair's names as the engine passes them (unnamed reads as the empty string): the
/// pair's own entry, else that material on any machine, else the tool's first entry. None only
/// when the tool holds no cutting data at all — the case the run fills with safe defaults.
pub fn resolved_cutting<'a>(tool: &'a DesignTool, pair: &JobPair) -> Option<&'a CuttingEntry> {
    let material = pair.material.as_deref().unwrap_or("");
    let machine = pair.machine.as_deref().unwrap_or("");
    let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    tool.cutting
        .iter()
        .find(|c| eq(&c.material, material) && eq(&c.machine, machine))
        .or_else(|| tool.cutting.iter().find(|c| eq(&c.material, material)))
        .or_else(|| tool.cutting.first())
}

/// The words that name a surfacing bit: the run writes its safe defaults only onto a bit whose
/// name says it is one (the owner, 2026-12-16, CAMCarve/surfacing#1). The host has no surfacing
/// kind — a surfacing bit is an end mill or bull nose like any other — so the name is the one
/// thing that tells a surfacing bit from a general tool another toolpath may share.
const SURFACING_WORDS: &[&str] = &["surfacing", "surface", "spoilboard", "spoil board", "flattening", "flattener", "fly cutter", "flycutter", "slab"];

/// Whether `tool` is a surfacing bit: a flat tool whose name says so ([`SURFACING_WORDS`]).
pub fn is_surfacing_bit(tool: &DesignTool) -> bool {
    let name = tool.name.to_lowercase();
    FLAT.contains(&tool.kind.as_str()) && SURFACING_WORDS.iter().any(|w| name.contains(w))
}

/// SolidCraft's own cutting data for a tool that holds none (`feature-routing`'s
/// `Cutting::default`): what a toolpath cuts with when the run leaves a general tool alone.
pub const HOST_DEFAULTS: SafeCutting = SafeCutting { pass_depth: 1.5, stepover: 0.4, rpm: 18_000.0, feed: 1_000.0, plunge_feed: 300.0 };

/// The stepovers SolidCraft's pocket takes, fractions of the diameter (`feature-routing`'s
/// `Tool::validate`).
pub const STEPOVER_RANGE: std::ops::RangeInclusive<f64> = 0.05..=0.95;

/// Why the facing cannot cut at the design's `stepover` for `tool`, or None when it can: a pocket
/// refuses one outside [`STEPOVER_RANGE`], in words that name neither the tool nor the fix. The
/// design's number is never changed for it.
pub fn stepover_refusal(tool: &str, stepover: f64, safe: f64, material: &str) -> Option<String> {
    let pct = |v: f64| crate::surfacing::round(v * 100.0, 2);
    (!STEPOVER_RANGE.contains(&stepover)).then(|| {
        format!(
            "the design holds a stepover of {}% of the diameter for {tool} on {material}: a facing takes {}% to {}%. Set its Stepover in the Tool Database (Routing tab) to {} ({}% of the diameter), or pick another tool",
            pct(stepover),
            pct(*STEPOVER_RANGE.start()),
            pct(*STEPOVER_RANGE.end()),
            safe,
            pct(safe)
        )
    })
}

/// What the run asks `routing.tool.edit` for, or None when it writes nothing: a tool that already
/// holds cutting data keeps it (the design's numbers govern, and the run never overwrites them —
/// the owner's rule from CAMCarve/lightbox#3), and a tool that is not a surfacing bit is left
/// alone even with none (the owner, 2026-12-16: the defaults are written only onto surfacing
/// bits, never onto a general tool other toolpaths share). With no entries at all the engine
/// makes the job's entry from what it reads for them now, so the edit lands cleanly.
pub fn cutting_call(tool: &DesignTool, safe: &SafeCutting) -> Option<Value> {
    (tool.cutting.is_empty() && is_surfacing_bit(tool)).then(|| cutting_edit(&tool.name, safe))
}

/// The tool `key` picks — a design tool's name (any case), its id, or its number on a machine
/// (`T3`) — checked that it can face flat. An empty key or "none" (the choice a tool-less design
/// offers, and the manifest's default) refuses with what to do about the design at hand.
pub fn picked<'a>(tools: &'a [DesignTool], key: &str) -> Result<&'a DesignTool, PluginError> {
    let key = key.trim();
    if key.is_empty() || key.eq_ignore_ascii_case("none") {
        let reason = if tools.iter().any(|t| FLAT.contains(&t.kind.as_str())) {
            "pick a surfacing bit: the design's flat end mills and bull noses are offered — choose one, or add another in the Routing tab"
        } else {
            "the design has no tool to cut with: add a flat end mill or bull nose in the Routing tab"
        };
        return Err(bad("tool", reason));
    }
    let t = tools
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(key))
        .or_else(|| tools.iter().find(|t| t.id == key))
        .or_else(|| tools.iter().find(|t| t.numbers.iter().any(|n| format!("T{n}").eq_ignore_ascii_case(key))))
        .ok_or_else(|| {
            let have: Vec<String> = tools.iter().filter(|t| FLAT.contains(&t.kind.as_str())).map(|t| t.name.clone()).collect();
            let have = if have.is_empty() {
                "the design has no flat end mill or bull nose".to_string()
            } else {
                format!("the design's flat bits: {}", have.join(", "))
            };
            bad("tool", format!("there's no tool {key} in the design; {have}"))
        })?;
    if !FLAT.contains(&t.kind.as_str()) {
        return Err(bad("tool", format!("{} is a {}: only a flat end mill or bull nose can face a workpiece", t.name, t.kind.replace('_', " "))));
    }
    Ok(t)
}

/// The widest flat tool: the dialog's default pick (surfacing wants the fewest passes a bit
/// gives, and the widest is that bit). None when the design holds none.
pub fn widest_flat(tools: &[DesignTool]) -> Option<&DesignTool> {
    tools.iter().filter(|t| FLAT.contains(&t.kind.as_str())).max_by(|a, b| a.diameter.partial_cmp(&b.diameter).unwrap_or(std::cmp::Ordering::Equal))
}

/// "SF - Facing (1.0 mm deep)": the depth in the form's units, as the lightbox names its
/// toolpaths in the job's.
pub fn depth_name(name: &str, depth: f64, inches: bool) -> String {
    let d = if inches {
        let v = format!("{:.4}", depth / INCH);
        format!("{} in", v.trim_end_matches('0'))
    } else {
        format!("{depth:.1} mm")
    };
    format!("{name} ({d} deep)")
}

/// The job's material as a reading: "MDF", or "no material named" when the design names none.
pub fn material_word(pair: &JobPair) -> String {
    pair.material.clone().unwrap_or_else(|| "no material named".to_string())
}

/// The workpiece rectangle, as `sketch.line`'s points: anchored at the job's corner (`anchor_x`,
/// `anchor_y` — the origin when the design holds no job), length along X, width along Y — the
/// face to surface, at the material's own corner and at its real size.
pub fn rect_points(anchor_x: f64, anchor_y: f64, length: f64, width: f64) -> Value {
    json!([[anchor_x, anchor_y], [anchor_x + length, anchor_y], [anchor_x + length, anchor_y + width], [anchor_x, anchor_y + width]])
}

/// How far the facing's boundary reaches past the workpiece's edges: the bit's radius plus a
/// margin of a tenth of its diameter. The host's pocket (`solidcore-toolpath`'s `pocket`) insets
/// a boundary by the bit's radius, so a boundary at the workpiece's own edge would leave every
/// corner standing r²(1 − π/4) proud of the cut and — with any zeroing error — a lip along the
/// edges. With this overhang the bit's cutting edges reach a tenth of the diameter past the
/// workpiece and face the corners clean, whatever the zero.
pub fn facing_overhang(diameter: f64) -> f64 {
    diameter / 2.0 + diameter / 10.0
}

/// The facing boundary, as `sketch.line`'s points: the workpiece rectangle offset outward by
/// `overhang` mm on every side, anchored where the workpiece is (the job's corner). The points
/// are rounded to a micron: the overhang's arithmetic leaves floating-point noise, and a
/// boundary carries none of it into the design.
pub fn facing_points(anchor_x: f64, anchor_y: f64, length: f64, width: f64, overhang: f64) -> Value {
    let r = |v: f64| crate::surfacing::round(v, 6);
    let (x0, y0) = (r(anchor_x - overhang), r(anchor_y - overhang));
    let (x1, y1) = (r(anchor_x + length + overhang), r(anchor_y + width + overhang));
    json!([[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
}

/// The facing toolpath's parameters less `sources`: a raster over the whole workpiece, its runs
/// along the long axis (angle 0: lines run along X, stepping in Y — the research's facing
/// guidance), ramping in at 3° rather than plunging (a surfacing bit never plunges), no wall
/// allowance and no finishing pass: facing leaves the walls alone.
pub fn pocket_params(name: &str, tool: &str, depth: f64, length: f64, width: f64) -> Value {
    json!({
        "name": name,
        "tool": tool,
        "depth": depth,
        "style": "raster",
        "raster_angle_deg": if length >= width { 0.0 } else { 90.0 },
        "allowance": 0.0,
        "ramp_angle_deg": 3.0,
        "final_pass": 0.0,
    })
}

/// The Job Setup write, or None when a held job needs no writing. A design with no job gets one
/// at the origin with the workpiece's size and thickness; a design that holds a job keeps its
/// corner, its thickness and its size — the workpiece only grows the material when it does not
/// fit (never made smaller, as the lightbox's rule). Moving the job's corner or thinning it
/// would move or re-depth every other toolpath in the design (review #2's finding 2), so a held
/// job is left alone and [`job_warnings`] says what differed. The job's type, units, datum and
/// Z zero are never given. `held` is the `routing.job_setup` read's reply.
pub fn job_setup_call(length: f64, width: f64, thickness: f64, held: &Value) -> Option<Value> {
    let Some(job) = held.get("job").filter(|j| !j.is_null()) else {
        // No job yet: the workpiece's own size at the origin.
        return Some(json!({ "width": length, "height": width, "thickness": thickness, "x": 0.0, "y": 0.0 }));
    };
    let (hw, hh) = (job["width"].as_f64().unwrap_or(0.0), job["height"].as_f64().unwrap_or(0.0));
    let (w, h) = (length.max(hw), width.max(hh));
    (w > hw || h > hh).then(|| json!({ "width": w, "height": h }))
}

/// The job's corner, or the origin when the design holds no job: where the workpiece is drawn.
pub fn job_corner(held: &Value) -> (f64, f64) {
    let job = &held["job"];
    (job["x"].as_f64().unwrap_or(0.0), job["y"].as_f64().unwrap_or(0.0))
}

/// The stock's thickness: the job's when it holds one — the run never changes a held job's
/// thickness — the workpiece's when it does not.
pub fn job_thickness(held: &Value, form: f64) -> f64 {
    held["job"]["thickness"].as_f64().filter(|t| t.is_finite()).unwrap_or(form)
}

/// What the run says when the design holds a job that differs from the workpiece form: the job
/// is left alone and the workpiece is drawn to fit it — the corner it holds, the thickness it
/// holds, and the material grown to fit a workpiece that does not fit.
pub fn job_warnings(length: f64, width: f64, thickness: f64, held: &Value) -> Vec<String> {
    let Some(job) = held.get("job").filter(|j| !j.is_null()) else { return Vec::new() };
    let mut out = Vec::new();
    let (x, y) = job_corner(held);
    if x != 0.0 || y != 0.0 {
        out.push(format!(
            "the design's job holds its corner at {}, {}: the run keeps it and draws the workpiece there",
            crate::surfacing::round(x, 3),
            crate::surfacing::round(y, 3)
        ));
    }
    let held_thickness = job["thickness"].as_f64().unwrap_or(thickness);
    if (held_thickness - thickness).abs() > 1e-9 {
        out.push(format!(
            "the design's job holds {} mm of stock: the run keeps it (the workpiece form said {} mm)",
            crate::surfacing::round(held_thickness, 3),
            crate::surfacing::round(thickness, 3)
        ));
    }
    let (hw, hh) = (job["width"].as_f64().unwrap_or(0.0), job["height"].as_f64().unwrap_or(0.0));
    if length > hw || width > hh {
        out.push(format!(
            "the job's material grows to fit the workpiece ({} x {} mm becomes {} x {} mm)",
            crate::surfacing::round(hw, 3),
            crate::surfacing::round(hh, 3),
            crate::surfacing::round(length.max(hw), 3),
            crate::surfacing::round(width.max(hh), 3)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stepover_the_pocket_refuses_is_refused_by_name() {
        for ok in [0.05, 0.5, 0.95] {
            assert_eq!(stepover_refusal("Surfacing Tool", ok, 0.5, "MDF"), None, "{ok}");
        }
        for no in [0.0, 0.049, 0.951, 1.0, f64::NAN] {
            assert!(stepover_refusal("Surfacing Tool", no, 0.5, "MDF").is_some(), "{no}");
        }
        let why = stepover_refusal("Surfacing Tool", 1.0, 0.5, "MDF").unwrap();
        assert!(why.contains("100% of the diameter for Surfacing Tool on MDF"), "{why}");
        assert!(why.contains("5% to 95%") && why.contains("to 0.5 (50% of the diameter)"), "{why}");
    }

    /// A design's tools as `routing.list` holds them: the 1" 3-flute surfacing bit (T1) with one
    /// cutting entry, a 1/8" end mill (T2) with none, and a V-bit that can't surface.
    fn design() -> Vec<DesignTool> {
        design_tools(&json!({
            "tools": [
                {"id": "id-1", "name": "1 in surfacing bit", "kind": "end_mill", "diameter": 25.4, "angle_deg": 90.0, "flutes": 3,
                 "numbers": [{"machine": "My router", "number": 1}],
                 "cutting": [{"material": "MDF", "machine": "My router", "pass_depth": 0.6, "stepover": 0.5, "rpm": 14000.0, "feed": 2400.0, "plunge_feed": 700.0}]},
                {"id": "id-2", "name": "1/8 in end mill", "kind": "end_mill", "diameter": 3.175, "angle_deg": 90.0, "flutes": 2,
                 "numbers": [{"machine": "My router", "number": 2}], "cutting": []},
                {"id": "id-3", "name": "60 deg V-bit", "kind": "v_bit", "diameter": 12.7, "angle_deg": 60.0, "flutes": 2,
                 "numbers": [{"machine": "My router", "number": 3}], "cutting": []},
            ]
        }))
    }

    #[test]
    fn the_design_tools_come_with_their_flutes_and_cutting_data() {
        let t = design();
        assert_eq!(t[0].flutes, 3);
        assert_eq!(t[0].cutting.len(), 1);
        assert_eq!((t[0].cutting[0].material.as_str(), t[0].cutting[0].pass_depth), ("MDF", 0.6));
        assert!(t[1].cutting.is_empty());
    }

    #[test]
    fn a_tool_is_picked_by_name_id_or_number_and_must_be_flat() {
        let t = design();
        assert_eq!(picked(&t, "1 in surfacing bit").unwrap().id, "id-1");
        assert_eq!(picked(&t, "id-2").unwrap().id, "id-2", "by id, as the engine matches it");
        assert_eq!(picked(&t, "T1").unwrap().id, "id-1", "by its number");
        assert!(picked(&t, "none").is_err(), "the None choice refuses with the guidance");
        let e = picked(&t, "none").unwrap_err();
        assert!(format!("{e:?}").contains("pick a surfacing bit"), "{e:?}");
        // A design with no flat tool at all says what to add.
        let e = picked(&design_tools(&json!({"tools": []})), "none").unwrap_err();
        assert!(format!("{e:?}").contains("no tool to cut with"), "{e:?}");
        assert!(picked(&t, "").is_err());
        assert!(picked(&t, "no such tool").is_err());
        let e = picked(&t, "60 deg V-bit").unwrap_err();
        assert!(matches!(e, PluginError::InvalidInput(ref f) if f.field == "tool"));
        // A bull nose surfaces; a ball nose does not.
        let bulls = design_tools(&json!({"tools": [
            {"id": "b", "name": "1/2 in bull nose", "kind": "bull_nose", "diameter": 12.7, "angle_deg": 90.0, "flutes": 2, "numbers": [], "cutting": []},
            {"id": "n", "name": "1/4 in ball nose", "kind": "ball_nose", "diameter": 6.35, "angle_deg": 90.0, "flutes": 2, "numbers": [], "cutting": []},
        ]}));
        assert_eq!(picked(&bulls, "1/2 in bull nose").unwrap().id, "b");
        assert!(picked(&bulls, "1/4 in ball nose").is_err());
    }

    #[test]
    fn the_default_pick_is_the_widest_flat_tool() {
        let t = design();
        assert_eq!(widest_flat(&t).unwrap().name, "1 in surfacing bit");
        let bulls = design_tools(&json!({"tools": [
            {"id": "a", "name": "1/8 in end mill", "kind": "end_mill", "diameter": 3.175, "angle_deg": 90.0, "flutes": 2, "numbers": [], "cutting": []},
            {"id": "b", "name": "1/2 in bull nose", "kind": "bull_nose", "diameter": 12.7, "angle_deg": 90.0, "flutes": 2, "numbers": [], "cutting": []},
            {"id": "c", "name": "60 deg V-bit", "kind": "v_bit", "diameter": 25.4, "angle_deg": 60.0, "flutes": 2, "numbers": [], "cutting": []},
        ]}));
        assert_eq!(widest_flat(&bulls).unwrap().name, "1/2 in bull nose", "the V-bit is wider but cannot surface");
        assert!(widest_flat(&design_tools(&json!({"tools": []}))).is_none());
    }

    #[test]
    fn the_cutting_entry_resolves_as_the_engine_resolves_it() {
        let t = design();
        let pair = |m: Option<&str>, mac: Option<&str>| JobPair { material: m.map(String::from), machine: mac.map(String::from) };
        // The pair's own entry.
        let r = resolved_cutting(&t[0], &pair(Some("MDF"), Some("My router"))).unwrap();
        assert_eq!(r.pass_depth, 0.6);
        // That material on any machine, then the first entry.
        let r = resolved_cutting(&t[0], &pair(Some("MDF"), Some("Other"))).unwrap();
        assert_eq!(r.pass_depth, 0.6, "the material's entry on any machine");
        let r = resolved_cutting(&t[0], &pair(Some("Hardwood"), None)).unwrap();
        assert_eq!(r.pass_depth, 0.6, "else the tool's first entry");
        let r = resolved_cutting(&t[0], &pair(None, None)).unwrap();
        assert_eq!(r.pass_depth, 0.6, "an unnamed job reads the first entry");
        // A tool with no cutting data at all: None — the case the run fills.
        assert!(resolved_cutting(&t[1], &pair(Some("MDF"), Some("My router"))).is_none());
        // The engine's spelling is case-insensitive.
        let r = resolved_cutting(&t[0], &pair(Some("mdf"), Some("my router"))).unwrap();
        assert_eq!(r.pass_depth, 0.6);
    }

    #[test]
    fn the_run_edits_only_a_surfacing_bit_with_no_cutting_data() {
        let t = design();
        let safe = crate::surfacing::safe_cutting(3.175, 2);
        // The 1/8" mill holds none, but it is a general tool: the run leaves it alone (the owner,
        // 2026-12-16).
        assert!(cutting_call(&t[1], &safe).is_none());
        // The 1" bit holds MDF data: the run never overwrites the design's numbers.
        assert!(cutting_call(&t[0], &safe).is_none());
        // A surfacing bit with no cutting data gets the safe defaults under its name.
        let mut bare = t[0].clone();
        bare.cutting.clear();
        let safe = crate::surfacing::safe_cutting(25.4, 3);
        let e = cutting_call(&bare, &safe).unwrap();
        assert_eq!(e["tool"], "1 in surfacing bit");
        assert_eq!(e["pass_depth"], 0.508);
    }

    #[test]
    fn a_surfacing_bit_is_a_flat_tool_its_name_calls_one() {
        let tool = |name: &str, kind: &str| DesignTool { name: name.into(), kind: kind.into(), ..design()[0].clone() };
        for name in [
            "1 in surfacing bit",
            "Spoilboard Surfacing Bit 2\"",
            "2 in spoilboard cutter",
            "Slab flattening bit",
            "Fly cutter 3 in",
            "Amana 45780 SURFACING",
        ] {
            assert!(is_surfacing_bit(&tool(name, "end_mill")), "{name}");
        }
        assert!(is_surfacing_bit(&tool("1 in surfacing bit", "bull_nose")));
        for name in ["1/8 in end mill", "3/4 in bull nose", "1/4 in downcut", "Profile mill"] {
            assert!(!is_surfacing_bit(&tool(name, "end_mill")), "{name}");
        }
        assert!(!is_surfacing_bit(&tool("surfacing V-bit", "v_bit")), "only a flat tool surfaces");
    }

    #[test]
    fn the_job_pair_reads_the_setups_names() {
        let job = json!({"job": null, "material_name": "MDF"});
        let machine = json!({"machine": null, "machine_name": "My router"});
        assert_eq!(job_pair(&job, &machine), JobPair { material: Some("MDF".into()), machine: Some("My router".into()) });
        let none = json!({"job": null, "machine": null});
        assert_eq!(job_pair(&none, &none), JobPair::default());
        let blank = json!({"material_name": "  "});
        assert_eq!(job_pair(&blank, &json!({})), JobPair::default(), "a blank name is no name");
    }

    #[test]
    fn the_names_and_parameters_carry_the_form() {
        assert_eq!(depth_name("SF - Facing", 1.0, false), "SF - Facing (1.0 mm deep)");
        assert_eq!(depth_name("SF - Facing", 0.0635, true), "SF - Facing (0.0025 in deep)");
        // The raster runs along the long axis: 0° when X is longer, 90° when Y is.
        let p = pocket_params("SF - Facing", "1 in surfacing bit", 1.0, 300.0, 200.0);
        assert_eq!(p["raster_angle_deg"], 0.0);
        assert_eq!(p["style"], "raster");
        assert_eq!(p["ramp_angle_deg"], 3.0, "a surfacing bit ramps in, never plunges");
        let p = pocket_params("SF - Facing", "1 in surfacing bit", 1.0, 200.0, 300.0);
        assert_eq!(p["raster_angle_deg"], 90.0);
        assert_eq!(rect_points(0.0, 0.0, 300.0, 200.0), json!([[0.0, 0.0], [300.0, 0.0], [300.0, 200.0], [0.0, 200.0]]));
        // The workpiece is drawn where the job's corner is.
        assert_eq!(rect_points(50.0, 30.0, 300.0, 200.0), json!([[50.0, 30.0], [350.0, 30.0], [350.0, 230.0], [50.0, 230.0]]));
    }

    #[test]
    fn the_facing_boundary_overhangs_the_workpiece_by_the_radius_plus_a_margin() {
        // A 1" bit: the boundary reaches 12.7 + 2.54 = 15.24 mm past the workpiece's edges, so
        // the host's inset leaves the cutting moves a tenth of the diameter past them — the
        // bit's edges a radius plus the margin past, corners and edges faced (review #2's
        // finding 1).
        let overhang = facing_overhang(25.4);
        assert!((overhang - 15.24).abs() < 1e-9, "{overhang}");
        let pts = facing_points(0.0, 0.0, 300.0, 200.0, overhang);
        assert_eq!(pts, json!([[-15.24, -15.24], [315.24, -15.24], [315.24, 215.24], [-15.24, 215.24]]));
        // Anchored at the job's corner, the overhang still reaches past the workpiece on every
        // side by the same amount.
        let pts = facing_points(50.0, 30.0, 300.0, 200.0, overhang);
        assert_eq!(pts[0], json!([34.76, 14.76]));
        assert_eq!(pts[2], json!([365.24, 245.24]));
        // The inset the host applies (the bit's radius) leaves the moves past the workpiece by
        // the margin — a tenth of the diameter, more than the zeroing error leaves any lip.
        let margin = overhang - 25.4 / 2.0;
        assert!((margin - 2.54).abs() < 1e-9);
        assert!(margin > 0.0, "the moves clear the workpiece's edges");
    }

    #[test]
    fn the_job_is_left_alone_and_only_grown_to_fit() {
        // A design with no job yet: the workpiece's own size at the origin.
        let j = job_setup_call(300.0, 200.0, 12.0, &json!({"job": null})).unwrap();
        assert!((j["width"].as_f64().unwrap() - 300.0).abs() < 1e-9);
        assert!((j["height"].as_f64().unwrap() - 200.0).abs() < 1e-9);
        assert_eq!(j["thickness"].as_f64().unwrap(), 12.0);
        assert_eq!((j["x"].as_f64().unwrap(), j["y"].as_f64().unwrap()), (0.0, 0.0));
        // The job holds a bigger sheet: nothing is written — its corner, thickness and size are
        // left alone (review #2's finding 2: rewriting them would move every other toolpath).
        let held = json!({"job": {"width": 1220.0, "height": 2440.0, "thickness": 25.0, "x": 50.0, "y": 30.0}});
        assert!(job_setup_call(300.0, 200.0, 18.0, &held).is_none(), "the workpiece fits: no write");
        // A workpiece that does not fit grows the material, and only the material.
        let j = job_setup_call(1300.0, 2440.0, 18.0, &held).unwrap();
        assert!((j["width"].as_f64().unwrap() - 1300.0).abs() < 1e-9);
        assert!((j["height"].as_f64().unwrap() - 2440.0).abs() < 1e-9);
        assert!(j.get("thickness").is_none() && j.get("x").is_none() && j.get("y").is_none(), "the job's corner and thickness are untouched");
        // The corner and the thickness read where the workpiece is drawn and what it cuts with.
        assert_eq!(job_corner(&held), (50.0, 30.0));
        assert_eq!(job_corner(&json!({"job": null})), (0.0, 0.0));
        assert_eq!(job_thickness(&held, 18.0), 25.0, "the job's own thickness governs");
        assert_eq!(job_thickness(&json!({"job": null}), 18.0), 18.0);
    }

    #[test]
    fn the_run_says_when_the_held_job_differs_from_the_workpiece() {
        // A job at the origin with the workpiece's own size and thickness: nothing to say.
        let same = json!({"job": {"width": 300.0, "height": 200.0, "thickness": 18.0, "x": 0.0, "y": 0.0}});
        assert!(job_warnings(300.0, 200.0, 18.0, &same).is_empty());
        assert!(job_warnings(300.0, 200.0, 18.0, &json!({"job": null})).is_empty());
        // A job elsewhere, thicker, and smaller than the workpiece: three things to say.
        let held = json!({"job": {"width": 250.0, "height": 300.0, "thickness": 25.0, "x": 50.0, "y": 30.0}});
        let w = job_warnings(300.0, 200.0, 18.0, &held);
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w[0].contains("corner at 50, 30") && w[0].contains("draws the workpiece there"), "{}", w[0]);
        assert!(w[1].contains("holds 25 mm of stock") && w[1].contains("form said 18 mm"), "{}", w[1]);
        assert!(w[2].contains("250 x 300 mm becomes 300 x 300 mm"), "{}", w[2]);
    }
}
