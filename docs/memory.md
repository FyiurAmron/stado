# Expanded memory

All backends provide 8 MiB of expanded memory through INT 67h, LIM 3.2
functions `40h`-`4Eh`. The page frame is at `E000h`. Programs can detect it by
opening `EMMXXXX0` or by the name in the segment of the vector. Mapping copies
pages, so a page mapped twice shows a write through one window in the other
only after the next mapping call. LIM 4.0 functions are unsupported.
