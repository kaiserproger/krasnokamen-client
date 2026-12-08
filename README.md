<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/kaiserproger/krasnokamen/main/docs/brand/krasnokamen-logo-on-dark.svg">
    <img src="https://raw.githubusercontent.com/kaiserproger/krasnokamen/main/docs/brand/krasnokamen-logo-on-light.svg" alt="Krasnokamen" width="420">
  </picture>
</p>

<h1 align="center">Krasnokamen native client</h1>

<p align="center">
  <b>An engine for large Minecraft-compatible simulations.</b><br>
  Native Rust client and launcher for Krasnokamen servers and singleplayer
</p>

<p align="center">
  <sub><b>Krasnokamen 1.0.0-rc.5 «Pauline»</b> · formerly Solaris (<a href="https://github.com/kaiserproger/krasnokamen/blob/main/docs/brand/README.md#formerly-solaris">why the name changed</a>)</sub>
</p>

A Rust/wgpu client for Minecraft Java Edition **26.3**, with a small launcher that sets everything up for you. This is an **offline/test-identity preview**: there is no Microsoft login yet and it is not full vanilla parity. It is built to play on Krasnokamen servers.

## Install and play

1. Download the archive for your system from the project's Releases page:
   - Linux x86_64: `krasnokamen-client-<version>-linux-x86_64.tar.gz`
   - Windows x86_64: `krasnokamen-client-<version>-windows-x86_64.zip`
   - macOS Apple Silicon: `krasnokamen-client-<version>-macos-aarch64.zip` (when listed for the release)
2. Unpack it anywhere. On Linux and Windows, keep `krasnokamen-launcher` and `krasnokamen-client` in the same folder. On macOS, keep the complete `Krasnokamen.app` bundle intact.
3. Run the launcher: `./krasnokamen-launcher` (Linux), double-click `krasnokamen-launcher.exe` (Windows), or open `Krasnokamen.app` (macOS).
   Linux desktop entry (optional): `./install-desktop.sh` adds "Krasnokamen Launcher" to your application menu; `./install-desktop.sh --uninstall` removes it.
   The macOS bundle is ad-hoc signed, not notarized. At first launch, Control-click **Krasnokamen.app**, choose **Open**, then confirm **Open**. Alternatively, after verifying the download, run `xattr -dr com.apple.quarantine /path/to/Krasnokamen.app`.
4. Use **Profiles** to choose or edit an **offline username** and **Servers** to choose a server (the **Krasnokamen test** server is pre-filled), then press **Play**.
5. **First run only:** the launcher downloads about **480 MB** and unpacks about **1 GB** into your data folder (see below), with a progress bar and a log. Later launches go straight into the game without touching the network. No Java is needed to play on a server.

The download is not bundled with the launcher: no Mojang files are ever shipped in this project's releases or repository. On first run your machine fetches them itself:

| What | From | Size |
|---|---|---|
| Minecraft 26.3 client jar (textures, models, fonts, lang) | Mojang (`piston-meta.mojang.com`, SHA-1 verified) | ~40 MB |
| Game assets (sounds, languages) | Mojang (`resources.download.minecraft.net`, SHA-1 verified) | ~440 MB |
| Krasnokamen data tables (block/item facts, collision shapes) | Krasnokamen static server (SHA-256 **pinned inside the launcher**) | ~1 MB |
| Singleplayer server data (registries, tags, loot tables, worldgen, reports): first singleplayer Play only | Krasnokamen static server (SHA-256 **pinned inside the launcher**) | ~3 MB |

Downloads are parallel, resumable (an interrupted run continues from the partial files) and every file is hash-checked. If anything is damaged use **Settings → Advanced → Verify / repair game files**.

### Launcher appearance

The native launcher opens at 820×530 logical pixels, resizes down to 640×460, and remembers its normal window size. Home keeps server/profile editing in compact dialogs rather than permanent forms.

