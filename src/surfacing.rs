//! Safe surfacing cutting parameters and the pass plan: the numbers the run writes onto a tool
//! that holds no cutting data, and the ones it reads from a tool that does, to say how many
//! passes the facing takes.
//!
//! The defaults follow published guidance for surfacing and insert cutters in wood, gathered
//! 2026-12-16 (ChipLoadLab's tested insert-cutter tables, Amana Tool's chip-load charts,
//! Carvepath/Cutter-shop facing guidance):
//!
//! - **Depth per pass** 0.5–2 mm overall; 1" insert cutters 0.015–0.025 in (≈ 0.4–0.6 mm), up
//!   to 2 mm in timber on a stiff machine. The default scales with the diameter at 0.02 mm per
//!   mm — 0.02 × 25.4 = 0.51 mm on a 1" bit, inside that band — floored at 0.3 mm for small
//!   bits and capped at 1.5 mm for large ones.
//! - **Stepover** 40–60% of the diameter; 40% hides tram error, and a raster at half the
//!   diameter guarantees every land between two runs is cut. 0.5 is the middle, and safe for
//!   coverage whatever the tram.
//! - **Spindle speed** 12,000–16,000 rpm on a 1" bit, lower for bigger diameters; TCT rated to
//!   about 12,000–24,000. The default holds the surface speed constant — 14,000 rpm at 1" —
//!   within 8,000 (floor) and 24,000 (cap): 355,600 / diameter, rounded to 500.
//! - **Feed** from chip load: 0.08–0.20 mm/tooth in MDF, the tested 1" 3-flute figure ≈ 100
//!   IPM ≈ 2,540 mm/min, hardwood −30%. The default is deliberately under both — 0.05 mm/tooth
//!   at 1" (2,100 mm/min on 3 flutes at 14,000), scaled by the square root of the diameter,
//!   floored at 0.035 and capped at 0.09 — so an unknown material stays inside the band. The
//!   tool's own flutes count is used when the design holds one, else 2 (conservative).
//! - **Plunge** a third of the feed, as the guidance's tables carry it (and as the host's own
//!   defaults do, 300 on 1,000). Facing ramps in at 3°, so the plunge barely cuts.
//!
//! A tool that already holds cutting data keeps it — the design's numbers are not defaults to
//! overwrite — and the run only says when they are aggressive for surfacing. Nothing here calls
//! SolidCraft, so it is unit-tested natively.

use serde_json::{Value, json};

/// The host's limit on a toolpath's passes (`feature-routing`'s `MAX_PASSES`): a deeper ask
/// refuses before anything is written, with the number that fits.
pub const MAX_PASSES: u32 = 1000;

/// One millimetre in inches, for the replies' inch readings.
pub const INCH: f64 = 25.4;

/// Safe cutting data for a flat surfacing tool, as `routing.tool.edit` takes it: mm, mm/min,
/// stepover a fraction of the diameter.
#[derive(Debug, Clone, PartialEq)]
pub struct SafeCutting {
    pub pass_depth: f64,
    pub stepover: f64,
    pub rpm: f64,
    pub feed: f64,
    pub plunge_feed: f64,
}

/// `v` clamped between `lo` and `hi`.
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.clamp(lo, hi)
}

/// The safe surfacing data for a tool of `diameter` mm and `flutes` flutes (0: unknown — two,
/// the conservative count). Every formula's anchor and band is the module header's.
pub fn safe_cutting(diameter: f64, flutes: u32) -> SafeCutting {
    let d = diameter.max(0.1);
    let z = if flutes >= 1 { flutes as f64 } else { 2.0 };
    let pass_depth = clamp(0.02 * d, 0.3, 1.5);
    let rpm = clamp((355_600.0 / d / 500.0).round() * 500.0, 8_000.0, 24_000.0);
    let chip = clamp(0.05 * (d / INCH).sqrt(), 0.035, 0.09);
    let feed = (chip * z * rpm / 10.0).round() * 10.0;
    SafeCutting { pass_depth, stepover: 0.5, rpm, feed, plunge_feed: feed / 3.0 }
}

/// The safe data as a `routing.tool.edit` call's cutting fields, for the tool `tool` (its id,
/// name or number — the caller gives what the design resolves).
pub fn cutting_edit(tool: &str, safe: &SafeCutting) -> Value {
    json!({
        "tool": tool,
        "pass_depth": round(safe.pass_depth, 3),
        "stepover": round(safe.stepover, 3),
        "rpm": safe.rpm,
        "feed": safe.feed,
        "plunge_feed": round(safe.plunge_feed, 1),
    })
}

/// `v` rounded to `places` decimals.
pub fn round(v: f64, places: u32) -> f64 {
    let k = 10f64.powi(places as i32);
    (v * k).round() / k
}

