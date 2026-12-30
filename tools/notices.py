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
# These crates declare their license in Cargo.toml but omit the corresponding
# repository-level text from the .crate archive.
APACHE = {
    "ecolor", "eframe", "egui", "egui-winit", "egui_glow", "emath", "epaint",
    "epaint_default_fonts", "gl_generator", "khronos_api", "profiling",
}


def run(*args):
    return subprocess.check_output(args, cwd=ROOT).decode("utf-8").strip()


def read(path):
    return path.read_text(encoding="utf-8-sig").strip()


def notices(name, directory, standard):
    files = {p.name: read(p) for p in sorted(directory.iterdir())
             if p.is_file() and NOTICE.match(p.name)}
    if name in APACHE:
        files["Apache-2.0"] = standard["Apache-2.0"]
    if name == "clipboard-win":
        files["BSL-1.0"] = standard["BSL-1.0"]
    if name == "nvidia-profile-sys":
        for key in ("LICENSE-MIT", "LICENSE-NVAPI"):
            if not files.get(key):
                raise ValueError(f"Missing {name} {key}")
    if name == "epaint_default_fonts":
        # Copyright lines from name ID 0 in the Noto Emoji and Ubuntu Light
        # font files. Recheck these when upgrading epaint_default_fonts.
        if directory.name != "epaint_default_fonts-0.33.3":
            raise ValueError("Review the default font names and copyright lines")
        for title, file, prefix in [
            ("Hack Regular", "Hack-Regular.txt", ""),
            ("Emoji Icon Font", "emoji-icon-font-mit-license.txt", ""),
            ("Noto Emoji", "OFL.txt", "Copyright 2013 Google Inc. All Rights Reserved."),
            ("Ubuntu Light", "UFL.txt", "Copyright 2011 Canonical Ltd.  Licensed under the Ubuntu Font Licence 1.0"),
        ]:
            files[f"{title} ({file})"] = (prefix + "\n\n" + read(directory / "fonts" / file)).strip()
    if name == "tracing-core":
        files["src/spin/LICENSE"] = read(directory / "src/spin/LICENSE")
    if name == "gl_generator":
        files["gl-rs"] = read(directory / "lib.rs").split("\n\n", 1)[0]
    if name == "khronos_api":
        for path in ("api/xml/gl.xml", "api/xml/wgl.xml", "api_egl/api/egl.xml"):
            head = read(directory / path)[:5000]
            files[path] = re.search(r"(?:<comment>|<!--)(.*?)(?:</comment>|-->)", head, re.S)[1].strip()
    if not files or not all(files.values()):
        raise ValueError(f"Check the license texts for {name}")
    return files


def main():
    metadata = json.loads(run("cargo", "metadata", "--locked", "--offline",
                              "--filter-platform", TARGET, "--format-version", "1"))
    packages = [p for p in metadata["packages"] if p["id"] not in metadata["workspace_members"]]
    roots = {p["name"]: Path(p["manifest_path"]).parent for p in packages}
    rust = Path(run("rustc", "--print", "sysroot")) / "share/doc/rust"
    standard = {
        "Apache-2.0": read(rust / "licenses/Apache-2.0.txt"),
        "BSL-1.0": read(roots["error-code"] / "LICENSE"),
    }
    if not standard["BSL-1.0"].startswith("Boost Software License - Version 1.0"):
        raise ValueError("Check the Boost Software License source")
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
<p><a href="#nvidia-profile-sys">NVAPI</a> · <a href="#host-grotesk">Host Grotesk</a> · <a href="#epaint_default_fonts">Fallback fonts</a> ·
<a href="#texts">License texts</a> · <a href="#rust">Rust standard library</a></p>""",
        f"<p>This inventory covers {len(packages)} Cargo packages for {TARGET}, including build tools. "
        "The license column shows each package’s declaration. Multiple packages can share a license text.</p>",
        "<table><thead><tr><th>Package</th><th>Declared license</th><th>Notices</th></tr></thead><tbody>"]
    # Preserve each distinct notice and all original copyright lines.
    texts = {}
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        name = package["name"]
        label = escape(f'{name} {package["version"]}')
        key = name if name in {"nvidia-profile-sys", "epaint_default_fonts"} else f'{name}-{package["version"]}'
        files = notices(name, Path(package["manifest_path"]).parent, standard)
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
