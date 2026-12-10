"""색 테마마다 쓰는 베리 우표·로딩 그림·탭 아이콘을 만든다.

블루베리 우표(frontend/src/design/assets/blueberry-stamp.png)가 원본이다. 테두리·물결·POST·잎은 그대로 두고 잉크 색만 바꾸며,
열매와 소인은 SVG로 새로 그려 합성한다. SVG는 Chrome(playwright-core, frontend/node_modules)으로 4배 크기로 그린 뒤 줄인다.

  python3 scripts/berry_art.py [--strawberry #A50D1A] [--raspberry #7A1440]

만드는 파일(frontend/src/design/assets): <베리>-stamp.png(256), <베리>-favicon.png(32), <베리>-fruit.png(로딩 화면),
blueberry-fruit.png(원본 우표에서 열매와 잎을 오린 것).
"""
import argparse, math, subprocess, tempfile
from pathlib import Path
from PIL import Image

ROOT=Path(__file__).resolve().parent.parent
ASSETS=ROOT/"frontend/src/design/assets"
RENDER=Path(__file__).resolve().parent/"berry_art_render.mjs"
SRC=ASSETS/"blueberry-stamp.png"
# 로딩 화면에 쓰는 우표 안 영역(x, y, 너비, 높이)과, 블루베리 열매·잎 윤곽.
FRUIT_BOX=(24,29,156,183)
BLUEBERRY_CLIP="M32 44 C52 49 55 28 88 34 C111 37 119 58 120 74 C128 70 134 48 143 54 Q148 58 140 66 Q128 77 128 99 L138 91 143 99 152 99 155 106 164 109 158 115 C183 125 182 155 168 176 C155 195 134 198 116 184 C102 212 66 217 43 196 C21 177 24 140 43 120 Q54 110 67 107 L72 101 79 108 89 108 99 101 96 113 Q103 106 117 104 Q121 90 124 80 Q109 97 100 111 L89 108 Q98 94 111 80 C78 108 46 94 32 44Z"
PAPER=(250,238,212); NAVY=(0,20,84)
GREEN="#2E6B1C"; GREEN_DK="#1F4D12"
P="#FAEED4"
def hexrgb(h): return tuple(int(h[i:i+2],16) for i in (1,3,5))

def base(ink):
  im=Image.open(SRC).convert("RGBA"); px=im.load(); W,H=im.size
  ink=hexrgb(ink)
  dv=[NAVY[i]-PAPER[i] for i in range(3)]; dd=sum(d*d for d in dv)
  for y in range(H):
    for x in range(W):
      p=px[x,y]
      if p[3]==0: continue
      g = p[1]>p[0]+15 and p[1]>p[2]+5
      if 30<=x<=232 and 27<=y<=210 and not (x>=176 and y>=135) and not g:
        px[x,y]=PAPER+(p[3],); continue
      if g: continue
      t=sum((p[i]-PAPER[i])*dv[i] for i in range(3))/dd
      t=max(0,min(1,t))
      px[x,y]=tuple(round(PAPER[i]+(ink[i]-PAPER[i])*t) for i in range(3))+(p[3],)
  return im

def berry_path(cx,y0,w,h):
  return (f"M{cx},{y0+0.04*h} C{cx-0.22*w},{y0-0.03*h} {cx-0.5*w},{y0+0.01*h} {cx-0.5*w},{y0+0.27*h} "
          f"C{cx-0.5*w},{y0+0.56*h} {cx-0.2*w},{y0+0.9*h} {cx},{y0+h} "
          f"C{cx+0.2*w},{y0+0.9*h} {cx+0.5*w},{y0+0.56*h} {cx+0.5*w},{y0+0.27*h} "
          f"C{cx+0.5*w},{y0+0.01*h} {cx+0.22*w},{y0-0.03*h} {cx},{y0+0.04*h}Z")

def rasp_path(cx,y0,w,h):
  return (f"M{cx},{y0+0.02*h} C{cx-0.3*w},{y0} {cx-0.5*w},{y0+0.14*h} {cx-0.5*w},{y0+0.4*h} "
          f"C{cx-0.5*w},{y0+0.72*h} {cx-0.24*w},{y0+h} {cx},{y0+h} "
          f"C{cx+0.24*w},{y0+h} {cx+0.5*w},{y0+0.72*h} {cx+0.5*w},{y0+0.4*h} "
          f"C{cx+0.5*w},{y0+0.14*h} {cx+0.3*w},{y0} {cx},{y0+0.02*h}Z")

