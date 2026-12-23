#!/usr/bin/env python3
"""Draws Retro Shelf's pixel-art LiveArea pictures into vita/package/sce_sys/.

    python3 tools/pixel-art/draw.py

Needs Pillow. The pictures are committed; a build does not run this. Each one
is drawn on a small canvas, scaled up without smoothing and saved as an
indexed 8-bit PNG, the only form the Vita accepts. The system draws "Start"
over the bottom of the gate image and LiveArea writes the name and version as
text, so only the splash has the name drawn into it.
"""
import random
from pathlib import Path

from PIL import Image

def hexc(h): h=h.lstrip('#'); return tuple(int(h[i:i+2],16) for i in (0,2,4))+(255,)
class C:
    def __init__(s,w,h,bg=(0,0,0,0)):
        s.w,s.h=w,h; s.im=Image.new('RGBA',(w,h),bg); s.p=s.im.load()
    def px(s,x,y,c):
        if 0<=x<s.w and 0<=y<s.h and c: s.p[x,y]=c if isinstance(c,tuple) else hexc(c)
    def rect(s,x,y,w,h,c):
        for j in range(h):
            for i in range(w): s.px(x+i,y+j,c)
    def box(s,x,y,w,h,fill,out,hl=None,sh=None):
        s.rect(x,y,w,h,out); s.rect(x+1,y+1,w-2,h-2,fill)
        if hl: s.rect(x+1,y+1,w-2,1,hl); s.rect(x+1,y+1,1,h-2,hl)
        if sh: s.rect(x+1,y+h-2,w-2,1,sh); s.rect(x+w-2,y+1,1,h-2,sh)
    def blit(s,o,x,y,k=1):
        for j in range(o.h):
            for i in range(o.w):
                c=o.p[i,j]
                if c[3]:
                    for b in range(k):
                        for a in range(k): s.px(x+i*k+a,y+j*k+b,c)
    def disc(s,cx,cy,r,c):
        for j in range(-r,r+1):
            for i in range(-r,r+1):
                if i*i+j*j<=r*r+r*0.6: s.px(cx+i,cy+j,c)

# 5x7 font
F={'R':["1110","1001","1001","1110","1010","1001","1001"],
'E':["1111","1000","1000","1110","1000","1000","1111"],
'T':["11111","00100","00100","00100","00100","00100","00100"],
'O':["0110","1001","1001","1001","1001","1001","0110"],
'S':["0111","1000","1000","0110","0001","0001","1110"],
'H':["1001","1001","1001","1111","1001","1001","1001"],
'L':["1000","1000","1000","1000","1000","1000","1111"],
'F':["1111","1000","1000","1110","1000","1000","1000"]}
def text(c,s,x,y,k,col,shadow=None):
    cx=x
    for ch in s:
        if ch==' ': cx+=3*k; continue
        g=F[ch]
        for r,row in enumerate(g):
            for q,v in enumerate(row):
                if v=='1':
                    if shadow: c.rect(cx+q*k+k,y+r*k+k,k,k,shadow)
        cx+=(len(g[0])+1)*k
    cx=x
    for ch in s:
        if ch==' ': cx+=3*k; continue
        g=F[ch]
        for r,row in enumerate(g):
            for q,v in enumerate(row):
                if v=='1': c.rect(cx+q*k,y+r*k,k,k,col)
        cx+=(len(g[0])+1)*k
    return cx-x-k
def text_w(s,k): return sum(((3 if ch==' ' else len(F[ch][0])+1)*k) for ch in s)-k

BAYER=[[0,8,2,10],[12,4,14,6],[3,11,1,9],[15,7,13,5]]
def lerp(a,b,t): return tuple(int(a[i]+(b[i]-a[i])*t) for i in range(3))+(255,)
def gradient(c,top,bot,steps=8,y0=0,y1=None):
    y1=y1 or c.h
    for y in range(y0,y1):
        t=(y-y0)/max(1,(y1-y0-1)); q=t*(steps-1); lo=int(q); fr=q-lo
        a=lerp(top,bot,lo/(steps-1)); b=lerp(top,bot,min(steps-1,lo+1)/(steps-1))
        for x in range(c.w):
            c.p[x,y]=b if fr*16>BAYER[y%4][x%4] else a
def stars(c,n,seed,cols,ymax=None):
    r=random.Random(seed)
    for _ in range(n):
        x=r.randrange(c.w); y=r.randrange(ymax or c.h); col=r.choice(cols)
        c.px(x,y,col)
        if r.random()<0.15: c.px(x+1,y,col);c.px(x-1,y,col);c.px(x,y+1,col);c.px(x,y-1,col)
