#!/usr/bin/env python3
# SPDX-FileCopyrightText: © 2026 sweatshopking
# SPDX-License-Identifier: GPL-3.0-or-later
"""Writes assets/models/eraser.onnx: how the model that fills in what's removed from a photo is put together.

That's big-lama, by Roman Suvorov and others (https://github.com/advimman/lama, Apache 2.0). Its numbers aren't in
there: they stay in the file its users have shared since 2022, which Photos fetches and checks, and the file made here
says where in it each one is. The model's Fourier steps are written as plain multiplications with fixed tables, so that
any engine can do them.

    pip install torch onnx onnxruntime
    tools/make-eraser.py big-lama.pt            # writes it, and compares the result with the original's
"""
import hashlib
import pathlib
import sys
import zipfile

import numpy as np
import onnx
import torch
from onnx import TensorProto as T, helper as h

SUM = "344c77bbcb158f17dd143070d1e789f38a66c04202311ae3a258ef66667a9ea9"
SIDE = 512
N = SIDE // 8  # what the middle part works on
file = pathlib.Path(sys.argv[1])
assert hashlib.sha256(file.read_bytes()).hexdigest() == SUM, "another file"
real = torch.jit.load(file, map_location="cpu").eval()
weights = real.state_dict()

# where each row of numbers is in the file (nothing in it is compressed)
raw = file.read_bytes()
places = {}
with zipfile.ZipFile(file) as z:
    for i in z.infolist():
        if "/data/" in i.filename and i.file_size:
            assert i.compress_type == zipfile.ZIP_STORED
            a = i.header_offset
            at = a + 30 + int.from_bytes(raw[a + 26:a + 28], "little") + int.from_bytes(raw[a + 28:a + 30], "little")
            places.setdefault(raw[at:at + i.file_size], at)

nodes, tables, used = [], {}, set()


def weight(name):
    if name not in used:
        used.add(name)
        w = weights[name].numpy()
        assert w.dtype == np.float32
        t = T(name=name, data_type=T.FLOAT, dims=w.shape, data_location=T.EXTERNAL)
        for k, v in dict(location="big-lama.pt", offset=places[w.tobytes()], length=w.nbytes).items():
            t.external_data.add(key=k, value=str(v))
        tables[name] = t
    return name


def table(name, v):
    if name not in tables:
        tables[name] = onnx.numpy_helper.from_array(np.asarray(v), name)
    return name


def op(kind, *of, **how):
    out = f"x{len(nodes)}"
    nodes.append(h.make_node(kind, list(of), [out], **how))
    return out


def conv(x, name, pad=0, stride=1, bias=False):
    if pad:
        x = op("Pad", x, table(f"pad{pad}", np.array([0, 0, pad, pad] * 2, np.int64)), mode="reflect")
    more = [weight(name + ".bias")] if bias else []
    k = weights[name + ".weight"].shape[-1]
    return op("Conv", x, weight(name + ".weight"), *more, strides=[stride] * 2, kernel_shape=[k, k])


def even(x, name):
    return op("BatchNormalization", x, *(weight(f"{name}.{k}") for k in ("weight", "bias", "running_mean", "running_var")))