**Settings → Appearance → Themes** contains 40 coordinated palettes with real interface miniatures, search, Dark/Light/Colorful filters and favorites. Click a preview or its name to apply it immediately; the choice is saved in `launcher.json`. Graphite is the default warm-accent dark theme. Custom themes support validated colors, editing, reset, deletion and JSON import/export (export never overwrites an existing file).

**Appearance → Background & motion** enables an optional landscape banner, accepts a local PNG, and offers reduced motion. The bundled default is an original Krasnokamen illustration, not a Minecraft screenshot. Images and settings stay local; no image service or sign-in is required.

**Profiles → Local skin PNG** previews a 64×64/64×32 skin (or an integer HD multiple) with its hat layer. Without a selected file, the launcher uses the installed Steve texture when present, otherwise a clearly labeled original Krasnokamen avatar. This is a launcher preview only: it does not change the skin used by an offline server. See [launcher verification and remaining acceptance gates](docs/LAUNCHER_REDESIGN.md).

### Connect to the Krasnokamen test server

The launcher ships with a server entry `Krasnokamen test` = `135.106.208.217:25565` (Minecraft Java 26.3, offline mode). Select it, choose a username (3–16 Latin letters, digits or `_`, as vanilla offline names) and press PLAY. Use **+ Add server** to add others (`host` or `host:port`).

Without the launcher: `krasnokamen-client --server 135.106.208.217:25565 --username YourName`.

### Singleplayer

**Singleplayer** on the title screen lists your worlds (`worlds/<name>` in the data folder) with last-played time and size; **Create New World** takes a name, an optional seed (blank = random, text is hashed like vanilla), game mode (survival/creative) and difficulty. **Play Selected World** starts the bundled Krasnokamen server (`krasnokamen`, next to the client or in `servers/`) on a free loopback port, joins it as the title screen's username and makes that player the operator. **Delete** asks for confirmation, **Open Folder** opens `worlds/`. In game, the pause menu's **Save & Quit to Title** stops the server gracefully so the world is saved.

The first Play installs the server's content cache (Minecraft 26.3 registries, tags, loot tables, worldgen data and reports, ~3 MB). The client asks `krasnokamen-launcher --singleplayer-runtime` (next to the client) to download it once from the Krasnokamen static server, SHA-256 pinned inside the launcher like the data tables. No Java runtime or Minecraft server jar is involved, and a server-only player never downloads it. The server binds an OS-assigned loopback port and the client reads the real port from its `is listening` line. If stopping the server fails or has to be killed, the error screen shows the end of its log ("world may not be fully saved"). Each world's server log is `worlds/<name>/logs/server.log`; if the server dies, the error screen shows the end of that log. Mode and difficulty are applied once with ordinary operator commands on the first join; later changes are yours via `/gamemode` and `/difficulty`. The bundled plugin pack is loaded without `krasnokamen-auth` (offline, local operator).

World startup follows the server's pushed log/progress and listening signal,
not a three-minute deadline. A slow first start remains cancellable; a server
that exits reports its log tail instead of asking you to press Play again.

World startup follows the server's pushed log/progress and listening signal,
not a three-minute deadline. A slow first start remains cancellable; a server
that exits reports its log tail instead of asking you to press Play again.

### Server dialogs

The client renders vanilla 26.1.2 server-driven dialogs (`show_dialog`/`clear_dialog`): `notice`, `confirmation` and `multi_action` with plain-message bodies and `text`, `number_range`, `boolean` and `single_option` inputs. Buttons answer with `custom_click_action` (`dynamic/custom` and `custom` actions carry the typed input values; `run_command` actions send the templated command). Plain-message text is centered line by line like vanilla; hovering a styled run shows its `hover_event` tooltip, and clicking a run with a `click_event` runs it like a button action (`custom` with its typed payload, `run_command`; other kinds are reported, not executed) followed by the dialog's `after_action`. `after_action`, `can_close_with_escape` and Escape-as-cancel follow vanilla. Not rendered: `server_links`/`dialog_list`, item bodies, button and title tooltips and vanilla's "custom screen" warning button. The server side is documented in the Krasnokamen repo (`docs/DIALOGS.md`).

