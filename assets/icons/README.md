# Interface icons

Lucide 0.468.0 is the default icon pack. Existing SVG files and paths remain unchanged. `crates/ui/src/icons.rs` is the authoritative manifest and semantic resolver; features use `IconRole`, not filenames. The upstream pin and license notices are in `THIRD_PARTY_NOTICES.md`.

## Semantic coverage

| Role | Lucide asset | Current use |
| --- | --- | --- |
| `Back` | `arrow-left.svg` | Return navigation |
| `Settings`, `Interface` | `settings.svg` | Settings caption action and Interface tab |
| `Appearance` | `palette.svg` | Settings tab |
| `Shortcuts` | `keyboard.svg` | Shortcuts tab |
| `Expand` | `chevron-down.svg` | Dropdown triggers |
| `MoveEarlier`, `MoveLater` | `arrow-up.svg`, `arrow-down.svg` | Queue ordering |
| `Edit` | `pencil.svg` | Individual queue editing |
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
| `AudioMix` | `operation-mix.svg` | Optional Audio Mix tab glyph |
| `VideoUpscale` | `operation-upscale.svg` | Optional Upscale tab glyph |
| `Remux` | `operation-remux.svg` | Optional Remux tab glyph |
| `AudioExtract` | `operation-extract.svg` | Optional Audio Extract tab glyph |
| `FrameCapture` | `operation-frame.svg` | Optional Frame Capture tab glyph |

Lucide shares artwork between `Decrease` and `Cancelled`, and between `Warning` and `Error`. These are distinct semantic roles so alternate packs can choose different glyphs. The logo, shared `spinner.svg`, native minimize/maximize/close glyphs and procedural selection/status marks are fixed, not pack roles.

## Adding a pack

- Use stable preference IDs: `lucide`, `tabler`, `phosphor`, `iconoir`, `reicon`. Use a dedicated family directory for new artwork, e.g. `assets/icons/tabler/`. Do not change existing Lucide paths.
- Pin an upstream revision and the exact style, and record redistribution notices before adding the pack to the registry. Embed only the required assets through the manifest; no runtime download, new icon font or dynamic filesystem lookup.
- Map every role exactly once; multiple roles may intentionally share one asset entry. Paths must be unique across packs. An isolated Lucide fallback must identify the role and the reviewable reason. Do not use fallback to present an otherwise incomplete pack as supported.
- Run the manifest coverage and embedded-asset tests. On Windows run `cargo test --locked -p apollo --lib ui::icons::tests` to also parse and rasterize the registered SVGs with the pinned GPUI renderer. A passing structural test alone does not certify rendering compatibility.
- Inspect each glyph at actual control sizes and in both light and dark palettes, including fractional DPI, status tint, optical alignment and hit areas. The picker samples use `OpenFolder`, `Edit`, `Settings`, `Queue` and `Delete` from each candidate pack. Preserve keyboard and accessible labels, and verify restart, fallback and Appearance reset before exposing the pack.

All five families are selectable. An unavailable known preference renders Lucide without overwriting the requested ID; invalid preference values use Lucide. The five `operation-*.svg` files, `keyboard.svg` and `grip-vertical.svg` are Apollo-authored outline symbols, not upstream Lucide assets. They are mapped in the default manifest and explicitly shared by all alternate packs; the original pack-specific roles retain direct mappings. This avoids mixing unverified upstream assets or changing the existing pack pins.

## Source pins

| Family | Variant | Data pin |
| --- | --- | --- |
| Tabler | Outline 3.55.0 | [Iconify tabler.json blob](https://api.github.com/repos/iconify/icon-sets/git/blobs/fb7157659832a2d8bf44c6629d7a56592786c248) |
| Phosphor | Regular 2.1.1 | [Iconify ph.json blob](https://api.github.com/repos/iconify/icon-sets/git/blobs/bcf0b7ebcc18a0a451e37fc884ca3166997ea690) |
| Iconoir | Regular/outline 7.12.2 | [Iconify iconoir.json blob](https://api.github.com/repos/iconify/icon-sets/git/blobs/a30c7ba9b5f16d55bfbbf14eefd72aa6922bccb1) |
| Reicon | Outline v1.5.0 | [Upstream data/icon-data.json](https://github.com/dqev/reicon/blob/v1.5.0/data/icon-data.json) (blob `3642a7851b1093d21421f6294b3d002fa341ce67`) |

The first three use the pinned Iconify distribution of upstream artwork. Reicon uses only `weights.Outline.code` from its icon dataset, not its former illustration library. SVG wrappers normalize size/viewBox and paint inheritance; the pinned upstream assets are unmodified in shape. Asset filenames correspond to their source keys. The icon manifest contains the full role-to-file mapping; the picker uses actual glyph paths from each manifest, independent of the active pack. Native GPUI acceptance remains a Windows check.