def hatch(id_, ink, angle=-35):
  return (f'<pattern id="{id_}" width="3" height="3" patternUnits="userSpaceOnUse" patternTransform="rotate({angle})">'
          f'<rect width="3" height="1.1" fill="{P}"/></pattern>')

def calyx(cx,cy,r,n=6,rot=-90):
  pts=[]
  for i in range(n*2):
    a=math.radians(rot+i*180/n); rr=r if i%2==0 else r*0.32
    pts.append(f"{cx+rr*math.cos(a)*1.25:.1f},{cy+rr*math.sin(a)*0.62:.1f}")
  return f'<polygon points="{" ".join(pts)}" fill="{GREEN}" stroke="{GREEN_DK}" stroke-width="1.2" stroke-linejoin="round"/>'

def strawberry(cx,y0,w,h,ink,key):
  d=berry_path(cx,y0,w,h)
  s=[f'<clipPath id="c{key}"><path d="{d}"/></clipPath>',
     f'<path d="{d}" fill="none" stroke="{P}" stroke-width="{6 if key=="a" else 0}"/>',
     f'<path d="{d}" fill="{ink}" stroke="{ink}" stroke-width="2"/>',
     f'<g clip-path="url(#c{key})">',
     f'<ellipse cx="{cx+0.28*w}" cy="{y0+0.62*h}" rx="{0.26*w}" ry="{0.30*h}" fill="url(#h{key})" opacity=".95"/>',
     f'<path d="M{cx-0.4*w},{y0+0.36*h} q{0.02*w},{-0.2*h} {0.2*w},{-0.24*h}" fill="none" stroke="{P}" stroke-width="2.4" stroke-linecap="round"/>']
  row=0; y=y0+0.22*h
  while y<y0+0.92*h:
    off=(row%2)*0.07*w; x=cx-0.5*w+off
    while x<cx+0.5*w:
      s.append(f'<path d="M{x:.1f},{y-2.6:.1f} q1.8,2.6 0,4.6 q-1.8,-2 0,-4.6z" fill="{P}"/>')
      x+=0.14*w
    y+=0.115*h; row+=1
  s.append('</g>')
  s.append(calyx(cx,y0+0.11*h,0.2*w))
  return "".join(s)

def raspberry(cx,y0,w,h,ink,key):
  d=rasp_path(cx,y0,w,h)
  s=[f'<clipPath id="c{key}"><path d="{d}"/></clipPath>',f'<path d="{d}" fill="none" stroke="{P}" stroke-width="{7 if key=="a" else 0}"/>',f'<path d="{d}" fill="{ink}"/>',f'<g clip-path="url(#c{key})">']
  r=w*0.12; dy=r*1.55; row=0; y=y0+0.1*h
  while y<y0+h+r:
    off=(row%2)*r*0.95; x=cx-0.5*w-r+off
    while x<cx+0.5*w+r:
      s.append(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r:.1f}" fill="{ink}" stroke="{P}" stroke-width="1.2"/>')
      s.append(f'<path d="M{x-r*0.55:.1f},{y-r*0.05:.1f} a{r*0.6:.1f},{r*0.6:.1f} 0 0 1 {r*0.5:.1f},{-r*0.5:.1f}" fill="none" stroke="{P}" stroke-width="1.3" stroke-linecap="round"/>')
      x+=r*1.9
    y+=dy; row+=1
  s.append('</g>')
  s.append(f'<path d="{d}" fill="none" stroke="{ink}" stroke-width="2.2"/>')
  s.append(calyx(cx,y0+0.05*h,0.2*w))
  return "".join(s)

def postmark(word,ink):
  cx,cy=191,80
  return (f'<g fill="none" stroke="{ink}"><circle cx="{cx}" cy="{cy}" r="43" stroke-width="2.6"/><circle cx="{cx}" cy="{cy}" r="27" stroke-width="1.6"/></g>'
    f'<path id="top" d="M{cx-35},{cy} A35,35 0 0 1 {cx+35},{cy}" fill="none"/>'
    f'<path id="bot" d="M{cx-35},{cy} A35,35 0 0 0 {cx+35},{cy}" fill="none"/>'
    f'<text font-family="Georgia" font-weight="700" font-size="{11.5 if len(word)>9 else 12.5}" fill="{ink}" letter-spacing=".4">'
    f'<textPath href="#top" startOffset="50%" text-anchor="middle" dominant-baseline="central">{word}</textPath></text>'
    f'<text font-family="Georgia" font-weight="700" font-size="12.5" fill="{ink}" letter-spacing="3">'
    f'<textPath href="#bot" startOffset="50%" text-anchor="middle" dominant-baseline="central">MAIL</textPath></text>'
    f'<g fill="{ink}"><polygon points="{star(cx-35,cy)}"/><polygon points="{star(cx+35,cy)}"/></g>'
    f'<g fill="none" stroke="{ink}" stroke-width="1.8" stroke-linejoin="round"><rect x="{cx-12}" y="{cy-8}" width="24" height="16"/>'
    f'<path d="M{cx-12},{cy-8} L{cx},{cy+2} L{cx+12},{cy-8}"/></g>')

