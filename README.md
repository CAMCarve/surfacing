# CAMCarve Surfacing for SolidCraft

Face a workpiece flat with a surfacing bit.

The plugin adds a **Surfacing** entry to the Routing ribbon and menu. Its dialog:

- **Surfacing bit** — the bit from the design's routing tools (the ones the Routing tab holds):
  flat end mills and bull noses are offered, each titled with its number, name and size. The
  field defaults to the design's widest flat tool. A tool that holds speeds and feeds for the
  job's material shows them under the field; one that holds none says the run will write safe
  surfacing defaults.
- **Workpiece** — its length, width and thickness, and the **total depth of cut** the whole face
  comes down.

The run then:

1. draws the workpiece as a sketch at the job's material corner and models it below the face;
2. sets the job's material to the workpiece's size (never made smaller than the job's own) and
   the stock's thickness;
3. writes safe surfacing speeds and feeds onto the bit — **only when the design holds no cutting
   data for it at all**; a bit that holds the design's numbers keeps them, and the run never
   overwrites the Tool Database;
4. lays out the facing toolpath: a raster over the whole workpiece, its runs along the long axis,
   ramping in at 3° (a surfacing bit never plunges), and
5. reports the passes it planned, the cutting data it cut with, and any warnings.

Everything it draws is named `SF_…`, every toolpath `SF - …`; a re-run deletes the last run's
first.

## The safe surfacing defaults

When the bit holds no cutting data, the run writes these (and says so in its reply), following
published guidance for surfacing and insert cutters in wood, gathered 2026-12-16:

| Quantity | Default | Basis |
| --- | --- | --- |
| Depth per pass | `0.02 × diameter`, clamped 0.3–1.5 mm | 0.015–0.025 in/pass on 1" insert cutters (≈ 0.4–0.6 mm); up to 2 mm in timber on a stiff machine |
| Stepover | 50% of the diameter | 40–60% band; half the diameter guarantees the raster covers every land |
| Spindle speed | `355,600 / diameter`, rounded to 500, clamped 8,000–24,000 rpm | 12,000–16,000 rpm on a 1" bit (14,000 here), lower for bigger; TCT rated to ~24,000 |
| Feed | chip load `0.05 × √(d/25.4)` mm/tooth (0.035–0.09) × flutes × rpm | 0.08–0.20 mm/tooth in MDF; the tested 1" 3-flute figure ≈ 2,540 mm/min, hardwood −30% — the default stays under both |
| Plunge | a third of the feed | the guidance's tables, and the host's own defaults |

Flutes: the bit's own count when the design holds one, else 2 (conservative). On Mark's example
— a 1" 3-flute carbide surfacing bit — that is 0.508 mm per pass, 14,000 rpm, 2,100 mm/min,
700 mm/min plunge: a 1 mm facing takes 2 passes.

A bit that holds the design's cutting data cuts with it — the run only warns when its depth per
pass is more than twice the safe guidance, and refuses one deeper than the bit is wide.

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
for the re-run case. Regenerate the first with `solidcraft-cli run` on a `routing.tool.add`
script and `--save`, then empty the 1/8" bit's `cutting` array in the zip's `document.json`.

Requires SolidCraft 0.63.0 or newer (the first release with the native routing commands).