### Far terrain
The render-distance setting ranges from 2 to 32 chunks in both the launcher
and in-game Video options. A multiplayer server can impose a lower view
distance; its operator must configure `server.view_distance = 32` to allow
the full setting.

Loaded terrain and far tiles share the same haze. In clear Overworld air,
Medium and High move their shared render-distance fade out to the far-terrain
reach allowed by the server, so distant ridges can remain visible. Biome and
weather fog still limit sight, and Low keeps the vanilla-distance fade. A
column's far tile stays visible until every non-empty section of the column has
a mesh that has finished fading in, avoiding gaps during loading. Far colours
are block texture averages seen over black (translucent water and cutout leaves read
darker from afar) times the biome's grass, foliage or water tint.

On Krasnokamen servers with `[lod]` enabled the client draws a coarse heightfield of the overworld beyond the render distance, fading into the sky. `far_terrain` in `client-settings.json` sets its reach in blocks (2048 by default, 1024 with the Low graphics preset, 0 turns it off; the server caps it). It is built from received chunks, stored server chunks and the server's terrain generator. Each column shows its top surface block, one with collision or holding a fluid; flowers, grass and thin snow are not ground (a snowy block reads as snow, kelp and seagrass as water). With `share_terrain_keys` the server sends its generation program for local generation; singleplayer always enables this. Hardware adapters can generate on the GPU; software adapters use the background CPU generator instead of putting expensive compute on the frame queue. An unconfigured software adapter starts at 4 near chunks and 256 far blocks. Valid saved choices take precedence; automatic defaults are not saved as user choices, even when another option is changed. Tiles are cached under `far-terrain/`. `KRASNOKAMEN_CLIENT_FAR_TERRAIN=<blocks>` overrides the setting; `KRASNOKAMEN_CLIENT_FAR_GPU=0` forces CPU generation.

## System requirements

- 64-bit Linux (glibc 2.35 or newer, e.g. Ubuntu 22.04+), Windows 10/11 x86_64, or macOS 11+ on Apple Silicon.
- A GPU and driver with **Vulkan 1.1+** on Linux/Windows (Intel, AMD or NVIDIA; software Vulkan via Mesa `lavapipe` also works but slowly), or Metal support on macOS. The launcher uses OpenGL 3.3 on Linux/Windows and the system graphics stack on macOS.
- ~1.5 GB free disk and working audio output (ALSA/PulseAudio/PipeWire on Linux; Core Audio on macOS). The qualified singleplayer memory envelope is below; a lower-RAM minimum has not been established.
- Internet access on first run.

### Measured weak singleplayer envelope

Owner-host simulation, 2026-11-07: client **and** local server together on four
logical CPUs (`0-3`), shared **8 GiB memory cap**, 1280×720 Vulkan lavapipe,
fresh seed 42, installed 26.3 content, Low preset. Quiet `mem-run -x` runs:

| | RC5 defaults | Software-adapter defaults |
|---|---:|---:|
| Play → presented world, loading closed | 17.87 s | 11.38 s |
| Play → ordinary look input observed | 18.17 s | 11.52 s |
| Combined cgroup peak | 2.87 GiB | 2.37 GiB |
| Near chunks / far blocks | 8 / 1024 | 4 / 256 |

Receipts: core harness `.analysis/validation/20261107T125724-native-sp-weak-hardware-1ev8zgzc/result.json`
and `20261107T125848-native-sp-weak-hardware-jd4y97cu/result.json`;
their `singleplayer/scenario.json` contains timings/RSS and screenshots contain
actual-window GPU/device evidence. The latter used the automatic defaults with
no settings-file or far-distance override; no settings file was written.

Software rendering is a functional fallback, not a smooth-framerate
recommendation: the final captured frame interval was 124 ms, not a sustained
FPS benchmark. These process-budget measurements do not qualify a particular
integrated GPU, a physical-machine RAM minimum, or content-download time.

## Where things live