def star(x,y,r=4.2):
  return " ".join(f"{x+(r if i%2==0 else r*0.42)*math.cos(math.radians(-90+i*36)):.1f},{y+(r if i%2==0 else r*0.42)*math.sin(math.radians(-90+i*36)):.1f}" for i in range(10))

def stems():
  return (f'<path d="M118,84 C112,92 104,100 98,110 M120,82 C128,88 134,98 138,112" fill="none" stroke="{GREEN}" stroke-width="3.2" stroke-linecap="round"/>')

def svg(fruit,ink,with_post=True):
  if fruit=="strawberry":
    body=stems()+strawberry(138,110,70,84,ink,"b")+strawberry(88,106,94,102,ink,"a")
  else:
    body=stems()+raspberry(139,110,64,76,ink,"b")+raspberry(90,108,84,94,ink,"a")
  word=fruit.upper()
  return (f'<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 256 256"><defs>{hatch("ha",ink)}{hatch("hb",ink)}</defs>'
          f'{body}{postmark(word,ink) if with_post else ""}</svg>')

def render(svg_text,width,height,size):
  """SVG를 Chrome으로 width×height 픽셀에 그려 size 크기 RGBA 이미지로 돌려준다."""
  with tempfile.TemporaryDirectory() as work:
    svg=Path(work)/"art.svg"; png=Path(work)/"art.png"
    svg.write_text(svg_text)
    subprocess.run(["node",str(RENDER),str(svg),str(png),f"{width}x{height}"],check=True)
    return Image.open(png).convert("RGBA").resize(size,Image.LANCZOS)

def blueberry_fruit():
  import base64
  data=base64.b64encode(SRC.read_bytes()).decode()
  x,y,w,h=FRUIT_BOX
  s=(f'<svg xmlns="http://www.w3.org/2000/svg" width="{w*4}" height="{h*4}" viewBox="{x} {y} {w} {h}" style="display:block">'
     f'<defs><clipPath id="c"><path d="{BLUEBERRY_CLIP}"/></clipPath></defs>'
     f'<image href="data:image/png;base64,{data}" width="256" height="256" clip-path="url(#c)"/></svg>')
  render(s,w*4,h*4,(w,h)).save(ASSETS/"blueberry-fruit.png")

def berry(fruit,ink):
  b=base(ink); b.alpha_composite(render(svg(fruit,ink),1024,1024,(256,256)))
  b.save(ASSETS/f"{fruit}-stamp.png")
  b.resize((32,32),Image.LANCZOS).save(ASSETS/f"{fruit}-favicon.png")
  # 로딩 그림: 새로 그린 열매에 원본의 초록 잎·줄기를 더한 모양만 남긴다.
  fo=render(svg(fruit,ink,False),1024,1024,(256,256)).load()
  src=Image.open(SRC).convert("RGBA").load()
  mask=Image.new("L",b.size,0); mp=mask.load()
  for y in range(256):
    for x in range(256):
      p=src[x,y]; leaf=p[3]>0 and p[1]>p[0]+15 and p[1]>p[2]+5 and x<150 and y<120
      mp[x,y]=max(fo[x,y][3],255 if leaf else 0)
  x,y,w,h=FRUIT_BOX
  f=b.copy(); f.putalpha(mask); f.crop((x,y,x+w,y+h)).save(ASSETS/f"{fruit}-fruit.png")

if __name__=="__main__":
  parser=argparse.ArgumentParser(description="베리 테마 그림을 만든다.")
  parser.add_argument("--strawberry",default="#A50D1A",help="스트로베리 우표 잉크 색")
  parser.add_argument("--raspberry",default="#7A1440",help="라즈베리 우표 잉크 색")
  args=parser.parse_args()
  berry("strawberry",args.strawberry)
  berry("raspberry",args.raspberry)
  blueberry_fruit()
