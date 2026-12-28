# `--join` (experimental)

Link several DOS MZ programs into one native runner. Use this when a program
replaces itself with another executable. The positional input starts first.
Repeat `--join` once per additional image:

```sh
./tools/build.sh --join EDIT.EXE --join VIEW.EXE MENU.EXE build/menu
```

In this example, `MENU.EXE` starts. Any image can replace itself with any
registered image, including `MENU.EXE`. The guest chooses the next program.
Joining a file does not create a menu or run the files in sequence.

The option applies to both targets and both backends. All images use the
same target, backend and optimization flags. See the
[SKUNNY example](../corpus/ext/SKUNNY/README.md) for a working pair.

## DOS names and files

- Each input's resolved basename must have 1–8 ASCII letters, digits or
  underscores followed by `.EXE`. Names must be unique ignoring case.
- Images appear at the root of `C:`. DOS path normalization, the current
  drive and the working directory apply. From `C:\TOOLS`, use `C:\EDIT.EXE`
  or `..\EDIT.EXE` to reach the registered editor.
- FindFirst, FindNext and attribute queries report read-only archive entries
  with the original file sizes. These names shadow matching host files.
  DOS cannot open, overwrite, rename or delete the entries.
- Keep ordinary data files in the working directory. `D:` retains the
  startup program's library mapping throughout the process.

## Replacement and limits

The translator currently recognizes a Borland C++ exec loader. Other CRTs
and versions may fail translation. General DOS EXEC, child processes,
returning to a suspended parent and dynamic overlay loading are unsupported.

Replacement copies the DOS command tail (up to 126 bytes), resets CPU state,
rebuilds the PSP, environment and interrupt vectors, and enters the selected
image. The working directory, open handles, BIOS data and video state persist.
An unknown image or invalid command tail returns `FFFFh` in AX to the loader.
Only statically linked entry points can run. No host process is launched.

`OUTPUT.gen/registry.c` lists the images and entry points. The startup image
uses `OUTPUT.gen/`; additional images use `joined_1/`, `joined_2/`, etc.,
in option order. Each has its own manifest and dispatch table. Builds without
`--join` omit the registry and replacement machinery.
