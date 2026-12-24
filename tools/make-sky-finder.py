#!/usr/bin/env python3
# SPDX-FileCopyrightText: © 2026 sweatshopking
# SPDX-License-Identifier: GPL-3.0-or-later
"""Writes assets/models/sky.onnx: the small model that finds the sky in a photo.

It's a U²-Net (the small one, 2 MB) that xiongzhu666 taught what sky is, and shares under the MIT licence:
https://github.com/xiongzhu666/Sky-Segmentation-and-Post-processing. There it's in the form another engine (ncnn) reads;
this turns it into ONNX, number for number.

    pip install numpy onnx onnxruntime
    tools/make-sky-finder.py skysegsmall_sim-opt-fp16.param skysegsmall_sim-opt-fp16.bin
"""
import hashlib
import pathlib
import sys

import numpy as np
import onnx
from onnx import TensorProto as T, helper as h

param, numbers = (pathlib.Path(p).read_bytes() for p in sys.argv[1:3])
SUMS = [hashlib.sha256(d).hexdigest() for d in (param, numbers)]
print(*SUMS)
nodes, tables, at, names = [], [], 0, {}
last = None
for line in param.decode().splitlines()[2:]:
    kind, name, ins, outs, *rest = line.split()
    ins, outs = int(ins), int(outs)
    of, to, how = rest[:ins], rest[ins:ins + outs], dict(p.split("=") for p in rest[ins + outs:])
    n = lambda k, d=0: int(how.get(str(k), d))
    of = [names.get(o, o) for o in of]
    if kind == "Split":
        for t in to:
            names[t] = of[0]
        continue
    if kind == "Input":
        continue
    if kind == "Convolution":
        assert numbers[at:at + 4] == b"\x47\x6b\x30\x01", "half-precision numbers"
        k, size, out = n(1), n(6), n(0)
        w = np.frombuffer(numbers, np.float16, size, at + 4).reshape(out, -1, k, k)
        at += 4 + (size * 2 + 3) // 4 * 4
        b = np.frombuffer(numbers, np.float32, out, at)
        at += 4 * out
        assert n(5) == 1 and abs(b).max() < 100
        tables += [onnx.numpy_helper.from_array(w, name + ".w16"), onnx.numpy_helper.from_array(b.copy(), name + ".b")]
        nodes.append(h.make_node("Cast", [name + ".w16"], [name + ".w"], to=T.FLOAT))
        act = {0: None, 1: "Relu", 4: "Sigmoid"}[n(9)]
        mid = to[0] + ".flat" if act else to[0]
        nodes.append(h.make_node("Conv", [of[0], name + ".w", name + ".b"], [mid], kernel_shape=[k, k],
                                 strides=[n(3, 1)] * 2, pads=[n(4)] * 4, dilations=[n(2, 1)] * 2))
        if act:
            nodes.append(h.make_node(act, [mid], to))
    elif kind == "Pooling":
        assert n(0) == 0
        nodes.append(h.make_node("MaxPool", of, to, kernel_shape=[n(1)] * 2, strides=[n(2)] * 2, ceil_mode=1))
    elif kind == "Interp":
        assert n(0) == 2 and n(6) == 0
        tables.append(onnx.numpy_helper.from_array(np.array([n(3), n(4)], np.int64), name + ".size"))
        nodes.append(h.make_node("Resize", [of[0], "", "", name + ".to"], to, mode="linear",
                                 coordinate_transformation_mode="half_pixel"))
        nodes[-1].input[3] = name + ".to"
        nodes.insert(len(nodes) - 1, ("size", name, of[0]))
    elif kind == "Concat":
        assert n(0) == 0
        nodes.append(h.make_node("Concat", of, to, axis=1))
    elif kind == "BinaryOp":
        nodes.append(h.make_node({0: "Add", 2: "Mul"}[n(0)], of, to))
    elif kind == "Sigmoid":
        nodes.append(h.make_node("Sigmoid", of, to))
        last = last or to[0]
        print("sigmoid", name, to)
    else:
        raise SystemExit(line)
assert at == len(numbers), (at, len(numbers))

# (the engine wants all four sizes: how many colours there are is known from what goes in)
channels = {"input.1": 3}
sizes = {t.name: t for t in tables}
done = []
for x in nodes:
    if isinstance(x, tuple):
        _, name, of = x
        hw = onnx.numpy_helper.to_array(sizes[name + ".size"])
        done_size = np.array([1, channels[of], *hw], np.int64)
        tables.append(onnx.numpy_helper.from_array(done_size, name + ".to"))
        continue
    if x.op_type == "Conv":
        channels[x.output[0]] = sizes[x.input[1] + "16"].dims[0]
    elif x.op_type == "Concat":
        channels[x.output[0]] = sum(channels[i] for i in x.input)
    elif x.op_type != "Cast":
        channels[x.output[0]] = channels[x.input[0]]
    done.append(x)
tables = [t for t in tables if not t.name.endswith(".size")]
g = h.make_graph(done, "sky", [h.make_tensor_value_info("input.1", T.FLOAT, [1, 3, 384, 384])], [], tables)
SIDE = int(sys.argv[3]) if len(sys.argv) > 3 else 384
last = sys.argv[4] if len(sys.argv) > 4 else last
g.output.append(h.make_tensor_value_info(last, T.FLOAT, [1, 1, SIDE, SIDE]))
m = h.make_model(g, opset_imports=[h.make_opsetid("", 17)], ir_version=8, producer_name="DriveDeck Photos")
m = onnx.shape_inference.infer_shapes(m)
m.graph.ClearField("value_info")
onnx.checker.check_model(m)
out = pathlib.Path(__file__).parent.parent / "assets/models/sky.onnx"
out.write_bytes(m.SerializeToString())
print(out, out.stat().st_size, "bytes")