The data folder is `$XDG_DATA_HOME/krasnokamen-client` (default `~/.local/share/krasnokamen-client`) on Linux, `%APPDATA%\krasnokamen-client` on Windows, and `~/Library/Application Support/krasnokamen-client` on macOS; **Settings → General → Open data folder** shows it. Override with `krasnokamen-launcher --data-dir DIR` or `krasnokamen-client --data-dir DIR`. Direct launches keep in-game Options and the saved multiplayer list in that root, not beside the installed executable. The explicit `KRASNOKAMEN_CLIENT_SETTINGS` environment override still selects a different settings file.

```
facts/ data/vanilla/                  Krasnokamen data tables (entity metadata and models ship inside the client)
resources/assets/                     textures/models/fonts unpacked from your client.jar
resources/.resources.json             marker: which client.jar produced the pack (rebuilt when it differs)
assets/asset-index.json, objects/     Mojang asset index and sound/language objects
mojang/versions/26.3/               official version json and client.jar
servers/content/26.3/               singleplayer only: server content cache, installed on its first Play
servers/                              singleplayer: plugin copy, optional krasnokamen
worlds/<name>/                        singleplayer worlds (world data, server.toml, ops.json, logs/server.log)
far-terrain/<server>/overworld/       far terrain tiles (heights and colours) per server
launcher.json                        launcher profiles and saved connections
client-settings.json  servers.json   in-game Options and the client's multiplayer list
artifacts/yyyy-MM-dd_HH.mm.ss.png     F2 screenshots (suffix _1, _2, … on collisions)
logs/launcher.log                     everything the launcher and the client printed
```

The resource pack is extracted whole from the official `client.jar`, never merged into an older tree, and carries `.resources.json` with that jar's measured SHA-1 plus the asset count and a digest of each asset's path, CRC-32 and size. A pack whose marker does not name the current jar is rebuilt on the next launch, so assets a release adds (`models/block/template_sign_*`, `textures/entity/cushion/*`, `textures/entity/sulfur_cube/*`) can never be missing after an upgrade. Developers can rebuild the repository's own pack for tests with `python3 tools/resources.py build --jar <client.jar>` (`check --models` verifies every embedded entity model's texture).

Render distance and fullscreen in the launcher's Settings use the same `client-settings.json` as the in-game Options screen. Launcher editing is disabled while installation or the launched game is active; use in-game Options while playing. Each launch reads the current persisted fullscreen value, and launcher edits refuse to overwrite corrupt or unreadable game settings with defaults. This does not coordinate independently started clients or multiple launcher instances.

In Multiplayer, select a saved row, then use **Join Server**, **Edit**, or **Delete**. Delete asks for confirmation; Edit and confirmed Delete rewrite the local `servers.json`. F2 reports screenshot success or failure in chat; it never replaces an earlier capture. Creative tabs and recipe controls adapt to the logical GUI width; on narrow windows the open recipe book temporarily covers the container, and its book button returns to the slots.

In an inventory, an initial press on an item picks it up; releasing that
gesture over another slot keeps it on the cursor. Click the destination slot
to place it. A drag that begins with an already-carried stack can still
distribute items over multiple slots.

Hold **Tab** while playing to show the server's listed online players and its
player-list header/footer; release it to hide the list. In chat, **Tab** completes
commands from the server's advertised command tree and requests server-provided
argument suggestions. Repeated Tab cycles completions; **Shift+Tab** cycles
backwards. Completions are cleared when disconnecting from a server.

## Troubleshooting

