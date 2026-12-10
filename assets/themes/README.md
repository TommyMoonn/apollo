# Bundled themes

These JSON files are Apollo adaptations of community color palettes. They use the same version 1 format as custom themes (see [the design guide](../../docs/DESIGN.md)). Palette roles cover the whole interface, not editor syntax. Some colors are shaded to maintain readable text, action states and status indicators.

| Dark | Light | Source |
| --- | --- | --- |
| Gruvbox Dark | Gruvbox Light | [Gruvbox](https://github.com/morhetz/gruvbox/blob/master/colors/gruvbox.vim) |
| Catppuccin Mocha, Macchiato, Frappé | Catppuccin Latte | [Catppuccin palette](https://github.com/catppuccin/palette/blob/main/palette.json) |
| Kanagawa Dragon | Kanagawa Lotus | [Kanagawa](https://github.com/rebelot/kanagawa.nvim/blob/master/lua/kanagawa/colors.lua) |
| Rosé Pine | Rosé Pine Dawn | [Rosé Pine palette](https://github.com/rose-pine/rose-pine-palette/blob/main/palette.json) |
| Nord Dark | Nord Light | [Nord palette](https://www.nordtheme.com/docs/colors-and-palettes/) |

Nord Light adapts Nord's documented bright-ambiance approach. See [third-party notices](../../THIRD_PARTY_NOTICES.md#repository-embedded-theme-palettes) for attribution and license terms.

Each family has its own directory, and each variant is a separate JSON file. For example, `catppuccin/mocha.json` has the stable ID `catppuccin-mocha`, while `catppuccin/latte.json` has `catppuccin-latte`. The directory names are family slugs; filenames are variant slugs. IDs are `<family>-<variant>`, not distribution-specific names.

To add a bundled variant, create the definition in its family directory and register its family and variant slugs in `BUNDLED_THEMES` (which derives the ID and relative path) in `crates/apollo/src/ui/design/themes.rs`. The manifest embeds the bytes at compile time; no runtime assets folder is required. Each bundled variant uses the same version 1 schema as an imported theme, with exactly one polarity. The built-in IDs are reserved, and their definitions cannot be overwritten, removed or exported. Custom themes retain the existing flat per-ID installation format. The focused theme tests validate each embedded definition and its availability, protection and resolution.
