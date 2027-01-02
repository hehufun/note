#!/usr/bin/env python3
"""构建 Rust 打字特效并发布固定名 exe 到网页根目录，供直链下载。

用法：
    python scripts/publish.py                 # 构建 + 覆盖根目录 firetype.exe
    python scripts/publish.py --archive       # 额外归档 releases/firetype X.Y.exe
    python scripts/publish.py --downloads     # 额外同步到 Downloads/firetype.exe
"""
import argparse
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROJECT = ROOT / "typing-fx-demo"
BUILT = PROJECT / "target" / "release" / "firetype.exe"
FIXED_NAME = "firetype.exe"
DOWNLOAD_URL = "https://note.hehu.fun/" + FIXED_NAME


def version() -> str:
    text = (PROJECT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"', text)
    if not m:
        raise RuntimeError("无法从 Cargo.toml 读取版本号")
    return m.group(1)


def copy_exe(src: Path, dst: Path) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    try:
        shutil.copy2(src, dst)
    except OSError as e:
        raise RuntimeError(f"覆盖失败（可能正在运行）：{dst}\n  {e}") from e
    try:
        label = str(dst.relative_to(ROOT))
    except ValueError:
        label = str(dst)
    print(f"  -> {label} ({dst.stat().st_size:,} B)")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--archive", action="store_true", help="归档带版本号的历史版本到 releases/")
    ap.add_argument("--downloads", action="store_true", help="同步到本机 Downloads")
    args = ap.parse_args()

    ver = version()
    print(f"构建 typing-fx-demo v{ver} ...")
    subprocess.run(["cargo", "build", "--release"], cwd=PROJECT, check=True)
    if not BUILT.exists():
        raise RuntimeError(f"未找到构建产物：{BUILT}")

    print("发布：")
    copy_exe(BUILT, ROOT / FIXED_NAME)
    if args.archive:
        copy_exe(BUILT, ROOT / "releases" / f"firetype {'.'.join(ver.split('.')[:2])}.exe")
    if args.downloads:
        copy_exe(BUILT, Path.home() / "Downloads" / FIXED_NAME)

    print(f"直链：{DOWNLOAD_URL}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, subprocess.CalledProcessError) as e:
        print(f"发布失败：{e}", file=sys.stderr)
        sys.exit(1)
