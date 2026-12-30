# SDL3 settings

`sdl3` runners read `.stado-config` in the startup directory, which is also
`C:`. DOS programs cannot see the file, since its name is not 8.3. The runner
never writes it. Without the file, the defaults below apply. `mini` and `sys`
do not read it.

[`default.config`](../src/runtime/backend/sdl3/default.config) is a template with every setting
commented out. The corpus build scripts in `tools/` copy it next to
`sdl3` runners unless a `.stado-config` is already there. A `.stado-config` in
the corpus item's directory takes the place of the template.

| Setting | Environment | Values | Default |
| --- | --- | --- | --- |
| `fullscreen` | `STADO_FULLSCREEN` | `off`, `on` | `off` |
| `fullscreen.key` | `STADO_FULLSCREEN_KEY` | any of `f11`, `alt+enter`, `win+enter`; or `none` | `f11 win+enter` |
| `scale` | `STADO_SCALE` | `auto`, 1-16 (times 320x240) | `auto` |
| `aspect` | `STADO_ASPECT` | `4:3`, `square` | `4:3` |
| `filter` | `STADO_FILTER` | `nearest`, `xbr` | `nearest` |
| `volume.fm` | `STADO_VOLUME_FM` | 0-100 | 100 |
| `volume.digital` | `STADO_VOLUME_DIGITAL` | 0-100 | 100 |
| `volume.speaker` | `STADO_VOLUME_SPEAKER` | 0-100 | 100 |
| `mouse.enabled` | `STADO_MOUSE_ENABLED` | `off`, `on` | `on` |
| `mouse.grab` | `STADO_MOUSE_GRAB` | `off`, `on` | `off` |
| `console` | `STADO_CONSOLE` | `auto`, `keep` (Windows only) | `auto` |
| `midi` | `STADO_MIDI` | see [audio](audio.md) | `off` |
| `pad.CONTROL` | `STADO_PAD_CONTROL` | key name, `none` | `none` |

A set environment variable wins over the file. Names and keywords ignore
case; `#` starts a comment. Unknown settings and invalid values print a
warning and are ignored.

- The DOS program does not receive the fullscreen keys. The desktop can
  reserve Windows-key combinations, in which case only F11 works.
- `aspect = square` affects modes with 200 or 400 lines, shown at 8:5. The
  other modes stay at 4:3.
- `mouse.enabled = off` reports no DOS mouse driver. Use this for keyboard
  play if a game tries to install an unsupported mouse callback.
- `filter = xbr` smooths edges in graphics modes on the GPU. It selects SDL's
  OpenGL renderer and needs OpenGL 3.0; otherwise the runner prints a warning
  and uses `nearest`. The shader is Hyllian's xBR-lv2 multipass (MIT, see
  [xbr.h](../src/runtime/backend/sdl3/xbr.h)).

## Gamepad keys

Controls: `south`, `east`, `west`, `north`, `up`, `down`, `left`, `right`,
`l1`, `r1`, `l2`, `r2`, `select`, `start`, `l3`, `r3`. The directions are the
D-pad and the left stick. For example, `pad.south = Space`.

Keys use SDL names, such as `Left Ctrl` or `Keypad 5`; `enter`, `esc`, `ctrl`,
`alt` and `shift` also work. F11, F12 and other keys without a scan code in the
runtime are rejected.

A mapped control acts only as its key. The others drive the
[joystick port](audio.md). Mapping needs a device that SDL knows as a gamepad.
