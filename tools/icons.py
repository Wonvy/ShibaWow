"""把大图标压成内置用的小图标：python tools/icons.py <原图文件夹>
文件名用 apps.txt 里的名称。需要 Pillow 和 numpy。"""
import sys, pathlib
import numpy as np
from PIL import Image, ImageDraw

SIZE, COLORS = 72, 64
out = pathlib.Path(__file__).parent.parent / "assets/icons"
for f in sorted(pathlib.Path(sys.argv[1]).iterdir()):
    im = Image.open(f).convert("RGBA")
    im = im.crop(im.getchannel("A").point(lambda a: 255 * (a > 8)).getbbox())
    if f.stem == "MonoFocus":  # 纯黑图标在深色界面上看不见，垫一块浅底
        n = 512; tile = Image.new("RGBA", (n, n)); ImageDraw.Draw(tile).rounded_rectangle((0, 0, n - 1, n - 1), 110, fill="#f2f2f4")
        im.thumbnail((340, 340)); tile.alpha_composite(im, ((n - im.width) // 2, (n - im.height) // 2)); im = tile
    im.thumbnail((SIZE, SIZE), Image.LANCZOS)
    full = Image.new("RGBA", (SIZE, SIZE)); full.paste(im, ((SIZE - im.width) // 2, (SIZE - im.height) // 2))
    a = np.asarray(full).astype(float); px = a.reshape(-1, 4).copy(); px[:, :3] *= px[:, 3:] / 255  # 预乘后再聚类
    rng = np.random.default_rng(1); pal = px[rng.choice(len(px), COLORS, False)]; pal[0] = 0
    for _ in range(40):
        near = ((px[:, None] - pal[None]) ** 2).sum(2).argmin(1)
        for k in range(1, COLORS):
            pal[k] = px[near == k].mean(0) if (near == k).any() else px[((px - pal[near]) ** 2).sum(1).argmax()]
    near = ((px[:, None] - pal[None]) ** 2).sum(2).argmin(1)
    rgb = np.where(pal[:, 3:] > 0, pal[:, :3] * 255 / np.maximum(pal[:, 3:], 1), 0).clip(0, 255).round().astype(np.uint8)
    p = Image.fromarray(near.reshape(SIZE, SIZE).astype(np.uint8), "P"); p.putpalette(rgb.tobytes())
    p.save(out / f"{f.stem}.png", optimize=True, transparency=bytes(pal[:, 3].round().astype(np.uint8)))
