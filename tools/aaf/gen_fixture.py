#!/usr/bin/env python3
"""Generate the independent AAF import fixture used by wide.video's tests.

The fixture is written with pyaaf2 1.7.1, an independent AAF implementation
vendored under ``target/aaf-ref/pylibs`` for test-only reference work. It is
not shipped with wide.video and is never linked into the application. The
generated fixture and its placeholder media live under ``tests/corpus/aaf``
so tests can check that wide.video's importer agrees with an AAF writer it did
not produce.

Everything is deterministic: fixed timestamps and generation AUID, UMID-style
MobIDs derived from stable seeds with ``uuid5``, fixed operation AUIDs and a
fixed mob/component insertion order.

Composition ``Independent AAF Interop Fixture`` (25 fps project profile):

- ``TC1`` (slot 1): timecode track, ignored by the importer.
- ``V1`` 25/1: filler 25; ``shot one`` clip start 10 length 50; a 10-unit
  transition at cut point 4 (preceding clip trimmed to 44 units ending at 69,
  following clip trimmed by 4 units and starts at source offset 7); ``b-roll``
  clip start 3 length 30; a single-input ``Soft Blur`` effect over a 20-unit
  ``clip-c`` clip (localised only through a bin basename match).
- ``V2`` 24/1: filler 24; ``shot-one-mirror`` clip start 24 length 48 whose
  locator URL basename matches the ``shot one`` source case-insensitively and
  whose slot edit rate exercises frame conversion.
- ``V3`` 30000/1001: filler 30; ``shot-one`` clip start 30 length 60 (NTSC rate
  rounding to 25 fps frames).
- ``V4`` 25/1: filler 5; a two-input ``Video Dissolve`` operation group
  (skipped, cursor advances 10); ``shot-one`` clip start 0 length 15; a
  single-input time-warp ``Test Timewarp`` operation group (skipped, cursor
  advances 20); ``b-roll`` clip start 1 length 10.
- ``A1`` 44100/1: filler 8820; ``dialog`` clip start 5292 length 35280; a clip
  whose media file is missing; a clip with a remote https URL; ``dialog`` clip
  start 8820 length 17640.
- ``A2`` 48000/1: filler 48000; ``dialog`` clip start 24000 length 96000
  (exercises 44.1 kHz vs 48 kHz conversion and bin source reuse).

Usage::

    python tools/aaf/gen_fixture.py
    python tools/aaf/gen_fixture.py --out path/to/other.aaf
"""

from __future__ import annotations

import argparse
import datetime as dt
import sys
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PYLIBS = ROOT / "target" / "aaf-ref" / "pylibs"
if PYLIBS.is_dir() and str(PYLIBS) not in sys.path:
    sys.path.insert(0, str(PYLIBS))

import aaf2  # noqa: E402  (test-only reference library)
from aaf2.auid import AUID  # noqa: E402
from aaf2.mobid import MobID  # noqa: E402

DEFAULT_OUT = ROOT / "tests" / "corpus" / "aaf" / "interop-timing.aaf"
FIXED_TIME = dt.datetime(2024, 1, 1, 0, 0, 0)
GENERATION_AUID = "b6f4c7e2-5a1d-4e3f-9c80-000000000001"
MOB_NAMESPACE = uuid.UUID("0d0e5aaf-0000-4000-8000-000000000001")
OP_NAMESPACE = uuid.UUID("0d0e5aaf-0000-4000-8000-000000000002")
# SMPTE ST 330 basic UMID label (material type 0Fh, UUID/UL creation method).
UMID_LABEL = [
    0x06, 0x0A, 0x2B, 0x34, 0x01, 0x01, 0x01, 0x05,
    0x01, 0x01, 0x0F, 0x20,
]

