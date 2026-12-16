# iced_graphics 0.13.0, patched

Vendored copy of the `iced_graphics` crate 0.13.0 from crates.io, used through
`[patch.crates-io]` in the workspace manifest. MIT licensed, by Héctor Ramón
Jiménez and the iced contributors; upstream: <https://github.com/iced-rs/iced>.

## Why

iced 0.13 draws right-to-left text with its horizontal alignment applied twice:

1. cosmic-text aligns an RTL line to the right edge of the paragraph buffer when
   the line has no explicit alignment. The layout gives the paragraph the full
   available width, even for a `Shrink`-width text widget.
2. iced then positions the paragraph again using `horizontal_alignment`.

The visible result is that every RTL string is displaced to the right by
(available width - text width) — labels fly out of their cards, button labels
vanish, and texts overlap the side rail. Left-to-right text is unaffected, so
the English interface looks perfect while the Persian one is unreadable.

iced 0.14 fixes this upstream, in `iced_graphics::text::align`. The same idea is
backported here, in `src/text/paragraph.rs`: after a paragraph is shaped, if any
layout run is RTL the cosmic-text buffer is resized to the measured text bounds,
which removes cosmic-text's implicit alignment and leaves iced's own alignment
as the only one.

## What changed

Only `src/text/paragraph.rs`:

- added `fit_rtl`, called after measuring in `with_text`, `with_spans` and
  `resize`.

Nothing else in the crate was modified. When the project moves to iced 0.14,
delete this directory and the `[patch.crates-io]` entry.
