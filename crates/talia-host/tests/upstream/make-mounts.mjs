// Which volumes upstream's `parseLinuxMounts` lists for made-up
// `/proc/self/mountinfo` files, and `parseDarwinMounts` for the output of a
// Mac's `/sbin/mount`.
//
//   . scripts/upstream-env.sh && node crates/talia-host/tests/upstream/make-mounts.mjs
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("source scripts/upstream-env.sh first");
const { parseLinuxMounts, parseDarwinMounts } = await import(
  pathToFileURL(join(upstream, "apps/server/src/resourceTelemetry/HostResources.ts")).href
);

let id = 20;
const line = (device, root, mount, fsType, source, options = "rw,relatime", superOptions = "rw") =>
  `${id++} 1 ${device} ${root} ${mount} ${options} shared:1 - ${fsType} ${source} ${superOptions}`;

const root = line("253:0", "/", "/", "ext4", "/dev/vda1");
const cases = [
  ["one disk", [root], ["/home/t/.t3", "/home/t/.t3/worktrees"]],
  ["nothing", [], ["/home/t"]],
  ["a data disk and what is no disk", [
    root,
    line("253:16", "/", "/data", "xfs", "/dev/vdb"),
    line("0:22", "/", "/proc", "proc", "proc"),
    line("0:24", "/", "/tmp", "tmpfs", "tmpfs"),
    line("253:1", "/", "/boot", "ext4", "/dev/vda2"),
    line("253:2", "/", "/boot/efi", "vfat", "/dev/vda15"),
    line("7:0", "/", "/snap/core/1", "squashfs", "/dev/loop0"),
    line("7:1", "/", "/mnt/image", "ext4", "/dev/loop1"),
    line("253:32", "/", "/mnt/archive", "ext4", "/dev/vdc", "ro,relatime"),
    line("253:48", "/", "/run/media/t/My\\040Stick", "exfat", "/dev/sda1"),
    line("253:64", "/", "/var/lib/docker/volumes", "ext4", "/dev/vdd"),
    line("0:50", "/", "/mnt/nas", "nfs4", "nas:/x"),
    "a line that is not one",
  ], ["/data/t3"]],
  ["bind mounts of one disk", [
    line("253:0", "/srv/work", "/home/t/work", "ext4", "/dev/vda1"),
    root,
    line("253:0", "/var", "/var/shared", "ext4", "/dev/vda1"),
  ], ["/home/t/work/.t3"]],
  ["subvolumes of one btrfs", [
    line("0:30", "/@home", "/home", "btrfs", "/dev/nvme0n1p2"),
    line("0:31", "/@", "/", "btrfs", "/dev/nvme0n1p2"),
    line("0:32", "/@log", "/var/log", "btrfs", "/dev/nvme0n1p2"),
  ], ["/home/t"]],
  ["state where nothing else is listed", [
    root,
    line("253:80", "/", "/usr/local/t3", "ext4", "/dev/vde", "ro,relatime"),
    line("253:96", "/", "/var/snap/t3", "ext4", "/dev/vdf"),
  ], ["/var/snap/t3/state", "/var/snap/t3/state/worktrees"]],
  ["a Windows drive under WSL", [
    root,
    line("0:70", "/", "/mnt/c", "9p", "C:\\134", "rw,noatime", "rw,aname=drvfs;path=C:\\;uid=0"),
    line("0:71", "/", "/usr/lib/wsl/drivers", "9p", "drivers", "ro", "ro,aname=drvfs;path=drivers"),
    line("0:72", "/", "/mnt/d", "drvfs", "D:"),
  ], ["/home/t"]],
  ["a later mount hides an earlier one", [
    root,
    line("253:112", "/", "/data", "ext4", "/dev/vdg"),
    line("0:80", "/", "/data", "tmpfs", "tmpfs"),
  ], ["/data"]],
];

const recorded = cases.map(([name, lines, dirs]) => {
  const mountInfo = `${lines.join("\n")}\n`;
  return { name, mountInfo, dirs, mounts: parseLinuxMounts(mountInfo, dirs) };
});
writeFileSync(
  new URL("expected/mounts.json", import.meta.url),
  `${JSON.stringify(recorded, null, 1)}\n`,
);
console.log(`${recorded.length} cases`);

const volumes = [
  "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)",
  "devfs on /dev (devfs, local, nobrowse)",
  "/dev/disk3s5 on /System/Volumes/Data (apfs, local, journaled, nobrowse, protect, root data)",
  "/dev/disk3s7 on /Volumes/SharedPool (apfs, local, journaled)",
  "/dev/disk5s1 on /Volumes/Samsung T7 (apfs, local, nodev, nosuid, journaled)",
  "/dev/disk7s1 on /Volumes/Firefox (apfs, local, nodev, nosuid, read-only, noowners)",
  "//user@nas/share on /Volumes/NAS (smbfs, nodev, nosuid, mounted by user)",
];
const macCases = [
  ["the system's and two disks", volumes, ["/System/Volumes/Data/Users/t/.t3", "/Volumes/Samsung T7/worktrees"]],
  ["nothing", [], ["/Users/t"]],
  ["brackets and blanks in a name, and lines that are none", [
    "/dev/disk3s1s1 on / (apfs, local)",
    "/dev/disk6s1 on /Volumes/Work (old)  (hfs, local, journaled)",
    "/dev/disk8s1 on /Volumes/ (hfs, local)",
    "map auto_home on /System/Volumes/Data/home (autofs, automounted, nobrowse)",
    "a line that is not one",
    "/dev/disk9s1 on /private/var/vm (apfs, local, journaled)",
  ], ["/Users/t/.t3"]],
  ["state on a volume that is otherwise not listed", [
    "/dev/disk3s1s1 on / (apfs, local, read-only)",
    "/dev/disk4s2 on /opt/state (apfs, local, journaled)",
    "/dev/disk4s3 on /opt/other (apfs, local, journaled)",
  ], ["/opt/state/t3"]],
  ["two volumes of one container and a trailing slash", [
    "/dev/disk5s2 on /Volumes/Longer name/ (apfs, local)",
    "/dev/disk5s1 on /Volumes/B (apfs, local)",
    "/dev/disk5s3 on /Volumes/A (apfs, local)",
    "/dev/disk6s1 on /Volumes/C (exfat, local)",
    "/dev/disk6s2 on /Volumes/D (exfat, local)",
  ], ["/Volumes/Longer name"]],
];
const recordedMac = macCases.map(([name, lines, dirs]) => {
  const output = `${lines.join("\n")}\n`;
  return { name, output, dirs, mounts: parseDarwinMounts(output, dirs) };
});
writeFileSync(
  new URL("expected/mounts-darwin.json", import.meta.url),
  `${JSON.stringify(recordedMac, null, 1)}\n`,
);
console.log(`${recordedMac.length} Mac cases`);
