from pathlib import Path
import unittest

from update_release import RELEASES, render


class WindowsDownload(unittest.TestCase):
    page = (Path(__file__).parent / "public" / "index.html").read_text(encoding="utf-8")

    def test_removed_last_release_drops_stale_links_and_size(self):
        html = render(self.page, None)
        self.assertNotIn(f"{RELEASES}/", html)
        self.assertNotIn(" MB</span>", html)
        self.assertNotIn("Download for Windows", html)
        self.assertEqual(html.count("View releases"), 2)

    def test_both_links_follow_the_latest_stable_asset(self):
        tag = "v9.8.7"
        name = "VectorPanel-9.8.7-windows-x64.zip"
        url = f"{RELEASES}/download/{tag}/{name}"
        release = {
            "tag_name": tag, "draft": False, "prerelease": False,
            "html_url": f"{RELEASES}/tag/{tag}",
            "assets": [{"name": name, "browser_download_url": url,
                        "state": "uploaded", "size": 10200000}],
        }
        html = render(self.page, release)
        self.assertEqual(html.count(url), 2)
        self.assertIn("<span>10.2 MB</span>", html)
        self.assertEqual(render(html, release), html)
        for change in [{"prerelease": True}, {"draft": True}, {"assets": []}]:
            with self.assertRaises(ValueError):
                render(self.page, {**release, **change})
