# Draw the icon

An icon says what a skill, an extension or a workflow works with. People see it in a list of two hundred others, and beside its steps in a chat at 16 pixels. The subject, the shapes and the colors are yours. A few limits keep it in one family with its neighbors.

Draw it as part of making the thing. Nobody has to ask for it.

## The file

Save one file, `icon.svg`, in your source:

| You are making | Put it |
|---|---|
| a skill | beside `SKILL.md` |
| a bundle of skills | at the top of the bundle. Its skills use it unless they have their own |
| an extension or an application | beside `manifest.json`, at the top of the package |
| a workflow | the same text inside the YAML, under `icon: \|` |

A skill installed on its own, outside its bundle, may show a plain placeholder instead of the bundle's icon. If people can install a skill alone, give it its own icon.

Never add it to a copy that was installed from the marketplace: that copy then counts as edited and stops updating. Start from this, and change the color:

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
</svg>
```

## Choose the subject

Pick one thing you could put on a table, taken from the work: the tube, the slide, the leaf, the gel, the map. Ask what a colleague would point at.

- Give it a shape of its own. Fill it in your mind: if the solid shape alone does not say what it is, you have drawn a box with lines, and a box with lines is every document.
- When the work has no object, draw what it touches or makes: the slide it reads, the plot it draws, the journal it searches.
- When a neighbor already has your subject, keep it and add the one detail that is yours: the ribbon in the book, the label on the tube.
- Never a letter, a robot, a sparkle, a brain or a code sign, and avoid a gear, a magnifier, a cloud, lightning, a rocket, a star or a speech bubble. Every app wears those.
- Not a lock, a tick, a cross or a warning sign. Biorouter uses them to say how something is.

## Draw it

- The grid is 16 by 16. Keep the middle of every line between 1.5 and 14.5, and make the drawing 11 to 13 units across its longer side.
- Outline it, with round ends. Biorouter draws every line 1.25 pixels wide, and 1.5 pixels in its largest tile.
- Use 2 to 5 shapes, never more than 10. Leave 2 units between two lines, or they close up at 16 pixels. When it is crowded, take out repeats first, then decoration, then any frame.
- Corners of a box: `rx="1.25"`. A dot: `M5 9h.01`.
- Fill only small parts.
- Allowed: `path`, `circle`, `ellipse`, `rect`, `line`, `polyline`, `polygon`, with their own numbers, `fill` and `stroke`.

## Choose the color

`color` on the first line is the color of the tile. Any hue will do. Your neighbors mostly use these:

| Field | Color |
|---|---|
| sequencing, genomics, omics | teal `#2a7d75` |
| clinical data, statistics, machine learning | blue `#3a62a3` |
| the bench: lab, proteins, drugs | green `#4b7d36` |
| reading and writing | ochre `#9a6a1c` |
| figures, imaging, chemistry | plum `#82508e` |
| code, computing, compliance | slate `#556070` |

Biorouter keeps your hue, makes it as calm as its neighbors, and mixes the pale tile, the dark tile and the line from it, so one file serves light and dark.

You may give one or two small filled parts a color of their own, as `fill="#ad7208" stroke="none"`, at least the size of a dot of radius 1. Lines are never colored: a thin colored line disappears. At 16 pixels everything is drawn in the text color, so the drawing must say what it is without the color.

## An example

A skill that keeps a freezer's sample list. The subject is the tube: a cap with its hinge, a tapered body, and the sample at the bottom in a second color.

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <rect x="4.25" y="2" width="7.5" height="3" rx="1"/>
  <path d="M5.5 5v4.75L8 14.25l2.5-4.5V5"/>
  <path d="M11.75 3.5h1c.5 0 .75.25.75.75v3"/>
  <path d="M6.6 11h2.8L8 13.4Z" fill="#3a62a3" stroke="none"/>
</svg>
```

## Check it and look at it

```bash
biorouter icon check path/to/my-skill -o icon-preview.png
```

It takes the file, its folder, a `.zip`, a `.brxt` or a workflow, and says what to change. Passing means the icon is allowed, not that it is good. The picture shows it at 16, 36 and 56 pixels, light and dark, beside the listed icons closest to it. Look at the 16 pixel one first:

1. Can you tell what it is?
2. Could it be mistaken for its neighbors, or for nothing?
3. Is there a shape you could take out?

Change it and look again until the answers are yes, no and no. Keep the picture out of the package.

## Refused

Text and comments, pictures, links, scripts, styles, groups, transforms, gradients, transparency and animation. Another grid. Anything but plain text. A file over 4 KB. A colored line. A drawing that is too small, too faint, too solid, or too close to one of Biorouter's own signs or icons.

A refused icon never stops anything: the skill or extension works, and a plain placeholder stands in until the icon is fixed.

Made by the Baranzini Lab (Wanjun Gu, UCSF).
Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.
Copyright: Baranzini Lab, University of California, San Francisco.
Licensed under the Apache License, Version 2.0.
