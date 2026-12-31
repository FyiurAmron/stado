# Contributing

Use [Conventional Commits](https://www.conventionalcommits.org/).

| Scope | Covers |
| --- | --- |
| `x86` | decoding and translating instructions, including x87 |
| `flow` | finding code: indirect calls, callbacks, switch tables |
| `le` | 32-bit DOS/4GW programs |
| `dos` | DOS and BIOS services, files, memory |
| `gfx` | video modes, text screen, fonts |
| `sfx` | sound cards, PC speaker, MIDI |
| `input` | keyboard, mouse, joystick |
| `mini`, `sys`, `sdl3` | one backend only |
| `corp` | corpus programs, in `core` or `ext` |

Use the backend's scope if only that backend gains the feature, otherwise the
area's. Leave the scope out if none fits or the change spans several.
Add a scope only for an area that keeps coming up, not for a one-off.

## Corpus files

Track `corpus/core/` in full. Keep corpus-specific ignore rules confined to
`corpus/ext/`. The root `.gitignore` excludes `corpus/ext/*/bin/*` by default.
List each file to track by name in `corpus/ext/<item>/.gitignore`, directly
above `bin/`, using rules such as `!/bin/CIV.EXE`.

Include file selection and build staging in the commit that adds the corpus
item. Use `test(corp)` for subsequent coverage of existing features.
