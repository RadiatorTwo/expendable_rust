# Contact sheet: up to 24 evenly spaced pictures of a folder, 6 a row, file names on top.
# python -I scripts/sheet.py <folder> <out.png>
import sys, glob, os
from PIL import Image, ImageDraw
files = sorted(glob.glob(sys.argv[1] + "/*.png"))
step = max(1, len(files)//24)
files = files[::step][:24]
W,H=213,160; cols=6; rows=(len(files)+cols-1)//cols
sheet = Image.new("RGB",(cols*W,rows*(H+12)),"black")
d=ImageDraw.Draw(sheet)
for i,f in enumerate(files):
    im=Image.open(f).convert("RGB").resize((W,H))
    x,y=(i%cols)*W,(i//cols)*(H+12)
    sheet.paste(im,(x,y+12)); d.text((x+2,y),os.path.basename(f),fill="yellow")
sheet.save(sys.argv[2])