def gridfloor(c, y0, col, lines=7):
    c.rect(0, y0, c.w, c.h - y0, hexc('#140d36'))
    for i in range(lines):
        c.rect(0, y0 + int((i / lines) ** 1.8 * (c.h - y0)), c.w, 1, col)
    cx = c.w // 2
    for k in range(-10, 11):
        for y in range(y0, c.h):
            t = (y - y0) / (c.h - y0)
            c.px(int(cx + k * t * 22), y, col)

# ---------- the cartridge (24x24) ----------
def s_cart(P):
    s=C(24,24); o=P['out']
    s.box(3,1,18,22,P['body'],o,P['hl'],P['sh'])
    s.rect(15,1,6,1,(0,0,0,0)); s.rect(18,1,3,3,(0,0,0,0)); s.rect(17,2,1,1,o); s.rect(18,3,1,1,o);s.rect(19,3,2,1,o); s.rect(17,1,3,1,o)
    s.box(6,5,12,9,P['label'],o,P['lhl'])
    s.rect(8,8,8,1,P['txt']); s.rect(8,10,5,1,P['acc'])
    s.rect(5,16,14,1,o)
    for i in range(7): s.rect(6+i*2,18,1,4,P['acc'])
    s.rect(5,17,14,1,P['sh'])
    return s
P = {k: hexc(v) for k, v in dict(
    out='#1b1030', body='#e8e6f2', hl='#ffffff', sh='#b9b4d6', label='#8b5cf6',
    lhl='#b79bfb', txt='#ffffff', acc='#fbbf24').items()}


def night(w, h, horizon, sun=None, seed=18):
    """Sky with stars, an optional striped sun and the grid floor."""
    c = C(w, h)
    gradient(c, hexc('#0d0a24')[:3], hexc('#3b2a7a')[:3], steps=9, y1=horizon)
    stars(c, w * horizon // 270, seed, [hexc('#ffffff'), hexc('#a78bfa'), hexc('#f0abfc')], ymax=horizon * 3 // 4)
    if sun:
        x, y, r = sun
        sky = c.im.copy().load()
        c.disc(x, y, r, hexc('#f472b6'))
        # Stripes across the lower half: the sky shows through the sun.
        for row in range(y, y + r, 4):
            top = row + (row - y) // 6
            for j in range(top, min(horizon, top + 1 + (row - y) // 12)):
                for i in range(max(0, x - r - 2), min(w, x + r + 3)):
                    c.px(i, j, sky[i, j])
    gridfloor(c, horizon, hexc('#6d4fd6'))
    return c


def cartridge(c, x, y, k):
    """The cartridge at k times its size, with a shadow down and to the right."""
    spr = s_cart(P)
    for j in range(spr.h * k):
        for i in range(spr.w * k):
            px, py = x + i + k, y + j + k
            if spr.p[i // k, j // k][3] and 0 <= px < c.w and 0 <= py < c.h:
                b = c.p[px, py]
                c.p[px, py] = tuple(int(b[n] * 0.55) for n in range(3)) + (255,)
    c.blit(spr, x, y, k)


def title(c, y, k):
    text(c, "RETRO SHELF", (c.w - text_w("RETRO SHELF", k)) // 2, y, k, hexc('#ffffff'), hexc('#5b34c9'))


def icon():
    c = C(32, 32)
    gradient(c, hexc('#1a1038')[:3], hexc('#3b2a7a')[:3], steps=6)
    c.blit(s_cart(P), 4, 4)
    return c, 4


def splash():
    """pic0.png, shown by the system while the app loads."""
    c = night(240, 136, 116, sun=(120, 46, 42))
    cartridge(c, 84, 10, 3)
    title(c, 96, 2)
    return c, 4


def background():
    """bg.png: the gate covers the middle, so the cartridges stand at the sides."""
    c = night(210, 125, 92, sun=(105, 66, 24))
    cartridge(c, 12, 62, 2)
    cartridge(c, 162, 62, 2)
    return c, 4


def gate():
    """startup.png: the system's "Start" covers the bottom."""
    c = night(140, 79, 58, sun=(70, 40, 26))
    cartridge(c, 46, 4, 2)
    return c, 2


def main():
    out = Path(__file__).resolve().parents[2] / 'vita' / 'package' / 'sce_sys'
    for name, draw in [('icon0.png', icon), ('pic0.png', splash), ('livearea/contents/bg.png', background),
                       ('livearea/contents/startup.png', gate)]:
        c, k = draw()
        image = c.im.convert('RGB').resize((c.w * k, c.h * k), Image.NEAREST)
        # The pictures use few colors, so the palette holds them all.
        image = image.convert('P', palette=Image.ADAPTIVE, colors=256)
        # A short palette would be saved with 4 bits a pixel; pad it to 256.
        palette = image.getpalette()
        image.putpalette(palette + [0] * (768 - len(palette)))
        image.save(out / name)
        print(name, image.size)


if __name__ == '__main__':
    main()
