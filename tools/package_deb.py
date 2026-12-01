#!/usr/bin/env python3
"""Build an amd64 Debian package with desktop integration and package-managed signed updates."""
import argparse
import hashlib
import math
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

from prepare_release import checked_binary
from release_assets import asset_names

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, default=ROOT / "dist")
    parser.add_argument("--android-experiment", type=int, metavar="BUILD")
    args = parser.parse_args()
    if args.android_experiment is not None and args.android_experiment < 1:
        parser.error("--android-experiment requires a positive build number")
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
    package_version = (
        f"{version}+android.{args.android_experiment}" if args.android_experiment is not None else version
    )
    import re
    protocol = int(re.search(r"pub const PROTOCOL: u16 = (\d+);", (ROOT / "src/compatibility.rs").read_text())[1])
    binary = args.binary.resolve()
    checked_binary(binary, "linux-x86_64", version, protocol)
    epoch = int(os.environ.get("SOURCE_DATE_EPOCH") or subprocess.check_output(
        ["git", "log", "-1", "--format=%ct"], cwd=ROOT))
    with tempfile.TemporaryDirectory(prefix="desk-switch-deb-") as temporary:
        work = Path(temporary)
        stage = work / "package"
        files = {
            "usr/lib/desk-switch/desk-switch": binary,
            "usr/lib/desk-switch/input-access": ROOT / "packaging/linux/desk-switch-input-access",
            "usr/lib/desk-switch/native-input-access": ROOT / "packaging/linux/desk-switch-native-input-access",
            "usr/lib/desk-switch/update-install": ROOT / "packaging/linux/desk-switch-update-install",
            "usr/share/desk-switch/update-public-key.hex": ROOT / "release/update-public-key.hex",
            "usr/lib/udev/rules.d/99-desk-switch-input-access.rules": ROOT / "packaging/linux/99-desk-switch-input-access.rules",
            "usr/share/polkit-1/actions/com.deskswitch.input-access.policy": ROOT / "packaging/linux/com.deskswitch.input-access.policy",
            "usr/share/polkit-1/actions/com.deskswitch.native-input-access.policy": ROOT / "packaging/linux/com.deskswitch.native-input-access.policy",
            "usr/share/polkit-1/actions/com.deskswitch.update.policy": ROOT / "packaging/linux/com.deskswitch.update.policy",
            "usr/bin/desk-switch": ROOT / "packaging/linux/desk-switch",
            "usr/share/applications/com.deskswitch.Desktop.desktop": ROOT / "packaging/linux/com.deskswitch.Desktop.desktop",
            "usr/share/doc/desk-switch/VB-CABLE-NOTICE.txt": ROOT / "assets/third-party/vb-cable/NOTICE.txt",
            "usr/share/doc/desk-switch/copyright": ROOT / "LICENSE",
            "usr/share/doc/desk-switch/THIRD-PARTY-NOTICES.md": ROOT / "THIRD-PARTY-NOTICES.md",
            "usr/share/doc/desk-switch/rust-auto-updator-LICENSE": ROOT / "vendor/rust-auto-updator/LICENSE",
            "usr/share/doc/desk-switch/cap-std-LICENSE-MIT": ROOT / "assets/third-party/file-transfer/cap-std-LICENSE-MIT",
            "usr/share/doc/desk-switch/rfd-LICENSE": ROOT / "assets/third-party/file-transfer/rfd-LICENSE",
            "usr/share/doc/desk-switch/rfd-window-identifier-LICENSE": ROOT / "assets/third-party/file-transfer/rfd-window-identifier-LICENSE",
            "usr/share/doc/desk-switch/fuser-LICENSE-MIT": ROOT / "assets/third-party/file-transfer/fuser-LICENSE-MIT",
            "usr/share/doc/desk-switch/nix-LICENSE-MIT": ROOT / "assets/third-party/file-transfer/nix-LICENSE-MIT",
            "usr/share/doc/desk-switch/page-size-LICENSE-MIT": ROOT / "assets/third-party/file-transfer/page-size-LICENSE-MIT",
            "usr/share/doc/desk-switch/ref-cast-LICENSE-MIT": ROOT / "assets/third-party/file-transfer/ref-cast-LICENSE-MIT",
            "usr/share/gnome-shell/extensions/desk-switch@siarheisinelnikau/metadata.json": ROOT / "packaging/linux/gnome-extension/metadata.json",
            "usr/share/gnome-shell/extensions/desk-switch@siarheisinelnikau/extension.js": ROOT / "packaging/linux/gnome-extension/extension.js",
        }
        for pixels in (16, 24, 32, 48, 64, 128, 256, 512):
            files[f"usr/share/icons/hicolor/{pixels}x{pixels}/apps/com.deskswitch.Desktop.png"] = (
                ROOT / f"assets/icons/desk-switch-{pixels}.png"
            )
        for name, source in files.items():
            target = stage / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            target.chmod(0o755 if name in {"usr/bin/desk-switch", "usr/lib/desk-switch/desk-switch", "usr/lib/desk-switch/input-access", "usr/lib/desk-switch/native-input-access", "usr/lib/desk-switch/update-install"} else 0o644)
        subprocess.run(["desktop-file-validate", str(stage / "usr/share/applications/com.deskswitch.Desktop.desktop")], check=True)
        (work / "debian").mkdir()
        (work / "debian/control").write_text("Source: desk-switch\n\nPackage: desk-switch\nArchitecture: amd64\nDescription: Share input and audio between PCs\n")
        shlibs = subprocess.check_output(["dpkg-shlibdeps", "-O", "-e", str(binary)], cwd=work, text=True)
        native = next(line.split("=", 1)[1] for line in shlibs.splitlines() if line.startswith("shlibs:Depends="))
        dependencies = native + ", pkexec, polkitd, openssl, acl, udev (>= 251), kmod, python3, ca-certificates, ddcutil, pipewire-bin, pipewire-pulse, pulseaudio-utils, libdbus-1-3, zenity, fuse3, xwayland, libx11-6, libx11-xcb1, libxcursor1, libxrandr2, libxi6, libxinerama1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0"
        control = stage / "DEBIAN"
        control.mkdir()
        shutil.copyfile(ROOT / "packaging/linux/postinst", control / "postinst")
        (control / "postinst").chmod(0o755)
        size = math.ceil(sum(p.stat().st_size for p in stage.rglob("*") if p.is_file()) / 1024)
        (control / "control").write_text(
            f"Package: desk-switch\nVersion: {package_version}\nArchitecture: amd64\n"
            "Maintainer: Desk Switch contributors <9218241+siarheisinelnikau@users.noreply.github.com>\n"
            "Section: utils\nPriority: optional\n"
            f"Installed-Size: {size}\nDepends: {dependencies}\n"
            "Recommends: wireplumber, xdg-desktop-portal, xdg-desktop-portal-gnome | xdg-desktop-portal-kde | xdg-desktop-portal-gtk\n"
            "Homepage: https://github.com/siarheisinelnikau/desk-switch\n"
            "Description: Share input, audio and clipboard across computers\n"
            " Native desktop workspace and tray for Windows, Ubuntu and macOS computers.\n"
            " Includes authenticated connections, signed updates and optional monitor switching.\n")
        (control / "md5sums").write_text("".join(
            f"{hashlib.md5((stage / name).read_bytes()).hexdigest()}  {name}\n" for name in sorted(files)))
        for path in stage.rglob("*"):
            os.utime(path, (epoch, epoch))
        os.utime(stage, (epoch, epoch))
        args.out.mkdir(parents=True, exist_ok=True)
        name = (
            f"desk-switch-v{version}-android-experiment.{args.android_experiment}-linux-x86-64.deb"
            if args.android_experiment is not None
            else asset_names(version)["linux-x86_64-deb"]
        )
        output = args.out.resolve() / name
        subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "--build", str(stage), str(output)],
                       check=True, env=dict(os.environ, SOURCE_DATE_EPOCH=str(epoch)))
        subprocess.run(["dpkg-deb", "--info", str(output)], check=True)
        print(output)


if __name__ == "__main__":
    main()
