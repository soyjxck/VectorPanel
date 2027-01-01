"""Generate offline release notices with Python 3.9+ after cargo build --locked."""

import json
import re
import subprocess
from html import escape
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"
OUTPUT = ROOT / "target" / "THIRD_PARTY_NOTICES.html"
NOTICE = re.compile(r"^(?:licen[sc]e|unlicense|copyright|copying|notice)", re.I)
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
GPUI = ("git+https://github.com/soyjxck/gpui?tag=v0.3.0-hibiki.1"
        "#dde808e1b48e916968a8e87d6299a87b57ff9852")
TASK_REV = "e91a66cfe9fbdbebe189d86a30d7957cececdc71"
TASK = f"git+https://github.com/Veykril/async-task?rev={TASK_REV}#{TASK_REV}"

# Reviewed upstream credits for MIT-only packages that omit the text or ship
# a relative path to a file outside the published archive. See THIRD_PARTY.md.
PLOTTERS = "Copyright (c) 2019-2021 Hao Hou <haohou302@gmail.com>"
MIT_CREDITS = {
    "plotters 0.3.7": PLOTTERS,
    "plotters-backend 0.3.7": PLOTTERS,
    "plotters-svg 0.3.7": PLOTTERS,
    "seahash 4.1.0": "Copyright (c) ticki and Tom Almeida",
    "taffy 0.16.1": "Copyright (c) 2018 Visly Inc.\nCopyright (c) 2026 Taffy Authors",
}
EXTRA = {
    "regex-syntax": "src/unicode_tables/LICENSE-UNICODE",
    "sha1_smol": "AUTHORS",
    "simd_helpers": "THIRD_PARTY_NOTICES.md",
    "simplecss": "AUTHORS",
    "svgtypes": "AUTHORS",
    "tracing-core": "src/spin/LICENSE",
    "unicode-bidi": "AUTHORS",
}


def run(*args):
    return subprocess.check_output(args, cwd=ROOT).decode("utf-8").strip()


def read(path):
    return path.read_text(encoding="utf-8-sig").strip()


def mit(credits):
    body = read(ROOT / "LICENSE")
    body = body[body.index("Permission is hereby granted, free of charge,"):]
    if not body.endswith("SOFTWARE."):
        raise ValueError("Review the MIT license template")
    return f"MIT License\n\n{credits}\n\n{body}"


def notices(package, gpui_root, apache):
    name = package["name"]
    directory = Path(package["manifest_path"]).parent
    label = f'{name} {package["version"]}'
    source = package["source"]
    if source == GPUI:
        # On Windows the per-crate license symlinks may contain only the
        # relative target name. Always read the actual checkout's root files.
        files = {"LICENSE-APACHE": read(gpui_root / "LICENSE-APACHE")}
        if name == "gpui":
            files["LICENSE-rust-glass"] = read(gpui_root / "LICENSE-rust-glass")
        if name == "gpui_renderer_d3d11":
            files["Slug and Windows Terminal"] = mit(
                "Copyright (c) 2017 Eric Lengyel.\nCopyright (c) Microsoft Corporation.")
    elif source == REGISTRY or (source == TASK and name == "async-task"):
        if label in MIT_CREDITS and package["license"] == "MIT":
            files = {"MIT": mit(MIT_CREDITS[label])}
        else:
            files = {p.name: read(p) for p in sorted(directory.iterdir())
                     if p.is_file() and NOTICE.match(p.name)}
        # Several workspace crates publish only their SPDX declaration.
        if not files and package["license"] in {
            "MIT OR Apache-2.0", "MIT OR Apache-2.0 OR Zlib",
        }:
            files["Apache-2.0"] = apache
        if name in EXTRA:
            files[EXTRA[name]] = read(directory / EXTRA[name])
        if name == "nvidia-profile-sys":
            for key in ("LICENSE-MIT", "LICENSE-NVAPI"):
                if not files.get(key):
                    raise ValueError(f"Missing {name} {key}")
    else:
        raise ValueError(f"Review the source and notices for {label}")
    if not files or any(not text or text.startswith(("../", "..\\")) for text in files.values()):
        raise ValueError(f"Check the license texts for {label}")
    return files


