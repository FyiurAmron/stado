For temporary and scratch files, use `./build/tmp` exclusively.

Follow `CONTRIBUTING.md` for commits.

Propose all changes to any `README.md` to the user and obtain their explicit
approval before editing the file. Keep proposed changes minimal. Leave existing
statements unchanged unless the change directly makes them false or obsolete.

The no-regression rule applies only to `corpus/core` executables running on
Linux with the `mini` backend. Changes, including support for `corpus/ext`,
MUST NOT slow down any of these executables. Benchmark each before and after
the change on the same host with identical inputs and build flags.
Compare each target separately; a speedup elsewhere cannot offset a regression.
Generation and native compilation may take longer. See `corpus/README.md`.
