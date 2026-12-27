"""Regenerate crates/widevideo-host/src/aaf/tables.rs from the AAF v1.1 baseline model.

Usage:
    python tools/aaf/gen_tables.py <path-to-pyaaf2-baseline.py> <out.rs>

`baseline.py` is the baseline object-model table (classes, properties, types and
definitions) from the AAF Object Specification v1.1 / AAF SDK, as transcribed
in pyaaf2 1.7.1 (MIT licence, Copyright (c) 2017 Mark Reid). Only the closure
of classes and types needed to write Media Composer-style composition AAFs is
emitted. The generated file is data only; see the notice in its header.
"""
import sys
from pathlib import Path

USED = [
    "Root", "Header", "Identification", "ContentStorage", "Dictionary", "MetaDictionary",
    "ClassDefinition", "PropertyDefinition", "DataDefinition", "OperationDefinition",
    "ParameterDefinition", "ContainerDefinition", "InterpolationDefinition",
    "Mob", "CompositionMob", "MasterMob", "SourceMob", "MobSlot", "TimelineMobSlot",
    "Component", "Segment", "Sequence", "SourceReference", "SourceClip", "Timecode",
    "Filler", "Locator", "NetworkLocator", "EssenceDescriptor", "FileDescriptor",
    "WAVEDescriptor", "SoundDescriptor", "PhysicalDescriptor", "ImportDescriptor",
    "DigitalImageDescriptor", "CDCIDescriptor", "OperationGroup", "Transition",
    "ConstantValue", "VaryingValue", "ControlPoint", "Parameter",
]

TYPE_CLASS = {
    "int": "TypeDefinitionInteger", "enum": "TypeDefinitionEnumeration",
    "record": "TypeDefinitionRecord", "fixed": "TypeDefinitionFixedArray",
    "varray": "TypeDefinitionVariableArray", "rename": "TypeDefinitionRename",
    "string": "TypeDefinitionString", "stream": "TypeDefinitionStream",
    "opaque": "TypeDefinitionOpaque", "extenum": "TypeDefinitionExtendibleEnumeration",
    "char": "TypeDefinitionCharacter", "genericchar": "TypeDefinitionGenericCharacter",
    "indirect": "TypeDefinitionIndirect", "set": "TypeDefinitionSet",
    "strongref": "TypeDefinitionStrongObjectReference",
    "weakref": "TypeDefinitionWeakObjectReference",
}

DEFINITIONS = {
    "DataDef_Picture": "data", "DataDef_Sound": "data", "DataDef_Timecode": "data",
    "ContainerDef_External": "container", "ContainerDef_AAF": "container",
    "InterpolationDef_Linear": "interpolation", "InterpolationDef_Constant": "interpolation",
    "OperationDef_MonoAudioGain": "operation", "OperationDef_MonoAudioPan": "operation",
    "OperationDef_MonoAudioDissolve": "operation",
    "ParameterDef_Amplitude": "parameter", "ParameterDef_Pan": "parameter", "ParameterDef_Level": "parameter",
}


