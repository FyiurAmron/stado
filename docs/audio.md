# Audio

Use `--backend sdl3` on Linux or Windows. With redirected stdout, set
`STADO_SDL_WINDOW=1` to enable interactive devices. The SDL audio stream
opens on first use. If opening it fails, the sound card appears absent.
`--capabilities` reports compiled support, independent of attached devices.

| Device | Guest interface |
| --- | --- |
| AdLib | `388h/389h`, OPL2, nine two-operator channels |

The SDL mixer combines FM and the PC speaker at 48 kHz.

AdLib uses [Nuked OPL3 1.8](https://github.com/nukeykt/Nuked-OPL3/tree/267ec689abd2792469698a85bec1ebb4d57254ce)
in OPL2 compatibility mode. The runtime handles timer status and waveform
selection. Nuked buffers register writes and resamples to the mixer rate.
Guest I/O timing is approximate.

The SDL3 archive includes the unmodified Nuked sources as a separate
`opl3.o` member. Nuked OPL3 is © 2013–2020 Nuke.YKT,
[LGPL-2.1-or-later](../runtime/backend/sdl3/nuked/LICENSE). When distributing
statically linked runners, include the license, library source and materials
needed to relink with a modified library (see LGPL §6). `raw` omits Nuked.