MEDIA_PLACEHOLDERS = {
    "shot one.mp4": b"wide.video AAF interop fixture placeholder picture media\n",
    "b-roll.mp4": b"wide.video AAF interop fixture placeholder picture media\n",
    "dialog.wav": b"wide.video AAF interop fixture placeholder sound media\n",
}


def mob_id_for(seed: str) -> MobID:
    """A deterministic UMID-style MobID whose material number is uuid5(seed)."""
    mob_id = MobID()
    mob_id.SMPTELabel = UMID_LABEL
    mob_id.length = 0x13
    mob_id.instanceHigh = 0
    mob_id.instanceMid = 0
    mob_id.instanceLow = 0
    mob_id.material = uuid.uuid5(MOB_NAMESPACE, seed)
    return mob_id


def auid_for(seed: str) -> AUID:
    return AUID(str(uuid.uuid5(OP_NAMESPACE, seed)))


def stamp_mob(mob, seed: str) -> None:
    mob.mob_id = mob_id_for(seed)
    mob["CreationTime"].value = FIXED_TIME
    mob["LastModified"].value = FIXED_TIME


def make_locator(f, url: str):
    locator = f.create.NetworkLocator()
    locator["URLString"].value = url
    return locator


def make_descriptor(f, media_kind: str, edit_rate: str, length: int):
    if media_kind == "picture":
        desc = f.create.CDCIDescriptor()
        desc["StoredWidth"].value = 1920
        desc["StoredHeight"].value = 1080
        desc["ComponentWidth"].value = 8
        desc["HorizontalSubsampling"].value = 2
        desc["FrameLayout"].value = "FullFrame"
        desc["VideoLineMap"].value = [0, 0]
        desc["ImageAspectRatio"].value = "16/9"
    else:
        desc = f.create.SoundDescriptor()
        desc["Channels"].value = 1
        desc["QuantizationBits"].value = 24
        desc["AudioSamplingRate"].value = edit_rate
    desc["SampleRate"].value = edit_rate
    desc["Length"].value = length
    return desc


def add_operation(
    f,
    name: str,
    number_inputs: int,
    is_time_warp: bool,
    media_kind: str = "picture",
) -> AUID:
    auid = auid_for(name)
    op = f.create.OperationDef(auid, name, f"wide.video interop fixture operation: {name}")
    op["DataDefinition"].value = f.dictionary.lookup_datadef(media_kind)
    op["NumberInputs"].value = number_inputs
    op["IsTimeWarp"].value = is_time_warp
    f.dictionary.register_def(op)
    return auid


def make_source_chain(
    f,
    key: str,
    display_name: str,
    media_kind: str,
    edit_rate: str,
    original_url: str,
    locator_url: str,
    length: int,
):
    """Build physical SourceMob -> file SourceMob -> MasterMob for one clip."""
    phys = f.create.SourceMob(f"{display_name} (physical)")
    stamp_mob(phys, f"{key}/physical")
    f.content.mobs.append(phys)
    phys_desc = f.create.ImportDescriptor()
    phys_desc["Locator"].value = [make_locator(f, original_url)]
    phys.descriptor = phys_desc
    pslot = phys.create_empty_slot(edit_rate, media_kind, slot_id=1)
    pslot.name = "PhysicalSource"
    pslot.segment.length = length

    file_mob = f.create.SourceMob(f"{display_name} (file)")
    stamp_mob(file_mob, f"{key}/file")
    f.content.mobs.append(file_mob)
    desc = make_descriptor(f, media_kind, edit_rate, length)
    desc["Locator"].value = [make_locator(f, locator_url)]
    file_mob.descriptor = desc
    fslot = file_mob.create_empty_slot(edit_rate, media_kind, slot_id=1)
    fslot.name = "Essence"
    fslot.segment.length = length

    master = f.create.MasterMob(display_name)
    stamp_mob(master, f"{key}/master")
    f.content.mobs.append(master)
    mslot = master.create_timeline_slot(edit_rate, slot_id=1)
    mslot.name = "Timeline"
    mclip = f.create.SourceClip(start=0, length=length, media_kind=media_kind)
    mclip.mob = file_mob
    mclip.slot = fslot
    mslot.segment = mclip
    return master, mslot


