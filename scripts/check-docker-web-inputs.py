#!/usr/bin/env python3
"""The Dockerfile's web-builder stage copies every file the web interface is built from.

Usage:
  python3 -I scripts/check-docker-web-inputs.py [--root DIR]
  python3 -I scripts/check-docker-web-inputs.py --self-test

`npm run build:web` runs in ui/desktop, but some sources there import files from the Rust crates
(the A2UI catalog, the figure style and drawing code, the vendored chart libraries). A full
checkout has all of them. The image's web-builder stage holds only what its COPY lines name, so a
new import with no COPY line passes every other check and then fails the scheduled image build.
That happened every day from 2026-12-18 with `figure/look-adapters.json`.

The check reads the stage's COPY lines up to the RUN that builds the interface, applies
.dockerignore, and works out where each file lands. Then it reads every relative path written
whole in quotes (or in a CSS `url()`) in the files the build starts from:

  - index.html, tsconfig.json, package.json, and the files the `npm ci` and `build:web` scripts
    name, which is how the Vite config and its plugins are reached;
  - every source under ui/desktop/src that is not a test, nor a module the browser tests share
    (`figures.browser.kit.ts`), which counts only once the app itself imports it;
  - and every file those lead to, inside ui/desktop or outside it.

So it does not matter whether a path is in an import, `import()`, `?raw`, `?url`, `new URL(...)`,
`import.meta.glob`, a CSS `@import` or a Tailwind `@source`. When it leaves ui/desktop and names
a file, a folder or a pattern in the repository, the stage must hold those files in the same place
relative to the file that reads them. An `import type` line needs nothing, because the build drops
it. Not seen: a path put together from pieces, as `join(here, '../..', 'crates')` is, so write a
path whole. A path that names nothing in the repository is left to the type checker.

scripts/check-docker-build.sh runs this as its rule 3. Standard library only, Python 3.9 or later.
"""

import glob
import json
import os
import posixpath
import re
import sys
import tempfile

