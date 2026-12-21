"""Build hook: puts the native library into the wheel and tags the wheel for this machine.

The library (`wisesip/_native/libwisesip.*`, made by scripts/build-python-sdk.sh) is ignored by
git, so hatchling would not pick it up by itself: it is forced in. The wheel then is not pure
Python. Its tag is `py3-none-<platform>`: the library is loaded with ctypes, so it does not
depend on the interpreter's version or ABI, only on the operating system and the CPU.
"""

from pathlib import Path

from hatchling.builders.hooks.plugin.interface import BuildHookInterface
from packaging import tags


class NativeLibraryHook(BuildHookInterface):
    def initialize(self, version: str, build_data: dict) -> None:
        if version != "standard":  # an editable install loads the library from the source tree
            return
        native = Path(self.root) / "src" / "wisesip" / "_native"
        libraries = sorted(
            p for p in native.glob("*wisesip.*") if p.suffix in (".so", ".dylib", ".dll")
        )
        if not libraries:
            raise RuntimeError(f"no libwisesip in {native}: run scripts/build-python-sdk.sh first")
        for library in libraries:
            build_data["force_include"][str(library)] = f"wisesip/_native/{library.name}"
        build_data["pure_python"] = False
        platform = next(iter(tags.sys_tags())).platform
        build_data["tag"] = f"py3-none-{platform}"
