# Package icons

> **What this is.** The maker's guide to the one icon every skill, bundle, extension, workflow and application carries: where the file goes, how to draw it, the rules Biorouter checks, how to check it, and what people see when it is missing or refused.
> **Status:** Current. The icon reader, `biorouter icon check` and the app's drawing of icons are in the tree as of 2026-12-16. Biorouter 1.96.0 and earlier ignore package icons.
> **Audience:** anyone who makes a skill, a bundle, an extension, a workflow or an application, including maintainers outside the Baranzini Lab who list their work on BAAM (the Biorouter AI Agent Marketplace).

An icon is the maker's job. Biorouter draws the icon your package ships, or a plain mark for its kind when there is none. It never picks a picture for you from a name, a keyword or a category. People see your icon in lists of about two hundred others, and beside your extension's steps in a chat at 16 pixels. The subject, the shapes and the color are yours. The rules below keep every icon in one family and keep it safe to draw.

A missing or refused icon never stops anything. The package installs and works, and the plain mark stands in until the icon is fixed.

## Where the file goes

One file, named exactly `icon.svg`, in a fixed place. There is no manifest field: the place is the contract.

| You are making | Put `icon.svg` |
|---|---|
| a skill | beside `SKILL.md` |
| a bundle of skills | at the bundle's top folder, beside `biorouter-package.json` or the plugin manifest folder when there is one. Its skills use it unless they have their own |
| several skills that are links into one shared folder, which Biorouter shows as one bundle | in that shared folder |
| an extension (`.brxt`) | at the top of the archive, beside `manifest.json`. In your repository that is the root, or the folder the `.brxt` is built from |
| a workflow | inside the YAML file, under `icon: \|` (see [A workflow's icon](#a-workflows-icon)) |
| an application from Application Drafter | in the application's folder, beside its `manifest.json` |

- The name is lower case and exact. `ICON.svg`, `icon.SVG` or a name with a trailing space is not read, and the check tells you to rename it.
- The file must be a plain file of its own. A symbolic link, a hard link, a folder or a device named `icon.svg` is never read.
- A skill installed on its own, outside its bundle, may show the plain mark instead of the bundle's icon. If people can install a skill alone, give it its own icon.
- The `icon` key of a `.brxt` manifest (a PNG path in the bundle format) is never read. Plugin logos, MCP server icons and PNG files are not read either.
- Biorouter never shows `icon.svg` to the model as part of a skill.
- Never add an icon to a copy that was installed from the marketplace. That copy then counts as edited, and Biorouter stops updating it on its own. Add the icon to your source and release a new version.

## Start from the template

Copy this, change the hex `color` to the hue you want, and draw inside it:

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
</svg>
```

An example: a skill that keeps a freezer's sample list. The subject is the tube: a cap with its hinge, a tapered body, and the sample at the bottom in a second color.

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <rect x="4.25" y="2" width="7.5" height="3" rx="1"/>
  <path d="M5.5 5v4.75L8 14.25l2.5-4.5V5"/>
  <path d="M11.75 3.5h1c.5 0 .75.25.75.75v3"/>
  <path d="M6.6 11h2.8L8 13.4Z" fill="#3a62a3" stroke="none"/>
</svg>
```

## Choose a subject

Pick one thing you could put on a table, taken from the work: the tube, the slide, the leaf, the gel, the map.

- Give it a shape of its own. If the solid outline alone does not say what it is, you have drawn a box with lines, and a box with lines looks like every document.
- When the work has no object, draw what it touches or makes: the slide it reads, the plot it draws, the journal it searches.
- When another listed item already has your subject, keep it and add the one detail that is yours: the ribbon in the book, the label on the tube.
- Never a letter, a robot, a sparkle, a brain or a code sign. Avoid a gear, a magnifier, a cloud, lightning, a rocket, a star or a speech bubble: every app wears those.
- Never a lock, a tick, a cross or a warning sign. Biorouter uses those to say how something is.

## The rules Biorouter checks

One reader decides, in Rust inside Biorouter. The website runs a copy of it, and both copies run one table of cases, so they give the same answer. The reader never runs, fetches or renders anything in the file. It turns the shapes into numbers and colors, and only those reach the app.

### The file

- At most 4 KB (4,096 bytes).
- Plain ASCII text: letters, digits, the usual signs, tabs and line breaks. One UTF-8 byte order mark at the start is allowed. Curly quotes, non breaking spaces and any other character outside ASCII are refused.
- It starts with `<svg>`. An XML line such as `<?xml version="1.0" encoding="UTF-8"?>` is the only thing allowed before it.
- No comments, no `<!DOCTYPE>`, no CDATA and no text between the shapes. Nothing after `</svg>`.

### The `<svg>` line

- `viewBox="0 0 16 16"` and a hex `color` (`#rrggbb` or `#rgb`) are required.
- `xmlns`, `fill`, `stroke`, `stroke-width`, `stroke-linecap` and `stroke-linejoin` may appear, each only with the value the template gives it. Biorouter sets the line width itself (1.25 pixels, 1.5 in the largest tile), with round ends and corners.
- `width` and `height` may appear and are ignored: Biorouter sets the size.
- Nothing else: no `style`, `class`, `id`, `transform`, event handler or link.

### The shapes

- Only `path`, `circle`, `ellipse`, `rect`, `line`, `polyline` and `polygon`, each straight inside `<svg>` with nothing inside it (close it with `/>`).
- Each shape carries its own geometry, plus `fill` and `stroke`. Nothing else: no `stroke-width`, `opacity`, `transform`, `style` or `class` on a shape.
- `fill` is `none` (the default), `currentColor` or a hex color. `stroke` is `currentColor` (the default) or `none`. A shape with neither is refused.
- No groups, `<defs>`, `<use>`, `<symbol>`, text, `<title>`, `<desc>`, styles, scripts, pictures, links, gradients, patterns, masks, clip paths, filters, markers or animation.
- Every number is a plain number between -100 and 100. A circle needs a radius above 0, and a rect a width and a height above 0.
- At most 10 shapes. Aim for 2 to 5; above 6 the check adds a note.
- At most 120 path commands across all shapes, after Biorouter rewrites every shape as a path. Each shape's path must also stay at most 2,000 characters long as the app receives it. Simpler curves fix both.
- A box corner reads well as `rx="1.25"`. A dot is a line of no length, such as `M5 9h.01`.

### The drawing at 16 pixels

- The middle of every line stays between 1.5 and 14.5 on the grid, so the drawing has air in its tile.
- The longer side of the drawing is at least 10 units. Under 11 the check notes that it is small. Aim for 11 to 13.
- There must be enough ink to see at 16 pixels: lines, not a few dots.
- Lines must not run together. Leave about 2 units between two lines, or take a shape out: repeats first, then decoration, then any frame.
- Only small parts may be solid: at most 24 square units of solid fill in all.

### Colors

- `color` is the color of the tile. Any hue works. Biorouter keeps your hue and holds its lightness and strength in one band. That way the lines reach a contrast of 4.5:1 and the accents 3:1 on the tile, in all three theme families, light and dark. A gray becomes slate. When the color moves visibly, the check says what it is drawn as.
- Up to two colors of your own may fill small parts, as `fill="#ad7208" stroke="none"`. Make each colored part at least as big as a dot of radius 1.
- Lines are never colored. A thin colored line disappears at 16 pixels.
- At 16 pixels the whole drawing, accents included, takes the text color of the row it sits in. It must say what it is without color.

These are the hues most listed items use, if you want to sit with your neighbors:

| Field | Color |
|---|---|
| sequencing, genomics, omics | teal `#2a7d75` |
| clinical data, statistics, machine learning | blue `#3a62a3` |
| the bench: lab, proteins, drugs | green `#4b7d36` |
| reading and writing | ochre `#9a6a1c` |
| figures, imaging, chemistry | plum `#82508e` |
| code, computing, compliance | slate `#556070` |

### What it may not look like

The reader compares the outline with a list of signs, and refuses a drawing that looks like one of them:

- the Private lock, in any of its forms;
- the warning triangle and the octagon;
- the failed, done, attention and information marks, bare, in a frame or in a ring;
- the plain marks of a skill, an extension and a workflow;
- the Biorouter mark;
- the stock robot, sparkle, brain and code signs;
- the icon of one of Biorouter's own skills or capabilities.

An installed extension never wears one of Biorouter's own icons, whatever its key. A drawing that only resembles another listed item is a note, not a refusal.

## Check the icon

```bash
biorouter icon check path/to/my-skill -o icon-preview.png
```

- The path may be an `icon.svg`, a skill or bundle folder (searched three folders down), a `.zip`, a `.brxt` or a workflow YAML. You may give several paths.
- For each icon it prints `good.` or `not yet.`, then one sentence per note or problem. It shows at most three problems at a time; fix those and run it again.
- It also notes when the skill folder you gave has no `icon.svg`, when a file is named almost `icon.svg`, and when an icon looks a lot like a listed one.
- It exits with 0 when every icon passes, 1 when an icon is refused or a path holds none, and 2 when `-o` does not name a new `.png` file.
- `-o picture.png` draws each icon that passes at 16, 36 and 56 pixels, light above dark, with the three listed icons closest to it on the right. Keep the picture out of the package; the check warns when you write it inside the folder you are checking.
- `--json` prints the result as JSON.
- It works offline. It compares against the marketplace's icons as this build of Biorouter carries them.

In a Biorouter chat, the agent can run the same command, and the side panel opens the picture. Biorouter's own skills for making skills and extensions (`develop-biorouter-skill` and `develop-biorouter-extension`) draw an icon and check it this way as part of making the package.

Without Biorouter installed, run the website's copy from the root of a checkout of the Biorouter repository. It gives the same verdict and needs only Node:

```bash
node landing/scripts/lib/icon-check.mjs path/to/my-skill -o icon-preview.png
```

Passing means the icon is allowed, not that it is good. Look at the 16 pixel drawing first:

1. Can you tell what it is?
2. Could it be mistaken for its neighbors, or for nothing?
3. Is there a shape you could take out?

Change it and look again until the answers are yes, no and no.

## A workflow's icon

A workflow is one file, so its icon lives inside it. Write the SVG text as a YAML block under a top level `icon:` key, indented with spaces. Biorouter writes it as the last key when it saves a workflow; put it there too.

```yaml
title: Freezer sample list
description: Keeps a freezer's sample list up to date.
instructions: Read the freezer sheet and update the list.
icon: |
  <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
    <rect x="4.25" y="2" width="7.5" height="3" rx="1"/>
    <path d="M5.5 5v4.75L8 14.25l2.5-4.5V5"/>
    <path d="M11.75 3.5h1c.5 0 .75.25.75.75v3"/>
    <path d="M6.6 11h2.8L8 13.4Z" fill="#3a62a3" stroke="none"/>
  </svg>
```

- The value must be a block (`|`, `|-` or `|+`), not a quoted string. The same rules apply to the text as to an `icon.svg`.
- A JSON workflow carries no icon.
- Any `icon:` value that is not text reads as no icon. The workflow still loads.
- When a chat saves a workflow, it may draw an icon. One that breaks a rule is dropped, and the workflow is saved without it.
- Check it with `biorouter icon check my-workflow.yaml`.

## What people see

**Where the icon is drawn.** As a 36 or 56 pixel tile in your color on the Skills, Extensions, Workflows and Applications pages and in the marketplace, on both the app and the website. The tile is a pale mix of your hue on a light theme and a stronger one on a dark theme, with the lines mixed from the same hue. At 16 pixels, beside an installed extension's tool steps in a chat, the drawing has no tile and takes the row's text color.

**Where it is never drawn.** Approval cards and permission prompts show the plain mark of the kind and the item's name, never your icon, so no drawing can make a request look like one of Biorouter's own. Biorouter puts no status badge on your icon either: a row states Private, Off or Failed in words at its end.

**When there is no icon,** Biorouter takes the first answer in this order:

1. The item's own `icon.svg`, or a workflow's `icon:` block, if the reader accepts it. A refused icon counts as none.
2. For a skill in a bundle, the bundle's icon.
3. For an item installed from BAAM, the marketplace's icon for it.
4. The plain mark of its kind in a neutral tile: the skill mark for a skill or a bundle, the puzzle piece for an extension, the pipeline for a workflow, the app window for an application.

An extension that was not installed from a `.brxt` (one added by hand as a command) has no package folder to read, so it shows the puzzle piece.

**When you install.** The import report of a skill and the install answer of a `.brxt` say once, in one sentence, when the package has no icon or its icon was not used. Run `biorouter icon check` for the reasons. Nothing repeats the sentence after that.

**When it changes.** The app asks for icons when it starts, when the window comes to the front, when the list of installed items changes, and when a page that lists items opens. An icon written during a chat shows the next time a list is opened.

## Listing on BAAM

The marketplace keeps a copy of each listed item's icon in `landing/catalog/icons/<kind>/<id>.svg` and publishes all of them as `landing/icons.json`. The page and the app draw from that copy, so a listed item shows its icon before anyone installs it. An installed item's own file wins over the copy.

- Release the icon with your package. For an extension, `icon.svg` sits at your release tag, in the folder the `.brxt` is built from.
- BAAM's maintainers copy it into the mirror with `landing/scripts/sync-icons.mjs`, which a person runs, never CI. `landing/scripts/write-icons.mjs` then rebuilds `icons.json` from the mirror.
- BAAM's catalog check, when it reads the extension repositories, requires that `icon.svg` exists at the release tag, passes the check, and equals the mirror's copy byte for byte.

See [The BAAM catalog](baam-catalog.md) for releasing and listing an item.

## Older versions of Biorouter

Versions that came before package icons ignore `icon.svg` and the `icon:` key. Nothing fails:

- a skill keeps its `icon.svg` in its folder, and an older version lists it to the model as a small supporting file;
- an older version drops a bundle's top level `icon.svg` when it installs the bundle;
- an older version drops a workflow's `icon:` when it saves the workflow.

## Related documentation

- [Skill packages](skill-packages.md): how a skill or a bundle is imported, and what lands on disk
- [Installing an extension, and where its credentials go](installing-an-extension.md): what a `.brxt` install does
- [The BRXT adapter kit](brxt-adapter-kit.md): adapter extensions, whose build packs `icon.svg` beside `manifest.json`
- [The BAAM catalog](baam-catalog.md): releasing, listing and checking an item on the marketplace
- [Provenance and credits](provenance.md): the other record every listed item carries
- [Workflow schema reference](../workflows/workflow-schema-reference.md): every other key of a workflow file
- [`crates/biorouter/src/icons/read.rs`](../../crates/biorouter/src/icons/read.rs) and [`landing/scripts/lib/icon-check.mjs`](../../landing/scripts/lib/icon-check.mjs): the two copies of the reader, held to one answer by [`icon_cases.json`](../../crates/biorouter/src/icons/icon_cases.json)
- [`references/icon.md`](../../crates/biorouter/src/agents/builtin_skills/develop-biorouter-skill/references/icon.md) of `develop-biorouter-skill`: the same guide as the agent reads it
