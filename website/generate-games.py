"""Run python website/generate-games.py to refresh the public title list."""

import argparse
import gzip
import json
import re
from pathlib import Path

SITE = Path(__file__).resolve().parent
ROOT = SITE.parent


def editable_ids(root):
    # game_settings::supports checks location(), which falls back to unreal::game().
    settings = (root / "src/game_settings.rs").read_text(encoding="utf-8")
    unreal = (root / "src/game_settings/unreal.rs").read_text(encoding="utf-8")
    cases = settings.split("fn location(", 1)[1].split("\n}", 1)[0]
    table = unreal.split("const GAMES:", 1)[1].split("\n];", 1)[0]
    direct = re.findall(r'^\s*"([^"]+)"\s*=>', cases, re.MULTILINE)
    engine = re.findall(r'^\s*id:\s*"([^"]+)"', table, re.MULTILINE)
    if (
        "_ => unreal::game(id)?.location" not in cases
        or len(direct) + 1 != cases.count("=>")
        or len(engine) != table.count("Game {")
        or not engine
    ):
        raise ValueError("Review the changed game_settings mappings before regenerating.")
    return set(direct + engine)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT, help="VectorPanel source checkout")
    root = parser.parse_args().source
    with gzip.open(root / "assets/game-settings.json.gz", "rt", encoding="utf-8") as source:
        games = json.load(source)["games"]
    editable = editable_ids(root)
    if not games or editable.difference(game["id"] for game in games):
        raise ValueError("The app catalogue and editable games are out of sync.")
    games.sort(key=lambda game: game["title"].casefold().replace("’", "'"))
    rows = [
        json.dumps({"title": game["title"], "editable": game["id"] in editable}, ensure_ascii=False)
        for game in games
    ]
    script = "window.vectorPanelGames = [\n  " + ",\n  ".join(rows) + "\n];\n"
    index = SITE / "public/index.html"
    html = index.read_text(encoding="utf-8")
    for name, count in (("game-count", len(games)), ("editable-count", len(editable))):
        html, matches = re.subn(rf'(?<=<span id="{name}">)\d+(?=</span>)', str(count), html)
        if matches != 1:
            raise ValueError(f"Expected one {name} in index.html")
    index.write_text(html, encoding="utf-8")
    (SITE / "public/assets/games.js").write_bytes(script.encode("utf-8"))
    print(f"Exported {len(rows)} games ({len(editable)} editable).")


if __name__ == "__main__":
    main()
