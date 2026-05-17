"""生成 Tauri 所需的 icon.png / icon.ico。"""
from pathlib import Path

try:
    from PIL import Image, ImageDraw
except ImportError:
    raise SystemExit("请先安装: pip install pillow")

icons_dir = Path(__file__).resolve().parent.parent / "src-tauri" / "icons"
icons_dir.mkdir(parents=True, exist_ok=True)

size = 256
img = Image.new("RGBA", (size, size), (244, 246, 248, 255))
draw = ImageDraw.Draw(img)
green = (7, 193, 96, 255)
draw.rounded_rectangle((24, 24, 232, 232), radius=40, fill=(255, 255, 255, 255), outline=green, width=8)
# 简易麦克风图标
cx = size // 2
draw.rounded_rectangle((cx - 28, 72, cx + 28, 148), radius=28, fill=green)
draw.arc((cx - 52, 120, cx + 52, 200), start=0, end=180, fill=green, width=10)
draw.line((cx, 200, cx, 228), fill=green, width=10)
draw.line((cx - 40, 228, cx + 40, 228), fill=green, width=10)

png_path = icons_dir / "icon.png"
ico_path = icons_dir / "icon.ico"
img.save(png_path)
img.save(ico_path, sizes=[(256, 256), (128, 128), (64, 64), (32, 32), (16, 16)])
print("已写入:", png_path, ico_path)
