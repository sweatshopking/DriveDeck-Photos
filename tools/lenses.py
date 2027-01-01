#!/usr/bin/env python3
# SPDX-FileCopyrightText: © 2027 sweatshopking
# SPDX-License-Identifier: GPL-3.0-or-later

"""Pack Lensfun's database into the photo app's small lens list."""

import glob
import math
import os
import struct
import sys
import xml.etree.ElementTree as ET
import zlib


ATTRIBUTION = (
    b"RAW-LENS-DATABASE version 1\n"
    b"Made from Lensfun's database: https://github.com/lensfun/lensfun\n"
    b"License: CC BY-SA 3.0\n"
    b"Source: https://github.com/lensfun/lensfun/tree/master/data/db\n\n"
)
MAGIC = b"LNS1"
MODELS = {
    "distortion": {"poly3": 1, "poly5": 2, "ptlens": 3},
    "tca": {"linear": 1, "poly3": 2},
    "vignetting": {"pa": 1},
}


def text(element, tag, default=""):
    child = element.find(tag)
    return (child.text or "").strip() if child is not None else default


def names(element, tag):
    return [value for child in element.findall(tag) if (value := (child.text or "").strip())]


def number(value, default=0.0):
    if value is None or not value.strip():
        return default
    result = float(value)
    if not math.isfinite(result):
        raise ValueError(f"non-finite database number: {value!r}")
    return result


def attr(element, key, default=0.0):
    return number(element.get(key), default)


def focal_range(element, calibrations, models):
    focal = element.find("focal")
    if focal is not None:
        if focal.get("value") is not None:
            value = number(focal.get("value"))
            return value, value
        low = number(focal.get("min"), 0.0)
        high = number(focal.get("max"), low)
        if low > 0 and high >= low:
            return low, high
    samples = [
        attr(sample, "focal")
        for calibration in calibrations
        for tag in ("distortion", "tca", "vignetting", "crop", "fov")
        for sample in calibration.findall(tag)
        if attr(sample, "focal") > 0
    ]
    if samples:
        return min(samples), max(samples)
    for model in models:
        token = model.lower().replace("–", "-")
        for end in ("mm", " mm"):
            at = token.find(end)
            if at >= 0:
                before = token[:at].strip()
                import re

                match = re.search(r"(\d+(?:\.\d+)?)\s*-\s*(\d+(?:\.\d+)?)$", before)
                if match:
                    return number(match.group(1)), number(match.group(2))
                match = re.search(r"(\d+(?:\.\d+)?)$", before)
                if match:
                    value = number(match.group(1))
                    return value, value
    return 0.0, 0.0


def aperture_range(element, calibrations, models):
    aperture = element.find("aperture")
    if aperture is not None:
        if aperture.get("value") is not None:
            value = number(aperture.get("value"))
            return value, value
        low = number(aperture.get("min"), 0.0)
        high = number(aperture.get("max"), low)
        if low > 0 and high >= low:
            return low, high
    samples = [
        attr(sample, "aperture")
        for calibration in calibrations
        for sample in calibration.findall("vignetting")
        if attr(sample, "aperture") > 0
    ]
    if samples:
        return min(samples), max(samples)
    import re

    for model in models:
        match = re.search(
            r"(?:\bf\s*/?\s*|\b1\s*[:/]\s*)(\d+(?:\.\d+)?)",
            model.lower(),
        )
        if match:
            value = number(match.group(1))
            return value, value
    return 0.0, 0.0


