# Audio and joystick

Use `--backend sdl3` on Linux or Windows. With redirected stdout, set
`STADO_SDL_WINDOW=1` to enable interactive devices. The SDL audio stream
opens on first use. If opening it fails, the sound cards appear absent.
`--capabilities` reports compiled support, independent of attached devices.

| Device | Guest interface |
| --- | --- |
| Sound Blaster | `220h`, IRQ 7, DMA 1, unsigned 8-bit mono PCM |
| AdLib | `388h/389h`, OPL2, nine two-operator channels |
| Joystick | `201h`, X/Y, four active-low buttons |

The SDL mixer combines PCM, FM and the PC speaker at 48 kHz. Sound Blaster
support covers DSP reset, time constant, sample rate, single-cycle and
auto-init DMA playback, pause/resume and speaker control. The runtime
copies each block from DOS memory, then delivers IRQ 7 when the mixer has
consumed it. There is no recording, Creative ADPCM or SB16 support.

AdLib uses [Nuked OPL3 1.8](https://github.com/nukeykt/Nuked-OPL3/tree/267ec689abd2792469698a85bec1ebb4d57254ce)
in OPL2 compatibility mode. The runtime handles timer status and waveform
selection. Nuked buffers register writes and resamples to the mixer rate.
Guest I/O timing is approximate.

The SDL3 archive includes the unmodified Nuked sources as a separate
`opl3.o` member. Nuked OPL3 is © 2013–2020 Nuke.YKT,
[LGPL-2.1-or-later](../runtime/backend/sdl3/nuked/LICENSE). When distributing
statically linked runners, include the license, library source and materials
needed to relink with a modified library (see LGPL §6). `raw` omits Nuked.

The first SDL joystick with two axes supplies X/Y. Its first hat overrides
the corresponding axes, and buttons 0–3 map to DOS buttons 1–4. Port writes
sample the joystick; axis discharge is measured in port reads. Calibrate
inside the DOS program. Disconnecting the device leaves the port high.

## Native output options for `raw` (design only)

`raw` currently exposes the PC speaker or console bell. No SDL dependency
is required. Two possible additions are independent:

- **PCM:** keep the DOS DSP, DMA and IRQ logic. Send the original unsigned
  samples to WinMM `waveOut` or Linux ALSA PCM (`default`, `SND_PCM_FORMAT_U8`).
  Use asynchronous buffers and report consumption to the guest thread.
  Host format conversion or resampling may still be necessary. Make ALSA
  optional to keep the default Linux build independent of `libasound`.
- **MIDI:** forward actual guest MIDI events, e.g. MPU-401 UART writes at
  `330h`, to WinMM `midiOut` or an ALSA sequencer destination. ALSA RawMIDI
  is an alternative for a hardware port. Select the destination explicitly;
  a Linux system may have no synthesizer or sequencer device. The receiving
  device supplies the sound. Reset active notes on exit or replacement.

OPL2 register writes describe operators and envelopes. They contain no
General MIDI instrument numbers. Converting them to MIDI would require
guessing instruments and tracking pitch and percussion changes. Programs
that only drive AdLib would still need an FM renderer for faithful playback.
