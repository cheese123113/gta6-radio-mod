# puts the test pictures (tests.rs, RADIO_OUT) on a screenshot: picture.py <folder> [screenshot]
import sys,struct,glob,os
from PIL import Image
d=sys.argv[1]; bg=None
if len(sys.argv)>2: bg=Image.open(sys.argv[2]).convert("RGB").resize((2560,1440))
for f in sorted(glob.glob(d+"/*.raw")):
    b=open(f,"rb").read(); w,h=struct.unpack_from("<ii",b)
    im=Image.frombuffer("RGBa",(w,h),b[8:],"raw","BGRa",0,1).convert("RGBA")
    base=(bg.crop((40,(1440-h)//2,40+w,(1440-h)//2+h)) if bg else Image.new("RGB",(w,h),(96,120,130))).convert("RGBA")
    base.alpha_composite(im); base.convert("RGB").save(f[:-4]+".png")
