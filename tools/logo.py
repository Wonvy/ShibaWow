"""生成主程序的图标：python tools/logo.py <放着 16.png … 256.png 的文件夹>
小尺寸用原图；128 和 256 压到 256 种颜色，肉眼看不出差别，体积小很多。需要 Pillow 和 numpy。"""
import io, pathlib, struct, sys
import numpy as np
from PIL import Image

src, out = pathlib.Path(sys.argv[1]), pathlib.Path(__file__).parent.parent / "assets"

def fewer(im, n=256):
    a = np.asarray(im).astype(np.float32); px = a.reshape(-1, 4).copy(); px[:, :3] *= px[:, 3:] / 255  # 预乘后再聚类
    rng = np.random.default_rng(1); some = px[rng.choice(len(px), min(len(px), 12000), False)]
    near = lambda p, pal: np.concatenate([((q[:, None] - pal[None]) ** 2).sum(2).argmin(1) for q in np.array_split(p, 16)])
    pal = np.unique(some.round(), axis=0); pal = pal[rng.choice(len(pal), n, False)]; pal[0] = 0
    for _ in range(25):
        k = near(some, pal)
        for i in range(1, n):
            if (k == i).any(): pal[i] = some[k == i].mean(0)
    rgb = np.where(pal[:, 3:] > 0, pal[:, :3] * 255 / np.maximum(pal[:, 3:], 1), 0)
    full = np.concatenate([rgb, pal[:, 3:]], 1).clip(0, 255).round().astype(np.uint8)
    return Image.fromarray(full[near(px, pal)].reshape(a.shape), "RGBA")

def png(size):
    im = Image.open(src / f"{size}.png").convert("RGBA")
    f = io.BytesIO(); (fewer(im) if size >= 128 else im).save(f, "PNG", optimize=True)
    return f.getvalue()

data = {s: png(s) for s in (16, 20, 24, 32, 40, 48, 64, 128, 256)}
(out / "icon").mkdir(exist_ok=True)
for s in (16, 32, 128, 256):  # macOS 用
    (out / f"icon/{s}.png").write_bytes(data[s])
use = [16, 20, 24, 32, 40, 48, 64, 256]  # Windows 用
head, body, at = struct.pack("<3H", 0, 1, len(use)), b"", 6 + 16 * len(use)
for s in use:
    head += struct.pack("<4B2H2I", s % 256, s % 256, 0, 0, 1, 32, len(data[s]), at + len(body)); body += data[s]
(out / "icon.ico").write_bytes(head + body)
print({s: len(d) for s, d in data.items()}, "ico", len(head + body))
