# Game highlights

In **Capture → Highlights**, choose a save delay of 2, 4, 6 or 8 seconds. Start **Instant Replay** separately. **Mark moment** works with any game once replay is ready. Automatic triggers are off by default.

The replay always uses your selected capture source, audio and folder. Check that the source is showing the game you want. A trigger can save anything visible or audible in that source. Nearby events share one save. **Cancel**, changing highlight preferences or stopping replay cancels a pending save.

## Counter-Strike 2 and Dota 2

1. Turn on **Save highlights automatically** under the game and choose the events you want.
2. In Steam, open the game's **Manage → Browse local files**. Under **Game State Integration**, click **Choose cfg folder…** in VectorPanel. Select the matching folder in the table.
3. Check the destination and click **Create file**. VectorPanel creates one new config named `gamestate_integration_vectorpanel.cfg`. It refuses to replace any existing file. Keep this file private.
4. For Dota 2, add `-gamestateintegration` to **Steam → Properties → General → Launch Options** without removing your other options. [Valve explains the requirement and possible performance cost](https://store.steampowered.com/news/posts/?appids=570&enddate=1648162911&feed=steam_community_announcements).
5. Restart the game. With replay ready, join a live match and look for **Watching match** in Highlights.

| Game | Select this folder | Config location | Local port |
| --- | --- | --- | --- |
| [Counter-Strike 2](https://github.com/antonpup/CounterStrike2GSI#how-to-use) | `game\csgo\cfg` | Directly in `cfg` | 39173 |
| [Dota 2](https://github.com/antonpup/Dota2GSI#how-to-use) | `game\dota\cfg` | In `cfg\gamestate_integration`, created if needed | 39174 |

**Counter-Strike 2** can save kills, headshot kills, assists and each kill from the second onward in a round. Clear **Kills** to limit saves to selected special events. VectorPanel requires live play, a living CT or T, and a player Steam ID matching the game's local ID. Warmup, spectating other players and posthumous kills are skipped. A round-ending event can be missed if the round counter changes before the game reports the kill.

**Dota 2** can save hero kills and assists. It requires a single local player on Radiant or Dire in an active, unpaused match with a nonzero match ID. Observer rosters and custom games are skipped.

Both games report snapshots. The first snapshot, a new player, a different round or match, and a gap of more than four seconds establish a fresh baseline. Only increases in live counters can trigger a save. Events during a gap may be missed.

## Local data and troubleshooting

The game sends match and player information, including Steam IDs, over HTTP to `127.0.0.1`. Each game config contains its own randomly generated token. VectorPanel stores only its hash in `highlights.json` and keeps game snapshots in memory. The listener runs only for a paired, enabled game with an event selected during replay. The **game** can continue sending requests while VectorPanel is off. Another process on this PC could listen on that port.

- **Waiting for game** — Check the folder and restart the game. Check Dota's launch option.
- **Port unavailable** — Close any other process using the listed port, then click **Retry**.
- **Check pairing token** — Move the old VectorPanel config outside the game folder, create a fresh one and restart the game. This also repairs pairing after a settings reset.
- To stop game updates entirely, remove the VectorPanel config and restart the game. Remove Dota's launch option if no other integration needs it.

## League of Legends

Choose champion kills, assists, multikills, your deaths or objectives you secure. Objective clips require the finishing blow on a dragon, Baron, Herald, turret or inhibitor. League needs no config file. VectorPanel checks the local [Live Client Data API](https://developer.riotgames.com/docs/lol#game-client-api_live-client-data-api) during replay. It skips prior events and ambiguous player names.

## World of Warcraft and Elite Dangerous

In **Capture → Highlights**, open the section for your game, select the local folder, choose events and enable **Auto-save highlights**. Each reader is independent. Only use a reader when the selected capture source is the one you want to save. These readers can trigger on background games too.

- **World of Warcraft** — Start combat logging with `/combatlog` in game and select that version's `Logs` folder. VectorPanel reads the newest `WoWCombatLog.txt` or `WoWCombatLog-*.txt`. Choose boss kills, wipes and completed keystones. Boss events cover the group. Abandoned keys are ignored. See the [combat log event reference](https://wowcoach.gg/docs/combat-log/metadata-events).
- **Elite Dangerous** — Choose the journal folder, normally `Saved Games\Frontier Developments\Elite Dangerous`. VectorPanel follows the newest `Journal.*.log`. Choose PvP kills, promotions, bounties and deaths. See the [Frontier Player Journal manual](https://hosting.zaonce.net/community/journal/v18/Journal_Manual_v18.pdf).

Both readers start at the end of the file. Switching files, truncation or falling behind resets the reader, so events during a gap may be missed. Existing history is skipped. The app keeps the chosen folder and event options locally. It does not edit the logs. Turn off **Auto-save highlights** to stop reading or choose **Forget** to also clear the folder and reset event choices.

## Game log

Open **Capture → Highlights → Game log**. Choose one of the two modes, select a local UTF-8 `.log` or `.txt` file, and click **Enable log highlights**. Once Instant Replay is ready, **Watching new lines** confirms that the reader can access the file. Check the selected recording source first. The log can trigger a save even when another game has focus.

- **Minecraft Java** — Enter your exact player name, select **Player kills** or **Advancements** and choose `%APPDATA%\.minecraft\logs\latest.log` or the corresponding file for your launcher instance. The preset matches English system messages for advancements, goals, challenges, and other players slain or shot by you. It skips ordinary player chat. Custom server formats, hidden announcements, other languages and different [death messages](https://minecraft.wiki/w/Death_messages) can cause missed events.
- **Custom text** — Enter a distinctive, case-sensitive phrase of 3–100 characters from the game's event lines. For example, use `Round victory` if that phrase appears after a win. Any matching line can trigger a replay, including chat.

VectorPanel starts at the end of the file, checks twice a second and processes only newly completed lines. It skips lines longer than 4,096 bytes and resumes at the end after a rotation, a read failure, a gap over two seconds or a burst over 64 KiB. These limits can cause missed highlights. The reader keeps log content in memory and saves the file path and matching settings in `highlights.json`.

Choose **Disable log highlights** to stop watching or edit the rule. **Forget log** clears the saved rule and path.
