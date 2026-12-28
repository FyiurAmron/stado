"""Drive the sys backend's terminal mouse on a pseudoterminal."""
import os
import pty
import select
import signal
import subprocess
import sys
import termios
import time

runner = os.path.abspath(sys.argv[1])
ON, OFF = b"\x1b[?1002h\x1b[?1003h\x1b[?1006h", b"\x1b[?1006l\x1b[?1003l\x1b[?1002l"


class Session:
    def __init__(self, term="xterm"):
        self.pid, self.fd = pty.fork()
        if not self.pid:
            os.environ["TERM"] = term
            # A shell keeps the terminal open to check what the runner leaves.
            os.execv("/bin/sh", ["sh", "-c", 'trap : INT; "$0"; echo "[exit $?]"; read x', runner])
        self.before = termios.tcgetattr(self.fd)
        self.out = b""

    def expect(self, text):
        deadline = time.monotonic() + 10
        while text not in self.out:
            left = deadline - time.monotonic()
            assert left > 0, (text, self.out)
            if select.select([self.fd], [], [], left)[0]:
                self.out += os.read(self.fd, 4096)
        head, self.out = self.out.split(text, 1)
        return head

    def send(self, data):
        os.write(self.fd, data)

    def finish(self, code):
        head = self.expect(b"[exit %d]" % code)
        assert OFF in head, head
        assert termios.tcgetattr(self.fd) == self.before
        self.close()

    def close(self):
        os.close(self.fd)
        os.waitpid(self.pid, 0)


s = Session()
s.expect(ON)
s.expect(b"[mouse 0 320 96]")
s.send(b"\x1b[<35;11;6M")
s.expect(b"[mouse 0 80 40]")
# Press and release in one read, between keys, with a split report.
s.send(b"a\x1b[<0;11;6M\x1b[<0;11;6mb\x1b[<2;1")
s.expect(b"[key 97]")
s.expect(b"[key 98]")
s.send(b"2;6M\x1b[<34;80;25M\x1b[<2;80;25m")
s.expect(b"[mouse 2 88 40]")
s.expect(b"[mouse 0 632 192]")
# Other escape sequences, a wheel report and the Escape key itself.
s.send(b"\x1b[A\x1b[<64;1;1M")
s.expect(b"[key 27][key 91][key 65]")
s.send(b"\x1b")
s.expect(b"[key 27]")
s.send(b"w")
s.expect(b"[key 119]")
s.send(b"\x1b[<35;1;1Mz")
s.expect(b"[dos 122]")
s.expect(b"[mouse 0 0 0]")
s.send(b"q")
s.finish(0)

s = Session()
s.expect(b"[mouse 0 320 96]")
s.send(b"\x1b[<0;11;6M\x1b[<0;11;6m")
s.expect(b"[mouse 1 80 40]")
s.expect(b"[mouse 0 80 40]")
s.send(b"c")
s.finish(128 + signal.SIGABRT)

s = Session()
s.expect(b"[mouse 0 320 96]")
s.send(b"\x03")
s.finish(130)

s = Session("dumb")
assert ON not in s.expect(b"absent")
s.close()

result = subprocess.run([runner], stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
assert result.stdout == b"absent\n", result
print("Terminal mouse passed")
