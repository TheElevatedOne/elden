"""upscale.py MODEL.safetensors: pictures in on the standard input, four times as large out on the standard output.

Before each picture come its width and height (32 bits each), then three bytes per pixel; the answer is only pixels.
Textures repeat, so what is beyond an edge is what is at the opposite one. Needs PyTorch, safetensors and spandrel."""
import struct
import sys

import numpy as np
import spandrel
import torch
from safetensors.torch import load_file

TILE, EDGE = 256, 16


@torch.inference_mode()
def upscale(model, kind, picture):
    height, width, _ = picture.shape
    x = torch.from_numpy(picture).to("cuda").permute(2, 0, 1)[None].to(kind) / 255
    # More than once around for pictures smaller than the edge.
    ys = torch.arange(-EDGE, height + EDGE, device="cuda") % height
    xs = torch.arange(-EDGE, width + EDGE, device="cuda") % width
    x = x[:, :, ys][:, :, :, xs]
    out = torch.empty((height * 4, width * 4, 3), dtype=torch.uint8, device="cuda")
    for top in range(0, height, TILE):
        for left in range(0, width, TILE):
            h, w = min(TILE, height - top), min(TILE, width - left)
            part = model(x[:, :, top : top + h + 2 * EDGE, left : left + w + 2 * EDGE])[0]
            part = part[:, EDGE * 4 : (EDGE + h) * 4, EDGE * 4 : (EDGE + w) * 4].float().clamp(0, 1)
            out[top * 4 : (top + h) * 4, left * 4 : (left + w) * 4] = (part * 255 + 0.5).to(torch.uint8).permute(1, 2, 0)
    return out.cpu().numpy()


def main():
    model = spandrel.ModelLoader(device="cuda").load_from_state_dict(load_file(sys.argv[1])).eval()
    kind = torch.half if model.supports_half else torch.float32
    model.model.to(kind)
    source, sink = sys.stdin.buffer, sys.stdout.buffer
    while len(size := source.read(8)) == 8:
        width, height = struct.unpack("<II", size)
        picture = np.frombuffer(bytearray(source.read(width * height * 3)), np.uint8).reshape(height, width, 3)
        sink.write(upscale(model, kind, picture).tobytes())
        sink.flush()


main()
