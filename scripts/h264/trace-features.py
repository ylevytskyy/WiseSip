"""Summarise the stream features in a JM syntax trace and decide whether the stream is in scope.

Usage: python3 -I scripts/h264/trace-features.py <trace_dec.txt> [<trace_dec.txt> ...]

In scope: profile_idc 66, constraint_set1_flag 1, no FMO (num_slice_groups_minus1 0), no redundant slices,
no arbitrary slice order (first_mb_in_slice never goes backwards inside a picture), progressive frames,
CAVLC (entropy_coding_mode_flag 0), I and P slices only.
"""
import os
import re
import sys

VALUE = re.compile(r"^@\w+\s+(\w+): (\w+)\s+\S+ \(\s*(-?\d+)\)")


def features(path):
    seen = {}
    slices = pics = 0
    prev_first = -1
    aso = False
    redundant = reorder = mmco = pcm = 0
    slice_types = set()
    nal_types = set()
    with open(path, errors="replace") as trace:
        for line in trace:
            if line.startswith("Annex B"):
                nal_types.add(int(re.search(r"nal_unit_type (\d+)", line).group(1)))
                continue
            m = VALUE.match(line)
            if not m:
                continue
            name, value = m.group(2), int(m.group(3))
            if name == "first_mb_in_slice":
                slices += 1
                if value == 0:
                    pics += 1
                    prev_first = 0
                else:
                    if value < prev_first:
                        aso = True
                    prev_first = value
            elif name == "slice_type":
                slice_types.add(value % 5)
            elif name == "redundant_pic_cnt" and value > 0:
                redundant += 1
            elif name == "ref_pic_list_reordering_flag_l0" and value:
                reorder += 1
            elif name == "adaptive_ref_pic_buffering_flag" and value:
                mmco += 1
            else:
                seen.setdefault(name, set()).add(value)
    return {
        "profile": sorted(seen.get("profile_idc", [])),
        "cs1": sorted(seen.get("constrained_set1_flag", [])),
        "slice_groups_minus1": sorted(seen.get("num_slice_groups_minus1", [])),
        "redundant_pic_cnt>0": redundant,
        "cabac": sorted(seen.get("entropy_coding_mode_flag", [])),
        "frame_mbs_only": sorted(seen.get("frame_mbs_only_flag", [])),
        "field_pic": sorted(seen.get("field_pic_flag", [])),
        "cip": sorted(seen.get("constrained_intra_pred_flag", [])),
        "slices": slices,
        "pics": pics,
        "aso": aso,
        "slice_types": sorted(slice_types),
        "reorder": reorder,
        "mmco_pics": mmco,
        "poc_type": sorted(seen.get("pic_order_cnt_type", [])),
        "crop": sorted(seen.get("frame_cropping_flag", [])),
        "nal_types": sorted(nal_types),
    }


def in_scope(f):
    return (
        f["profile"] == [66]
        and f["cs1"] == [1]
        and f["slice_groups_minus1"] == [0]
        and f["redundant_pic_cnt>0"] == 0
        and not f["aso"]
        and f["cabac"] in ([0], [])
        and f["frame_mbs_only"] == [1]
        and set(f["slice_types"]) <= {0, 2}
    )


def main(paths):
    for path in paths:
        name = os.path.basename(os.path.dirname(os.path.abspath(path)))
        f = features(path)
        print(f"{name}: {'IN-SCOPE' if in_scope(f) else 'OUT'} {f}")


if __name__ == "__main__":
    main(sys.argv[1:])
