"""Frame-crop detector and crop evidence for the Xvfb latency rung."""

import json
from pathlib import Path
import struct
import zlib


def changed_bytes(bits, size):
    return size - bits.to_bytes(size, "little").count(0) if bits else 0


def bounds(bits, shape):
    w, h = shape
    data = bits.to_bytes(w * h, "little")
    index = [i for i, byte in enumerate(data) if byte]
    if not index:
        return None
    xs = [i % w for i in index]
    ys = [i // w for i in index]
    return [min(xs), min(ys), max(xs) + 1, max(ys) + 1]


def rect_mask(bounds, shape):
    x0, y0, x1, y1 = bounds
    w, _ = shape
    row = ((1 << ((x1 - x0) * 8)) - 1) << (x0 * 8)
    out = 0
    for y in range(y0, y1):
        out |= row << (y * w * 8)
    return out


def crop_rows(pixels, shape, bounds):
    w, _ = shape
    x0, y0, x1, y1 = bounds
    return [pixels[y * w + x0:y * w + x1] for y in range(y0, y1)]


def write_png(path, width, height, rows):
    def chunk(kind, data):
        body = kind + data
        return (struct.pack(">I", len(data)) + body
                + struct.pack(">I", zlib.crc32(body) & 0xffffffff))

    raw = b"".join(b"\x00" + row for row in rows)
    header = struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0)
    Path(path).write_bytes(
        b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def changed_pixels(ref, gray, shape, bounds, limit=0):
    w, _ = shape
    x0, y0, x1, y1 = bounds
    coords = []
    for y in range(y0, y1):
        base = y * w
        for x in range(x0, x1):
            i = base + x
            if ref[i] != gray[i]:
                coords.append({"x": x, "y": y,
                               "reference": ref[i], "detected": gray[i]})
                if limit and len(coords) >= limit:
                    return coords, True
    return coords, False


class CropDetector:
    def __init__(self, masks, shape, live, size, floor_mode="half", save_dir=None):
        self.shape = shape
        self.live = live
        self.size = size
        self.floor_mode = floor_mode
        self.save_dir = Path(save_dir) if save_dir else None
        self.steps = {}
        self.saved = []
        self.candidates = {}
        for step, mask in masks.items():
            box = bounds(mask, shape)
            if box is None:
                continue
            calib = changed_bytes(mask, size)
            if floor_mode == "half":
                floor = max(16, (calib + 1) // 2)
            else:
                floor = max(16, calib // 100)
            self.steps[step] = {
                "bounds": box,
                "calibration_diff": calib,
                "floor": floor,
                "old_floor": max(16, calib // 100),
                "region": rect_mask(box, shape) & ~live,
            }

    def reset_evidence(self):
        self.saved = []
        self.candidates = {}

    def region(self, step):
        return self.steps[step]["region"]

    def floor(self, step):
        return self.steps[step]["floor"]

    def old_floor(self, step):
        return self.steps[step]["old_floor"]

    def bounds(self, step):
        return self.steps[step]["bounds"]

    def config(self):
        return {
            "floor_mode": self.floor_mode,
            "steps": {
                step: {key: value for key, value in data.items() if key != "region"}
                for step, data in self.steps.items()
            },
        }

    def candidate(self, step, ref, gray, changed):
        self.candidates[step] = self.candidates.get(step, 0) + 1
        if self.save_dir is None or len(self.saved) >= 3:
            return
        self.save_dir.mkdir(parents=True, exist_ok=True)
        box = self.bounds(step)
        index = len(self.saved) + 1
        prefix = f"noise-{index}-{step}"
        ref_rows = crop_rows(ref, self.shape, box)
        gray_rows = crop_rows(gray, self.shape, box)
        width, height = box[2] - box[0], box[3] - box[1]
        write_png(self.save_dir / f"{prefix}-reference.png", width, height, ref_rows)
        write_png(self.save_dir / f"{prefix}-detected.png", width, height, gray_rows)
        diff_rows = [bytes(0 if a == b else 255 for a, b in zip(rr, gr))
                     for rr, gr in zip(ref_rows, gray_rows)]
        write_png(self.save_dir / f"{prefix}-diff.png", width, height, diff_rows)
        coords, truncated = changed_pixels(ref, gray, self.shape, box)
        record = {
            "step": step,
            "bounds": box,
            "changed": changed,
            "pixels_total": len(coords) + (1 if truncated else 0),
            "calibration_diff": self.steps[step]["calibration_diff"],
            "floor": self.steps[step]["floor"],
            "reference": f"{prefix}-reference.png",
            "detected": f"{prefix}-detected.png",
            "diff": f"{prefix}-diff.png",
            "pixels": coords,
        }
        (self.save_dir / f"{prefix}-changed.json").write_text(
            json.dumps(record, indent=2) + "\n")
        self.saved.append(record)

    def summary(self):
        return {
            "floor_mode": self.floor_mode,
            "steps": {
                step: {key: value for key, value in data.items() if key != "region"}
                for step, data in self.steps.items()
            },
            "candidates": dict(self.candidates),
            "saved": self.saved,
        }
