# Difference of two pictures, amplified x8 (black: the same), and how many pixels differ.
# python -I scripts/diff.py <a.png> <b.png> <out.png>
import sys
from PIL import Image, ImageChops
a = Image.open(sys.argv[1]).convert("RGB")
b = Image.open(sys.argv[2]).convert("RGB").resize(a.size)
d = ImageChops.difference(a, b)
d.point(lambda v: min(255, v * 8)).save(sys.argv[3])
n = sum(1 for p in d.getdata() if max(p) > 8)
print(f"{n} of {a.size[0] * a.size[1]} pixels differ by more than 8")
