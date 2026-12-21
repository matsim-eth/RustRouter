"""Owns native handles and response buffers; keeps JSON conversion outside Rust search workers."""

from __future__ import annotations

import ctypes
import json
import os
from pathlib import Path
import platform


class _Native:
    def __init__(self, library):
        name = {
            "Windows": "multimodal_router.dll",
            "Linux": "libmultimodal_router.so",
            "Darwin": "libmultimodal_router.dylib",
        }[platform.system()]
        path = library or os.environ.get("MMROUTER_LIBRARY")
        if not path:
            candidate = Path(__file__).resolve().parent / "_native" / name
            if not candidate.is_file():
                # Editable/source checkouts may discover their own build, never an arbitrary cwd.
                checkout = Path(__file__).resolve().parents[3]
                if (checkout / "Cargo.toml").is_file():
                    candidate = checkout / "target" / "release" / name
            if not candidate.is_file():
                raise RuntimeError(
                    "Provide library=... or MMROUTER_LIBRARY after building mmrouter-ffi; see docs/interop.md"
                )
            path = candidate
        self.lib = ctypes.CDLL(str(Path(path).expanduser().resolve(strict=True)))
        self.lib.mmr_protocol_version.argtypes = []
        self.lib.mmr_protocol_version.restype = ctypes.c_int32
        if self.lib.mmr_protocol_version() != 1:
            raise RuntimeError(
                "Unsupported native router protocol; rebuild the library and client together"
            )
        try:
            self.lib.mmr_api_version.argtypes = []
            self.lib.mmr_api_version.restype = ctypes.c_int32
            if self.lib.mmr_api_version() < 2:
                raise RuntimeError("Native library needs client API 2; rebuild with tools/build.py")
        except AttributeError as error:
            raise RuntimeError(
                "Native library predates client API 2; rebuild with tools/build.py"
            ) from error
        self.lib.mmr_request.argtypes = [ctypes.c_int64, ctypes.c_char_p]
        self.lib.mmr_request.restype = ctypes.c_void_p
        self.lib.mmr_free.argtypes = [ctypes.c_void_p]
        self.lib.mmr_free.restype = None

    def call(self, handle, command):
        payload = json.dumps(command, allow_nan=False, separators=(",", ":")).encode("utf-8")
        pointer = self.lib.mmr_request(handle, payload)
        if not pointer:
            raise RuntimeError("Native router returned a null response")
        try:
            response = json.loads(ctypes.string_at(pointer).decode("utf-8"))
        finally:
            self.lib.mmr_free(pointer)
        if not response["ok"]:
            raise ValueError(response["error"])
        return response["result"]
