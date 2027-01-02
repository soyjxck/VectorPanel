"""Refresh the published site's Windows download in the temporary Pages checkout."""

import json
import os
import re
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

REPOSITORY = "soyjxck/vectorpanel"
RELEASES = f"https://github.com/{REPOSITORY}/releases"


def render(html, release):
    if release is None:
        # The last stable release was removed. Keep the checked-in catalogue
        # but don't send visitors to a deleted archive or display its size.
        html, count = re.subn(r'(?<=class="download" href=")[^"]+', RELEASES, html)
        if count != 2:
            raise ValueError("Expected both Windows download links")
        html = re.sub(r'<a class="release".*?</a>', '', html)
        html = re.sub(r'<span>[0-9]+(?:\.[0-9]+)? MB</span>', '', html)
        return (html.replace("Download for Windows", "View releases")
                .replace(f'"{RELEASES}/latest"', f'"{RELEASES}"'))

    tag = release["tag_name"]
    if (release["draft"] is not False or release["prerelease"] is not False
            or not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag)):
        raise ValueError("Expected a stable release tagged vMAJOR.MINOR.PATCH")

    name = f"VectorPanel-{tag[1:]}-windows-x64.zip"
    download = f"{RELEASES}/download/{tag}/{name}"
    notes = f"{RELEASES}/tag/{tag}"
    assets = [asset for asset in release["assets"] if asset["name"] == name]
    if len(assets) != 1 or assets[0]["state"] != "uploaded":
        raise ValueError(f"Expected exactly one uploaded {name}")
    if release["html_url"] != notes or assets[0]["browser_download_url"] != download:
        raise ValueError("Unexpected release or download URL")
    size = assets[0]["size"]
    if type(size) is not int or size <= 0:
        raise ValueError("Expected a positive Windows ZIP size in bytes")

    # Keep the checked-in preview usable offline and allow repeated refreshes.
    replacements = [
        (r'(?<=class="download" href=")[^"]+', download, 2),
        (r'(?<=class="release" href=")[^"]+', notes, 1),
        (r'(?<=<span>)v[0-9]+\.[0-9]+\.[0-9]+(?=</span>)', tag, 1),
        (r'(?<=<span>)[0-9]+(?:\.[0-9]+)? MB(?=</span>)', f"{size / 1_000_000:.1f} MB", 1),
    ]
    for pattern, value, expected in replacements:
        html, count = re.subn(pattern, value, html)
        if count != expected:
            raise ValueError(f"Expected {expected} matches for {pattern}, found {count}")
    return html


if __name__ == "__main__":
    request = Request(f"https://api.github.com/repos/{REPOSITORY}/releases/latest")
    if token := os.getenv("GH_TOKEN"):
        request.add_header("Authorization", f"Bearer {token}")
    try:
        with urlopen(request, timeout=30) as response:
            latest = json.load(response)
    except HTTPError as error:
        if error.code != 404:
            raise
        latest = None
    index = Path(__file__).with_name("public") / "index.html"
    index.write_text(render(index.read_text(encoding="utf-8"), latest), encoding="utf-8")
    if latest is not None and (output := os.getenv("GITHUB_OUTPUT")):
        with open(output, "a", encoding="utf-8") as stream:
            print(f"tag={latest['tag_name']}", file=stream)
