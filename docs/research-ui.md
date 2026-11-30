# Research: glass and colour (2026-11-30)

Scout research for the UI redesign. Owner answers: docs/decisions.md (round 8).


## Summary
- Glass looks premium when the backdrop is blurred hard, there is little tint, the edges catch light (a dark outer line plus a bright inner line), and the panels holding text are thick. Glass looks cheap when panels are thin and see-through, colour is spread evenly over a coloured tint, and a rainbow is used as an accent.
- GPUI (gpui-pre 0.3.14 plus the vendored Windows patch) can do everything needed for "one blurred window plus tinted layers". It supports two-stop gradients interpolated in Oklab, multiple box shadows including inset ones, a radius per corner, and border colours with alpha. It has no blur per element and no custom shaders.
- Running 30+ agents calmly comes down to three rules: the most common state ("working") gets no colour, only motion; each state has its own shape; and the list is sorted with "needs you" first.

## 1. Glass and materials, 2025–2026
**Apple Liquid Glass** ([WWDC25 "Meet Liquid Glass"](https://developer.apple.com/videos/play/wwdc2025/219)):
- It is made of layers: lensing, highlights that respond to geometry and motion, and a shadow that adapts. The shadow gets darker over text and lighter over light, plain backgrounds.
- Tint and dynamic range shift so text stays legible. Larger glass looks "thicker", with deeper shadows and a softer scatter of light.
- The rules: glass belongs to the navigation layer only, never glass on top of glass, and tint only the primary action.
- The "Clear" variant needs a dimming layer. The HIG says to add 35% black dimming over bright content ([HIG Materials](https://developer.apple.com/design/human-interface-guidelines/materials)).
- Criticism over legibility led to a Clear/Tinted toggle in iOS 26.1 ([TidBITS](https://tidbits.com/2025/10/21/ios-26-1-to-add-optional-opacity-to-liquid-glass)) and a slider in iOS 27 ([Engadget](https://www.engadget.com/2252856/how-to-adjust-liquid-glass-effect-ios-27)).
- Lesson for Divider: provide an opacity control, and make overlays thicker than chrome, never thinner.

**Fluent 2** ([Material](https://fluent2.microsoft.design/material), [Acrylic](https://learn.microsoft.com/en-us/windows/apps/design/style/acrylic), [Mica](https://github.com/MicrosoftDocs/windows-dev-docs/blob/docs/hub/apps/design/style/mica.md)):
- **Mica** is opaque. It samples the wallpaper once, so it is cheap, and it turns neutral when the window is inactive. It is meant for the window base and title bar.
- **Mica Alt** carries a stronger wallpaper tint. It is for tabbed title bars, laid out as base, then a commanding layer, then a content layer.
- **Acrylic** is built as blur, then exclusion blend, then tint, then noise. Use it for transient surfaces only. Don't stack it, and don't put panes edge to edge because that leaves a seam. Don't put accent-coloured text on acrylic.
- **Smoke** is always a translucent black scrim behind modals.
- Acrylic turns solid in Battery Saver, when transparency is turned off, and on inactive windows.
- Values I recall from WinUI theme resources but did not re-check this session:
  - Acrylic default, dark: tint #2C2C2C, tint opacity 0.15, luminosity 0.96. Light: #FCFCFC, 0, 0.85.
  - Mica, dark: #202020, 0.8, 1.0. Light: #F3F3F3, 0.5.
  - Mica Alt, dark: #0A0A0A, 0. Light: #DADADA, 0.5.
  - Layer fill on Mica: dark #3A3A3A at 30%, light white at 50%.
- The pattern to take from Fluent: tint opacity stays low, and the luminosity layer does the work of keeping text legible.

**What makes glass premium** (from [NN/G](https://www.nngroup.com/articles/glassmorphism) and the sources above):
- Strong blur: Ghostty's default blur radius is 20 ([reference](https://ghostty.org/docs/config/reference)).
- Fills of 20–40% only where no text sits on them.
- A thin stroke or gradient stroke to give the panel thickness.
- About 2% monochrome noise. Acrylic and NSVisualEffectView already add noise, so Divider doesn't need to.
- Shadows that deepen as the surface rises.
- A user setting to reduce transparency.

## 2. Developer tools
- **Linear** ([2026 refresh](https://linear.app/now/behind-the-latest-design-refresh)): themes are generated from a base colour, an accent and a contrast value in LCH ([Eldh](https://x.com/eldh/status/1773462909185597617)). The 2026 refresh moved from cool blue-grey to a "warmer gray… less saturated". The sidebar was dimmed by a few notches and borders were softened: "Structure should be felt not seen."
- **T3 Code** ([concept redesign](https://medalink.github.io/t3code-design-ideas/)):
  - Six surface greys from #090909 to #161616, selection in #1d1a26, four text levels.
  - All hues share the same saturation and lightness, so "none shouts".
  - States: working #4867cc, done #48cb74, waiting #cb9948, failed #cb4863. Hover is grey, and selection is the only use of purple.
- **herdr** ([agents docs](https://herdr.dev/docs/agents), [home](https://herdr.dev/)): states are idle, working, blocked and done. Status rolls up the tree: a blocked agent marks its pane, tab and workspace as blocked. Done stays visible until you view it. The phone inbox is sorted needs you → done → working → idle.
- **cmux** ([agents](https://cmux.com/agents)): each sidebar row shows branch, directory, ports and the latest output line. A pane "rings" and an unread badge appears when an agent needs you.
- **Ghostty** has `background-blur`, `macos-glass-regular|clear`, `minimum-contrast` (WCAG ratio; 1.1 avoids invisible text, 3 or more for readability) and `background-opacity-cells`.
- **Zed** uses `background.appearance: blurred`. Its known failures on transparent themes are directly relevant to Divider: hover popovers forced fully transparent and unreadable, and gradient fade masks that leave a "dirty smudge" ([#51131](https://github.com/zed-industries/zed/issues/51131)). Windows energy saving also turns the blur off ([#41230](https://github.com/zed-industries/zed/issues/41230)).
- **Raycast** themes are a background (solid or gradient), primary colours and support colours ([manual](https://manual.raycast.com/themes)).

## 3. Colour engineering
- **Build ramps in OKLCH:** keep hue fixed, step lightness evenly, and keep chroma low for neutrals (0.004–0.016). Accents work around chroma 0.11–0.19.
  - Radix gives each of its 12 steps a job: 1–2 backgrounds, 3–5 components, 6–8 borders, 9–10 solids, 11–12 text. It also ships alpha variants that look identical over the page background ([Radix scale](https://www.radix-ui.com/colors/docs/palette-composition/understanding-the-scale)).
  - Tailwind v4's OKLCH palette gives exact anchors to start from, used in the directions below.
- **Contrast on translucent surfaces:** measure against the worst-case composite, meaning the tint over a white or black backdrop. APCA scores polarity correctly where WCAG 2 is wrong for dark UIs: #949494 on black passes WCAG at 6.9:1 but scores only Lc −44.6 in APCA ([Auric](https://auricartisan.com/library/learn/articles/wcag-vs-apca)). Targets: Lc 75 for body text, Lc 60 for other text.
- **Colour-blind safety:** blue against amber/orange is safe; red against green is not. Use at least two of colour, shape and symbol, and add an outline to light-coloured shapes such as yellow ([Carbon](https://www.carbondesignsystem.com/building-blocks/core/patterns/status-indicators)).
- **ANSI palettes on glass:**
  - Campbell's blue #0037DA and purple #881798 sit at mid lightness and high saturation, so they fall below 3:1 once a dark backdrop shows through.
  - One Half Dark (#61AFEF, #98C379, #E5C07B, #E06C75 on #282C34) and Catppuccin's pastels keep high lightness, so they survive.
  - Rose Pine's muted #6e6a86 and Tokyo Night's comment #565f89 are already low-contrast and turn to mud on glass.
  - Cells with an explicit background paint opaque patches unless `background-opacity-cells` is set.
  - For Divider: ANSI colours at lightness 0.72–0.82 and chroma at most 0.13, plus a renderer-side `minimum-contrast` like Ghostty's.

## 4. What GPUI can do
These are checked against the [zed gpui source](https://raw.githubusercontent.com/zed-industries/zed/main/crates/gpui/src/style.rs), the gpui-pre 0.3.14 docs and `vendor/`.

| Effect | Status |
|---|---|
| Linear gradient | `linear_gradient(angle, a, b)` takes **2 stops only**, at any angle. `.color_space(ColorSpace::Oklab)` is available. No radial or conic gradients. For more stops, put elements next to each other. |
| Box shadows | `Vec<BoxShadow>` with blur, spread, and **`.inset()`** (present in 0.3.14; the vendored shader is at `shaders.hlsl:997`). Blurred rounded rects are analytic, so they are cheap. A large coloured shadow can stand in for a radial glow. |
| Radii / borders | Radius per corner. Border width per side but **one colour**, alpha allowed, no gradient strokes. For a top highlight use an inset shadow `0 1 0`, or a 1px child element with a gradient. |
| Opacity, patterns | `.opacity()`, plus built-in `pattern_slash` and `checkerboard` backgrounds. |
| Images / SVG | `img()` with ObjectFit but **no tiling**. SVGs render tinted in one colour. Noise would need a texture the size of the window; skip it, because the system materials already add noise. |
| Custom shaders, blur per element | None. Painting is limited to `paint_quad`, `paint_path`, image, SVG and shadows. |
| Window backdrop | Opaque, Transparent, Blurred, MicaBackdrop, MicaAltBackdrop. The local patch maps Blurred to TRANSIENTWINDOW, Mica to MAINWINDOW and Mica Alt to TABBEDWINDOW (`vendor/gpui-pre-windows/src/window.rs:925-947`). |

**Constraint:** overlays sit over sharp in-app content, not over the blur. Their fill should be at least 95% opaque. Use ellipsis instead of alpha fade masks.

## 5. Calm status at 30+ items
- **GitHub Actions and Vercel:** a dot animates only while in progress. Vercel: "Don't flash the color through every transitional state" and "Color is not the only signal" ([Geist StatusDot](https://vercel.com/geist/status-dot)).
- **Carbon:** a group shows the colour of its most urgent child ([link](https://www.carbondesignsystem.com/building-blocks/core/patterns/status-indicators)).
- **Linear and Datadog** (from general knowledge, not looked up this session): states are told apart by icon shape, such as a half-filled circle or a check; unknown or idle states are grey.
- **What this means for Divider:**
  - Working: neutral colour plus a slow sweep, because most rows are in this state.
  - Blocked: the loudest hue, a filled diamond, and it raises the host and taskbar badge.
  - Done: a cool hue with a check, and it fades once seen.
  - Error: red with an ×.
  - Idle: a hollow neutral circle.
  - Sort needs-you first. Use colour fills only at 12–16% alpha chips, never full rows.

## Why v0 probably looks cheap
I couldn't see the build. Items 1–6 come from the code; 7 is inferred.
1. **Double tint.** Navy #0D1320 at 55% sits on top of Acrylic's own tint and luminosity layer, so the result is muddy and wallpaper-coloured, and the dark-navy look is generic.
2. **Overlays thinner than chrome.** `OVERLAY_OPACITY` is 0.72 (`theme.rs:36`) over unblurred content, so menus look see-through.
3. **ANSI equals status.** ANSI colours 1–6 are the status bands (`palette.rs:175-185`). Every `git diff` paints status colours, so the "Spectrum Is Reserved" rule breaks in practice and 30 panes become a rainbow.
4. **Neon and rainbow.** Five pastels share the same lightness and high chroma, and the rainbow edge is a gamer cue. Chaining 2-stop sRGB gradients from red to green goes brown in the middle; use Oklab.
5. **Theme drift.** The theme is set through `cx.global_mut::<Theme>()` after `Theme::change` (`theme.rs:180-191`). `coding-guides.md:390-400` warns this leaves `tokens` stale, so gpui-kit backgrounds can come from the default theme. Use `Theme::update`.
6. **Flat depth.** Depth comes only from opacity. A single light hairline disappears over a bright wallpaper. There is no dark outer edge and no shadow stack.
7. **[INFERENCE] Text rendering.** On transparent swapchains text gets grayscale antialiasing only, so 13px text over translucency looks thin. Keep text panels at least 88% opaque.

## Three directions

### A. Graphite Mica: the quiet instrument
Status colour is almost the only colour on screen.

| Role | Dark | Light |
|---|---|---|
| Backdrop | Mica Alt | Mica Alt |
| Chrome | transparent, white 4% | transparent, white 50% |
| Content | zinc-900 #18181b oklch(.21 .006 286), opaque | #ffffff |
| Raised / overlay | zinc-800 #27272a, opaque | zinc-100 #f4f4f5 |
| Text / muted | #f4f4f5 / zinc-400 #9f9fa9 | #18181b / zinc-500 #71717a |
| Edges | inner white 7%, outer black 50% | black 8% |
| Focus | 2px #f4f4f5 ring, selection #3f3f46 | #18181b ring, selection #e4e4e7 |

- **Status:** blocked amber-400 #ffb900 (light amber-700 #bb4d00); error red-400 #ff6467 (red-700 #c10007); done blue-400 #51a2ff (blue-700 #1447e6); working neutral sweep.
- **Signature:** a 2px status gutter, and otherwise identical rows.
- **Strengths and risk:** the cheapest and most legible option, Windows-native, close to Linear, Geist and T3. The risk is that it isn't glassy enough.

### B. Smoked Quartz: real glass
| Role | Dark | Light |
|---|---|---|
| Backdrop | Acrylic | Acrylic |
| Tint | smoke oklch(.18 .014 295) ≈#13111a | frost oklch(.975 .004 295) ≈#f8f7fb |
| Levels | chrome 45%, content 90% (slider 80–100), overlay oklch(.23 .016 295) at 97% | 60% / 92% / 98% |
| Text / muted | oklch(.96 .006 295) ≈#f3f2f7 / #9f9fa9 | oklch(.20 .015 295) ≈#17141e / #71717a |
| Accent (focus only) | violet-300 #c4b4ff | violet-700 #7008e7 |

- **Edges:** 1px outer line in black 45%, an inset shadow `0 1 0` in white 10%, and a top child gradient fading from transparent to 16% white and back. Overlays add `0 8 24` at 40% plus `0 2 6` at 30%.
- **Status:** amber-400/700; error rose-400 #ff637e (rose-700 #c70036); done cyan-400 #00d3f2 (cyan-700 #007595).
- **Signature:** a catch-light edge replaces the rainbow. The focused pane's highlight rises to 28%, with a 1px lilac ring at 50% and a lilac glow `0 0 24` at 10%.
- **References:** Tahoe sidebars, Raycast, Ghostty glass.

### C. Patina & Ember: warm means you
Cool teal-graphite surfaces. The only warm pixels on screen are things that need you.

| Role | Dark | Light |
|---|---|---|
| Backdrop | Mica | Mica |
| Chrome | oklch(.17 .014 210) ≈#0e1618 at 70% | white 50% over Mica |
| Content | oklch(.20 .014 210) ≈#131c1f, opaque | oklch(.985 .004 200) ≈#f8fbfb |
| Raised | oklch(.26 .016 210) ≈#1f2a2d | oklch(.95 .006 200) |
| Text / muted | oklch(.95 .01 200) ≈#ebf3f3 / oklch(.72 .022 205) ≈#97aaad | oklch(.23 .018 215) ≈#142023 / oklch(.52 .025 210) ≈#5a6c70 |
| Selection | porcelain: white 10% fill and white ring, never warm | black 6% fill |

- **Status:**
  - Blocked: ember orange-400 #ff8904. In light mode, an orange-100 #ffedd4 chip with orange-800 #9f2d00 text.
  - Error: red-400 #ff6467 (red-700).
  - Done: sea-glass teal-300 #46ecd5 (teal-700 #00786f).
  - Working: neutral.
- **Signature:** an ember rail and taskbar badge. When anything is blocked, a faint warm glow (a coloured shadow, 4% alpha, 400px blur) appears in the sidebar corner. It is the only allowed "blob", and it carries meaning.
- **References:** Rose Pine (cool base, warm accents), Linear's shift to warm grey, herdr's inbox.

## Files
- `DESIGN.md`: the v0 Pryzmat tokens and rules.
- `docs/decisions.md:193-212`: ADR-013, the glass constraints.
- `crates/divider-desktop/src/ui/theme.rs`: glass levels, opacities, and the gpui-kit theme push (lines 180-191).
- `crates/divider-desktop/src/palette.rs:46-65,94-185`: palette, `ansi16` mapped onto the status bands, and its tests.
- `vendor/gpui-pre-windows/src/window.rs:925-947`: the backdrop mapping.
- `vendor/gpui-pre-windows/src/shaders.hlsl:61,326,889-1000`: gradients, Oklab and inset shadows.
- `.claude/skills/gpui-kit/references/coding-guides.md:380-400`: the warning about theme tokens.