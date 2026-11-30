---
name: Divider
description: Remote-first workspace for coding agents — glass that divides light.
colors:
  # dark (default) — "Pryzmat"
  ink-glass: "#0D1320"
  frost-text: "#E9EEF7"
  slate-muted: "#8F9BB3"
  band-blue: "#5BC8FF"
  band-amber: "#FFB547"
  band-green: "#6FE3A0"
  band-red: "#FF6B8A"
  band-violet: "#A78BFA"
  # light — "Pryzmat jasny"
  clear-glass: "#EEF2F8"
  graphite-text: "#121826"
  steel-muted: "#55607A"
  band-blue-deep: "#0A6FA8"
  band-amber-deep: "#9A5A00"
  band-green-deep: "#18794A"
  band-red-deep: "#C42A50"
  band-violet-deep: "#6D4ED8"
rounded:
  sm: 6px
  md: 10px
  lg: 14px
---

# Design System: Divider

> **Superseded (2026-11-30).** The owner rejected the v0 look. The new direction is
> **"Obserwatorium" (night observatory)**, recorded as a direction contract in
> `.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md` (product record: `PRODUCT.md`,
> research: `docs/research-ui.md`, decision: `docs/decisions.md` round 8). This file is rewritten
> from the built world when the redesign spec ships; until then, the direction contract wins
> wherever it conflicts with the v0 rules below. Kept below for reference: the v0 tokens.

Status (v0, 2026-11-30): palette, material, modes, TUI background (ADR-013). Fonts and exact
opacities were proposals.

## Overview

**Creative North Star: "The Prism"**

Divider is a sheet of glass between you and your servers. Glass that divides white light into its
spectrum is the whole idea: the window is one clear, cool pane, and colour appears only where light is
split — an agent's status, the active pane's edge, a selection. Everything else stays quiet, frosted
and grey-blue, so a screen full of thirty agents reads at a glance by colour alone.

This is an Operate surface: dense, keyboard-first, scanned more than read. Brand lives in precise
details (the spectral edge, the status bands), never in decoration.

**Key Characteristics:**
- One blurred window backdrop; panels are tinted translucent layers over it (GPUI has no per-element
  backdrop blur — ADR-013).
- Colour is information: the five spectrum bands are the status system.
- Dark and light, following the OS setting.
- Same palette in the desktop app, TUI and CLI output.

## Colors

A cool, near-colourless glass with five spectral bands that are reserved for meaning.

### Spectrum bands (status)
| Band | Dark | Light | Meaning |
|---|---|---|---|
| **Blue** | `#5BC8FF` | `#0A6FA8` | working |
| **Amber** | `#FFB547` | `#9A5A00` | blocked — needs you |
| **Green** | `#6FE3A0` | `#18794A` | done, unseen |
| **Red** | `#FF6B8A` | `#C42A50` | error |
| **Violet** | `#A78BFA` | `#6D4ED8` | focus, selection, links |

Idle uses the muted neutral, not a band.

### Neutral
- **Ink Glass** (`#0D1320`, dark) / **Clear Glass** (`#EEF2F8`, light): the tint laid over the blurred
  backdrop, and the opaque fallback when blur is unavailable.
- **Frost Text** (`#E9EEF7`) / **Graphite Text** (`#121826`): primary text. 15.9:1 / 15.8:1.
- **Slate Muted** (`#8F9BB3`) / **Steel Muted** (`#55607A`): secondary text, idle state. 6.6:1 / 5.6:1.
- Borders: primary text colour at 10% alpha; inner top highlight: white at 8% (dark) / 60% (light).

Measured against the fallback tint, every band passes WCAG AA for text (dark ≥ 6.8:1, light ≥ 4.8:1).
Translucent surfaces must keep text at or above these values; when the backdrop would push contrast
below 4.5:1, the surface opacity rises, never the text weight.

### Named Rules
**The Spectrum Is Reserved Rule.** Band colours mean status or focus and nothing else. No band colour
as decoration, brand fill or illustration.