a = 2 * np.pi / N
k, n, half = np.arange(N), np.arange(N), np.arange(N // 2 + 1)
full = np.outer(k, n) * a
part = np.outer(n, half) * a
twice = np.where((half == 0) | (half == N // 2), 1.0, 2.0)
f = lambda v: (v / np.sqrt(N)).astype(np.float32)
C, S = table("cos", f(np.cos(full))), table("sin", f(np.sin(full)))
CW, SW = table("cos_w", f(np.cos(part))), table("sin_w", f(np.sin(part)))
CB, SB = table("cos_back", f(np.cos(part).T * twice[:, None])), table("sin_back", f(np.sin(part).T * twice[:, None]))


def waves(x, name, c):
    """The Fourier unit: to waves, each one's two numbers next to each other, a step there, and back."""
    re, im = op("MatMul", x, CW), op("MatMul", x, SW)  # (x · e^-i: im is taken away)
    r = op("Sub", op("MatMul", C, re), op("MatMul", S, im))
    i = op("Neg", op("Add", op("MatMul", C, im), op("MatMul", S, re)))
    three = table(f"apart{c}", np.array([1, c, 1, N, N // 2 + 1], np.int64))
    both = op("Concat", op("Reshape", r, three), op("Reshape", i, three), axis=2)
    x = op("Reshape", both, table(f"flat{c}", np.array([1, 2 * c, N, N // 2 + 1], np.int64)))
    x = op("Relu", even(conv(x, name + ".conv_layer"), name + ".bn"))
    x = op("Reshape", x, table(f"pairs{c}", np.array([1, c, 2, N, N // 2 + 1], np.int64)))
    r, i = (op("Gather", x, table(f"n{j}", np.array(j, np.int64)), axis=2) for j in (0, 1))
    re = op("Sub", op("MatMul", C, r), op("MatMul", S, i))
    im = op("Add", op("MatMul", C, i), op("MatMul", S, r))
    return op("Sub", op("MatMul", re, CB), op("MatMul", im, SB))


def wide(x, name, stride=1):
    assert stride == 1
    x = op("Relu", even(conv(x, name + ".conv1.0"), name + ".conv1.1"))
    c = weights[name + ".conv1.0.weight"].shape[0]
    return conv(op("Add", x, waves(x, name + ".fu", c)), name + ".conv2")


def step(l, g, name):
    a = op("Add", conv(l, name + ".ffc.convl2l", 1), conv(g, name + ".ffc.convg2l", 1))
    b = op("Add", conv(l, name + ".ffc.convl2g", 1), wide(g, name + ".ffc.convg2g"))
    return op("Relu", even(a, name + ".bn_l")), op("Relu", even(b, name + ".bn_g"))


m = "generator.model."
hole = op("Sub", table("one", np.float32(1)), "mask")
x = op("Concat", op("Mul", "image", hole), "mask", axis=1)
x = op("Relu", even(conv(x, m + "1.ffc.convl2l", 3), m + "1.bn_l"))
for i in (2, 3):
    x = op("Relu", even(conv(x, f"{m}{i}.ffc.convl2l", 1, 2), f"{m}{i}.bn_l"))
l = op("Relu", even(conv(x, m + "4.ffc.convl2l", 1, 2), m + "4.bn_l"))
g = op("Relu", even(conv(x, m + "4.ffc.convl2g", 1, 2), m + "4.bn_g"))
for i in range(5, 23):
    l2, g2 = step(*step(l, g, f"{m}{i}.conv1"), f"{m}{i}.conv2")
    l, g = op("Add", l, l2), op("Add", g, g2)
x = op("Concat", l, g, axis=1)
for i in (24, 27, 30):
    x = op("ConvTranspose", x, weight(f"{m}{i}.weight"), weight(f"{m}{i}.bias"),
           strides=[2, 2], pads=[1] * 4, output_padding=[1, 1], kernel_shape=[3, 3])
    x = op("Relu", even(x, f"{m}{i + 1}"))
x = op("Sigmoid", conv(x, m + "34", 3, bias=True))
nodes[-1].output[0] = "filled"
left = {k for k in weights if not k.endswith("num_batches_tracked")} - used
assert not left, left

shape = lambda c: [1, c, SIDE, SIDE]
model = h.make_model(
    h.make_graph(nodes, "eraser",
                 [h.make_tensor_value_info("image", T.FLOAT, shape(3)), h.make_tensor_value_info("mask", T.FLOAT, shape(1))],
                 [h.make_tensor_value_info("filled", T.FLOAT, shape(3))], list(tables.values())),
    opset_imports=[h.make_opsetid("", 17)], ir_version=8, producer_name="DriveDeck Photos")
out = pathlib.Path(__file__).parent.parent / "assets/models/eraser.onnx"
out.parent.mkdir(exist_ok=True)
out.write_bytes(model.SerializeToString())
print(out, out.stat().st_size, "bytes")

# the same as the original?
import onnxruntime
import tempfile
with tempfile.TemporaryDirectory() as t:
    t = pathlib.Path(t)
    (t / "eraser.onnx").write_bytes(out.read_bytes())
    (t / "big-lama.pt").write_bytes(raw)
    s = onnxruntime.InferenceSession(t / "eraser.onnx")
    np.random.seed(1)
    y, x = np.mgrid[:SIDE, :SIDE] / SIDE
    image = np.stack([x, y, (np.sin(x * 40) + 1) / 2]).astype(np.float32)[None]
    mask = ((x - .5) ** 2 + (y - .4) ** 2 < .03).astype(np.float32)[None, None]
    ours = s.run(None, dict(image=image, mask=mask))[0]
    with torch.no_grad():
        theirs = real(torch.from_numpy(image), torch.from_numpy(mask)).numpy()
    far = np.abs((ours - theirs) * mask).max()
    print("furthest from the original, of 1:", far)
    assert far < 1e-3
