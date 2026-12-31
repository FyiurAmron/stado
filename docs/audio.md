# Audio and joystick

Use `--backend sdl3` on Linux or Windows. With redirected stdout, set
`STADO_SDL_WINDOW=1` to enable interactive devices. The SDL audio stream
opens on first use. If opening it fails, the sound cards appear absent.
`--capabilities` reports compiled support, independent of attached devices.

| Device | Guest interface |
| --- | --- |
| Sound Blaster | `220h`, IRQ 7, DMA 1, unsigned 8-bit mono PCM |
| AdLib | `388h/389h`, OPL2, nine two-operator channels |
| MPU-401 | `330h/331h`, UART output when `STADO_MIDI` is set |
| Joystick | `201h`, X/Y, four active-low buttons |

The SDL mixer combines PCM, FM and the PC speaker at 48 kHz. Sound Blaster
support covers DSP reset, time constant, sample rate, single-cycle and
auto-init DMA playback, pause/resume and speaker control. The runtime
copies each block from DOS memory, then delivers IRQ 7 when the mixer has
consumed it. Reading port `08h` reports and clears DMA channel 1's
terminal count. IRQ probes can save and restore the slave PIC mask at
`A1h`. The DSP has no recording, Creative ADPCM or SB16 support.

Programs that load `CT-VOICE.DRV` get a built-in one if PCM is available,
and "file not found" if not. A real driver on disk is ignored. It plays VOC
blocks 1-8 with 8-bit samples or Creative ADPCM; stereo plays as mono.

Programs can also play samples by moving the speaker cone, with bit 1 of port
`61h` or one-shot pulses of timer 2. The runtime integrates those to 48 kHz
over guest time and catches up on late timer ticks. A BEL character printed to
the window beeps for half a second.

Port `42h` also reads timer 2. A latch command on `43h` holds the
count across the low and high byte reads used for FM detection.

AdLib uses [Nuked OPL3 1.8](https://github.com/nukeykt/Nuked-OPL3/tree/267ec689abd2792469698a85bec1ebb4d57254ce)
in OPL2 compatibility mode. The runtime handles timer status and waveform
selection. Nuked buffers register writes and resamples to the mixer rate.
Guest I/O timing is approximate.

The SDL3 archive includes the unmodified Nuked sources as a separate
`opl3.o` member. Nuked OPL3 is © 2013–2020 Nuke.YKT,
[LGPL-2.1-or-later](../src/runtime/backend/sdl3/nuked/LICENSE). When distributing
statically linked runners, include the license, library source and materials
needed to relink with a modified library (see LGPL §6). Both console backends omit Nuked.

The first gamepad supplies X/Y from its left stick and D-pad, and DOS buttons
1–4 from its south, east, west and north buttons. [Settings](config.md) can map
controls to keys instead. Without a gamepad, the first joystick with two axes
supplies X/Y. Its first hat overrides the axes; buttons 0–3 are DOS buttons 1–4. Port writes
sample the joystick; axis discharge is measured in port reads. Calibrate
inside the DOS program. Disconnecting the device leaves the port high.

## Console backends

`mini` (default) targets text and file tools such as compilers and linkers.
It preserves PIT and speaker port state but ignores tone requests. An
explicit ASCII BEL still passes through console output.

`sys` adds PC speaker output (Linux console or terminal bell, Windows
system beep), Sound Blaster PCM and MPU-401 UART output. Speaker samples
use a second PCM stream, also selected by `STADO_PCM`. Neither console
backend requires SDL or provides VGA, AdLib synthesis or a joystick.

```sh
./tools/build.sh --backend sys INPUT.EXE build/program
STADO_PCM=default STADO_MIDI=128:0 build/program
./tools/build.sh --target windows --backend sys INPUT.EXE build/program.exe
```

PCM uses the same DSP, DMA and IRQ settings as SDL3. The host receives
unsigned mono bytes at the guest rate. Linux uses ALSA PCM (`default`
or a device named by `STADO_PCM`); Windows uses WinMM `waveOut` with
the default mapper. Set `STADO_PCM=off` to disable PCM.
The host must support the requested format or provide conversion.

## MIDI (`sys` and `sdl3`)

Both backends use the same native MIDI output, independently of PCM,
SDL audio initialization and window creation. MIDI is off until
`STADO_MIDI` selects a destination:

- Linux: ALSA sequencer `client:port` (see `aconnect -o`).
- Windows: WinMM output number starting at zero, or `default` for
  `MIDI_MAPPER`. For example, `set STADO_MIDI=default` in cmd.exe.

Select MPU-401 UART at `330h` in the DOS program. The runtime forwards
channel messages, including running status, and releases notes on reset,
image replacement and normal exit. The destination supplies the sound.
Games that only write AdLib registers need `sdl3` for FM music.

For an external MT-32 or compatible synthesizer, also set `STADO_MT32=1`.
This permits guest writes to the selected device, including patch changes
and resets. Only enable it for trusted programs. The UART accepts Roland
model `16h` DT1 packets with a valid checksum and up to 256 data bytes.
Other system messages are discarded. MIDI input and intelligent mode are
unsupported.

## Runner dependencies

Direct dynamic imports for x86-64 builds with glibc and MinGW-w64:

| Backend | Linux | Windows |
| --- | --- | --- |
| `mini` | `libc.so.6` | `KERNEL32.dll`, `msvcrt.dll` |
| `sys` | `libc.so.6`, `libasound.so.2` | `KERNEL32.dll`, `msvcrt.dll`, `USER32.dll`, `WINMM.dll` |
| `sdl3` | `libc.so.6`, `libasound.so.2`, `libSDL3.so.0` | `KERNEL32.dll`, `msvcrt.dll`, `WINMM.dll`, `SDL3.dll` |

Older glibc versions may also link `libpthread` for `sys`. ALSA is a link
dependency on Linux even when MIDI is disabled. `tools/build.sh` copies `SDL3.dll`
beside Windows SDL3 runners. Nuked OPL3 is statically linked. Capstone is
only used by the translator; Cargo locks its version in `Cargo.lock`.
