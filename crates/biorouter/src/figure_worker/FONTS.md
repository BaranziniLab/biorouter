# Preview font sources

The figure worker uses bundled fonts so a headless preview does not depend on the host's installed fonts or network access. The Latin face and Greek fallback are static regular-weight subsets of the desktop's existing SIL Open Font License assets. Their license notices accompany the TTF files.

Reproduce from the repository root using fonttools 4.69.1 with Brotli 1.2.1.

```python
from pathlib import Path
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

inputs = Path("ui/desktop/public/fonts/files")
outputs = Path("crates/biorouter/src/figure_worker")
for source, target in [
    ("schibsted-grotesk-latin-wght-normal.woff2", "SchibstedGrotesk-Regular.ttf"),
    ("jetbrains-mono-greek-wght-normal.woff2", "JetBrainsMono-Greek.ttf"),
]:
    font = TTFont(inputs / source, recalcTimestamp=False)
    font.flavor = None
    instantiateVariableFont(font, {"wght": 400}, inplace=True, updateFontNames=True)
    font.save(outputs / target)
```
