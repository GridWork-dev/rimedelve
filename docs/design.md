# Heat, light and glyphs

## One turn below the ice

The simulation keeps a temperature, an ice level and a light level for every cell of a grid, and knows which cells are walls. In one heat tick each open cell gains one eighth of the temperature difference to each open neighbour. The tick reads only the temperatures from before it began, so the order of the cells cannot change the result. Walls block heat, and heat sources keep their own temperature. Below freezing the ice grows by one per tick, above freezing it shrinks by two. Everything is in whole numbers, so a recorded run gives the same result on every machine. Tests compare a checksum of the game state with the recorded one, without a graphics card.

Light is a separate rule. Each lamp starts at a given brightness, and the light drops by one with every cell. A wall can be lit by the cell beside it, but it stops the light there. The party remembers every cell that was lit once. Thermal sight shows warm enemies in the dark, but it does not add unseen cells to the map.

The torch ties light and cold together. Every action burns fuel. The torch shines equally bright until the fuel is gone; while the torchbearer is down it is dimmer. Once the torch is out, each action also costs the party warmth.

The [simulation](../crates/rimedelve_sim/src/sim.rs) holds the rules for heat, ice and light. The [game loop](../crates/rimedelve_game/src/game.rs) adds the party, enemies, fuel and the remembered map. The ruin puts several floors into one simulation and joins them with stairs.

## From 3D to a screen of text

The game has a flat text view and a 3D view that is also drawn with characters. The 3D view reads the game and never changes it. The map gives it walls and floors, and the party and every enemy in the light become simple figures. A table of materials gives each of them a flat colour. Light, shadows and what the party has seen decide the rest of the picture.

This view has gaps. Heat and ice do not show, water looks like floor, and enemies that only thermal sight finds are missing. The walls and floors are rebuilt when the party changes floors or a door or ice block changes the visible floor's geometry. The flat view also shows water, heavy ice and enemies detected by thermal sight. Neither view marks stairs, relics or fuel caches.

The [scene renderer](../crates/rimedelve_render/src/passes/scene_renderer.rs) draws the shadow maps first. The next pass writes down which surface and material lies behind every sample, and the lighting pass lights those surfaces. The cell passes then collect the samples that fall into one character cell and pick a character, an ink colour and a background colour. The last passes draw the characters and, on a grid of their own, the status rows.

Each material has its own list of characters, and its unlit colour picks the place in the list. So in the game light changes the colours of a wall but not its characters. Where two surfaces share a cell, a wall draws a line along the edge. Where a second surface only just reaches into the cell, the character whose shape fits best wins ([shape.rs](../crates/rimedelve_assets/src/shape.rs) explains the fit). A cell keeps its old character while that one still fits almost as well. This matters most for materials whose characters follow the light, which only the tests draw so far: it keeps their picture calm when the light moves.

The idea of describing a character by six regions and matching a cell to it was published by Alex Harri in January 2026, in ["ASCII characters are not pixels"](https://alexharri.com/blog/ascii-rendering). This project uses rectangles and a least-squares fit instead.

An earlier art experiment used textures, a set of model parts and a rigged character. Those files are not part of this repository, and the game does not load any of them.