STAGE = "web-builder"
WEB = "ui/desktop"
BUILD_SCRIPT = "build:web"
# What `npm ci` and `npm run build:web` run, in package.json's words.
NPM_SCRIPTS = (
    "preinstall",
    "install",
    "postinstall",
    "preprepare",
    "prepare",
    "postprepare",
    f"pre{BUILD_SCRIPT}",
    BUILD_SCRIPT,
    f"post{BUILD_SCRIPT}",
)
SOURCES = (".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".css", ".html")
# Tried in turn on a path that names no file as written, as Vite does.
ENDINGS = (".mjs", ".js", ".mts", ".ts", ".jsx", ".tsx", ".json", "/index.ts", "/index.tsx", "/index.js")
# TypeScript lets an import name the JavaScript file its source would become.
TYPESCRIPT = {".js": (".ts", ".tsx"), ".mjs": (".mts",), ".cjs": (".cts",), ".jsx": (".tsx",)}
TEST = re.compile(r"\.(test|spec)\.|(^|/)(test|tests|__tests__|__mocks__|__fixtures__)/")
# What the browser tests share, as `figures.browser.kit.ts` is. The build does not start from one.
BROWSER_TEST_MODULE = re.compile(r"\.browser\.[^/]*$")

QUOTED = re.compile(r"""(['"`])((?:file:)?\.\.?/[^'"`\n]*)\1""")
CSS_URL = re.compile(r"""url\(\s*(\.\.?/[^'")\s]+)\s*\)""")
TYPE_ONLY = re.compile(
    r"""\b(?:import|export)\s+type\s+(?:\{[^}]*\}|\*(?:\s+as\s+\w+)?|\w+)\s+from\s*(['"])[^'"\n]*\1"""
)


class Unreadable(Exception):
    """The Dockerfile says something this check cannot follow, so it must not pass."""


def pattern(text):
    """A .dockerignore pattern as a regular expression for a path, or anything under it."""
    out, i = "", 0
    while i < len(text):
        if text.startswith("**/", i):
            out, i = out + "(?:.*/)?", i + 3
        elif text.startswith("**", i):
            out, i = out + ".*", i + 2
        elif text[i] == "*":
            out, i = out + "[^/]*", i + 1
        elif text[i] == "?":
            out, i = out + "[^/]", i + 1
        elif text[i] == "[" and "]" in text[i:]:
            end = text.index("]", i)
            out, i = out + text[i : end + 1], end + 1
        else:
            out, i = out + re.escape(text[i]), i + 1
    return re.compile(out + "(?:/.*)?")


def ignore_rules(root):
    """.dockerignore as (kept again, expression) pairs; the last one that matches decides."""
    rules = []
    try:
        with open(os.path.join(root, ".dockerignore"), encoding="utf-8") as handle:
            lines = handle.read().splitlines()
    except FileNotFoundError:
        return rules
    for line in lines:
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        kept = line.startswith("!")
        text = posixpath.normpath(line[1:].strip() if kept else line).lstrip("/")
        rules.append((kept, pattern(text)))
    return rules


def ignored(path, rules):
    answer = False
    for kept, expression in rules:
        if answer == kept and expression.fullmatch(path):
            answer = not kept
    return answer


def files_under(root, path):
    """The files of the repository a path names: itself, or everything in a folder."""
    full = os.path.join(root, path)
    if os.path.isfile(full):
        return [path]
    found = []
    for folder, folders, names in os.walk(full):
        folders[:] = [name for name in folders if name not in ("node_modules", ".git", "target")]
        found += [os.path.relpath(os.path.join(folder, name), root).replace(os.sep, "/") for name in names]
    return sorted(found)


def logical_lines(text):
    """One Dockerfile instruction per item: comments dropped, continuations joined."""
    joined = ""
    for line in text.splitlines():
        if line.lstrip().startswith("#"):
            continue
        joined = f"{joined} {line.strip()}".strip()
        if joined.endswith("\\"):
            joined = joined[:-1].rstrip()
            continue
        if joined:
            yield joined
        joined = ""
    if joined:
        yield joined


def stage_files(root):
    """What the stage holds when it builds: {path in the image: path in the repository}, and
    the folder the build runs in."""
    with open(os.path.join(root, "Dockerfile"), encoding="utf-8") as handle:
        lines = list(logical_lines(handle.read()))
    rules = ignore_rules(root)
    held, workdir, inside = {}, "/", False
    for line in lines:
        word, _, rest = line.partition(" ")
        word, rest = word.upper(), rest.strip()
        if word == "FROM":
            if inside:
                break
            inside = re.search(rf"\sAS\s+{re.escape(STAGE)}$", rest, re.IGNORECASE) is not None
        elif not inside:
            continue
        elif word == "WORKDIR":
            if "$" in rest:
                raise Unreadable(f"cannot follow a variable in '{line}'")
            workdir = posixpath.normpath(posixpath.join(workdir, rest))
        elif word == "RUN" and BUILD_SCRIPT in rest:
            return held, workdir
        elif word in ("COPY", "ADD"):
            copy_line(root, line, rest, rules, workdir, held)
    if not inside:
        raise Unreadable(f"the Dockerfile has no stage named {STAGE}")
    raise Unreadable(f"the {STAGE} stage has no RUN line with 'npm run {BUILD_SCRIPT}'")


def copy_line(root, line, rest, rules, workdir, held):
    """Add what one COPY line brings from the repository to `held`."""
    words = json.loads(rest) if rest.startswith("[") else rest.split()
    flags = [word for word in words if word.startswith("--")]
    words = [word for word in words if not word.startswith("--")]
    if any(flag.startswith("--from=") for flag in flags):
        return
    unknown = [flag for flag in flags if not re.match(r"--(chown|chmod)=|--link(=|$)", flag)]
    if unknown or len(words) < 2 or any("$" in word or word.startswith("<<") for word in words):
        raise Unreadable(f"cannot follow '{line}'")
    target = posixpath.join(workdir, words[-1])
    into_folder = len(words) > 2 or words[-1].endswith(("/", "/.")) or words[-1] == "."
    for word in words[:-1]:
        source = posixpath.normpath(word.lstrip("/") or ".")
        names = [source]
        if glob.has_magic(source):
            matches = glob.glob(os.path.join(glob.escape(root), source))
            names = sorted(os.path.relpath(match, root).replace(os.sep, "/") for match in matches)
        brought = 0
        for name in names:
            folder = os.path.isdir(os.path.join(root, name))
            for path in files_under(root, name):
                if ignored(path, rules):
                    continue
                if folder:
                    place = posixpath.join(target, os.path.relpath(path, name).replace(os.sep, "/"))
                elif into_folder:
                    place = posixpath.join(target, posixpath.basename(path))
                else:
                    place = target
                held[posixpath.normpath(place)] = path
                brought += 1
        if not brought:
            raise Unreadable(
                f"'{line}' brings nothing for {word}: the repository has no such file, or .dockerignore drops it"
            )


def references(text):
    """The relative paths a source names, with whatever follows `?` split off."""
    text = TYPE_ONLY.sub("", text)
    for expression, group in ((QUOTED, 2), (CSS_URL, 1)):
        for match in expression.finditer(text):
            before = text[text.rfind("\n", 0, match.start()) + 1 : match.start()].lstrip()
            open_comment = any(before.startswith(a) and b not in before for a, b in (("/*", "*/"), ("<!--", "-->")))
            if open_comment or before.startswith(("//", "*")):
                continue
            named = match.group(group)
            named = named[len("file:") :] if named.startswith("file:") else named
            path, _, query = named.partition("?")
            path = path.partition("#")[0]
            # `'../'` alone climbs and names nothing: a prefix some code strips, or a first piece.
            if posixpath.basename(posixpath.normpath(path)) not in ("", ".", ".."):
                yield path, query


def spellings(path):
    """Every path a pattern with `{a,b}` stands for. `${name}` in a template can be anything."""
    path = re.sub(r"\$\{[^{}]*\}", "*", path)
    choice = re.search(r"\{([^{}]*)\}", path)
    if not choice:
        return [path]
    before, after = path[: choice.start()], path[choice.end() :]
    return [whole for part in choice.group(1).split(",") for whole in spellings(before + part + after)]


def named_files(root, path):
    """The repository files a reference names: one file, or all that a folder or a pattern holds."""
    stem, ending = posixpath.splitext(path)
    tries = [path] + [path + more for more in ENDINGS] + [stem + more for more in TYPESCRIPT.get(ending, ())]
    for candidate in tries:
        if os.path.isfile(os.path.join(root, candidate)):
            return [candidate]
    if glob.has_magic(path):
        matches = glob.glob(os.path.join(glob.escape(root), path), recursive=True)
        names = (os.path.relpath(match, root).replace(os.sep, "/") for match in matches)
        return sorted(name for name in names if os.path.isfile(os.path.join(root, name)))
    return [] if path.startswith("../") else files_under(root, path)


def starting_files(root, held):
    """The sources the web build starts from, all inside ui/desktop."""
    with open(os.path.join(root, WEB, "package.json"), encoding="utf-8") as handle:
        scripts = json.load(handle).get("scripts", {})
    start = [f"{WEB}/index.html", f"{WEB}/tsconfig.json", f"{WEB}/package.json"]
    for name in NPM_SCRIPTS:
        for word in scripts.get(name, "").split():
            path = posixpath.normpath(posixpath.join(WEB, word))
            if path.startswith(f"{WEB}/") and os.path.isfile(os.path.join(root, path)):
                start.append(path)
    source = f"{WEB}/src/"
    start += [
        path
        for path in held.values()
        if path.startswith(source)
        and path.endswith(SOURCES)
        and not TEST.search(path)
        and not BROWSER_TEST_MODULE.search(path)
    ]
    return list(dict.fromkeys(start))


def check(root):
    """(problems, files outside ui/desktop the build reads); raises Unreadable."""
    held, workdir = stage_files(root)
    place = {path: where for where, path in held.items()}
    if held.get(posixpath.join(workdir, "package.json")) != f"{WEB}/package.json":
        raise Unreadable(f"the {STAGE} stage does not copy {WEB} into {workdir}, where it builds")

    queue = starting_files(root, held)
    seen, missing, outside = set(queue), {}, set()
    while queue:
        reader = queue.pop(0)
        if reader not in place:
            continue
        with open(os.path.join(root, reader), encoding="utf-8", errors="replace") as handle:
            text = handle.read()
        for named, query in references(text):
            path = posixpath.normpath(posixpath.join(posixpath.dirname(reader), named))
            leaves = not (path + "/").startswith(f"{WEB}/")
            if "/node_modules/" in f"/{path}/":
                continue
            if not leaves and os.path.isdir(os.path.join(root, path)):
                continue
            for file in [file for whole in spellings(path) for file in named_files(root, whole)]:
                if leaves:
                    outside.add(file)
                    # Where the build looks for it: the same way up from the reader's own place.
                    hops = posixpath.relpath(file, posixpath.dirname(reader))
                    looked_for = posixpath.normpath(posixpath.join(posixpath.dirname(place[reader]), hops))
                    if held.get(looked_for) != file:
                        missing.setdefault(file, []).append(reader)
                        continue
                followed = file.endswith(SOURCES) and not re.search(r"\b(raw|url)\b", query)
                if followed and file not in seen and not TEST.search(file):
                    seen.add(file)
                    queue.append(file)
    problems = [
        f"the web interface reads {file}, which the {STAGE} stage does not copy to where the build looks for it "
        f"(read by {', '.join(dict.fromkeys(readers))}); add it to that stage's COPY lines in the Dockerfile"
        for file, readers in sorted(missing.items())
    ]
    return problems, sorted(outside)


def run(root):
    try:
        problems, outside = check(root)
    except (OSError, ValueError, Unreadable) as error:
        problems, outside = [str(error)], []
    for problem in problems:
        print(f"::error::check-docker-build rule 3: {problem}", file=sys.stderr)
    if problems:
        return 1
    print(f"docker build: the {STAGE} stage copies every file the web interface reads outside {WEB} ({len(outside)})")
    return 0


# A small repository whose Dockerfile copies everything its web build reads.
CLEAN = {
    "Dockerfile": (
        "FROM rust:1.92-bookworm AS builder\n"
        "WORKDIR /build\n"
        "COPY . .\n"
        "FROM node:24-bookworm AS web-builder\n"
        "COPY --from=builder /build/rust.ready /tmp/rust.ready\n"
        "WORKDIR /build/ui/desktop\n"
        "COPY ui/desktop/ ./\n"
        "# COPY crates/a/unused.json /build/crates/a/unused.json\n"
        "COPY crates/a/look.json \\\n"
        "     crates/a/look.mjs \\\n"
        "     /build/crates/a/\n"
        "COPY crates/a/words.json /build/crates/a/words.json\n"
        "COPY crates/a/templates/ /build/crates/a/templates/\n"
        "RUN npm ci && npm run build:web\n"
        "FROM debian:bookworm-slim\n"
        "COPY --from=web-builder /build/ui/desktop/src/web /usr/share/biorouter/web\n"
    ),
    ".dockerignore": "# comment\n**/node_modules/\n*.log\n**/*.env\nui/desktop/src/web/\n",
    "crates/a/look.json": "{}",
    "crates/a/look.mjs": (
        "import words from './words.json';\n"
        "export const look = (ref) => (ref.startsWith('../') ? ref.slice(3) : ref === '../key');\n"
    ),
    "crates/a/words.json": "{}",
    "crates/a/unused.json": "{}",
    "crates/a/types.ts": "export type T = 1;\n",
    "crates/a/templates/one.js": "",
    "crates/a/templates/deep/two.css": "",
    "crates/a/other/three.css": "",
    "ui/desktop/package.json": (
        '{"scripts": {"build:web": "vite build --config vite.renderer.config.mts", '
        '"postinstall": "node scripts/after.mjs", "start": "cd ../.. && just run-ui"}}'
    ),
    "ui/desktop/tsconfig.json": '{"include": ["src"]}',
    "ui/desktop/index.html": '<script type="module" src="./src/main.tsx"></script>\n',
    "ui/desktop/vite.renderer.config.mts": "import { plugin } from './vite-plugins/plugin.mjs';\n",
    "ui/desktop/vite-plugins/plugin.mts": "export const plugin = 1;\n",
    "ui/desktop/scripts/after.mjs": "",
    "ui/desktop/scripts/unrelated.mjs": "import '../../../crates/a/unused.json';\n",
    "ui/desktop/src/main.tsx": (
        "import LOOK from '../../../crates/a/look.json';\n"
        "import { look } from '../../../crates/a/look.mjs';\n"
        "import type { T } from '../../../crates/a/types';\n"
        "// before 2026 this was import('../../../crates/a/unused.json')\n"
        "const one = () => import('../../../crates/a/templates/one.js?raw');\n"
        "const near = './not/a/file';\n"
    ),
    "ui/desktop/src/style.css": "@import '../../../crates/a/templates/deep/two.css';\n",
    "ui/desktop/src/main.test.tsx": "import '../../../crates/a/unused.json';\n",
    "ui/desktop/src/test/setup.ts": "import '../../../../crates/a/unused.json';\n",
    "ui/desktop/src/look.browser.kit.ts": "import '../../../crates/a/unused.json';\n",
}
DOCKERFILE, MAIN, STYLE = "Dockerfile", f"{WEB}/src/main.tsx", f"{WEB}/src/style.css"


def self_test():
    failures = cases = 0

    def expect(name, want, *edits):
        """Write CLEAN with `edits` (file, old text, new text; old None appends), then check it."""
        nonlocal failures, cases
        cases += 1
        tree = dict(CLEAN)
        for file, old, new in edits:
            if old is not None and old not in tree[file]:
                raise AssertionError(f"{name}: {file} does not hold {old!r}")
            tree[file] = tree.get(file, "") + new if old is None else tree[file].replace(old, new)
        with tempfile.TemporaryDirectory(prefix="docker-web-inputs-selftest.") as root:
            for file, text in tree.items():
                os.makedirs(os.path.dirname(os.path.join(root, file)), exist_ok=True)
                with open(os.path.join(root, file), "w", encoding="utf-8") as handle:
                    handle.write(text)
            try:
                got = check(root)[0]
            except (OSError, ValueError, Unreadable) as error:
                got = [str(error)]
        good = not got if want is None else any(all(part in sentence for part in want) for sentence in got)
        if good:
            print(f"ok   {name}")
        else:
            failures += 1
            print(f"FAIL {name}: want {want!r}, got {got}")

    copy_words = "COPY crates/a/words.json /build/crates/a/words.json\n"
    copy_templates = "COPY crates/a/templates/ /build/crates/a/templates/\n"
    unused = "import '../../../crates/a/unused.json';\n"

    expect("a stage that copies every input passes; tests, type imports, comments and other strings need nothing", None)
    expect(
        "an import with no COPY line fails and names the file and the importer (the fault of 2026-12-18)",
        [MAIN, "crates/a/look.json", "does not copy"],
        (DOCKERFILE, "COPY crates/a/look.json \\\n     crates/a/look.mjs", "COPY crates/a/look.mjs \\\n    "),
    )
    expect(
        "a file that only an outside module imports fails",
        ["reads crates/a/words.json", "(read by crates/a/look.mjs)"],
        (DOCKERFILE, copy_words, ""),
    )
    expect("a ?raw import fails", [MAIN, "crates/a/templates/one.js"], (DOCKERFILE, copy_templates, ""))
    expect("a CSS @import fails", [STYLE, "templates/deep/two.css"], (DOCKERFILE, copy_templates, ""))
    for name, file, line, wanted in (
        ("a CSS url()", STYLE, "a { b: url(../../../crates/a/unused.json) }\n", "unused.json"),
        ("a Tailwind @source glob", STYLE, "@source '../../../crates/a/other/**/*.css';\n", "three.css"),
        ("a new URL()", MAIN, "new URL('../../../crates/a/unused.json', import.meta.url);\n", "unused.json"),
        ("an import.meta.glob", MAIN, "import.meta.glob('../../../crates/a/other/*.css');\n", "three.css"),
        ("a pattern with choices", MAIN, "import.meta.glob('../../../crates/a/{gone,unused}.json');\n", "unused.json"),
        ("a template import", MAIN, "import(`../../../crates/a/other/${name}.css`);\n", "three.css"),
        ("a path after a comment", MAIN, "import(\n  /* why */ '../../../crates/a/unused.json'\n);\n", "unused.json"),
        ("an import over several lines", MAIN, "import {\n  a,\n} from '../../../crates/a/unused.json';\n", "unused.json"),
        ("an import with no ending", MAIN, "import { v } from '../../../crates/a/types';\n", "types.ts"),
        ("the Vite config's plugin", f"{WEB}/vite-plugins/plugin.mts", unused, "unused.json"),
        ("the postinstall script", f"{WEB}/scripts/after.mjs", unused, "unused.json"),
        ("a tsconfig extends", f"{WEB}/tsconfig.json", '{"extends": "../../crates/a/unused.json"}', "unused.json"),
    ):
        expect(f"{name} that names an uncopied file fails", [f"(read by {file})", wanted], (file, None, line))
    expect(
        "a module the browser tests share fails once the app imports it",
        ["(read by ui/desktop/src/look.browser.kit.ts)", "unused.json"],
        (MAIN, None, "import './look.browser.kit';\n"),
    )
    expect(
        "a file copied to the wrong place fails",
        ["crates/a/words.json", "to where the build looks for it"],
        (DOCKERFILE, "/build/crates/a/words.json", "/build/crates/words.json"),
    )
    expect(
        "a file copied after the build fails",
        ["crates/a/words.json"],
        (DOCKERFILE, copy_words, ""),
        (DOCKERFILE, "npm run build:web\n", f"npm run build:web\n{copy_words}"),
    )
    expect(
        "a file .dockerignore drops from a copied folder fails",
        [MAIN, "crates/a/templates/one.js"],
        (".dockerignore", None, "crates/a/templates/*.js\n"),
    )
    expect(
        "a file .dockerignore drops and then keeps again passes",
        None,
        (".dockerignore", None, "crates/**/*.js\n!crates/a/templates/**\n"),
    )
    expect(
        "a COPY line whose file .dockerignore drops fails",
        ["brings nothing for crates/a/words.json"],
        (".dockerignore", None, "**/words.json\n"),
    )
    expect(
        "a COPY line that names no file fails",
        ["brings nothing for crates/a/gone.json"],
        (DOCKERFILE, "COPY crates/a/words.json", "COPY crates/a/gone.json crates/a/words.json"),
    )
    expect("a COPY line with a variable fails", ["cannot follow"], (DOCKERFILE, copy_words, "COPY $WORDS /build/\n"))
    expect("a COPY line with an unknown flag fails", ["cannot follow"], (DOCKERFILE, "COPY ui", "COPY --exclude=src ui"))
    expect("a stage without ui/desktop fails", ["does not copy ui/desktop"], (DOCKERFILE, "COPY ui/desktop/ ./\n", ""))
    expect("no web-builder stage fails", ["no stage named web-builder"], (DOCKERFILE, "AS web-builder", "AS web"))
    expect("a stage that never builds fails", ["no RUN line"], (DOCKERFILE, " && npm run build:web", ""))

    if failures:
        print(f"::error::{failures} of {cases} check-docker-web-inputs self test case(s) did not behave as expected")
        return 1
    print(f"check-docker-web-inputs self test: {cases} cases behaved as expected")
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if not argv:
        return run(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    if len(argv) == 2 and argv[0] == "--root":
        return run(os.path.abspath(argv[1]))
    print("usage: check-docker-web-inputs.py [--root DIR] | --self-test", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