**The One Edge Rule.** The full spectral gradient (red → amber → green → blue → violet) appears in
exactly one place at a time: the 1–2 px top edge of the focused pane.

## Typography (proposal)

**UI Font:** Instrument Sans (OFL), fallback system UI.
**Mono Font:** Monaspace Neon (OFL, texture healing), fallback Cascadia Mono / Menlo / DejaVu Sans Mono.

**Character:** a crisp, slightly condensed grotesk for chrome next to a mono with real texture for
terminals and code. Both bundled with the app so Windows, macOS and Linux render the same. To confirm
in the first UI spec: licence files, Polish diacritics, hinting at 13 px on Windows.

### Hierarchy
- **Title** (600, 15 px, 1.3): pane and panel titles.
- **Body** (400, 13 px, 1.45): lists, sidebar, dialogs.
- **Label** (500, 11 px, +0.02em): status pills, shortcuts, metadata.
- **Mono** (400, 13 px, 1.35): terminals, editor, diffs.

## Layout

Dock layout from GPUI Kit: sidebar (hosts → workspaces → agents), central split panes (terminals,
editor, diffs), optional right panel (files, git). 4 px spacing grid; dense by default, comfortable
density as a setting.

## Elevation & Depth

Depth is opacity, not shadow. Three glass levels over the window backdrop (dark values; light mirrors
them):

| Level | Use | Tint opacity |
|---|---|---|
| 0 Backdrop | window (Acrylic on Windows 11, `NSVisualEffectView` on macOS) | system |
| 1 Chrome | sidebar, tab bar, status bar | 55% |
| 2 Content | terminal, editor, diff | 86% (setting: 70–100%) |
| 3 Overlay | palette, menus, dialogs, toasts | 72% + soft ambient shadow |

Without blur (Linux without `ext-background-effect`, X11, Windows 10, remote desktop) every level
falls back to opaque Ink Glass / Clear Glass with the same borders, so layouts never depend on blur.

## Shapes

Radii `sm 6 / md 10 / lg 14` px. Hairline 1 px borders with the inner top highlight on every glass
surface — the highlight is what makes a translucent panel read as glass rather than as fog.

## Components

### Status band (signature)
A 3 px vertical band on the left of each agent row in the sidebar, in the agent's band colour. While
working it carries a slow light sweep (one pass per ~2 s); static when the OS asks for reduced motion.
Blocked agents also raise an amber dot on their host and on the window/taskbar badge.

### Focused pane edge
The spectral gradient as a 2 px top edge (One Edge Rule). Unfocused panes: neutral hairline.

### Buttons
Glass level 1 surface, `md` radius, text in primary colour; primary action uses violet text and a
violet 1 px border, never a violet fill. Focus: 2 px violet ring, always visible on keyboard focus.

### Inputs
Level 2 surface, `sm` radius, neutral hairline; focus switches the border to violet.

## TUI / CLI

- Background is never painted: the terminal's own Acrylic/blur shows through (Windows Terminal,
  Ghostty, WezTerm). Divider ships matching colour schemes and glass settings for those three.
- Truecolor palette identical to the desktop; automatic 256-colour fallback.
- Rounded box drawing (`╭─╮`); the focused pane's top border is drawn as the spectral gradient,
  one colour step per cell.
- CLI output uses band colours only for status words (`working`, `blocked`, `done`, `error`).

## Do's and Don'ts

### Do:
- **Do** keep text contrast ≥ 4.5:1 on every translucent surface; raise opacity to get there.
- **Do** design every screen so it works with blur turned off.
- **Do** respect reduced motion and OS light/dark changes live, without restart.

### Don't:
- **Don't** use band colours for anything but status and focus.
- **Don't** stack translucent panels more than three levels deep — the result is fog, not glass.
- **Don't** use purple-to-blue gradient fills, glowing neon edges or large blurred colour blobs; the
  glass is clear, the colour is a thin line of light.