def make_clip(f, master, slot, start: int, length: int, media_kind: str):
    clip = f.create.SourceClip(start=start, length=length, media_kind=media_kind)
    clip.mob = master
    clip.slot = slot
    return clip


def picture_slot(comp, f, slot_id: int, name: str, edit_rate: str):
    slot = comp.create_empty_sequence_slot(edit_rate, slot_id=slot_id, media_kind="picture")
    slot.name = name
    return slot


def sound_slot(comp, f, slot_id: int, name: str, edit_rate: str):
    slot = comp.create_empty_sequence_slot(edit_rate, slot_id=slot_id, media_kind="sound")
    slot.name = name
    return slot


def append_transition(f, sequence, operation: AUID, length: int, cut_point: int) -> None:
    group = f.create.OperationGroup(
        operationdef=operation, length=length, media_kind="picture"
    )
    transition = f.create.Transition(length=length, media_kind="picture")
    transition["OperationGroup"].value = group
    transition["CutPoint"].value = cut_point
    sequence.components.append(transition)


def build(out: Path) -> None:
    out.parent.mkdir(parents=True, exist_ok=True)
    with aaf2.open(str(out), "w") as f:
        identification = f.header["IdentificationList"].value[0]
        identification["Date"].value = FIXED_TIME
        identification["GenerationAUID"].value = AUID(GENERATION_AUID)
        f.header["LastModified"].value = FIXED_TIME

        dissolve = add_operation(f, "Video Dissolve", 2, False)
        blur = add_operation(f, "Soft Blur", 1, False)
        timewarp = add_operation(f, "Test Timewarp", 1, True)

        shot_one, shot_one_slot = make_source_chain(
            f, "shot-one", "shot one", "picture", "25/1",
            "file:///original/shot-one.mov", "media/shot%20one.mp4", 500,
        )
        b_roll, b_roll_slot = make_source_chain(
            f, "b-roll", "b-roll", "picture", "25/1",
            "file:///original/b-roll.mov", "media/b-roll.mp4", 500,
        )
        clip_c, clip_c_slot = make_source_chain(
            f, "clip-c", "clip-c", "picture", "25/1",
            "file:///original/clip-c.mov",
            "file:///Volumes/Archive/Project/clip-c.mov", 500,
        )
        mirror, mirror_slot = make_source_chain(
            f, "shot-one-mirror", "Shot One", "picture", "24/1",
            "file:///original/shot-one.mov",
            "file:///Other/Volume/Shot%20One.mp4", 500,
        )
        dialog, dialog_slot = make_source_chain(
            f, "dialog", "dialog", "sound", "48000/1",
            "file:///original/dialog.wav", "media/dialog.wav", 480000,
        )
        missing, missing_slot = make_source_chain(
            f, "missing-dialog", "missing-dialog", "sound", "48000/1",
            "file:///original/missing.wav", "media/missing.wav", 480000,
        )
        remote, remote_slot = make_source_chain(
            f, "remote-shot", "remote-shot", "sound", "48000/1",
            "file:///original/remote.wav", "https://example.com/remote.mov", 480000,
        )

        comp = f.create.CompositionMob("Independent AAF Interop Fixture")
        stamp_mob(comp, "composition")
        comp.usage = "Usage_TopLevel"
        f.content.mobs.append(comp)

        tc_slot = comp.create_timeline_slot("25/1", slot_id=1)
        tc_slot.name = "TC1"
        tc_slot["PhysicalTrackNumber"].value = 1
        tc = f.create.Timecode(fps=25, drop=False, length=250)
        tc.start = 0
        tc_slot.segment = tc

        # V1: filler, clip, transition (10 units, cut point 4), clip, effect.
        v1 = picture_slot(comp, f, 2, "V1", "25/1")
        seq = v1.segment
        seq.components.append(f.create.Filler(media_kind="picture", length=25))
        seq.components.append(make_clip(f, shot_one, shot_one_slot, 10, 50, "picture"))
        append_transition(f, seq, dissolve, 10, 4)
        seq.components.append(make_clip(f, b_roll, b_roll_slot, 3, 30, "picture"))
        blur_group = f.create.OperationGroup(operationdef=blur, length=20, media_kind="picture")
        blur_group.segments.append(make_clip(f, clip_c, clip_c_slot, 5, 20, "picture"))
        seq.components.append(blur_group)
        seq.length = 115

        # V2: 24 fps slot reusing the "shot one" source by URL basename.
        v2 = picture_slot(comp, f, 3, "V2", "24/1")
        seq = v2.segment
        seq.components.append(f.create.Filler(media_kind="picture", length=24))
        seq.components.append(make_clip(f, mirror, mirror_slot, 24, 48, "picture"))
        seq.length = 72

        # V3: 30000/1001 slot reusing the same source at an NTSC rate.
        v3 = picture_slot(comp, f, 4, "V3", "30000/1001")
        seq = v3.segment
        seq.components.append(f.create.Filler(media_kind="picture", length=30))
        seq.components.append(make_clip(f, shot_one, shot_one_slot, 30, 60, "picture"))
        seq.length = 90

        # V4: multi-input effect, clip, time-warp effect, clip.
        v4 = picture_slot(comp, f, 5, "V4", "25/1")
        seq = v4.segment
        seq.components.append(f.create.Filler(media_kind="picture", length=5))
        multi = f.create.OperationGroup(operationdef=dissolve, length=10, media_kind="picture")
        multi.segments.append(make_clip(f, shot_one, shot_one_slot, 0, 10, "picture"))
        multi.segments.append(make_clip(f, b_roll, b_roll_slot, 0, 10, "picture"))
        seq.components.append(multi)
        seq.components.append(make_clip(f, shot_one, shot_one_slot, 0, 15, "picture"))
        warp = f.create.OperationGroup(operationdef=timewarp, length=20, media_kind="picture")
        warp.segments.append(make_clip(f, shot_one, shot_one_slot, 2, 10, "picture"))
        seq.components.append(warp)
        seq.components.append(make_clip(f, b_roll, b_roll_slot, 1, 10, "picture"))
        seq.length = 60

        # A1: 44.1 kHz sound slot with a missing and a remote reference.
        a1 = sound_slot(comp, f, 6, "A1", "44100/1")
        seq = a1.segment
        seq.components.append(f.create.Filler(media_kind="sound", length=8820))
        seq.components.append(make_clip(f, dialog, dialog_slot, 5292, 35280, "sound"))
        seq.components.append(make_clip(f, missing, missing_slot, 0, 17640, "sound"))
        seq.components.append(make_clip(f, remote, remote_slot, 0, 17640, "sound"))
        seq.components.append(make_clip(f, dialog, dialog_slot, 8820, 17640, "sound"))
        seq.length = 97020

        # A2: 48 kHz sound slot reusing the "dialog" source.
        a2 = sound_slot(comp, f, 7, "A2", "48000/1")
        seq = a2.segment
        seq.components.append(f.create.Filler(media_kind="sound", length=48000))
        seq.components.append(make_clip(f, dialog, dialog_slot, 24000, 96000, "sound"))
        seq.length = 144000

        f.save()

    media_dir = out.parent / "media"
    media_dir.mkdir(parents=True, exist_ok=True)
    for name, payload in MEDIA_PLACEHOLDERS.items():
        (media_dir / name).write_bytes(payload)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT, help="output AAF path")
    args = parser.parse_args()
    build(args.out.resolve())
    print(f"wrote {args.out.resolve()}")


if __name__ == "__main__":
    main()
