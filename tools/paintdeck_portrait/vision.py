"""CPU-only portrait preparation and reference similarity. No biometric data is persisted."""
from pathlib import Path
from threading import RLock
import numpy as np
import cv2 as cv

ROOT=Path(__file__).parent/"weights"
LOCK=RLock()
nets={}

def net(name):
    if name not in nets:
        p=ROOT/(name+".onnx")
        if not p.is_file():raise RuntimeError("PaintDeck Portrait: missing "+p.name)
        path=str(p)
        if name=="yunet":obj=cv.FaceDetectorYN.create(path,"",(320,320),score_threshold=.78)
        elif name=="sface":obj=cv.FaceRecognizerSF.create(path,"")
        else:obj=cv.dnn.readNetFromONNX(path)
        nets[name]=obj
    return nets[name]

def detect(rgb):
    h,w=rgb.shape[:2]
    scale=min(1.8,640/max(w,h))
    image=cv.resize(rgb,(max(1,round(w*scale)),max(1,round(h*scale))))
    ih,iw=image.shape[:2]
    image=cv.copyMakeBorder(image,0,-ih%32,0,-iw%32,cv.BORDER_CONSTANT)
    with LOCK:
        model=net("yunet")
        model.setInputSize((image.shape[1],image.shape[0]))
        boxes=model.detect(cv.cvtColor(image,cv.COLOR_RGB2BGR))[1]
    if boxes is None:return []
    boxes=boxes.copy()
    boxes[:,:14]/=scale
    return [b for b in boxes if min(b[2],b[3])>=32 and b[0]<w and b[1]<h]

def bounds(rgb,face,margin):
    x,y,w,h=face[:4]
    H,W=rgb.shape[:2]
    return (max(0,int(x-w*margin)),max(0,int(y-h*(margin+.3))),
            min(W,int(x+w*(1+margin))),min(H,int(y+h*(1+margin*.55))))

def remove_background(rgb):
    a=cv.resize(rgb,(320,320)).astype(np.float32)/255.
    a=(a-np.array([.485,.456,.406],np.float32))/np.array([.229,.224,.225],np.float32)
    with LOCK:
        model=net("u2netp")
        model.setInput(a.transpose(2,0,1)[None].copy())
        m=model.forward().squeeze().copy()
    if not np.isfinite(m).all() or np.ptp(m)<.15:return rgb,False
    mask=cv.resize(np.clip((m-.05)/.9,0,1),(rgb.shape[1],rgb.shape[0]))[:,:,None]
    if mask.mean()<.04:return rgb,False
    return (rgb*mask+150*(1-mask)).round().astype(np.uint8),True

def prepare(rgb,crop,cut):
    faces=detect(rgb)
    state="found" if len(faces)==1 else "multiple" if faces else "missing"
    cropped=False
    if crop and len(faces)==1:
        a,b,c,d=bounds(rgb,faces[0],.4)
        if min(c-a,d-b)>=64:
            rgb=rgb[b:d,a:c];cropped=True
    removed=False
    if cut:rgb,removed=remove_background(rgb)
    return np.ascontiguousarray(rgb),dict(face=state,cropped=cropped,removed=removed)

def embedding(rgb,face):
    with LOCK:
        m=net("sface")
        v=m.feature(m.alignCrop(cv.cvtColor(rgb,cv.COLOR_RGB2BGR),face)).flatten().copy()
    return v/(np.linalg.norm(v)+1e-8)

def colors(rgb):
    hsv=cv.cvtColor(cv.resize(rgb,(128,128)),cv.COLOR_RGB2HSV)
    hist=cv.calcHist([hsv],[0,1,2],None,[12,4,4],[0,180,0,256,0,256])
    return hist.flatten()/max(hist.sum(),1)

def compare(source,result,outfit=None,scene=None):
    a,b=detect(source),detect(result)
    match=None
    if len(a)==len(b)==1:
        v=float(embedding(source,a[0])@embedding(result,b[0]))
        if np.isfinite(v):match=round(100*min(1,max(0,v)),2)
    gray=cv.cvtColor(cv.resize(result,(384,384)),cv.COLOR_RGB2GRAY)
    sharp=min(100,round(float(np.log1p(cv.Laplacian(gray,cv.CV_32F).var()))*15,1))
    parts=[(sharp,.12)]
    if match is not None:parts.append((match,.65))
    def palette(ref,region):
        if ref is None:return None
        v=round(float(np.minimum(colors(ref),colors(region)).sum()*100),1)
        parts.append((v,.17))
        return v
    h,w=result.shape[:2]
    cloth=palette(outfit,result[h//3:4*h//5,w//4:3*w//4])
    background=palette(scene,np.concatenate((result[:,:w//5],result[:,-w//5:]),axis=1))
    return dict(score=round(sum(x*y for x,y in parts)/sum(y for _,y in parts),2),
                face=match,sharp=sharp,cloth=cloth,scene=background,faces=len(b),source_faces=len(a))