def calibration_records(lens, calibration):
    # (the lens says it for all its calibrations, unless one has its own)
    crop = attr(calibration, "cropfactor", number(text(lens, "cropfactor"), 1.0))
    aspect_text = calibration.get("aspect-ratio") or text(lens, "aspect-ratio", "1.5")
    if ":" in aspect_text:
        left, right = aspect_text.split(":", 1)
        aspect = number(left) / number(right)
    else:
        aspect = number(aspect_text, 1.5)
    if crop <= 0 or aspect < 1:
        raise ValueError(f"invalid calibration crop/aspect on {text(lens, 'model')}")

    distortion = []
    for sample in calibration.findall("distortion"):
        model = sample.get("model", "none")
        if model in ("poly3", "poly5"):
            terms = [attr(sample, f"k{i}") for i in range(1, 6)]
        elif model == "ptlens":
            terms = [attr(sample, key) for key in ("a", "b", "c")]
            terms.extend(attr(sample, f"k{i}") for i in (4, 5))
        else:
            terms = [0.0] * 5
        focal = attr(sample, "focal")
        real_focal = attr(sample, "real-focal")
        if real_focal <= 0:
            if model == "ptlens":
                real_focal = focal * (1 - sum(terms[:3]))
            elif model == "poly3":
                real_focal = focal * (1 - terms[0])
            else:
                real_focal = focal
        distortion.append(
            (MODELS["distortion"].get(model, 0), focal, real_focal, terms)
        )

    tca = []
    for sample in calibration.findall("tca"):
        model = sample.get("model", "none")
        terms = [
            attr(sample, "kr", attr(sample, "vr", attr(sample, "alpha0", 1.0))),
            attr(sample, "kb", attr(sample, "vb", attr(sample, "beta0", 1.0))),
            attr(sample, "cr", attr(sample, "alpha1")),
            attr(sample, "cb", attr(sample, "beta1")),
            attr(sample, "br", attr(sample, "alpha2")),
            attr(sample, "bb", attr(sample, "beta2")),
        ]
        tca.append((MODELS["tca"].get(model, 0), attr(sample, "focal"), terms))

    farthest = {}
    for sample in calibration.findall("vignetting"):
        key = (attr(sample, "focal"), attr(sample, "aperture"))
        candidate = (
            attr(sample, "distance"),
            MODELS["vignetting"].get(sample.get("model", "none"), 0),
            key[0],
            key[1],
            [attr(sample, f"k{i}") for i in range(1, 4)],
        )
        previous = farthest.get(key)
        if previous is None or candidate[0] > previous[0]:
            farthest[key] = candidate
    vignetting = [
        (model, focal, aperture, distance, terms)
        for distance, model, focal, aperture, terms in farthest.values()
    ]

    distortion.sort(key=lambda row: (row[1], row[0], row[2], row[3]))
    tca.sort(key=lambda row: (row[1], row[0], row[2]))
    vignetting.sort(key=lambda row: (row[1], row[2], row[0], row[3]))
    return {
        "crop": crop,
        "aspect": aspect,
        "distortion": distortion,
        "tca": tca,
        "vignetting": vignetting,
    }


def load_database(folder):
    files = sorted(glob.glob(os.path.join(folder, "*.xml")))
    if not files:
        raise ValueError(f"no Lensfun XML files in {folder}")
    mounts = {}
    cameras = []
    lenses_by_key = {}
    for filename in files:
        root = ET.parse(filename).getroot()
        for mount in root.findall("mount"):
            name = text(mount, "name")
            if name:
                mounts.setdefault(name, set()).update(names(mount, "compat"))
        for camera in root.findall("camera"):
            makers, models = names(camera, "maker"), names(camera, "model")
            mount = text(camera, "mount")
            crop = number(text(camera, "cropfactor"), 0.0)
            if makers and models and mount and crop > 0:
                cameras.append(
                    {
                        "makers": makers,
                        "models": models,
                        "variant": text(camera, "variant"),
                        "mount": mount,
                        "crop": crop,
                    }
                )
        for lens in root.findall("lens"):
            calibrations = lens.findall("calibration")
            has_calibration = any(
                any(calibration.find(tag) is not None for tag in ("distortion", "tca", "vignetting", "crop", "fov"))
                for calibration in calibrations
            )
            makers, models = names(lens, "maker"), names(lens, "model")
            if not has_calibration or not makers or not models:
                continue
            lens_mounts = sorted(set(names(lens, "mount")))
            samples = [calibration_records(lens, c) for c in calibrations if list(c)]
            focal_min, focal_max = focal_range(lens, calibrations, models)
            aperture_min, aperture_max = aperture_range(lens, calibrations, models)
            center = lens.find("center")
            key = (tuple(makers), tuple(models), tuple(lens_mounts))
            entry = lenses_by_key.get(key)
            if entry is None:
                lenses_by_key[key] = {
                    "makers": makers,
                    "models": models,
                    "focal_min": focal_min,
                    "focal_max": focal_max,
                    "aperture_min": aperture_min,
                    "aperture_max": aperture_max,
                    "mounts": lens_mounts,
                    "fixed": not lens_mounts,
                    "center_x": attr(center, "x") if center is not None else 0.0,
                    "center_y": attr(center, "y") if center is not None else 0.0,
                    "calibrations": samples,
                }
            else:
                if focal_min > 0:
                    entry["focal_min"] = min(entry["focal_min"], focal_min) if entry["focal_min"] > 0 else focal_min
                    entry["focal_max"] = max(entry["focal_max"], focal_max)
                if aperture_min > 0:
                    entry["aperture_min"] = min(entry["aperture_min"], aperture_min) if entry["aperture_min"] > 0 else aperture_min
                    entry["aperture_max"] = max(entry["aperture_max"], aperture_max)
                entry["calibrations"].extend(samples)
    lenses = list(lenses_by_key.values())
    for lens in lenses:
        combined = {}
        for calibration in lens["calibrations"]:
            key = (calibration["crop"], calibration["aspect"])
            if key not in combined:
                combined[key] = calibration
                continue
            destination = combined[key]
            for name in ("distortion", "tca", "vignetting"):
                destination[name].extend(calibration[name])
        lens["calibrations"] = list(combined.values())
    cameras.sort(key=lambda row: (row["makers"], row["models"], row["mount"], row["crop"]))
    lenses.sort(key=lambda row: (row["makers"], row["models"], row["mounts"]))
    return mounts, cameras, lenses


