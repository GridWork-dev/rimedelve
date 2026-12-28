# Rimedelve

Rimedelve is a turn-based survival prototype about keeping a party warm in the ruins below a frozen settlement. The world is drawn with text characters.

**Status: paused.** This is a snapshot of a prototype from November and December 2026. It can be played, but it is not a finished game.

![The ruin exit, the party and an enemy in torchlight](docs/images/ruin.png)

Figures are drawn with characters too: the block of amber E is the exit, the yellow @ is the party with its torch, and the red x is an enemy, a husk. Walls are made of x and #, floors of dots. The glow on the left comes from a brazier, the one around the party from its torch. More pictures: [a lit courtyard](docs/images/courtyard.png), [the pause menu in the browser](docs/images/pause.png), [the settlement around its furnace](docs/images/hearth.png).

## Where to start reading

The project is large. These five files show how it works, and each one can be read alone.

1. [`rimedelve_sim/src/sim.rs`](crates/rimedelve_sim/src/sim.rs): the rules for heat, ice and light on a grid, in whole numbers. The first 280 lines are code, the rest are tests.
2. [`rimedelve_game/src/game.rs`](crates/rimedelve_game/src/game.rs), function `advance`: plays one turn. The party acts, the torch burns, the cold bites, the enemies move, the heat spreads.
3. [`rimedelve_assets/src/shape.rs`](crates/rimedelve_assets/src/shape.rs): how six brightness values pick the character that fits a small patch of the 3D picture.
4. [`rimedelve_tools/src/validate/ruin.rs`](crates/rimedelve_tools/src/validate/ruin.rs): a checker for level authors. It looks for places where ice could lock the party in.
5. [`rimedelve_render/src/passes/watchdog.rs`](crates/rimedelve_render/src/passes/watchdog.rs): lowers the picture quality after two seconds of slow frames.

The [design notes](docs/design.md) explain the simulation and the drawing.

## Play

Start with the grey-box level. You lead a guard, a scout and a torchbearer across a small map to the exit, the E on the far right, and press U there. You fight by stepping into enemies. The torch burns fuel with every action. When it is empty, the cold takes warmth from the party.

The flat view shows the party as an arrow (a slash when it faces a diagonal) and the enemies as the letters `h`, `p` and `s`. While the Scout stands, hunting enemies appear as `H`, `P` and `S`. `#` is a wall, `.` is floor and `~` is floor under heavy ice. In the native 3D view, a tall wall can hide the party. Press `[` or `]` to turn the camera.

**It is hard.** [This recorded run](tests/replays/013-grey-box-route-a.replay) shows a way out. Its `keys` lines are the keys that were pressed, with a dot for Space.

The ruin is a longer descent over three floors with relics, sealed doors, ice blocks and stairs. The map does not mark stairs, relics or fuel caches; a message tells you when you have stepped on one. The first stairs are 16 steps east of the start. The way out is the E beside the start.

The settlement shows the furnace, the work sites and the ring of warmth on the surface. You can only watch it, or steer it with a script (`--help` lists the commands).

| Key | Action |
| --- | --- |
| W A S D or arrows | Move or attack |
| Q E Z C | Move diagonally |
| Space | Wait one turn |
| T | Switch thermal sight on or off |
| F | Thaw a sealed door or an ice block next to the party, in the ruin |
| U | Climb out, when the party stands on the E |
| + / − | Change the size of the characters |
| [ ] | Turn the camera, in the 3D window |
| Esc | Open the menu or go back. In the 3D window and the settlement window it closes the window |

## Setup on Linux

On Ubuntu 24.04, install the [Linux packages](docs/linux.md), then install Rust through [rustup](https://rustup.rs/).

The repository pins Rust 1.97.1 and its WASM target. The setup script builds the menu fonts, downloads the 3D font and checks it. Cargo downloads the locked Rust dependencies.

```sh
python3 tools/prepare-assets.py
cargo run --locked -p rimedelve_client -- --level grey-box
cargo run --locked -p rimedelve_client -- --level grey-box --scene
cargo run --locked -p rimedelve_client -- --level ruin
cargo run --locked -p rimedelve_client -- --settlement
```

`--scene` draws the world in 3D and then turns the picture into characters. On a software graphics adapter the window keeps the flat view. Without a `--level` the game opens a very small test level.

This plays five keys without a window and prints the result as text:

```sh
cargo run --locked -p rimedelve_client -- --level grey-box --headless --dump --script wwdwt
```

## Tests

```sh
cargo test --workspace --locked
cargo test --locked -p rimedelve_render -p rimedelve_client \
  --features rimedelve_render/gpu-tests,rimedelve_client/gpu-tests -- --test-threads=1
```

Both commands need the fonts from the setup script. The first needs no graphics card and lists the graphics tests as ignored. The second command switches them on and needs a real graphics card. The automatic checks run the first command, check formatting and Clippy lints, compile the browser version, and check dependencies for known security holes and unsuitable licences.

## Browser setup

Install [Trunk 0.22.2](https://github.com/trunk-rs/trunk/releases/tag/v0.22.2) and Rust through rustup. Trunk uses the wasm-bindgen and Binaryen versions pinned in [Trunk.toml](Trunk.toml).

```sh
python3 tools/prepare-assets.py
tools/build-web.sh
python3 -m http.server 8080 --bind 127.0.0.1 --directory dist
```

Open `http://127.0.0.1:8080/?level=grey-box` in a desktop browser with working WebGPU. Use `?level=ruin` for the longer descent or `?mode=settlement` for the surface. Supply `script=KEYS` to play commands before the first frame. Add `&scene=1` to ask for the 3D view on a hardware adapter. To host a demo, serve the generated `dist/` folder over HTTPS.

If you asked for the 3D view and are not sure that you see it, type `window.__rimedelve.scene` in the browser console. `"ok"` means yes.

## What works and what does not

| Works | Missing or limited |
| --- | --- |
| Both descents from start to end, in the flat view | There is no saving. Only settings such as the key bindings are kept |
| Heat, ice, light, enemies, thermal sight, doors, water and relics | Playing the settlement by hand. It runs, but takes commands only from a script |
| The 3D view of both descents on a graphics card | In 3D, water looks like floor, and enemies visible only through thermal sight are absent |
| The flat view in a browser | The 3D view in a browser has been tried only in Chrome on one Apple computer |
| Recorded runs that must end in the same state every time | Touch screens and phones |

Replay state hashes omit the party’s remembered terrain, which the game uses to choose a thaw target.

The game draws walls, floors and figures as simple shapes in flat colours. It is silent.

## How it was built

Rust runs the game rules and wgpu draws the world. Each map is a text file. AI coding agents wrote most of the code.

The way a character is matched to six regions of a cell follows an idea that Alex Harri published in January 2026, ["ASCII characters are not pixels"](https://alexharri.com/blog/ascii-rendering). The code here is its own version of it.

## Licence

The game code and the original game data use the [MIT Licence](LICENSE). One function that draws font outlines is adapted from font-rs and uses [Apache 2.0](LICENSES/Apache-2.0.txt). The fonts use SIL OFL 1.1. See the [third-party notices](THIRD-PARTY-NOTICES.md) and the [asset record](ASSETS.json).