- **No window / "Failed to create wgpu adapter" / black window.** The client needs Vulkan on Linux/Windows and uses Metal on macOS. Check `vulkaninfo --summary` on Linux; install your GPU's Vulkan driver (Linux: `mesa-vulkan-drivers`, or NVIDIA's proprietary driver). On Windows update the GPU driver. `WGPU_BACKEND=gl` selects the OpenGL fallback if Vulkan is broken. Set it in your shell, then start the launcher from that shell.
- **Launcher window does not open or is garbled.** It needs OpenGL 3.3 on Linux/Windows (`LIBGL_ALWAYS_SOFTWARE=1 ./krasnokamen-launcher` forces Mesa software rendering). Check `glxinfo -B`.
- **Wayland vs X11 (Linux).** Both work. If a window is missing, scaled wrongly or has no input under Wayland, force X11 with `WAYLAND_DISPLAY= WINIT_UNIX_BACKEND=x11 ./krasnokamen-launcher`; to force Wayland unset `DISPLAY`. The game inherits the launcher's environment.
- **macOS says Krasnokamen.app cannot be opened.** The app is ad-hoc signed but not notarized. Control-click it, choose **Open**, and confirm; or run `xattr -dr com.apple.quarantine /path/to/Krasnokamen.app` after verifying the download.
- **Download fails / stalls.** Press PLAY again: it resumes. Behind a proxy set `HTTPS_PROXY`/`HTTP_PROXY` (also used for the Krasnokamen data download over plain HTTP). **Verify / repair** re-checks every file. The full log is in the Logs tab and `logs/launcher.log`.
- **"refusing content bundle … does not match the hash pinned in this launcher".** The Krasnokamen data on the server changed after this launcher was built. Download the newest launcher release. The launcher never installs a bundle it was not built to trust.
- **Singleplayer's first Play fails while downloading the server data.** Only singleplayer needs it (multiplayer never does): the client runs `krasnokamen-launcher --singleplayer-runtime` from beside itself, which downloads from the content manifest in **Settings → Advanced** (`launcher.json`) and logs to `logs/launcher.log`. Set `KRASNOKAMEN_LAUNCHER_BIN` if the launcher is not next to the client.
- **Singleplayer starts slowly.** The loading screen shows the local server's startup progress. Startup waits for its actual readiness or failure, not a fixed 180-second deadline; Cancel still stops it. “Preparing terrain and light” closes only after nearby terrain/light and a completed GPU frame are ready.
- **Windows SmartScreen warns about an unsigned app.** The preview is unsigned: "More info → Run anyway".
- **`Client exited with …`.** See the Logs tab; the client's output is prefixed `[client]`.
- **Start fresh.** Quit everything and delete the data folder.

## Command line

```
krasnokamen-launcher                                  open the window
krasnokamen-launcher --headless-bootstrap [--force] [--play]
                 [--data-dir DIR] [--manifest URL] [--server HOST[:PORT]] [--username NAME]
krasnokamen-client [--server HOST[:PORT]] [--username NAME] [--width W --height H] [--fullscreen] [--data-dir DIR]
krasnokamen-client --help
```

`--headless-bootstrap` does the whole first-run install without a window (CI, servers; `--play` then starts the game and waits). `--autoplay` / `--tab settings|logs` are window-mode helpers for testing.

On Windows both executables use the GUI subsystem: desktop launches do not
create a console window. When started from a terminal, they attach to its
existing console before printing help, `setup`/bootstrap output or errors;
redirected stdout/stderr remain available to scripts and the launcher's
`logs/launcher.log`. No new console is allocated. In an interactive `cmd.exe`,
use `start "" /wait krasnokamen-client.exe setup ...` (or the launcher command)
when the shell must wait for the GUI-subsystem process to finish.

Check the shipped executables' subsystem on Linux or Windows with
`python3 packaging/check-windows-subsystem.py PATH/krasnokamen-client.exe PATH/krasnokamen-launcher.exe`.
This checks the PE headers, not console attachment or window behavior on Windows.

## Building from source

```sh
cargo build --release          # builds krasnokamen-client and krasnokamen-launcher into target/release/
```

`rust-toolchain.toml` pins Rust 1.95.0. The client links ALSA on Linux and Core Audio on macOS; the launcher uses wgpu with Vulkan/X11/Wayland on Linux, Direct3D 12 or Vulkan on Windows, and Metal on macOS. On the shared dev host the build is wrapped as described in [PLAYING.md](PLAYING.md).

CI (`.github/workflows/release.yml`) builds Linux and Windows archives plus an ad-hoc-signed Apple Silicon `Krasnokamen.app` zip on every `v*` tag, attaches checksums, and asserts that no `.jar` or `assets/` directory is in the package.