/// How many passes `depth` mm takes at `pass_depth` mm per pass — the host's `pass_depths`
/// (`solidcore-toolpath`'s `depth`): the depth split into equal passes, each at most
/// `pass_depth`, the deepest an even split into whole passes. The `1e-9` is the host's: it keeps
/// an exact multiple from tipping a whole number of passes into one more on a rounding error
/// (0.9 mm at 0.3 mm per pass is three, not four). None when it would need more than
/// [`MAX_PASSES`] passes (the host refuses a toolpath that many), so the caller refuses with the
/// number that fits.
pub fn pass_count(depth: f64, pass_depth: f64) -> Option<u32> {
    if !(depth.is_finite() && pass_depth.is_finite()) || depth <= 0.0 || pass_depth <= 0.0 {
        return None;
    }
    let n = (depth / pass_depth - 1e-9).ceil().max(1.0) as u64;
    (n <= MAX_PASSES as u64).then_some(n as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_one_inch_three_flute_bit_lands_inside_the_research_bands() {
        // The owner's example: a 1" 3-flute carbide surfacing bit.
        let s = safe_cutting(25.4, 3);
        // 0.015–0.025 in per pass on insert cutters, 0.4–0.6 mm on a 1" bit.
        assert!((s.pass_depth - 0.508).abs() < 1e-9, "{}", s.pass_depth);
        assert!(s.pass_depth >= 0.4 && s.pass_depth <= 0.6);
        // 12,000–16,000 rpm on a 1" bit.
        assert_eq!(s.rpm, 14_000.0);
        assert!(s.stepover > 0.4 && s.stepover <= 0.6);
        // The tested 1" 3-flute figure is ≈ 2,540 mm/min; the safe default stays under it.
        assert_eq!(s.feed, 2_100.0);
        assert!(s.feed < 2_540.0);
        assert!((s.plunge_feed - 700.0).abs() < 1e-9);
    }

    #[test]
    fn small_bits_floor_and_big_bits_cap() {
        let small = safe_cutting(6.35, 2);
        assert!((small.pass_depth - 0.3).abs() < 1e-9, "a 1/4\" bit floors at 0.3 mm");
        assert_eq!(small.rpm, 24_000.0, "capped, not the 56,000 the surface speed would ask");
        assert!((small.feed - 1_680.0).abs() < 1e-9, "0.035 chip load, 2 flutes, 24,000");
        let big = safe_cutting(50.8, 4);
        assert!((big.pass_depth - 1.016).abs() < 1e-9, "0.02 × 50.8");
        assert_eq!(big.rpm, 8_000.0, "floored, not the 7,000 the surface speed would ask");
        assert!(big.pass_depth <= 1.5, "the cap holds on a 2\" bit");
    }

    #[test]
    fn unknown_flutes_read_as_two() {
        let known = safe_cutting(25.4, 3);
        let unknown = safe_cutting(25.4, 0);
        assert_eq!(unknown.feed, 1_400.0, "0.05 × 2 × 14,000");
        assert!(unknown.feed < known.feed, "conservative");
    }

    #[test]
    fn the_pass_count_is_the_ceil_and_refuses_beyond_the_host_limit() {
        assert_eq!(pass_count(1.0, 0.508), Some(2), "1 mm at 0.508: two passes");
        assert_eq!(pass_count(1.0, 1.0), Some(1));
        assert_eq!(pass_count(0.5, 0.508), Some(1), "a depth below one pass is one pass");
        // The host's exact-multiple tolerance: an exact multiple stays exact (the host's formula
        // carries the same 1e-9), and a rounding-error overshoot does not tip it up (review #2's
        // finding 4: 0.9 at 0.3 is three passes, as the host cuts them).
        assert_eq!(pass_count(1.0, 0.5), Some(2), "an exact multiple: two, not three");
        assert_eq!(pass_count(0.9, 0.3), Some(3), "0.9/0.3 rounds over 3; the host cuts three");
        assert_eq!(pass_count(0.6, 0.3), Some(2));
        assert_eq!(pass_count(1.0, 0.001), Some(1_000), "exactly the limit");
        assert_eq!(pass_count(1.001, 0.001), None, "one more pass than the host takes");
        assert_eq!(pass_count(0.0, 1.0), None);
        assert_eq!(pass_count(1.0, 0.0), None);
        assert_eq!(pass_count(f64::NAN, 1.0), None);
    }

    #[test]
    fn the_edit_carries_every_cutting_field() {
        let s = safe_cutting(25.4, 3);
        let e = cutting_edit("1 in surfacing bit", &s);
        assert_eq!(
            e,
            json!({
                "tool": "1 in surfacing bit",
                "pass_depth": 0.508,
                "stepover": 0.5,
                "rpm": 14000.0,
                "feed": 2100.0,
                "plunge_feed": 700.0,
            })
        );
    }
}
