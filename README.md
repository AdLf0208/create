# Create for Horizon — 0.1.3 (re-cut to pin 7ec3f5b; kinetics engine + interop surface)

A native `.hmod` for Horizon (pin `7ec3f5b` / mixins `e59da90`, game 26.3). It publishes the
world/data surface dependent add-ons bind to, solves connected rotation, and runs a working press:

- `create:creative_motor`, `create:shaft`, `create:cogwheel`, `create:large_cogwheel`,
  `create:encased_shaft` and `create:mechanical_press` each carry a block entity publishing
  `Speed`, `Capacity`, `Stress` and `NetworkStatus` in its saved NBT;
- a pure, bounded network solver in `src/runtime.rs` recognises those ids, propagates rotation
  across connected axes, and charges stress as `Σ impact × |speed| / 16` (a press is 8 SU at the
  artefact's canonical 16 RPM);
- the mechanical press consumes one item at the artefact's strike tick and yields the declared
  sheet (`minecraft:iron_ingot` → `create:iron_sheet` at 16 RPM after 60 ticks); an unpowered press
  leaves its input untouched;
- parsed commands `/create source <x> <y> <z>`, `/create network <x> <y> <z>`,
  `/create press load <x> <y> <z> <item>` and `/create press <x> <y> <z>` return the four values,
  the neighbour's published speed and the press transform — the network command publishes the result
  into every node's saved data, the same read path an add-on uses;
- the Create ids named by viable add-ons (motor block item, `andesite_alloy`, brass and sheet
  items, one craftable recipe, its loot table and the `c:nuggets/iron` tag), all with regenerated
  art.

There is no cross-mod Rust API: interop is at the world/data level only. Belts, chains, clutches,
contraptions, trains and Ponder are out of scope; see `notes.md` for the stated simplifications.

## Building and checking

The hosted pipeline is the only build/test/e2e path (no local cargo on the dev host):

```sh
ports/tools/gh-slice.sh prepare create     # test branch + adapted workflow
ports/tools/gh-slice.sh dispatch create    # workflow run
ports/tools/gh-slice.sh watch-bg create <run-id>
ports/tools/gh-slice.sh await create <run-id>
ports/tools/gh-slice.sh mirror create <run-id>  # logs + deploys create.hmod
```

Local, tool-free checks (no toolchain needed):

```sh
python3 tools/gen_assets.py --check          # art is reproducible
python3 tools/inventory.py --check           # the carried-id contract
python3 tools/check_provenance.py --check    # zero jar-derived asset bytes
ports/tools/verify-sdk-package.py create     # the package gate
```

## Licence

MIT code (The Create Team / contributors); the All-Rights-Reserved upstream assets are **not**
carried — see [`LICENSE`](LICENSE), [`LICENSE-NOTICE.md`](LICENSE-NOTICE.md) and
[`PROVENANCE.md`](PROVENANCE.md).
