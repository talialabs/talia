#!/usr/bin/env python3
# Stands in for `ssh`: no network. The other machine is a folder of the test's own, what is run
# there is run here with that folder as home, and the questions are those of `scenario.json`
# beside this file.
import fcntl, json, os, select, socket, subprocess, sys

here = os.path.dirname(os.path.abspath(__file__))
scenario = json.load(open(os.path.join(here, "scenario.json")))
args = sys.argv[1:]
with open(os.path.join(here, "calls"), "a") as calls:
    calls.write(json.dumps(args) + "\n")

master, control, forward, rest, settings = False, None, None, [], False
at = 0
while at < len(args):
    arg = args[at]
    if arg == "--":
        rest = args[at + 1 :]
        break
    if arg == "-G":
        settings = True
    elif arg == "-M":
        master = True
    elif arg == "-S":
        at += 1
        control = args[at]
    elif arg == "-W":
        at += 1
        forward = args[at]
    elif arg in ("-F", "-o", "-p"):
        at += 1
    at += 1
destination, command = rest[0], rest[1:]
if settings:
    print("stricthostkeychecking", scenario.get("strict", "ask"))
    sys.exit(0)


def login_shell():
    """The other machine's login shell: a server there reads its `PATH`, and gets the one it was
    given, not the one of this computer's own start files (a Mac's adds folders to it)."""
    shell = os.path.join(here, "shell")
    if not os.path.exists(shell):
        # Whole under its name at once: another `ssh` may be looking.
        made = f"{shell}.{os.getpid()}"
        with open(made, "w") as file:
            file.write('#!/bin/sh\n[ "$1" = -ilc ] && exec /bin/sh -c "$2"\nexec /bin/sh "$@"\n')
        os.chmod(made, 0o755)
        os.replace(made, shell)
    return shell


def there(command):
    home = scenario.get("homes", {}).get(destination, scenario["home"])
    env = {"HOME": home, "SHELL": login_shell(), "PATH": "/usr/bin:/bin"}
    os.chdir(home)
    os.execve("/bin/sh", ["sh", "-c", " ".join(command)], env)


def ask(words):
    """As ssh asks: the script also gets a second end of the answer's pipe, which nothing may keep."""
    read, write = os.pipe()
    second = fcntl.fcntl(write, fcntl.F_DUPFD, 5)
    script = subprocess.Popen(
        [os.environ["SSH_ASKPASS"], words], stdout=write, pass_fds=(second,)
    )
    os.close(write)
    os.close(second)
    status = script.wait()
    os.set_blocking(read, False)
    answer = b""
    try:
        while got := os.read(read, 4096):
            answer += got
    except BlockingIOError:
        sys.stderr.write("the answer's pipe is still held: ssh would wait for ever\n")
        sys.exit(255)
    os.close(read)
    return status, answer.decode()


if master:
    if scenario.get("says"):
        sys.stderr.write(scenario["says"])
        sys.exit(255)
    for words, expected in scenario.get("asks_of", {}).get(destination, scenario.get("asks", [])):
        if ask(words) != (0, expected + "\n"):
            sys.stderr.write(f"{destination}: Permission denied (publickey,password).\n")
            sys.exit(255)
    # Its number, which `exec` keeps: what goes through it ends with it, and a test can end it.
    for at in (control, os.path.join(here, "master")):
        with open(at, "w") as file:
            file.write(str(os.getpid()))
    there(command)

if not os.path.exists(control):
    sys.exit(255)
if forward is None:
    there(command)

host, port = forward.rsplit(":", 1)
remote = socket.create_connection((host, int(port)))
ends = {0: remote.fileno(), remote.fileno(): 1}
through = int(open(control).read())
while True:
    ready, _, _ = select.select(list(ends), [], [], 0.2)
    try:
        os.kill(through, 0)
    except ProcessLookupError:
        sys.exit(255)
    for end in ready:
        piece = os.read(end, 65536)
        if not piece:
            sys.exit(0)
        while piece:
            piece = piece[os.write(ends[end], piece) :]
