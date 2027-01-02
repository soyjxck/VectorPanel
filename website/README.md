# VectorPanel website

Open [public/index.html](public/index.html) in a browser to preview the site. All assets are bundled. No build step is required. [Compare both themes](mockups.html) at desktop and phone sizes.

The site follows the system theme until a visitor chooses one in the header. Use `?theme=dark` or `?theme=light` to preview a theme without changing the saved choice.

The tour shows Liquid Glass, the default app style. When refreshing the screenshots, use the matching dark and light captures from `target/ui-smoke/` and `target/ui-smoke/light/`. Selecting Classic before a smoke run sends its captures to the `classic/` subfolder.

## Overlay demo

Open [the demo](public/index.html#overlay) and select **Play demo** or use the controls directly. The guided sequence starts replay, starts a recording, saves a clip and stops recording while replay continues. **Reset demo** clears the session. Alt+Z works while focus is inside the demo if the browser receives the shortcut.

The demo uses a generated racing still and simulated statistics. It has no screen, audio or hardware access. **View full menu** shows the app’s actual menu from the `MenuHome` smoke test in the current theme. Refresh both screenshots if the desktop menu changes.

## Publish on GitHub Pages

1. In [Settings → Pages](https://github.com/soyjxck/vectorpanel/settings/pages), set **Build and deployment → Source** to **GitHub Actions**.
2. Push the site and [workflow](../.github/workflows/pages.yml) to `main`. GitHub publishes only `website/public/`.
3. When the [deployment](https://github.com/soyjxck/vectorpanel/actions/workflows/pages.yml) succeeds, open [soyjxck.github.io/vectorpanel/](https://soyjxck.github.io/vectorpanel/).

Publishing a stable release, turning a prerelease into a stable one, or unpublishing or deleting a stable release redeploys the site. So does pushing changes to the public site, its Python scripts or the workflow on `main`. The `github-pages` environment allows the `main` branch and `v*.*.*` tags.

Each deployment uses the website from `main`. It checks [the latest stable release](https://github.com/soyjxck/vectorpanel/releases/latest), refreshes the version, download links and ZIP size, then rebuilds the game search and counts from that release’s tag. This keeps unreleased games out of the public list. If the Windows ZIP is missing, upload it and rerun **Actions → Deploy VectorPanel website → Run workflow** on `main`.

If the last stable release is removed, both buttons link to the releases page. The site hides the version and ZIP size and keeps the checked-in game catalogue. Run `python -m unittest discover -s website` to check both paths locally.

## Refresh the local preview

Run `python website/update_release.py` from the repository root for the latest Windows download. Run `python website/generate-games.py` to use the current checkout’s game data. Both commands update files under `website/public/`. If the editable game mappings change format, update [the generator](generate-games.py) to match before publishing.
