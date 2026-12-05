"""Create a portable Twinsill desktop archive from a built runner and Rust core."""

import argparse
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from notices import ROOT


def package(bundle, native, runtime):
    windows = sys.platform == "win32"
    if not windows and not sys.platform.startswith("linux"):
        raise ValueError("use package-macos.sh on macOS")
    platform = "Windows" if windows else "Linux"
    target = "x86_64-pc-windows-msvc" if windows else "x86_64-unknown-linux-gnu"
    suffix = ".exe" if windows else ""
    core = "nexdesk_ffi.dll" if windows else "libnexdesk_ffi.so"
    manifest = (ROOT / "apps/desktop/pubspec.yaml").read_text(encoding="utf-8")
    version = re.search(r"^version: (\d+\.\d+\.\d+)(?:\+\d+)?$", manifest, re.MULTILINE)
    if not version:
        raise ValueError("expected a version in apps/desktop/pubspec.yaml")

    destination = ROOT / "target" / f"release-{version[1]}"
    destination.mkdir(parents=True, exist_ok=True)
    filename = f"Twinsill-{version[1]}-Desktop-{platform}-x64"
    archive_type = "zip" if windows else "gztar"
    file_extension = ".zip" if windows else ".tar.gz"
    output = destination / (filename + file_extension)
    if output.exists():
        raise FileExistsError(output)

    files = {f"twinsill_desktop{suffix}": bundle / f"twinsill_desktop{suffix}"}
    for name in (f"twinsill-agent{suffix}", f"twinsill-cli{suffix}", core):
        files[name] = native / name
    if windows:
        files["flutter_windows.dll"] = bundle / "flutter_windows.dll"
        if runtime is None:
            raise ValueError("supply the Visual C++ redistributable DLL directory")
        for name in ("msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"):
            files[name] = runtime / name

    with tempfile.TemporaryDirectory(dir=destination, prefix="desktop-") as temporary:
        scratch = Path(temporary)
        staged = scratch / "payload"
        staged.mkdir()
        for name, source in files.items():
            shutil.copy2(source, staged / name)
        shutil.copytree(bundle / "data", staged / "data")
        if not windows:
            shutil.copytree(bundle / "lib", staged / "lib")
        subprocess.run(
            [sys.executable, str(ROOT / "tools/release/notices.py"),
             str(staged / "THIRD-PARTY-NOTICES.txt"), "--rust-target", target, "--flutter",
             "--extra", "Twinsill bundled fonts", str(ROOT / "apps/desktop/assets/fonts/LICENSE.txt")],
            cwd=ROOT,
            check=True,
        )
        pending = Path(shutil.make_archive(str(scratch / filename), archive_type, staged))
        pending.rename(output)
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", type=Path, help="Flutter release directory")
    parser.add_argument("native", type=Path, help="Cargo release directory")
    parser.add_argument("--runtime", type=Path, help="Microsoft VC x64 CRT directory")
    args = parser.parse_args()
    try:
        print(package(args.bundle.resolve(), args.native.resolve(), args.runtime))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")
