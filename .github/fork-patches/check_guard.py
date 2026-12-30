"""Is the fork's guard in the tree? python check_guard.py <patch>, in the repository; reads the index.
By content, not by place: each run of added lines of the patch stands in its file exactly once, and
each run of removed lines is nowhere in it. Anything else ends with 1, and says which lines."""
import re
import subprocess
import sys


def runs(patch):
    """(file, "+" or "-", lines) for each run of lines of one kind that follow each other."""
    file, kind, lines, left = None, None, [], [0, 0]
    for line in [*patch.split("\n"), "end"]:
        inside = left[0] > 0 or left[1] > 0
        now = line[:1] if inside and line[:1] in "+-" and line else None
        if now != kind:
            if kind:
                yield file, kind, lines
            kind, lines = now, []
        if now:
            lines.append(line[1:])
        if inside:
            left[0] -= now != "+"
            left[1] -= now != "-"
        elif line.startswith("+++ b/"):
            file = line[6:]
        elif m := re.match(r"@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@", line):
            left = [int(n) if n else 1 for n in m.groups()]


def count(text, lines):
    """How often the lines stand in the text one after the other."""
    return ("\n" + text).count("\n" + "\n".join(lines) + "\n")


def problems(patch, read):
    """What is wrong; `read` gives the text of a file, or None."""
    found, seen = [], 0
    for file, kind, lines in runs(patch):
        seen += 1
        text = read(file)
        n = 0 if text is None else count(text, lines)
        if kind == "+" and n != 1:
            found.append((file, f"guarded lines stand there {n} times, not once", lines))
        if kind == "-" and (n or text is None):
            found.append((file, "lines the guard takes away are still there", lines))
    if not seen:
        found.append(("the patch", "holds no changed line", []))
    return found


def index(file):
    got = subprocess.run(["git", "show", ":" + file], capture_output=True)
    return got.stdout.decode("utf-8").replace("\r\n", "\n") if got.returncode == 0 else None


if __name__ == "__main__":
    with open(sys.argv[1], encoding="utf-8", newline="") as f:
        bad = problems(f.read().replace("\r\n", "\n"), index)
    for file, what, lines in bad:
        print(f"::error::fork guard: {file}: {what}")
        print("\n".join("    " + line for line in lines))
    if bad:
        sys.exit(1)
    print("The fork guard is in the tree, line by line.")
