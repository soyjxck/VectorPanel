# Game camera controls

Choose a game under **Capture → Game cameras** or **Overlay → Settings → Game cameras**. Camera controls work independently of recording and instant replay. Check your capture source before taking a photo.

## Skyrim Special Edition, Fallout 3 and Fallout New Vegas

These single-player PC games provide their own [free camera](https://geckwiki.com/index.php?title=ToggleFlyCam). Make a separate save first. Using console commands can affect achievements.

1. Switch to third person. Open the game console with the key below Escape and type `tfc` for fly mode or `tfc 1` to freeze the action as well. If the game does not accept pasted text, type the command directly.
2. Close the console, frame the shot and take a photo. To return to your character, enter `tfc` again.
3. Optionally use **Save preset beside game** to create `vpPhoto.txt` beside the chosen executable. This is a plain text file of game commands. VectorPanel shows the contents before saving and leaves existing files alone. Type `bat vpPhoto` in the game console to toggle the preset. Start with the regular camera and HUD active. Repeat the same command to return. Remove the text file to uninstall the preset.

**Toggle the game HUD too** includes `tm`. It can hide the console text. If necessary, open the console and type `tm` again while the text is hidden.

## X-Plane 12

1. Load a flight in X-Plane 12.1.1 or later. Use the 3D cockpit, pause head tracking and choose **Connect to X-Plane**. The [local Web API](https://developer.x-plane.com/article/x-plane-web-api/) must be available on port 8086.
2. Adjust the pilot’s head position in metres, yaw, pitch, roll and field of view in degrees. **Apply camera** sends the changed values to the simulator and reads back the view. The controls affect the cockpit viewpoint only.
3. **Refresh** discards edits. If the simulator or aircraft changes, disconnect and reconnect. After an error, refresh to check whether the simulator applied any changes.
4. Choose **Restore camera** before disconnecting to request the starting view. The simulator can retain field of view changes.

X-Plane and League support three **Camera bookmarks** per connection. **Save** remembers the draft. **Recall** loads it into the editor. Press **Apply camera** to move the camera. Disconnecting clears bookmarks.

## League of Legends

Start a saved League replay to use these controls.

### Enable the game’s local Replay API

1. Find `Config\game.cfg` in your League of Legends installation. The default location is `C:\Riot Games\League of Legends\Config\game.cfg`.
2. Under the existing `[General]` section, add `EnableReplayApi=1` or change its current value to `1`. Save the file and reopen your replay. See [Riot’s Replay API setup](https://developer.riotgames.com/docs/lol#game-client-api_replay-api).
3. Once the replay has loaded, open **Game cameras**, select **League of Legends** and choose **Connect to replay**. This reads the playback state and remembers the starting camera for this connection.

VectorPanel leaves the game configuration alone. To disable the API later, revert the setting yourself and restart the replay.

## Frame a shot

- **Pause** the replay for precise framing. Click **Refresh** after changing the camera or playback in the game. The time and camera mode shown are from the last read.
- Select **FPS camera** and click **Apply camera**. If the game keeps the previous mode, choose **FPS Camera** in the replay viewer’s camera menu and click **Refresh**. [Riot’s League Director guide](https://github.com/RiotGames/leaguedirector) explains the in-game controls.
- Drag the field of view slider or type a value. Drag or click the X, Y and Z fields to set position and rotation. **Apply camera** sends edited properties and checks what the game reports back. **Discard edits** returns to the last read without contacting the game.
- **Restore camera** requests the mode, field of view, position and rotation saved at connection. The replay may move the camera again if it is following the action. **Resume** playback separately.
- **Disconnect** forgets the saved camera and leaves the game as it is. Restore first if you want the starting view back. If you open a different replay, disconnect and connect again.

## Privacy and troubleshooting

The controls contact only Riot’s local HTTPS endpoints under `https://127.0.0.1:2999/replay/` when you request an action. They use [Riot’s game certificate](https://static.developer.riotgames.com/docs/lol/riotgames.pem) without installing it in Windows. They keep camera values and a replay process identifier in memory only. A failed check after submitting a change can mean the game already applied it. Check the replay and refresh before retrying.

VectorPanel isn't endorsed by Riot Games and doesn't reflect the views or opinions of Riot Games or anyone officially involved in producing or managing Riot Games properties. Riot Games and all associated properties are trademarks or registered trademarks of Riot Games, Inc.
