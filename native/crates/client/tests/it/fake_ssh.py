#!/usr/bin/env python3
# Stands in for `ssh`: no network. The other machine is a folder of the test's own, what is run
# there is run here with that folder as home, and the questions are those of `scenario.json`
# beside this file.
import fcntl, json, os, select, shutil, socket, subprocess, sys, tempfile, time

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
    for name, value in scenario.get("settings", {}).items():
        print(name, value)
    sys.exit(0)


# `testing`'s `HOST_TOOLS` and `SYSTEM_TOOLS`.
NOT_THERE = "az cafe fj gh glab gt origin src curl open osascript security ssh xcrun xdg-open".split()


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


def server_path():
    """The PATH there, as `testing::server_path` makes one: what reaches a host, this user's keys
    or screen fails ahead of the system's own folders (a Mac's hold the real ones)."""
    absent = os.path.join(here, "absent")
    os.makedirs(absent, exist_ok=True)
    for tool in NOT_THERE + scenario.get("absent", []):
        program = os.path.join(absent, tool)
        if not os.path.exists(program):
            made = f"{program}.{os.getpid()}"
            with open(made, "w") as file:
                file.write("#!/bin/sh\nexit 127\n")
            os.chmod(made, 0o755)
            os.replace(made, program)
    node = shutil.which("node")
    if node:
        try:
            os.symlink(node, os.path.join(absent, "node"))
        except FileExistsError:
            pass
    return f"{absent}:/usr/bin:/bin"


def there(command):
    home = scenario.get("homes", {}).get(destination, scenario["home"]) + scenario.get("ends", "")
    env = {
        "HOME": home,
        "SHELL": login_shell(),
        "PATH": server_path(),
        # As `testing::server_environment`: not git's own file of the system, and no `https`.
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_ALLOW_PROTOCOL": "file:ssh",
        # Never the machine's own systemd.
        "TALIA_AGENT_SCOPES": "",
    }
    os.chdir(home)
    # The other machine's own `/etc`, for the script that this app has it run.
    if scenario.get("root") and "sh -s" in " ".join(command):
        script = sys.stdin.read().replace("/etc/t3code", scenario["root"] + "/etc/t3code")
        with tempfile.TemporaryFile("w+") as file:
            file.write(script)
            file.flush()
            file.seek(0)
            os.dup2(file.fileno(), 0)
    os.execve("/bin/sh", ["sh", "-c", " ".join(command)], env)


def ask(words):
    """As ssh asks: the script also gets a second end of the answer's pipe, which nothing may keep."""
    read, write = os.pipe()
    second = fcntl.fcntl(write, fcntl.F_DUPFD, 5)
    # Where the askpass script keeps its pipe: beside it, which for a long temporary folder (a
    # Mac's) is not the folder the test gave.
    with open(os.path.join(here, "asked"), "w") as file:
        file.write(os.path.dirname(os.environ["SSH_ASKPASS"]))
    script = subprocess.Popen(
        [*scenario.get("shell", []), os.environ["SSH_ASKPASS"], words],
        stdout=write,
        pass_fds=(second,),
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


def touched(words):
    """A security key that is touched at once: ssh ends the script by a signal, and waits for it.
    The signal comes as soon as the question is there, so also while the script gets to its `read`."""
    script = subprocess.Popen(
        [*scenario.get("shell", []), os.environ["SSH_ASKPASS"], words],
        stdout=subprocess.DEVNULL,
        env={**os.environ, "SSH_ASKPASS_PROMPT": "none"},
    )
    seen = os.path.join(os.path.dirname(os.environ["SSH_ASKPASS"]), f"q.{script.pid}", "words")
    while not os.path.exists(seen):
        select.select([], [], [], 0.0005)
    script.terminate()
    try:
        script.wait(20)
    except subprocess.TimeoutExpired:
        script.kill()
        sys.stderr.write("the script took no notice of its signal: ssh would wait for ever\n")
        sys.exit(255)


if master and scenario.get("hangs"):
    # Until the app gives it up, or ends, or the test lets it go on.
    app = os.getppid()
    goes_on = os.path.join(here, "goes-on")
    while os.getppid() == app and not os.path.exists(goes_on):
        select.select([], [], [], 0.05)
    if os.getppid() != app:
        sys.exit(255)
if master:
    for _ in range(scenario.get("touches", 0)):
        touched("Confirm user presence for key ED25519-SK SHA256:abc")
    says = scenario.get("says_of", {}).get(destination, scenario.get("says"))
    if says:
        sys.stderr.write(says)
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


def silent(which):
    """A network that went without a word: `ssh` runs, and nothing gets through that one. `new`:
    only what was open before still does."""
    try:
        with open(os.path.join(here, "silent")) as file:
            return file.read() == f"{which} {through}"
    except FileNotFoundError:
        return False


mute = silent("new") or silent("late")
# Since when something that the app sent is held up.
held = None


def holds(ready):
    """`late`: one message still comes over what was open before, after more than half a second, and
    it is the last."""
    global held
    if not silent("late"):
        return False
    if held is None and 0 in ready:
        held = time.monotonic()
    return held is None or time.monotonic() < held + 0.6


while True:
    ready, _, _ = select.select(list(ends), [], [], 0.2)
    try:
        os.kill(through, 0)
    except ProcessLookupError:
        sys.exit(255)
    if mute or silent("all") or holds(ready):
        # What is there to read stays there.
        select.select([], [], [], 0.05)
        continue
    for end in ready:
        piece = os.read(end, 65536)
        if not piece:
            sys.exit(0)
        while piece:
            piece = piece[os.write(ends[end], piece) :]
        mute = mute or (end != 0 and silent("late"))
