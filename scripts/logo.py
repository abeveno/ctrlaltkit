# Vẽ lại icon và logo: python scripts/logo.py <thư mục ra> (cần Pillow). Chép ApplicationIcon.ico, logo.png vào assets,
# logo-msix.png vào installer/msix/logo.png, AppIcon.icns vào installer/macos.
from PIL import Image, ImageDraw, ImageFont, ImageFilter
import sys
OUT=sys.argv[1]
def grad(w,h,a,b):
    g=Image.new('RGB',(1,h)); 
    for y in range(h): g.putpixel((0,y),tuple(round(a[i]+(b[i]-a[i])*y/max(1,h-1)) for i in range(3)))
    return g.resize((w,h))
def key(im,box,r,top,bottom,side,depth):
    x0,y0,x1,y1=map(round,box); d=ImageDraw.Draw(im)
    d.rounded_rectangle((x0,y0+depth,x1,y1),r,fill=side)
    w,h=x1-x0,y1-y0-depth
    m=Image.new('L',(w,h),0); ImageDraw.Draw(m).rounded_rectangle((0,0,w-1,h-1),r,fill=255)
    im.paste(grad(w,h,top,bottom),(x0,y0),m)
    # viền sáng mặt phím
    hl=Image.new('RGBA',im.size,(0,0,0,0)); ImageDraw.Draw(hl).rounded_rectangle((x0,y0,x1,y0+h),r,outline=(255,255,255,60),width=max(2,round(r*.09)))
    im.alpha_composite(hl)
    return (x0,y0,x1,y0+h)
BLUE=((82,170,250),(37,112,208),(20,66,132,255)); DARK=((74,85,104),(45,55,72),(24,31,43,255))
def glyph_k(im,face,scale=1.0,weight=.17):
    x0,y0,x1,y1=face; s=(x1-x0); cx=(x0+x1)/2; cy=(y0+y1)/2; h=(y1-y0)*.56*scale; w=s*.40*scale; t=s*weight
    d=ImageDraw.Draw(im); W=(255,255,255,255)
    L=cx-w/2; R=cx+w/2+t*.1; T=cy-h/2; B=cy+h/2
    def line(a,b):
        d.line([a,b],fill=W,width=round(t)); 
        for p in (a,b): d.ellipse((p[0]-t/2,p[1]-t/2,p[0]+t/2,p[1]+t/2),fill=W)
    line((L,T),(L,B)); line((L+t*.35,cy+t*.12),(R,T)); line((L+w*.36,cy-h*.06),(R,B))
def icon(n):
    k=max(1,2048//n) if n>=64 else 32; N=n*k; im=Image.new('RGBA',(N,N),(0,0,0,0))
    p=N*(.02 if n<=24 else .045); depth=round(N*(.09 if n<=24 else .10))
    f=key(im,(p,p,N-p,N-p),round(N*.2),*BLUE,depth); glyph_k(im,f,1.06 if n<=24 else 1,.18 if n<=24 else .155)
    return im.resize((n,n),Image.LANCZOS)
sizes=[16,20,24,32,40,48,64,128,256]
ims=[icon(s) for s in sizes]
ims[-1].save(OUT+'/ApplicationIcon.ico',sizes=[(s,s) for s in sizes],append_images=ims[:-1])
icon(150).save(OUT+'/logo-msix.png')
# macOS chừa viền quanh icon: hình chiếm 824 trên 1024 điểm.
mac=Image.new('RGBA',(1024,1024),(0,0,0,0)); mac.alpha_composite(icon(1024).resize((906,906),Image.LANCZOS),(59,59))
mac.save(OUT+'/AppIcon.icns')
# Logo ba phím
def word():
    k=6; H=200*k; f=ImageFont.truetype('C:/Windows/Fonts/seguisb.ttf',64*k); pad=8*k; gap=18*k; x=pad; keys=[('Ctrl',DARK),('Alt',DARK),('Kit',BLUE)]
    ws=[f.getlength(t)+72*k for t,_ in keys]; im=Image.new('RGBA',(round(sum(ws)+gap*2+pad*2),H),(0,0,0,0))
    for (t,c),w in zip(keys,ws):
        a=key(im,(x,pad,x+w,H-pad),30*k,*c,18*k); d=ImageDraw.Draw(im); d.text(((a[0]+a[2])/2,(a[1]+a[3])/2+2*k),t,font=f,fill=(255,255,255,255),anchor='mm'); x+=w+gap
    return im.resize((im.width//3,im.height//3),Image.LANCZOS)
w=word(); w.save(OUT+'/logo.png')