def main():
    metadata = json.loads(run("cargo", "metadata", "--locked", "--offline",
                              "--filter-platform", TARGET, "--format-version", "1"))
    packages = [p for p in metadata["packages"] if p["id"] not in metadata["workspace_members"]]
    roots = {p["name"]: Path(p["manifest_path"]).parent for p in packages}
    rust = Path(run("rustc", "--print", "sysroot")) / "share/doc/rust"
    apache = read(rust / "licenses/Apache-2.0.txt")
    gpui_root = roots["gpui"].parents[1]
    library = read(rust / "COPYRIGHT-library.html")
    library_body = library.split("<body>", 1)[1].split("</body>", 1)[0]
    sections = ["""<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>VectorPanel third-party notices</title>
<style>
body { max-width: 72rem; margin: 2rem auto; padding: 0 1.2rem; font: 1rem/1.55 system-ui,sans-serif; color: #18232f }
a { color: #006b60 } h1,h2,h3 { line-height: 1.2 }
table { width: 100%; border-collapse: collapse }
td,th { text-align: left; border-bottom: 1px solid #c4ced6; padding: .45rem }
tr:target,h3:target { background: #d7f8ed } pre { white-space: pre-wrap; font: .92rem/1.5 monospace }
body, code, pre { overflow-wrap: anywhere } article { border-top: 1px solid #c4ced6; margin-top: 2rem }
</style><body id="index"><h1>VectorPanel third-party notices</h1>
<p><a href="#nvidia-profile-sys">NVAPI</a> · <a href="#host-grotesk">Host Grotesk</a> · <a href="#gpui">GPUI</a> ·
<a href="#texts">License texts</a> · <a href="#rust">Rust standard library</a></p>""",
        f"<p>This inventory covers {len(packages)} Cargo packages for {TARGET}, including build tools. "
        "The license column shows each package’s declaration. Multiple packages can share a license text.</p>",
        "<table><thead><tr><th>Package</th><th>Declared license</th><th>Notices</th></tr></thead><tbody>"]
    # Preserve each distinct notice and all original copyright lines.
    texts = {}
    for package in sorted(packages, key=lambda p: (p["name"], p["version"], p["source"])):
        name = package["name"]
        label = escape(f'{name} {package["version"]}')
        key = name if name in {"nvidia-profile-sys", "gpui"} else f'{name}-{package["version"]}'
        files = notices(package, gpui_root, apache)
        if package["source"] != REGISTRY:
            # The graph includes registry and Git builds of async-task 4.8.0.
            repo, revision = package["source"][4:].rsplit("#", 1)
            repo = repo.split("?", 1)[0]
            if name != "gpui":
                key += f"-{revision}"
            label += (f'<br><a href="{escape(repo)}/tree/{revision}">'
                      f'{escape(repo.split("/")[-2])} / {revision}</a>')
        links = []
        for filename, body in files.items():
            ident, refs = texts.setdefault(body, (len(texts) + 1, []))
            refs.append(f'<a href="#{key}">{label}</a>')
            links.append(f'<a href="#license-{ident}">{escape(filename)}</a>')
        sections.append(f'<tr id="{key}"><td>{label}</td><td>{escape(package["license"])}</td>'
                        f'<td>{" · ".join(links)}</td></tr>')
    sections.append('</tbody></table><h2 id="texts">License texts and notices</h2>')
    font_license = read(ROOT / "assets/fonts/OFL-HostGrotesk.txt")
    sections.append('<article id="host-grotesk"><h3>Host Grotesk Regular, Medium and SemiBold</h3>'
                    f'<pre>{escape(font_license)}</pre><a href="#index">Back to index</a></article>')
    for body, (ident, refs) in texts.items():
        sections.append(f'<article><h3 id="license-{ident}">Notice {ident}</h3>'
                        f'<p>{", ".join(refs)}</p><pre>{escape(body)}</pre>'
                        '<a href="#index">Back to index</a></article>')
    sections.append(f'<article id="rust"><h2>{escape(run("rustc", "--version"))}</h2>'
                    f'{library_body}</article></body></html>')
    OUTPUT.parent.mkdir(exist_ok=True)
    OUTPUT.write_bytes("\n".join(sections).encode("utf-8"))
    print(f"Wrote {OUTPUT.name} with {len(packages)} packages and {len(texts)} distinct notices.")


if __name__ == "__main__":
    main()
