# CAMCarve Surfacing for SolidCraft

Face a workpiece flat with a surfacing bit.

The plugin adds a **Surfacing** entry to the Routing ribbon and menu. Its dialog:

- **Surfacing bit** — the bit from the design's routing tools (the ones the Routing tab holds):
  flat end mills and bull noses are offered, each titled with its number, name and size. The
  field defaults to the design's widest flat tool. A tool that holds speeds and feeds for the
  job's material shows them under the field; one that holds none says what the run will do with
  it (safe surfacing defaults for a surfacing bit, nothing for a general tool).
- **Material** — the material the job is cut from, out of Routing's material database. It starts on
  the job's. Picking another changes the job's material, for every toolpath in the design: the
  reply names the others it affects. When the bit has no cutting data for it, the field says so.
- **Workpiece** — its length, width and thickness, and the **total depth of cut** the whole face
  comes down.

The run then:

1. draws the workpiece as a sketch at the job's material corner and models it below the face;
2. sets the job's material: a design with no job gets one at the workpiece's size and thickness;
   a design that holds a job keeps its corner, thickness and size (the material only grows to fit
   a workpiece that does not fit) — moving or thinning a held job would move or re-depth every
   other toolpath in the design — and says what differed from the workpiece form;
3. writes safe surfacing speeds and feeds onto the bit — **only when it is a surfacing bit and the
   design holds no cutting data for it at all, and only in a wood** (or a job that names no
   material); a bit that holds the design's numbers keeps them,
   and the run never overwrites the Tool Database. What it writes becomes the bit's cutting data
   for the job's material: any other toolpath cutting that bit on that material reads it too (the
   reply says so). A bit with no cutting data for the material is
   otherwise left alone: a general tool (a 1/8" end mill, say), any bit in metal or plastic, and a
   bit that only holds another material's numbers. The facing is drawn, the reply says the bit has
   no data for the material, and G-code export refuses the toolpath until the Tool Database has
   some;
   A surfacing bit is a flat end mill or bull nose whose name says so: "surfacing", "surface",
   "spoilboard", "flattening", "flattener", "fly cutter" or "slab";
4. lays out the facing toolpath: a raster over the facing boundary, its runs along the long axis,
   ramping in at 3° (a surfacing bit never plunges), and
5. reports the passes it planned, the cutting data it cut with, the extent the toolpath's cutting
   moves reach, and any warnings.

Everything it draws is named `SF_…`, every toolpath `SF - …`; a re-run deletes the last run's
first.

## How the facing cuts: the boundary overhangs the workpiece

The facing's boundary is the workpiece offset outward by the bit's radius plus a tenth of its
diameter — not the workpiece's own edge. The host's pocket insets a boundary by the bit's radius,
so a boundary at the workpiece's edge would leave every corner standing r²(1 − π/4) proud of the
cut and — with any zeroing error — a lip along the edges. With the overhang, the toolpath's
cutting moves reach a tenth of the diameter past the workpiece's edges and the bit's cutting
edges reach a radius plus that margin past them: the corners and edges are faced whatever the
zero. The run measures the toolpath's own cutting moves and reports the extent in its reply.

The job's material stays the workpiece's real size, so the bit's overhang reaches outside the
material and the G-code export notes that the toolpath goes outside it — by design: that note is
the overhang doing its job, not a fault.

## The safe surfacing defaults

When a surfacing bit holds no cutting data and the job is in a wood, the run writes these (and says so in its reply), following
published guidance for surfacing and insert cutters in wood, gathered 2026-12-16:

| Quantity | Default | Basis |
| --- | --- | --- |
| Depth per pass | `0.02 × diameter`, clamped 0.3–1.5 mm | 0.015–0.025 in/pass on 1" insert cutters (≈ 0.4–0.6 mm); up to 2 mm in timber on a stiff machine |
| Stepover | 50% of the diameter | 40–60% band; half the diameter guarantees the raster covers every land |
| Spindle speed | `355,600 / diameter`, rounded to 500, clamped 8,000–24,000 rpm | 12,000–16,000 rpm on a 1" bit (14,000 here), lower for bigger; TCT rated to ~24,000 |
| Feed | chip load `0.05 × √(d/25.4)` mm/tooth (0.035–0.09) × flutes × rpm | 0.08–0.20 mm/tooth in MDF; the tested 1" 3-flute figure ≈ 2,540 mm/min, hardwood −30% — the default stays under both |
| Plunge | a third of the feed | the guidance's tables, and the host's own defaults |

Flutes: the bit's own count when the design holds one, else 2 (conservative). On the owner's
example — a 1" 3-flute carbide surfacing bit — that is 0.508 mm per pass, 14,000 rpm, 2,100 mm/min,
700 mm/min plunge: a 1 mm facing takes 2 passes.

A bit that holds the design's cutting data cuts with it — the run only warns when its depth per
pass is more than twice the safe guidance, and refuses one deeper than the bit is wide. It also
refuses a stepover outside 5–95% of the diameter, the range SolidCraft's pocket takes, before it
draws anything.

## Building and testing

```sh
./tools/package.sh                                        # dist/surfacing.zip
solidcraft-cli plugin check dist/surfacing                # the host's install review
solidcraft-cli plugin test dist/surfacing.zip             # every case in tests/, on the host
cargo test                                                # the pure parts, natively
```

The design fixtures are saved designs: `tests/design-with-tools.sc` holds a 1" 3-flute surfacing
bit (with MDF cutting data), a 1/8" end mill (with none, as an imported design has it), a 60°
V-bit and a 3/4" bull nose (with aggressive 1.5 mm/pass data), on a 300 × 200 × 18 MDF job;
`tests/design-with-prior-run.sc` holds a run's leftovers (the facing toolpath, sketch and model)
for the re-run case; `tests/design-held-job.sc` holds a job at a corner away from the origin, a
thicker stock than the form's default and a toolpath that isn't this plugin's, for the
leave-a-held-job-alone case; `tests/design-bare-surfacing-bit.sc` is the first with only its
surfacing bit, its `cutting` array emptied, for the write-the-safe-defaults case. `tests/design-full-stepover.sc` is the
first with its surfacing bit's stepover at 1.0, for the refused-stepover case. Regenerate the first with `solidcraft-cli run` on a
`routing.tool.add` script and `--save`, then empty the 1/8" bit's `cutting` array in the zip's
`document.json`.

**It needs a SolidCraft build with the Routing tab.** The routing commands the plugin runs
(`routing.*`) exist only in [CAMCarve's routing branch of
SolidCraft](https://github.com/CAMCarve/routing-solidcraft/tree/routing): no SolidCraft release has
them yet. The manifest's `min_host_version` is the routing build's own version (0.65.0) so a
routing build can install and test it; it gets pinned to the version of the first SolidCraft
release with Routing when that ships. Until then, package and check it against a
routing build, as above.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE). `wit/plugin.wit` is SolidCraft's
plugin interface, copyright the SolidCraft maintainers, used under the same licence.
