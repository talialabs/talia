# The logo

![The mark, the name, the icons and both in the sidebar, on light and dark](overview.png)

The logo in the app is the name with タリア under it (since 24 December; the picture above is older and still shows the mark
there). The app's icon, in the Dock too, is the mark (since 27 December).

The mark is a lower-case t with one cut, for places too narrow for the name. While agents work, the cut opens and an eye looks out:

![The cut opens, the eye blinks, the cut closes](mark-opens.gif)

| | on light | on dark |
| --- | --- | --- |
| the mark | `mark.svg` | `mark-dark.svg` |
| the mark, open | `mark-open.svg` | `mark-open-dark.svg` |
| the name | `name.svg` | `name-dark.svg` |
| the name with タリア ("talia" in Japanese) | `name-ja.svg` | `name-ja-dark.svg` |

- **Icons:** the mark, `icon.svg` (also `assets/icon.svg`) and `icon-open.svg`, and `icon-name.svg`, the name with
  タリア under it. From 32 px down use the `-small` one of each; `icon-name-small.svg` leaves タリア out, which is a smear there.
- **The app's icon** is `assets/icon.svg`, `icon.svg` since 27 December: the Linux package has it as it is, and
  `native/scripts/mac-icon` draws it in Apple's measure into `native/icon/talia.iconset` for the Mac. `mac-icon icon-name`,
  `mac-icon icon-open` or `mac-icon icon-ta` makes that one the app's icon; commit what it changed. It is README's picture too.
- **Extra:** `icon-ta.svg`, タ, for stickers or as another icon.
- **Colours:** ink `#0d0d14`, white `#f6f6fb`, pink `#ff2e88`, and blue `#4fc8ff` for the eye only.

All shapes are outlines drawn for talia, so no font is needed. Nobody has checked yet whether a similar logo is already in use.
