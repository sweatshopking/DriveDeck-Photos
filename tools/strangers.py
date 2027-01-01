#!/usr/bin/env python3
# SPDX-FileCopyrightText: © 2026 sweatshopking
# SPDX-License-Identifier: GPL-3.0-or-later
"""Makes data/strangers.ddp (see `usual` in src/engine/faces.rs) and measures the grouping.

Only ever with public sets of photos. In a folder of their own (DIR):
  lfw.out, fairface.out    what the test engine::faces::tests::numbers_of_a_list wrote for LFW and for
                           FairFace's validation photos (padding 1.25), lfw_lab.npz and
                           fairface_lab.npz their notes (label; age, race)
  pets.out, dogs.out, dogs.who   the same of engine::pets::tests for COCO's cats and dogs and for
                           DogFaceNet (DDP_WHOLE=1), and whose each line of dogs.list is
  poor.npy                 the numbers (one long) of faces that SFace says little about, blurred or turned
                           away: under 8 long as they come out of it. Open Images' pictures, from half of
                           the photographers
make DIR       writes data/strangers.ddp, from half of FairFace, poor.npy, and half of COCO's pets
poor DIR       puts poor.npy's kinds into data/strangers.ddp, and leaves the others as they are
lists DIR      writes people.truth and pets.truth, with the other halves as strangers
score DIR      reads people.groups and pets.groups (library::people::tests::groups_of_a_list)
"""
import sys, numpy as np
from pathlib import Path

what, D = sys.argv[1], Path(sys.argv[2])
unit = lambda x: x / np.linalg.norm(x, axis=1, keepdims=True)


def rows(name, skip):
    r = [l.split() for l in open(D / name)]
    v = np.array([[float(a) for a in l] for l in r], np.float32)
    return v[:, 0].astype(int), v[:, 1:skip], v[:, skip:]


def middle(name):
    """The face nearest the middle of each photo: the one the notes are about."""
    i, at, x = rows(name, 6)
    off = np.hypot(at[:, 0] + at[:, 2] / 2 - .5, at[:, 1] + at[:, 3] / 2 - .5) - at[:, 2] / 2
    best = {}
    for n in np.argsort(-off):
        best[i[n]] = n
    k = np.array(sorted(best)); return k, x[[best[a] for a in k]]


def types(x, k, rng):
    c = x[rng.choice(len(x), k, replace=False)]
    for _ in range(30):
        a = (x @ c.T).argmax(1)
        c = unit(np.array([x[a == j].sum(0) if (a == j).any() else x[rng.integers(len(x))] for j in range(k)]))
    return c


def halves(n, seed=1):
    return np.random.default_rng(seed).random(n) < .5


def kinds(x, k, rng):
    # (an average of one or two photos would be somebody: only those of five or more)
    for more in range(k, 6 * k, k // 8):
        c = types(x, more, rng); n = np.bincount((x @ c.T).argmax(1), minlength=more)
        if (n >= 5).sum() >= k:
            break
    else:
        sys.exit(f'too few faces for {k} kinds of five')
    c = c[np.argsort(-n, kind='stable')[:k]]; print(k, 'kinds of at least', np.sort(n)[-k])
    return np.round(c / np.abs(c).max(1, keepdims=True) * 127).astype(np.int8).tobytes()


if what in ('make', 'poor'):
    file, rng = Path('data/strangers.ddp'), np.random.default_rng(2)
    if what == 'make':
        _, f = middle('fairface.out'); _, _, p = rows('pets.out', 7)
        people, pets = kinds(f[halves(len(f))], 256, rng), kinds(p[halves(len(p))], 64, rng)
    else:
        people, pets = (b := file.read_bytes())[:256 * 128], b[-64 * 384:]
    out = people + kinds(np.load(D / 'poor.npy'), 64, np.random.default_rng(5)) + pets
    file.write_bytes(out); print(len(out), 'bytes')
elif what == 'lists':
    a, x = middle('lfw.out'); lab = np.load(D / 'lfw_lab.npz')['label'][a]
    keep = np.concatenate([np.where(lab == p)[0][:40] for p in np.unique(lab)])
    b, f = middle('fairface.out'); h = ~halves(len(f)); n = np.load(D / 'fairface_lab.npz')
    who = np.concatenate([lab[keep], 100000 + b[h]])
    np.savez(D / 'people_who.npz', who=who, age=np.concatenate([np.full(len(keep), -1), n['age'][b[h]]]),
             race=np.concatenate([np.full(len(keep), -1), n['race'][b[h]]]))
    write = lambda name, kind, v: open(D / name, 'w').writelines(f"{kind} {' '.join(map(repr, map(float, r)))}\n" for r in v)
    write('people.truth', 0, np.concatenate([x[keep], f[h]]))
    di, _, d = rows('dogs.out', 7); w = open(D / 'dogs.who').read().split('\n'); pi, at, p = rows('pets.out', 7); h = ~halves(len(p))
    names = {k: i for i, k in enumerate(dict.fromkeys(w))}
    np.savez(D / 'pets_who.npz', who=np.concatenate([[names[w[i]] for i in di], 100000 + np.arange(h.sum())]),
             kind=np.concatenate([np.full(len(di), -1), at[h, 0]]))
    write('pets.truth', 1, np.concatenate([d, p[h]]))
else:
    for n in ('people', 'pets'):
        if not (D / f'{n}.groups').exists(): continue
        z = np.load(D / f'{n}_who.npz'); who = z['who']; g = np.array([int(l) for l in open(D / f'{n}.groups')])
        pairs = lambda v: (np.unique(v, return_counts=True)[1].astype(float) ** 2).sum() / 2 - len(v) / 2
        both = pairs(who.astype(np.int64) * (1 << 42) + (g + (1 << 41)))
        size = dict(zip(*np.unique(g, return_counts=True)))
        big = [p for p, c in zip(*np.unique(who, return_counts=True)) if c >= 5]
        most = [np.unique(g[who == p], return_counts=True)[1].max() / (who == p).sum() for p in big]
        shared = np.array([size[a] > 1 for a in g]); lone = who >= 100000
        # of the groups the page would show (3 or more): how many hold more than one
        show = [a for a, c in size.items() if c >= 3]; mixed = sum(len(np.unique(who[g == a])) > 1 for a in show)
        print(f'{n}: right of what is together {both / pairs(g):.4f}, together of what is right {both / pairs(who):.3f}, '
              f'biggest part of someone in 5+ photos {np.mean(most):.3f}, shown {len(show)} of them mixed {mixed}, biggest {max(size.values())}')
        k = z['race'] if n == 'people' else z['kind']
        for age, t in (((0,), '0-2'), ((1,), '3-9'), (range(2, 9), 'older')) if n == 'people' else (((), ''),):
            row = []
            for r in np.unique(k[lone]):
                i = lone & (k == r) & (np.isin(z['age'], age) if n == 'people' else True); row.append(f'{shared[i].mean() * 100:.1f}')
            print('  strangers put with someone, %, by group', t, ' '.join(row))
