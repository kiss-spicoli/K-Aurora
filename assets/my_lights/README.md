# My Lights projector images

Images a My Lights spot projects, built into the executable and offered, in
this order, in the Spot section of the My Lights window: three soft circles,
a window gobo and a test pattern. `circle-40-50.png` is a new spot's image.

| File | Source | Licence |
|---|---|---|
| `circle.png` | made by Kissmy Spicoli for KStorm's KLight | CC0 1.0 |
| `circle-40-50.png` | the same | CC0 1.0 |
| `circle-50-70.png` | the same | CC0 1.0 |
| `gobo-window.png` | the same | CC0 1.0 |
| `test-pattern.png` | the offline demo's projector pattern (`TEX_PROJECTED` in `crates/aurora-viewer/src/demo.rs`), drawn at 256 × 256 by the Aurora Viewer contributors | GPL-3.0-or-later |

Changes: the 1024 × 1024 RGB circles, downscaled to 512 × 512 (Lanczos) and
saved as greyscale PNGs (their three channels were equal, or differed by one
level). The 512 × 1024 gobo is only saved as a greyscale PNG; it is not
square, and a spot's frustum is, so it is stretched over it.

The author of the four images dedicates them to the public domain (CC0 1.0,
https://creativecommons.org/publicdomain/zero/1.0/): anyone may use,
change and share them, for any purpose, without asking.
