# Interface icons

Lucide 0.468.0 is the default and currently only registered icon pack. Existing SVG files and paths remain unchanged. `src/ui/icons.rs` is the authoritative manifest and semantic resolver; features use `IconRole`, not filenames. The upstream pin and license notices are in `THIRD_PARTY_NOTICES.md`.

## Semantic coverage

| Role | Lucide asset | Current use |
| --- | --- | --- |
| `Back` | `arrow-left.svg` | Return navigation |
| `Settings` | `settings.svg` | Settings caption action |
| `Appearance` | `palette.svg` | Settings tab |
| `Expand` | `chevron-down.svg` | Dropdown triggers |
| `MoveEarlier`, `MoveLater` | `arrow-up.svg`, `arrow-down.svg` | Queue ordering |
| `Edit` | `pencil.svg` | Queue and batch editing |
| `Delete` | `trash.svg` | Remove queue item |
| `OpenFolder` | `folder.svg` | Open published output folder; file/folder preview sample |
| `Previous`, `Next` | `chevron-left.svg`, `chevron-right.svg` | Frame stepping and theme galleries |
| `JumpBackward`, `JumpForward` | `chevrons-left.svg`, `chevrons-right.svg` | Larger frame steps |
| `Play`, `Pause` | `play.svg`, `pause.svg` | Frame playback |
| `Copy` | `copy.svg` | Copy frame |
| `Decrease`, `Increase` | `minus.svg`, `plus.svg` | Numeric steppers |
| `Completed`, `Failed`, `Cancelled` | `check.svg`, `x.svg`, `minus.svg` | Queue outcome glyphs |
| `Queue` | `list.svg` | Empty queue |
| `Unavailable` | `info.svg` | Unavailable capability or content |
| `Warning`, `Error` | `alert-circle.svg` | Warning indicators and error states |

Lucide shares artwork between `Decrease` and `Cancelled`, and between `Warning` and `Error`. These are distinct semantic roles so alternate packs can choose different glyphs. The logo, shared `spinner.svg`, native minimize/maximize/close glyphs and procedural selection/status marks are fixed, not pack roles.

## Adding a pack (U08.6)

- Use stable preference IDs: `lucide`, `tabler`, `phosphor`, `iconoir`, `reicon`. Use a dedicated family directory for new artwork, e.g. `assets/icons/tabler/`. Do not change existing Lucide paths.
- Pin an upstream revision and the exact style, and record redistribution notices before adding the pack to the registry. Embed only the required assets through the manifest; no runtime download, new icon font or dynamic filesystem lookup.
- Map every role exactly once; multiple roles may intentionally share one asset entry. Paths must be unique across packs. An isolated Lucide fallback must identify the role and the reviewable reason. Do not use fallback to present an otherwise incomplete pack as supported.
- Run the manifest coverage and embedded-asset tests. On Windows run `cargo test --locked --lib ui::icons::tests` to also parse and rasterize the registered SVGs with the pinned GPUI renderer. A passing structural test alone does not certify rendering compatibility.
- Inspect each glyph at actual control sizes and in both light and dark palettes, including fractional DPI, status tint, optical alignment and hit areas. The picker samples use `OpenFolder`, `Edit`, `Settings`, `Queue` and `Delete` from each candidate pack. Preserve keyboard and accessible labels, and verify restart, fallback and Appearance reset before exposing the pack.

The four alternate preference IDs are reserved in U08.5, but are not registered or selectable until U08.6. An unavailable known preference renders Lucide without overwriting the requested ID; invalid preference values use Lucide.