def pack(folder, output):
    mounts, cameras, lenses = load_database(folder)
    strings = {""}
    for name, compatible in mounts.items():
        strings.add(name)
        strings.update(compatible)
    for camera in cameras:
        strings.update(camera["makers"] + camera["models"])
        strings.update((camera["variant"], camera["mount"]))
    for lens in lenses:
        strings.update(lens["makers"] + lens["models"] + lens["mounts"])
    ordered_strings = sorted(strings, key=lambda value: value.encode("utf-8"))
    if len(ordered_strings) > 65535:
        raise ValueError("too many unique strings for the packed list")
    indexes = {value: index for index, value in enumerate(ordered_strings)}

    out = bytearray(ATTRIBUTION)
    out.extend(MAGIC)
    checksum_at = len(out)
    out.extend(b"\0\0\0\0")

    def u8(value):
        out.extend(struct.pack("<B", value))

    def u16(value):
        out.extend(struct.pack("<H", value))

    def f32(value):
        if not math.isfinite(value):
            raise ValueError(f"non-finite packed number: {value}")
        out.extend(struct.pack("<f", value))

    def sid(value):
        u16(indexes[value])

    def string_ids(values):
        if len(values) > 255:
            raise ValueError("too many aliases or mounts in one database record")
        u8(len(values))
        for value in values:
            sid(value)

    u16(len(ordered_strings))
    for value in ordered_strings:
        encoded = value.encode("utf-8")
        if len(encoded) > 65535:
            raise ValueError("database string is too long")
        u16(len(encoded))
        out.extend(encoded)

    mount_names = sorted(mounts)
    mount_indexes = {name: index for index, name in enumerate(mount_names)}
    if len(mount_names) > 65535:
        raise ValueError("too many mounts")
    u16(len(mount_names))
    for name in mount_names:
        sid(name)
        compatible = sorted(value for value in mounts[name] if value in mount_indexes)
        string_ids(compatible)

    if len(cameras) > 65535 or len(lenses) > 65535:
        raise ValueError("too many cameras or lenses")
    u16(len(cameras))
    for camera in cameras:
        string_ids(camera["makers"])
        string_ids(camera["models"])
        sid(camera["variant"])
        sid(camera["mount"])
        f32(camera["crop"])

    u16(len(lenses))
    for lens in lenses:
        string_ids(lens["makers"])
        string_ids(lens["models"])
        for key in ("focal_min", "focal_max", "aperture_min", "aperture_max", "center_x", "center_y"):
            f32(lens[key])
        string_ids(lens["mounts"])
        u8(int(lens["fixed"]))
        if len(lens["calibrations"]) > 255:
            raise ValueError("too many calibration sets for one lens")
        u8(len(lens["calibrations"]))
        for calibration in lens["calibrations"]:
            f32(calibration["crop"])
            f32(calibration["aspect"])
            for key, term_count in (("distortion", 5), ("tca", 6), ("vignetting", 3)):
                records = calibration[key]
                if len(records) > 65535:
                    raise ValueError("too many calibration records")
                u16(len(records))
                for record in records:
                    u8(record[0])
                    if key == "distortion":
                        f32(record[1])
                        f32(record[2])
                        terms = record[3]
                    elif key == "tca":
                        f32(record[1])
                        terms = record[2]
                    else:
                        f32(record[1])
                        f32(record[2])
                        f32(record[3])
                        terms = record[4]
                    if len(terms) != term_count:
                        raise ValueError(f"wrong coefficient count for {key}")
                    for term in terms:
                        f32(term)

    struct.pack_into("<I", out, checksum_at, zlib.crc32(out[checksum_at + 4 :]))
    with open(output, "wb") as stream:
        stream.write(out)
    print(
        f"Wrote {output}: {len(cameras)} cameras, {len(lenses)} calibrated lenses, "
        f"{len(mount_names)} mounts, {len(out)} bytes"
    )


def main(arguments):
    if len(arguments) != 3:
        raise SystemExit("usage: lenses.py DB_FOLDER OUT")
    pack(arguments[1], arguments[2])


if __name__ == "__main__":
    main(sys.argv)