def main():
    src, out = Path(sys.argv[1]), Path(sys.argv[2])
    sys.path.insert(0, str(src.parent))
    import baseline as B  # noqa: E402

    def lineage(n):
        chain = []
        while n is not None:
            chain.append(n)
            n = B.CLASSES[n][1]
        return chain

    def closure(classes):
        dc, dt, work = [], [], list(classes)
        while work:
            cls = work.pop()
            for name in lineage(cls):
                if name in dc:
                    continue
                dc.append(name)
                ts = [r[3] for r in B.CLASSES[name][3]]
                while ts:
                    typ = ts.pop()
                    if typ in dt:
                        continue
                    dt.append(typ)
                    row = B.TYPES[typ]
                    kind = row[0]
                    if kind in ("enum", "fixed", "varray", "set", "string", "rename"):
                        ts.append(row[2])
                    elif kind == "record":
                        ts.extend(m for _n, m in row[2])
                    elif kind in ("strongref", "weakref"):
                        work.append(row[2])
                        if kind == "weakref":
                            work.extend(c for c, _p in row[3] if c != "Root")
        return dc, dt

    classes, types = closure(set(USED) | {"ClassDefinition", "PropertyDefinition"})
    for _round in range(4):
        tcs = {TYPE_CLASS[B.TYPES[t][0]] for t in types}
        nc, nt = closure(sorted(set(classes) | tcs))
        if set(nc) == set(classes) and set(nt) == set(types):
            break
        classes, types = nc, nt
    # `Root` stays in the class table because weak-reference paths name its
    # properties (`Root.MetaDictionary`, `Root.Header`); it is left out of the
    # MetaDictionary's ClassDefinitions when the file is written, matching the
    # AAF SDK / pyaaf2 baseline. Its two strong-reference types come from the
    # baseline TYPES table like any other type.
    classes = sorted(classes)
    types = sorted(types)

    # Dynamic property ids are assigned per file from 0xFFFF down, in baseline order.
    dynamic_pid = {}
    free = 0xFFFF
    for cname, (_a, _p, _c, props) in B.CLASSES.items():
        for prop, _pa, pid, _t, _o, _u in props:
            if pid is None:
                dynamic_pid[(cname, prop)] = free
                free -= 1

    def s(text):
        return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'

    lines = []
    w = lines.append
    w("//! AAF v1.1 baseline definitions (data tables) for the classes and types the")
    w("//! AAF interchange writer declares in its MetaDictionary.")
    w("//!")
    w("//! @generated by tools/aaf/gen_tables.py from the AAF Object Specification v1.1 /")
    w("//! AAF SDK baseline model as transcribed in pyaaf2 1.7.1's `aaf2/model` tables.")
    w("//! pyaaf2 is Copyright (c) 2017 Mark Reid and distributed under the MIT License:")
    w("//! permission is granted to use, copy, modify and distribute this data, with the")
    w("//! copyright notice and permission notice retained. AUIDs and property tags are")
    w("//! SMPTE/AMWA register values (AAF Object Specification, RP 224, RP 210).")
    w("#![allow(clippy::all)]")
    w("")
    w("pub struct PropDef {")
    w("    pub name: &'static str,")
    w("    pub auid: &'static str,")
    w("    pub pid: u16,")
    w("    pub typ: &'static str,")
    w("    pub optional: bool,")
    w("    pub unique: bool,")
    w("}")
    w("")
    w("pub struct ClassDef {")
    w("    pub name: &'static str,")
    w("    pub auid: &'static str,")
    w("    pub parent: Option<&'static str>,")
    w("    pub concrete: bool,")
    w("    pub props: &'static [PropDef],")
    w("}")
    w("")
    w("pub enum TypeKind {")
    w("    Int { size: u8, signed: bool },")
    w("    Enum { element: &'static str, values: &'static [(i64, &'static str)] },")
    w("    ExtEnum { values: &'static [(&'static str, &'static str)] },")
    w("    Record { members: &'static [(&'static str, &'static str)] },")
    w("    Fixed { element: &'static str, count: u32 },")
    w("    VarArray(&'static str),")
    w("    Set(&'static str),")
    w("    String(&'static str),")
    w("    Stream,")
    w("    Opaque,")
    w("    Char,")
    w("    GenericChar(u16),")
    w("    Indirect,")
    w("    Rename(&'static str),")
    w("    StrongRef(&'static str),")
    w("    WeakRef { target: &'static str, path: &'static [(&'static str, &'static str)] },")
    w("}")
    w("")
    w("pub struct TypeDef {")
    w("    pub name: &'static str,")
    w("    pub auid: &'static str,")
    w("    pub kind: TypeKind,")
    w("}")
    w("")
    w("pub static CLASSES: &[ClassDef] = &[")
    for name in classes:
        auid, parent, concrete, props = B.CLASSES[name]
        w("    ClassDef {")
        w(f"        name: {s(name)},")
        w(f"        auid: {s(auid)},")
        w(f"        parent: {'Some(' + s(parent) + ')' if parent else 'None'},")
        w(f"        concrete: {'true' if concrete else 'false'},")
        if props:
            w("        props: &[")
            for prop, pauid, pid, typ, optional, unique in props:
                if pid is None:
                    pid = dynamic_pid[(name, prop)]
                w("            PropDef {")
                w(f"                name: {s(prop)}, auid: {s(pauid)}, pid: {pid},")
                w(f"                typ: {s(typ)}, optional: {'true' if optional else 'false'}, unique: {'true' if unique else 'false'},")
                w("            },")
            w("        ],")
        else:
            w("        props: &[],")
        w("    },")
    w("];")
    w("")
    w("pub static TYPES: &[TypeDef] = &[")
    for name in types:
        row = B.TYPES[name]
        kind = row[0]
        w("    TypeDef {")
        w(f"        name: {s(name)}, auid: {s(row[1])}, kind: TypeKind::", )
        k = []
        if kind == "int":
            k.append(f"Int {{ size: {row[2]}, signed: {'true' if row[3] else 'false'} }}")
        elif kind == "enum":
            vals = ", ".join(f"({v}, {s(n)})" for v, n in row[3])
            k.append(f"Enum {{ element: {s(row[2])}, values: &[{vals}] }}")
        elif kind == "extenum":
            vals = ", ".join(f"({s(a)}, {s(n)})" for a, n in row[2])
            k.append(f"ExtEnum {{ values: &[{vals}] }}")
        elif kind == "record":
            vals = ", ".join(f"({s(n)}, {s(t)})" for n, t in row[2])
            k.append(f"Record {{ members: &[{vals}] }}")
        elif kind == "fixed":
            k.append(f"Fixed {{ element: {s(row[2])}, count: {row[3]} }}")
        elif kind == "varray":
            k.append(f"VarArray({s(row[2])})")
        elif kind == "set":
            k.append(f"Set({s(row[2])})")
        elif kind == "string":
            k.append(f"String({s(row[2])})")
        elif kind == "stream":
            k.append("Stream")
        elif kind == "opaque":
            k.append("Opaque")
        elif kind == "char":
            k.append("Char")
        elif kind == "genericchar":
            k.append(f"GenericChar({row[2]})")
        elif kind == "indirect":
            k.append("Indirect")
        elif kind == "rename":
            k.append(f"Rename({s(row[2])})")
        elif kind == "strongref":
            k.append(f"StrongRef({s(row[2])})")
        elif kind == "weakref":
            vals = ", ".join(f"({s(c)}, {s(p)})" for c, p in row[3])
            k.append(f"WeakRef {{ target: {s(row[2])}, path: &[{vals}] }}")
        else:
            raise SystemExit(f"unhandled type kind {kind} for {name}")
        # append kind on the TypeDef line (the text above leaves the line open)
        lines[-1] = lines[-1] + k[0] + ","
        w("    },")
    w("];")
    w("")
    w("pub const ROOT_CLASS: &str = \"b3b398a5-1c90-11d4-8053-080036210804\";")
    w("pub const AAF_4K_SIGNATURE: &str = \"0d010201-0200-0000-060e-2b3403020101\";")
    w("")
    for name, kind in DEFINITIONS.items():
        assert name in B.DEFINITIONS[kind], name
        const = "DEF_" + name.upper()
        w(f"pub const {const}: &str = \"{B.DEFINITIONS[kind][name]}\";")
    w("")
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {out} ({len(classes)} classes, {len(types)} types, {out.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
