#!/usr/bin/env python3
"""Every text of Photos into po/drivedeck-photos.pot, and new ones (still empty) into each language.
Run it after changing a text: tools/texts.py. `tools/texts.py --left de` lists what de still lacks."""
import ast, json, pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
POT = ROOT / "po/drivedeck-photos.pot"
LIT = r'"(?:\\.|[^"\\])*"'

def entries(text):
    """[(id, plural or None, {0: text, ...})], in the file's order"""
    out = []
    for block in re.split(r"\n\s*\n", text):
        parts, key = {}, None
        for line in block.splitlines():
            if m := re.match(r'(msgid|msgid_plural|msgstr(?:\[\d\])?)\s+(".*")$', line):
                key = m[1]; parts[key] = ast.literal_eval(m[2])
            elif line.startswith('"') and key:
                parts[key] += ast.literal_eval(line)
        if parts.get("msgid"):
            strs = {int(k[7]) if k != "msgstr" else 0: v for k, v in parts.items() if k.startswith("msgstr")}
            out.append((parts["msgid"], parts.get("msgid_plural"), strs))
    return out

def without_tests(text):
    # (with its texts in it: "mod pretend;" is only the name of another file)
    cut = re.search(r"\n#\[cfg\(test\)\]\nmod \w+ \{", text)
    return text[: cut.start()] if cut else text

def rust():
    for f in sorted((ROOT / "src").rglob("*.rs")):
        text = without_tests(f.read_text())
        for m in re.finditer(rf"\btr!\(\s*({LIT})(?:\s*\|\s*({LIT}))?", text):
            yield tuple(ast.literal_eval(x) if x else None for x in m.groups())

def write(path, head, items):
    q = lambda s: json.dumps(s, ensure_ascii=False)
    out = [head.rstrip("\n")]
    for id, plural, strs in items:
        block = [f"msgid {q(id)}"]
        if plural:
            block.append(f"msgid_plural {q(plural)}")
            block += [f"msgstr[{i}] {q(s)}" for i, s in sorted(strs.items())]
        else:
            block.append(f"msgstr {q(strs.get(0, ''))}")
        out.append("\n".join(block))
    path.write_text("\n\n".join(out) + "\n")

def forms(lang):
    return {"ja": 1, "ko": 1, "zh_CN": 1, "ru": 3, "pl": 3, "cs": 3, "uk": 3}.get(lang, 2)

def main():
    if sys.argv[1:2] == ["--take"]: return take(sys.argv[2])
    tmp = ROOT / "target/window.pot"
    subprocess.run(["slint-tr-extractor", "--no-default-translation-context", "-o", tmp, *sorted(str(f) for f in (ROOT / "ui").glob("*.slint"))], cwd=ROOT, check=True)
    all = {}
    for id, plural in [(i, p) for i, p, _ in entries(tmp.read_text())] + list(rust()):
        if id not in all or plural: all[id] = plural
    write(POT, 'msgid ""\nmsgstr ""\n"Content-Type: text/plain; charset=UTF-8\\n"', [(i, p, dict.fromkeys(range(2 if p else 1), "")) for i, p in all.items()])
    for d in sorted((ROOT / "po").iterdir()):
        if not d.is_dir(): continue
        f = d / "LC_MESSAGES/drivedeck-photos.po"
        text = f.read_text(); head = text.split("\n\n")[0]
        have = {i: s for i, p, s in entries(text)}
        items = []
        for i, p in all.items():
            n = forms(d.name) if p else 1
            old = have.get(i, {})
            items.append((i, p, {k: old.get(k, "") for k in range(n)}))
        write(f, head, items)
        left = [i for i, _, s in items if not all_there(s)]
        print(f"{d.name}: {len(items)} texts, {len(left)} to translate")
        if sys.argv[1:] == ["--left", d.name]: print("\n".join(json.dumps(i, ensure_ascii=False) for i in left))

def spots(text):
    """The places filled in later, "{}" counted: "{} of {}" is the same as "{0} of {1}"."""
    n = iter(range(99))
    return sorted(m or str(next(n)) for m in re.findall(r"\{(\w*)\}", text))

def take(folder):
    """Takes translations in from folder/out-<language>.json ({"0": text or [forms], ...}, by the .pot's order)."""
    ids = entries(POT.read_text())
    for f in sorted(pathlib.Path(folder).glob("out-*.json")):
        lang = f.stem[4:]
        po = ROOT / f"po/{lang}/LC_MESSAGES/drivedeck-photos.po"
        said, items, bad = json.loads(f.read_text()), [], 0
        for k, (id, plural, _) in enumerate(ids):
            v = said.get(str(k), "")
            v = v if isinstance(v, list) else [v]
            want = forms(lang) if plural else 1
            # (a form for one number may leave the number out)
            loose = lambda t: [x for x in spots(t) if x != "n"] if plural else spots(t)
            wrong = len(v) != want or any(not t.strip() or loose(t) != loose(id) for t in v)
            wrong = wrong or id[:1].isspace() != v[0][:1].isspace() or id.count("\n") != v[0].count("\n")
            if wrong:
                bad += 1
                print(f"{lang} {k}: {id!r} -> {v!r}")
            items.append((id, plural, {i: "" if wrong else t for i, t in enumerate((v + [""] * want)[:want])}))
        write(po, po.read_text().split("\n\n")[0], items)
        print(f"{lang}: {len(items)} texts, {bad} refused")

def all_there(s): return bool(s) and all(s.values())

if __name__ == "__main__":
    main()
