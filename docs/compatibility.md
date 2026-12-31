# Compatibility and support

## Hardware scope

Cover the following choices when a program offers them:

- Graphics: VGA, MCGA and EGA.
- Sound: silent, IBM PC speaker, AdLib, Sound Blaster and Roland MT-32.
  MT-32 is required even if FM works. Use an external MIDI destination.
  Check initialization, instrument uploads where used and playback.
- Input: keyboard and mouse, including keyboard-only operation when offered.

Tandy 1000 graphics and PSG sound are parked. Preserve existing tests.
Other devices retain their documented coverage. See [video](video.md),
[audio](audio.md) and [mouse](mouse.md) for implemented interfaces and limits.

## Support criteria

Keep generated C independent of host and backend. Implement hardware behavior
in the shared runtime and expose it through capable backends. Keep `mini`
limited to text and disk tools. Preserve guest device detection and startup
errors when a device, driver or data file is unavailable.

Compile alternative drivers into one runner and let the guest select them.
Accept only drivers supplied at translation time. Check file identity, live
allocations and export targets before executing loaded code.

Report translation, startup and verified operation separately. For each
supported graphics and sound combination, exercise representative use and
normal exit. Compare rendering, input and persistent output with a reference
run. Check actual device activity for sound and silence when disabled.
Distinguish MIDI transport tests from playback on a connected synthesizer.

Record tested revisions, hosts, backends, configurations and remaining gaps
with each corpus program. Keep untested combinations explicit.