Windows process-loopback audio uses the pinned `windows` / `windows-core`
0.58 `PROPVARIANT` wrapper: initialize its raw representation, then wrap it
without running `PropVariantClear` on the borrowed activation parameters.
Both GNU and MSVC use this API. `cargo check --target x86_64-pc-windows-gnu
--workspace --all-targets --locked` compile-checks the Windows-only paths;
it does not verify desktop capture or audio on a Windows device.

### Tests

```sh
python3 tools/resources.py build --jar <26.3 client.jar> --models   # once per worktree: dist/ is ignored
cargo test --locked -p krasnokamen-client --lib
```

The model tests check every shipped rig's texture against that pack and fail with this command when it is absent; `KRASNOKAMEN_CLIENT_NO_PACK=1` is the explicit opt-out where no client jar exists. `python3 tools/resources.py check --models` verifies a pack without running the suite.

### Publishing the data bundles

The launcher installs two bundles, each pinned by name and SHA-256 in `launcher/src/pins.rs`: the facts bundle on every install and the content bundle on the first singleplayer Play. Each script merges its entry into `target/publish/solaris-content.json`, keeping the other entries; `publish_content.sh` takes the release from `GAME_VERSION` in `launcher/src/paths.rs`:

```sh
tools/publish_facts.sh <rev>      # builds target/publish/solaris-facts-26.3-r<rev>.tar.zst + solaris-content.json
CONTENT=<cache> KRASNOKAMEN_V2=<krasnokamen> tools/publish_content.sh <rev>
                                  # target/publish/solaris-content-26.3-r<rev>.tar.zst
```

The bundle and manifest names keep their published `solaris-` prefix: released launchers pin and look them up by these names.

Upload the archive(s) and `solaris-content.json` to `http://135.106.208.217:8080/static/`, then set `FACTS_*`/`CONTENT_*` in `launcher/src/pins.rs` to the printed values and release a new launcher. The facts bundle holds only pure data tables (block/item/interaction facts, collision shapes, registry and item-default reports). The content bundle is the complete cache `krasnokamen content import` derives (`version.json`, `data/`, `reports/`, e.g. the Krasnokamen checkout's `data/vanilla`); the script runs `krasnokamen content verify` on it before packing. Textures, models, fonts and sounds are never published (they come from Mojang's own servers to the user's machine), and entity models/metadata are Krasnokamen-authored data inside the client binary.

### Developer content setup (no launcher)

```sh
./target/release/krasnokamen-client setup --from-dist ./dist --assets "$HOME/.local/share/PrismLauncher/assets"
./target/release/krasnokamen-client
```

`setup` installs an existing locally prepared bundle and Prism assets cache into the data folder. Unix uses symlinks, so keep the source caches in place. Windows copies the files without requiring administrator rights or Developer Mode; allow enough disk space for a second copy. Repeating a Windows setup accepts identical files, but refuses conflicting existing files rather than overwriting them. The asset index always comes from the prepared bundle, not a newer Prism index.

`KRASNOKAMEN_CLIENT_*` variables optionally override individual content paths (see [docs/AGENT_TESTING.md](docs/AGENT_TESTING.md)); `KRASNOKAMEN_CLIENT_DATA_DIR` is the **vanilla metadata directory** (`data/vanilla`), not the whole root. Missing startup files produce an error naming the path before a window opens. `KRASNOKAMEN_CLIENT_SETTINGS` overrides where Options are saved (default: `client-settings.json` in the selected data folder, shared with the launcher).

No arguments opens the Title screen; `--server HOST[:PORT]` joins directly (default port `25565`, default username `Player`). The `play` subcommand and automation flags remain supported (`play --help`).

## Legal

The Krasnokamen client is independent and unofficial. It contains no Mojang code or assets; everything from Mojang is downloaded by the user's own machine from Mojang's official endpoints, as any third-party launcher does. Minecraft is a trademark of Mojang AB / Microsoft; this project is not affiliated with them. Licensed MIT OR Apache-2.0.
