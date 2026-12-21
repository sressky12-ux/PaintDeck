"""PaintDeck Portrait nodes for ComfyUI. CPU face processing; optional local refinement."""
import json
import logging
import os
import re
import tempfile
import types
from pathlib import Path
import numpy as np
import torch
import folder_paths
import nodes
from . import vision

def pixels(t):
    return (t[0,:,:,:3].detach().cpu().numpy().clip(0,1)*255).round().astype(np.uint8)

def tensor(a):
    return torch.from_numpy(a.copy()).float().div_(255).unsqueeze(0)

class Prepare:
    @classmethod
    def INPUT_TYPES(cls):
        return {"required":{"image":("IMAGE",),"crop":("BOOLEAN",{"default":True}),"cut":("BOOLEAN",{"default":False})}}
    FUNCTION="process"
    RETURN_TYPES=("IMAGE","STRING")
    CATEGORY="PaintDeck/Portrait"
    def process(self,image,crop,cut):
        result,info=vision.prepare(pixels(image),crop,cut)
        return tensor(result),json.dumps(info)

def with_boost(fn,value):
    # GG 0.6.1 captures its scalar factor in a closure. Copy it without mutating shared weights or globals.
    if not isinstance(fn,types.FunctionType) or "ref_boost" not in fn.__code__.co_freevars:
        raise ValueError("Unsupported GG Krea2 version. Use constant strength or GG Krea2 0.6.1.")
    cells=list(fn.__closure__)
    cells[fn.__code__.co_freevars.index("ref_boost")]=(lambda:value).__closure__[0]
    return types.FunctionType(fn.__code__,fn.__globals__,fn.__name__,fn.__defaults__,tuple(cells))

class Schedule:
    @classmethod
    def INPUT_TYPES(cls):
        return {"required":{"model":("MODEL",),"strength":("FLOAT",{"default":1.0,"min":.1,"max":3.0}),"profile":(["balanced","free","steady"],)}}
    FUNCTION="attach"
    RETURN_TYPES=("MODEL",)
    CATEGORY="PaintDeck/Portrait"
    def attach(self,model,strength,profile):
        out=model.clone()
        opts=out.model_options["transformer_options"]
        funcs=opts.get("wrappers",{}).get("diffusion_model",{}).get("krea2_edit",[])
        if len(funcs)!=1:raise ValueError("Connect the output of Krea2Compose with an identity reference")
        factors={"free":(.5,1,1.55),"balanced":(.8,1,1.25),"steady":(1,1,1)}[profile]
        stages=[with_boost(funcs[0],min(3.,strength*x)) for x in factors]
        def apply(executor,x,t,context,*args,**kw):
            options=kw.get("transformer_options") or next((v for v in reversed(args) if isinstance(v,dict)),{})
            sigmas=options.get("sample_sigmas")
            current=options.get("sigmas")
            if sigmas is not None and current is not None and len(sigmas)>1:
                pct=int((sigmas[:-1]-current.reshape(-1)[0]).abs().argmin().item())/max(1,len(sigmas)-2)
            else:
                raw=float(t.reshape(-1)[0].item())
                pct=1-raw/(1000 if raw>1 else 1)
            idx=0 if pct<.3 else 1 if pct<.72 else 2
            logging.info("PDPortrait phase=%d strength=%.2f",idx,min(3.,strength*factors[idx]))
            return stages[idx](executor,x,t,context,*args,**kw)
        funcs[0]=apply
        return (out,)

def refine(image,seed,model,positive,negative,vae):
    # Always re-use the exact connected Krea model, including its LoRAs and reference conditioning.
    rgb=pixels(image)
    faces=vision.detect(rgb)
    if len(faces)!=1:return None
    x,y,w,h=[float(n) for n in faces[0][:4]]
    if min(w,h)<48:return None
    cv=vision.cv
    mask=np.zeros(rgb.shape[:2],np.float32)
    cv.ellipse(mask,(int(x+w*.5),int(y+h*.5)),(int(.54*w),int(.57*h)),0,0,360,1,-1)
    mask=cv.GaussianBlur(mask,(0,0),max(1,min(w,h)*.055))
    mask[mask<.01]=0
    latent=nodes.VAEEncode().encode(vae,image)[0]
    latent["noise_mask"]=torch.from_numpy(mask)[None]
    result=nodes.common_ksampler(model,seed,5,1.0,"euler","simple",positive,negative,latent,denoise=.25)[0]
    patch=nodes.VAEDecode().decode(vae,result)[0]
    alpha=torch.from_numpy(mask).to(image)[None,:,:,None]
    return torch.lerp(image,patch.to(image),alpha)

def save_report(ticket,report):
    if not re.fullmatch("[a-f0-9]{32}",ticket):return
    root=Path(folder_paths.get_input_directory())
    target=root/("pd-result-"+ticket+"-"+report["seed"]+".json")
    payload=json.dumps(report,allow_nan=False)
    with tempfile.NamedTemporaryFile(dir=root,mode="w",delete=False,encoding="utf8") as f:
        f.write(payload)
    os.replace(f.name,target)

class Review:
    @classmethod
    def INPUT_TYPES(cls):
        return {"required":{"image":("IMAGE",),"source":("IMAGE",),"ticket":("STRING",{"default":""}),
          "repair":(["off","krea"],),"threshold":("FLOAT",{"default":55,"min":0,"max":100}),
          "model":("MODEL",),"positive":("CONDITIONING",),"negative":("CONDITIONING",),"vae":("VAE",)},
          "optional":{"scene":("IMAGE",),"outfit":("IMAGE",),"info":("STRING",{"forceInput":True})},
          "hidden":{"workflow":"PROMPT"}}
    FUNCTION="review"
    CATEGORY="PaintDeck/Portrait"
    RETURN_TYPES=("IMAGE","STRING")
    def review(self,image,source,ticket,repair,threshold,model,positive,negative,vae,scene=None,outfit=None,info="",workflow=None):
        ref=pixels(source)
        cloth=pixels(outfit) if outfit is not None else None
        bg=pixels(scene) if scene is not None else None
        def score(i):return vision.compare(ref,pixels(i),cloth,bg)
        result=score(image)
        seed=next((n["inputs"]["seed"] for n in (workflow or {}).values() if n.get("class_type")=="KSampler" and isinstance(n["inputs"].get("seed"),int)),0)
        state="off" if repair=="off" else "not_needed"
        old=result.copy()
        if repair=="krea" and result["face"] is None:state="no_face"
        elif repair=="krea" and result["face"]<threshold:
            try:
                patched=refine(image,seed,model,positive,negative,vae)
                state="kept"
                if patched is not None:
                    check=score(patched)
                    if check["face"] is not None and check["face"]>old["face"] and check["score"]>old["score"]:
                        result=check
                        image=patched
                        state="improved"
            except (FileNotFoundError,ValueError,RuntimeError,OSError) as e:
                logging.warning("PDPortrait refinement unavailable: %s",e)
                state="unavailable"
        report=dict(**result,seed=str(seed),before=old["face"],repair=state,prep=json.loads(info) if info else {})
        try:
            save_report(ticket,report)
        except (ValueError,TypeError,OSError) as err:
            logging.warning("Portrait score could not be written: %s",err)
        return image,json.dumps(report,default=float)

NODE_CLASS_MAPPINGS={"PDPortraitPrepare":Prepare,"PDPortraitSchedule":Schedule,"PDPortraitReview":Review}
