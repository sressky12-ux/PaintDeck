//! 影音工作台離線輸出的濾鏡圖。只產生數字與固定濾鏡，素材以 multipart 索引指定。
//! 疊放順序（下到上）：主片 → 舊疊影 layers → tracks（陣列後面的在下）→ 主片字卡 caption → subtitles。
use serde::Deserialize;

pub const FPS: u64 = 24;
/// 48 kHz 下每格的取樣數
const SPF: u64 = 2000;
pub const MAX: u64 = FPS * 3600 * 12;
const MAX_TRACKS: usize = 64;
const MAX_TRACK_CLIPS: usize = 512;
const MAX_KEYS: usize = 256;
const MAX_ALL_KEYS: usize = 20000;
const MAX_SUBS: usize = 128;
pub const MAX_INPUTS: usize = 1024;

#[derive(Deserialize)]
pub struct Plan {
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub seam_ms: u64,
    #[serde(default)]
    pub layers: Vec<Layer>,
    pub music: Option<Music>,
    pub height: u32,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub subtitles: Vec<Subtitle>,
}
#[derive(Deserialize)]
pub struct Clip {
    pub file: usize,
    pub start: u64,
    pub frames: u64,
    pub volume: f64,
    pub zoom: [u32; 2],
    #[serde(default)]
    pub sharpen: u8,
    pub fade: u64,
    pub caption: Option<usize>,
    #[serde(default)]
    pub grade: Option<Grade>,
}
fn one() -> f64 {
    1.0
}
#[derive(Deserialize, Clone, Copy)]
pub struct Grade {
    #[serde(default = "one")]
    pub brightness: f64,
    #[serde(default = "one")]
    pub contrast: f64,
    #[serde(default = "one")]
    pub saturation: f64,
}
#[derive(Deserialize)]
pub struct Layer {
    pub file: usize,
    pub start: u64,
    pub offset: u64,
    pub frames: u64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub opacity: f64,
    pub volume: f64,
}
#[derive(Deserialize)]
pub struct Music {
    pub file: usize,
    pub start: u64,
    pub frames: u64,
    pub volume: f64,
    pub fade: u64,
}
#[derive(Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Video,
    Audio,
}
#[derive(Deserialize)]
pub struct Track {
    pub kind: Kind,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub hidden: bool,
    pub clips: Vec<TrackClip>,
}
/// file 可省略：該片在此軌既不出畫面也不出聲（隱藏＋靜音）時前端不必上傳素材，只用來算總長。
#[derive(Deserialize)]
pub struct TrackClip {
    #[serde(default)]
    pub file: Option<usize>,
    pub start: u64,
    pub offset: u64,
    pub frames: u64,
    pub volume: f64,
    pub opacity: f64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub rate: f64,
    pub fade: u64,
    #[serde(default)]
    pub keys: Vec<Key>,
}
#[derive(Deserialize, Clone, Copy)]
pub struct Key {
    pub at: u64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub opacity: f64,
    pub volume: f64,
}
#[derive(Deserialize)]
pub struct Subtitle {
    pub file: usize,
    pub start: u64,
    pub frames: u64,
}

/// 每個素材檔的串流
#[derive(Clone, Copy, Default)]
pub struct Streams {
    pub video: bool,
    pub audio: bool,
}

#[derive(Debug)]
pub struct Render {
    /// 每個 ffmpeg 輸入對應的上傳檔索引（同一檔可出現多次，各自獨立解碼）
    pub inputs: Vec<usize>,
    pub filters: String,
    /// 成片總格數
    pub total: u64,
}

fn valid(start: u64, n: u64, volume: f64) -> bool {
    n > 0 && n <= MAX && start <= MAX - n && (0.0..=1.0).contains(&volume)
}
fn unit(v: f64) -> bool {
    (0.0..=1.0).contains(&v)
}
/// 變速片實際消耗的素材格數
pub fn need(frames: u64, rate: f64) -> u64 {
    // 與 tracks.js 的 Math.ceil(frames*rate-1e-8) 一致，避免浮點誤差多吃一格
    (frames as f64 * rate - 1e-8).ceil() as u64
}
fn num(v: f64) -> String {
    // Rust 的 f64 Display 不會出現指數記號，ffmpeg 運算式可直接讀
    let s = format!("{v}");
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}
fn audio(input: usize, start: u64, len: u64, volume: f64, has: bool) -> String {
    if has {
        format!("[{input}:a:0]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,atrim=start_sample={}:end_sample={},asetpts=N/SR/TB,apad=whole_len={},atrim=end_sample={},volume={volume}",start*SPF,(start+len)*SPF,len*SPF,len*SPF)
    } else {
        format!("anullsrc=r=48000:cl=stereo,atrim=end_sample={}", len * SPF)
    }
}
fn video(input: usize, start: u64, len: u64) -> String {
    format!("[{input}:v:0]setpts=PTS-STARTPTS,fps=24:round=near,tpad=stop_mode=clone:stop=1,trim=start_frame={start}:end_frame={},setpts=N/(24*TB)",start+len)
}
/// 變調不變速：atempo 單級限 0.5～2，超出就串接。
fn atempo(rate: f64) -> String {
    let mut r = rate;
    let mut out = vec![];
    while r > 2.0 {
        out.push("atempo=2".to_string());
        r /= 2.0;
    }
    while r < 0.5 {
        out.push("atempo=0.5".to_string());
        r /= 0.5;
    }
    if (r - 1.0).abs() > 1e-9 {
        out.push(format!("atempo={}", num(r)));
    }
    out.join(",")
}
/// CSS brightness → contrast → saturate 的近似（sRGB 數值，各步驟截斷到 0～1）
fn grade(g: &Grade) -> Result<String, String> {
    let ok = |v: f64, a: f64, b: f64| v.is_finite() && v >= a && v <= b;
    if !ok(g.brightness, 0.5, 1.5) || !ok(g.contrast, 0.5, 1.5) || !ok(g.saturation, 0.0, 2.0) {
        return Err("調色數值超出範圍".into());
    }
    let mut f = String::new();
    if g.brightness != 1.0 || g.contrast != 1.0 {
        // Escape every argument separator: the inner min() is also in the filter graph.
        let e = format!(
            "clip((min(val*{}\\,255)-127.5)*{}+127.5\\,0\\,255)",
            num(g.brightness),
            num(g.contrast)
        );
        f += &format!(",format=rgb24,lutrgb=r={e}:g={e}:b={e}");
    }
    if g.saturation != 1.0 {
        let s = g.saturation;
        let m = [
            0.213 + 0.787 * s,
            0.715 - 0.715 * s,
            0.072 - 0.072 * s,
            0.213 - 0.213 * s,
            0.715 + 0.285 * s,
            0.072 - 0.072 * s,
            0.213 - 0.213 * s,
            0.715 - 0.715 * s,
            0.072 + 0.928 * s,
        ];
        if f.is_empty() {
            f += ",format=rgb24";
        }
        f += &format!(
            ",colorchannelmixer=rr={}:rg={}:rb={}:gr={}:gg={}:gb={}:br={}:bg={}:bb={}",
            num(m[0]),
            num(m[1]),
            num(m[2]),
            num(m[3]),
            num(m[4]),
            num(m[5]),
            num(m[6]),
            num(m[7]),
            num(m[8])
        );
    }
    Ok(f)
}

/// 關鍵影格的線性插值運算式：v0 + Σ Δv·clip((L-a)/d,0,1)。l 為片內格數的運算式。
fn lerp(keys: &[Key], get: impl Fn(&Key) -> f64, l: &str) -> String {
    let mut s = num(get(&keys[0]));
    for w in keys.windows(2) {
        let dv = get(&w[1]) - get(&w[0]);
        if dv != 0.0 {
            s += &format!(
                "+({})*clip(({l}-{})/{}\\,0\\,1)",
                num(dv),
                w[0].at,
                w[1].at - w[0].at
            );
        }
    }
    s
}
/// 首尾淡化係數 min(1, L/f, (frames-1-L)/f)，截斷到 0～1
fn fade_expr(fade: u64, frames: u64, l: &str) -> String {
    format!(
        "clip(min(min(1\\,({l})/{fade})\\,({}-({l}))/{fade})\\,0\\,1)",
        frames as i64 - 1
    )
}
/// Rust 端的同一套插值，供測試與前端比對
#[cfg(test)]
pub fn value_at(keys: &[Key], get: impl Fn(&Key) -> f64, l: f64) -> f64 {
    let mut v = get(&keys[0]);
    for w in keys.windows(2) {
        let t = ((l - w[0].at as f64) / (w[1].at - w[0].at) as f64).clamp(0.0, 1.0);
        v += (get(&w[1]) - get(&w[0])) * t;
    }
    v
}

impl TrackClip {
    fn varies(&self, get: impl Fn(&Key) -> f64) -> bool {
        self.keys.windows(2).any(|w| get(&w[0]) != get(&w[1]))
    }
    /// 沒有關鍵影格就用靜態值；有就以第一格為準（全部相同時視為靜態）
    fn fixed(&self, get: impl Fn(&Key) -> f64, own: f64) -> f64 {
        self.keys.first().map(get).unwrap_or(own)
    }
    fn audible(&self) -> bool {
        self.volume > 0.0 && self.keys.is_empty() || self.keys.iter().any(|k| k.volume > 0.0)
    }
    fn opaque(&self) -> bool {
        self.opacity > 0.0 && self.keys.is_empty() || self.keys.iter().any(|k| k.opacity > 0.0)
    }
    fn check(&self) -> Result<(), String> {
        let geo = |x: f64, y: f64, w: f64| {
            x.is_finite()
                && y.is_finite()
                && (0.0..=100.0).contains(&x)
                && (0.0..=100.0).contains(&y)
                && (5.0..=100.0).contains(&w)
        };
        if !valid(self.start, self.frames, self.volume)
            || !unit(self.opacity)
            || !geo(self.x, self.y, self.width)
            || !self.rate.is_finite()
            || !(0.25..=4.0).contains(&self.rate)
            || self.fade > self.frames
        {
            return Err("軌道片段的範圍、位置或速度無效".into());
        }
        let n = need(self.frames, self.rate);
        if n == 0 || self.offset > MAX - n.min(MAX) || n > MAX {
            return Err("軌道片段的素材起點無效".into());
        }
        if self.keys.len() > MAX_KEYS {
            return Err(format!("單一片段最多 {MAX_KEYS} 個關鍵影格"));
        }
        for (i, k) in self.keys.iter().enumerate() {
            if k.at > MAX
                || !geo(k.x, k.y, k.width)
                || !unit(k.opacity)
                || !unit(k.volume)
                || i > 0 && self.keys[i - 1].at >= k.at
            {
                return Err("關鍵影格需依時間遞增且數值在範圍內".into());
            }
        }
        Ok(())
    }
}

struct Builder<'a> {
    streams: &'a [Streams],
    inputs: Vec<usize>,
    shared: Vec<Option<usize>>,
    parts: Vec<String>,
}
impl Builder<'_> {
    fn file(&self, f: usize) -> Result<Streams, String> {
        self.streams.get(f).copied().ok_or_else(|| "素材索引無效".to_string())
    }
    /// 舊有部分沿用同一輸入（與舊版相同）
    fn shared(&mut self, f: usize) -> usize {
        if let Some(i) = self.shared[f] {
            return i;
        }
        self.inputs.push(f);
        self.shared[f] = Some(self.inputs.len() - 1);
        self.inputs.len() - 1
    }
    /// 軌道片段各自解碼，避免同一檔被不同時間點使用時在濾鏡內堆積整段畫格
    fn fresh(&mut self, f: usize) -> usize {
        self.inputs.push(f);
        self.inputs.len() - 1
    }
}

pub fn graph(p: &Plan, streams: &[Streams]) -> Result<Render, String> {
    let h = p.height;
    if !matches!(h, 720 | 1080) || p.clips.is_empty() || p.clips.len() > 300 || p.layers.len() > 64
    {
        return Err("輸出規格或片段數無效".into());
    }
    if p.tracks.len() > MAX_TRACKS
        || p.tracks.iter().map(|t| t.clips.len()).sum::<usize>() > MAX_TRACK_CLIPS
        || p.tracks.iter().flat_map(|t| &t.clips).map(|c| c.keys.len()).sum::<usize>() > MAX_ALL_KEYS
    {
        return Err(format!(
            "最多 {MAX_TRACKS} 條軌、{MAX_TRACK_CLIPS} 個軌道片段、{MAX_ALL_KEYS} 個關鍵影格"
        ));
    }
    if p.subtitles.len() > MAX_SUBS {
        return Err(format!("字幕最多 {MAX_SUBS} 條"));
    }
    let w = h * 16 / 9;
    let mut b = Builder {
        streams,
        inputs: vec![],
        shared: vec![None; streams.len()],
        parts: vec![],
    };
    let mut labels = String::new();
    if !matches!(p.seam_ms, 0 | 3 | 5 | 10 | 20) {
        return Err("主片剪點淡化值無效".into());
    }
    // At most 960 samples on each side. Even a one-frame clip holds 2,000 samples.
    let seam = p.seam_ms * 48;
    let cut = |left: &Clip, right: &Clip| {
        left.file != right.file || left.start.checked_add(left.frames) != Some(right.start)
            || left.volume != right.volume
    };
    let mut main_total = 0;
    let mut captions = vec![];
    for (i, c) in p.clips.iter().enumerate() {
        let n = c.frames;
        if !valid(c.start, n, c.volume)
            || c.file >= streams.len()
            || c.fade > n / 2
            || !c.zoom.iter().all(|z| (100..=300).contains(z))
            || main_total + n > MAX
        {
            return Err("主軌剪點或素材無效".into());
        }
        let s = b.file(c.file)?;
        if !s.video {
            return Err(format!("主軌第 {} 段沒有畫面", i + 1));
        }
        // 在縮放、字幕和疊影之前，只處理原片亮度。舊專案沿用空濾鏡。
        let sharpen = match c.sharpen {
            0 => "",
            25 => ",unsharp=5:5:0.25:5:5:0",
            45 => ",unsharp=5:5:0.45:5:5:0",
            _ => return Err("銳化強度不支援".into()),
        };
        let graded = match &c.grade {
            Some(g) => grade(g)?,
            None => String::new(),
        };
        let input = b.shared(c.file);
        let mut v=format!("{}{sharpen}{graded},scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p",video(input,c.start,n));
        let [za, zb] = c.zoom;
        if za != 100 || zb != 100 {
            v+=&format!(",zoompan=z='({za}+({zb}-{za})*on/{})/100':x='iw/2-iw/zoom/2':y='ih/2-ih/zoom/2':d=1:s={w}x{h}:fps=24",(n-1).max(1))
        }
        let fade = c.fade.min((n - 1) / 2);
        if fade > 0 {
            v += &format!(",fade=in:0:{fade},fade=out:{}:{fade}", n - 1 - fade)
        }
        b.parts.push(format!("{v}[v{i}]"));
        let mut a = audio(input, c.start, n, c.volume, s.audio);
        if seam > 0 && s.audio && c.volume > 0. {
            if i > 0 && cut(&p.clips[i - 1], c) {
                a += &format!(",afade=in:ss=0:ns={seam}");
            }
            if p.clips.get(i + 1).is_some_and(|next| cut(c, next)) {
                a += &format!(",afade=out:ss={}:ns={seam}", n * SPF - seam - 1);
            }
        }
        b.parts.push(format!("{a}[a{i}]"));
        labels += &format!("[v{i}][a{i}]");
        if let Some(k) = c.caption {
            if k >= streams.len() {
                return Err("字幕索引無效".into());
            }
            captions.push((k, main_total, main_total + n - 1))
        }
        main_total += n;
    }
    // 軌道先驗證並算總長：主片結束後補黑直到最長軌尾
    let mut total = main_total;
    for t in &p.tracks {
        let mut order: Vec<&TrackClip> = t.clips.iter().collect();
        for c in &order {
            c.check()?;
            total = total.max(c.start + c.frames);
        }
        order.sort_by_key(|c| c.start);
        if order.windows(2).any(|w| w[0].start + w[0].frames > w[1].start) {
            return Err("同一軌的片段不能重疊".into());
        }
    }
    if total > MAX {
        return Err("成片過長".into());
    }
    let mut count = p.clips.len();
    if total > main_total {
        let gap = total - main_total;
        b.parts.push(format!(
            "color=c=black:s={w}x{h}:r=24,format=yuv420p,setsar=1,trim=end_frame={gap}[vgap]"
        ));
        b.parts.push(format!(
            "anullsrc=r=48000:cl=stereo,atrim=end_sample={}[agap]",
            gap * SPF
        ));
        labels += "[vgap][agap]";
        count += 1;
    }
    b.parts
        .push(format!("{labels}concat=n={count}:v=1:a=1[base][sound]"));
    b.parts.push("[base]settb=1/24,setpts=N[main0]".into());
    let mut sound = String::from("[sound]");
    let mut mixes = 1;
    let mut top = 0usize;
    for (i, l) in p.layers.iter().enumerate() {
        if l.file >= streams.len()
            || !valid(l.offset, l.frames, l.volume)
            || !valid(l.start, l.frames, l.opacity)
            || !(5..=100).contains(&l.width)
            || l.x > 100 - l.width
            || l.y > 100 - l.width
        {
            return Err("疊影片段範圍無效".into());
        }
        let s = b.file(l.file)?;
        if !s.video {
            return Err("疊影素材沒有畫面".into());
        }
        let input = b.shared(l.file);
        let width = w * l.width / 200 * 2;
        let height = h * l.width / 200 * 2;
        b.parts.push(format!("{},scale={width}:{height}:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1,format=yuva420p,colorchannelmixer=aa={},setpts=PTS+{}/TB/24[layer{i}]",video(input,l.offset,l.frames),l.opacity,l.start));
        b.parts.push(format!("[main{top}][layer{i}]overlay=x={}+( {width}-w)/2:y={}+({height}-h)/2:eof_action=pass:repeatlast=0:enable='between(n,{},{})'[main{}]",w*l.x/100,h*l.y/100,l.start,l.start+l.frames-1,top+1));
        top += 1;
        if l.volume > 0.0 && s.audio {
            b.parts.push(format!(
                "{},adelay={}S:all=1[la{i}]",
                audio(input, l.offset, l.frames, l.volume, true),
                l.start * SPF
            ));
            sound += &format!("[la{i}]");
            mixes += 1;
        }
    }
    // 軌道：陣列後面的先疊（在下），第一條最後疊（在最上）
    for (ti, t) in p.tracks.iter().enumerate().rev() {
        for (ci, c) in t.clips.iter().enumerate() {
            let tag = format!("t{ti}c{ci}");
            let show = t.kind == Kind::Video && !t.hidden && c.opaque();
            let hear = !t.muted && c.audible();
            let Some(f) = c.file else {
                if show || hear && t.kind == Kind::Audio {
                    return Err("軌道片段缺少素材".into());
                }
                continue;
            };
            let s = b.file(f)?;
            if t.kind == Kind::Video && !s.video {
                return Err("影片軌的素材沒有畫面".into());
            }
            if t.kind == Kind::Audio && !s.audio {
                return Err("音訊軌的素材沒有聲音".into());
            }
            let hear = hear && s.audio;
            if !show && !hear {
                continue;
            }
            let input = b.fresh(f);
            let n = need(c.frames, c.rate);
            if show {
                let chain = track_video(&tag, input, c, w, h);
                b.parts.extend(chain.0);
                b.parts.push(format!(
                    "[main{top}][{tag}v]overlay=x={}:y={}:eof_action=pass:repeatlast=0:enable='between(n,{},{})'[main{}]",
                    chain.1,
                    chain.2,
                    c.start,
                    c.start + c.frames - 1,
                    top + 1
                ));
                top += 1;
            }
            if hear {
                let fixed = c.keys.is_empty() && c.fade == 0;
                let mut a = audio(input, c.offset, n, if fixed { c.volume } else { 1.0 }, true);
                if c.rate != 1.0 {
                    a += &format!(
                        ",{},apad=whole_len={},atrim=end_sample={}",
                        atempo(c.rate),
                        c.frames * SPF,
                        c.frames * SPF
                    );
                }
                if !fixed {
                    let l = "(t*24)";
                    let mut e = if c.varies(|k| k.volume) {
                        lerp(&c.keys, |k| k.volume, l)
                    } else {
                        num(c.fixed(|k| k.volume, c.volume))
                    };
                    if c.fade > 0 {
                        e = format!("({e})*{}", fade_expr(c.fade, c.frames, l));
                    }
                    a += &format!(",asetnsamples=n=480,volume='{e}':eval=frame");
                }
                b.parts.push(format!("{a},adelay={}S:all=1[{tag}a]", c.start * SPF));
                sound += &format!("[{tag}a]");
                mixes += 1;
            }
        }
    }
    if p.subtitles.iter().any(|s| !valid(s.start, s.frames, 0.0)) {
        return Err("字幕時間超出範圍".into());
    }
    for (k, a, e) in captions {
        let input = b.shared(k);
        // 與獨立字幕同格時讓位給獨立字幕
        let mut enable = format!("between(n,{a},{e})");
        for s in &p.subtitles {
            if s.start <= e && s.start + s.frames > a {
                enable += &format!("*not(between(n,{},{}))", s.start, s.start + s.frames - 1);
            }
        }
        b.parts.push(format!("[{input}:v:0]scale={w}:{h}[sub{top}]"));
        b.parts.push(format!(
            "[main{top}][sub{top}]overlay=enable='{enable}'[main{}]",
            top + 1
        ));
        top += 1;
    }
    // 獨立字幕：下方四分之一的字帶，永遠在最上層
    let band = h / 4;
    let mut last = 0;
    for (i, s) in p.subtitles.iter().enumerate() {
        if s.file >= streams.len() || !valid(s.start, s.frames, 0.0) || s.start < last {
            return Err("字幕需依時間排序且不能重疊".into());
        }
        if !b.file(s.file)?.video {
            return Err("字幕圖無法解碼".into());
        }
        last = s.start + s.frames;
        if s.start >= total {
            continue;
        }
        let input = b.shared(s.file);
        b.parts.push(format!(
            "[{input}:v:0]scale={w}:{band},format=yuva420p[st{i}]"
        ));
        b.parts.push(format!(
            "[main{top}][st{i}]overlay=x=0:y={}:enable='between(n,{},{})'[main{}]",
            h - band,
            s.start,
            (s.start + s.frames).min(total) - 1,
            top + 1
        ));
        top += 1;
    }
    if let Some(m) = &p.music {
        if m.file >= streams.len()
            || !streams[m.file].audio
            || !valid(m.start, m.frames, m.volume)
            || m.fade > 240
        {
            return Err("配樂無效".into());
        }
        let input = b.shared(m.file);
        let mut a = audio(input, 0, m.frames, m.volume, true);
        if m.fade > 0 {
            a += &format!(
                ",afade=in:ss=0:ns={},afade=out:ss={}:ns={}",
                m.fade * SPF,
                m.frames.saturating_sub(m.fade) * SPF,
                m.fade * SPF
            )
        }
        b.parts
            .push(format!("{a},adelay={}S:all=1[music]", m.start * SPF));
        sound += "[music]";
        mixes += 1;
    }
    if b.inputs.len() > MAX_INPUTS {
        return Err("素材輸入過多".into());
    }
    b.parts.push(format!(
        "{sound}amix=inputs={mixes}:duration=first:normalize=0,atrim=end_sample={}[outa]",
        total * SPF
    ));
    b.parts.push(format!("[main{top}]fps=24,format=yuv420p[outv]"));
    Ok(Render {
        inputs: b.inputs,
        filters: b.parts.join(";"),
        total,
    })
}

/// 軌道影片：回傳（濾鏡、overlay x、overlay y）。輸出標籤為 [{tag}v]，已位移到時間軸位置。
fn track_video(tag: &str, input: usize, c: &TrackClip, w: u32, h: u32) -> (Vec<String>, String, String) {
    let n = need(c.frames, c.rate);
    let frames = c.frames;
    let mut parts = vec![];
    let mut v = video(input, c.offset, n);
    if c.rate != 1.0 {
        // 素材第 m 格放在 m/rate 格的位置，round=up 使第 k 格取 floor(k*rate)
        v += &format!(",settb=1/24000,setpts=N*1000/{},fps=24:round=up", num(c.rate));
    }
    v += &format!(",tpad=stop_mode=clone:stop={frames},trim=end_frame={frames},setpts=N/(24*TB)");
    let grow = c.varies(|k| k.width);
    let width = if grow {
        c.keys.iter().map(|k| k.width).fold(5.0, f64::max)
    } else {
        c.fixed(|k| k.width, c.width)
    };
    let even = |v: f64| ((v / 2.0).round() as u32).max(1) * 2;
    let bw = even(w as f64 * width / 100.0);
    let bh = even(h as f64 * width / 100.0);
    v += &format!(",scale={bw}:{bh}:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1,format=yuva420p,pad={bw}:{bh}:(ow-iw)/2:(oh-ih)/2:color=black@0");
    // 透明度：靜態用 colorchannelmixer；關鍵影格或淡化用 2×2 遮罩逐格相乘
    let dynamic = c.varies(|k| k.opacity) || c.fade > 0;
    if dynamic {
        let l = "N";
        let mut e = if c.varies(|k| k.opacity) {
            lerp(&c.keys, |k| k.opacity, l)
        } else {
            num(c.fixed(|k| k.opacity, c.opacity))
        };
        if c.fade > 0 {
            e = format!("({e})*{}", fade_expr(c.fade, frames, l));
        }
        parts.push(format!("{v}[{tag}s]"));
        parts.push(format!("color=c=black:s=2x2:r=24,format=yuva420p,geq=lum=0:cb=128:cr=128:a='255*clip({e}\\,0\\,1)',scale={bw}:{bh}[{tag}m]"));
        v = format!("[{tag}s][{tag}m]blend=c3_mode=multiply:shortest=1");
    } else {
        let o = c.fixed(|k| k.opacity, c.opacity);
        if o < 1.0 {
            v += &format!(",colorchannelmixer=aa={}", num(o));
        }
    }
    let px = |p: f64| w as f64 * p / 100.0;
    let py = |p: f64| h as f64 * p / 100.0;
    let (x, y);
    if grow {
        // 寬度會變：把框放進四周留 2 像素透明邊的整個畫布，用 perspective 逐格縮放與平移
        let (cw, ch) = (w + 4, h + 4);
        let l = "in";
        let s = format!("(({})/{})", lerp(&c.keys, |k| k.width, l), num(width));
        let ex = format!("({}*({})/100+2)", w, lerp(&c.keys, |k| k.x, l));
        let ey = format!("({}*({})/100+2)", h, lerp(&c.keys, |k| k.y, l));
        let left = format!("{ex}-2*{s}");
        let right = format!("{ex}+{}*{s}", cw - 2);
        let top = format!("{ey}-2*{s}");
        let bottom = format!("{ey}+{}*{s}", ch - 2);
        v += &format!(",pad={cw}:{ch}:2:2:color=black@0,perspective=sense=destination:eval=frame:x0='{left}':y0='{top}':x1='{right}':y1='{top}':x2='{left}':y2='{bottom}':x3='{right}':y3='{bottom}'");
        x = "-2".to_string();
        y = "-2".to_string();
    } else if c.varies(|k| k.x) || c.varies(|k| k.y) {
        let l = format!("(t*24-{})", c.start);
        x = format!("'{}*({})/100'", w, lerp(&c.keys, |k| k.x, &l));
        y = format!("'{}*({})/100'", h, lerp(&c.keys, |k| k.y, &l));
    } else {
        x = num(px(c.fixed(|k| k.x, c.x)).round());
        y = num(py(c.fixed(|k| k.y, c.y)).round());
    }
    v += &format!(",setpts=PTS+{}/TB/24[{tag}v]", c.start);
    parts.push(v);
    (parts, x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan(json: &str) -> Plan {
        serde_json::from_str(json).unwrap()
    }
    const BASE: &str = r#""height":720,"clips":[{"file":0,"start":0,"frames":48,"volume":1,"zoom":[100,100],"fade":0,"caption":null}]"#;
    fn av() -> Vec<Streams> {
        vec![Streams { video: true, audio: true }; 4]
    }
    #[test]
    fn legacy_plan_without_tracks_keeps_old_graph() {
        let p = plan(&format!("{{{BASE},\"layers\":[],\"music\":null}}"));
        let r = graph(&p, &av()).unwrap();
        assert_eq!(r.inputs, vec![0]);
        assert_eq!(r.total, 48);
        assert!(!r.filters.contains("vgap"));
        assert!(r.filters.contains("concat=n=1:v=1:a=1"));
        assert!(r.filters.ends_with("[main0]fps=24,format=yuv420p[outv]"));
    }
    #[test]
    fn handle_only_real_main_audio_seams() {
        let mut p = plan(r#"{"height":720,"seam_ms":5,"clips":[
            {"file":0,"start":0,"frames":2,"volume":1,"zoom":[100,100],"fade":0},
            {"file":0,"start":2,"frames":1,"volume":1,"zoom":[100,100],"fade":0},
            {"file":1,"start":3,"frames":1,"volume":1,"zoom":[100,100],"fade":0}
        ]}"#);
        let r = graph(&p, &av()).unwrap();
        assert_eq!(r.total, 4);
        assert_eq!(r.filters.matches("afade=").count(), 2);
        assert!(r.filters.contains("afade=out:ss=1759:ns=240[a1]"));
        assert!(r.filters.contains("afade=in:ss=0:ns=240[a2]"));
        p.seam_ms = 0;
        assert!(!graph(&p, &av()).unwrap().filters.contains("afade="));
        p.seam_ms = 20;
        p.clips[1].volume = 0.7;
        let fx = graph(&p, &av()).unwrap().filters;
        assert!(fx.contains("afade=in:ss=0:ns=960,afade=out:ss=1039:ns=960[a1]"));
        p.seam_ms = 1000;
        assert!(graph(&p, &av()).is_err());
    }
    #[test]
    fn tracks_extend_with_black_and_order_first_on_top() {
        let p = plan(&format!(
            r#"{{{BASE},"music":null,"tracks":[
            {{"kind":"video","clips":[{{"file":1,"start":10,"offset":0,"frames":20,"volume":0,"opacity":1,"x":0,"y":0,"width":50,"rate":1,"fade":0}}]}},
            {{"kind":"audio","clips":[{{"file":2,"start":40,"offset":5,"frames":60,"volume":0.5,"opacity":1,"x":0,"y":0,"width":100,"rate":2,"fade":4}}]}}]}}"#
        ));
        let r = graph(&p, &av()).unwrap();
        assert_eq!(r.total, 100);
        assert!(r.filters.contains("trim=end_frame=52[vgap]"));
        assert!(r.filters.contains("concat=n=2:v=1:a=1"));
        // 音訊軌：atempo 不變調，消耗 120 格
        assert!(r.filters.contains("atempo=2"));
        assert!(r.filters.contains(&format!("end_sample={}", (5 + 120) * 2000)));
        // 軌道片段各自一個輸入
        assert_eq!(r.inputs, vec![0, 2, 1]);
        assert!(r.filters.contains("[main0][t0c0v]overlay"));
    }
    #[test]
    fn rejects_overlap_bad_keys_and_missing_streams() {
        let clip = |start: u64| format!(r#"{{"file":1,"start":{start},"offset":0,"frames":20,"volume":1,"opacity":1,"x":0,"y":0,"width":50,"rate":1,"fade":0}}"#);
        let p = plan(&format!(
            r#"{{{BASE},"music":null,"tracks":[{{"kind":"video","clips":[{},{}]}}]}}"#,
            clip(25),
            clip(10)
        ));
        assert!(graph(&p, &av()).unwrap_err().contains("重疊"));
        let p = plan(&format!(
            r#"{{{BASE},"music":null,"tracks":[{{"kind":"video","clips":[{{"file":1,"start":0,"offset":0,"frames":20,"volume":1,"opacity":1,"x":0,"y":0,"width":50,"rate":1,"fade":0,"keys":[{{"at":5,"x":0,"y":0,"width":50,"opacity":1,"volume":1}},{{"at":5,"x":0,"y":0,"width":50,"opacity":1,"volume":1}}]}}]}}]}}"#
        ));
        assert!(graph(&p, &av()).is_err());
        let mut s = av();
        s[1].audio = false;
        let p = plan(&format!(
            r#"{{{BASE},"music":null,"tracks":[{{"kind":"audio","clips":[{}]}}]}}"#,
            clip(0)
        ));
        assert!(graph(&p, &s).unwrap_err().contains("沒有聲音"));
        // 隱藏＋靜音的片段可省略素材，仍計入總長
        let p = plan(&format!(
            r#"{{{BASE},"music":null,"tracks":[{{"kind":"video","hidden":true,"muted":true,"clips":[{{"start":70,"offset":0,"frames":20,"volume":1,"opacity":1,"x":0,"y":0,"width":50,"rate":1,"fade":0}}]}}]}}"#
        ));
        let r = graph(&p, &av()).unwrap();
        assert_eq!((r.total, r.inputs.len()), (90, 1));
        for (from, to) in [
            (r#""rate":1"#, r#""rate":5"#),
            (r#""width":50"#, r#""width":4"#),
            (r#""x":0"#, r#""x":101"#),
            (r#""opacity":1"#, r#""opacity":2"#),
            (r#""fade":0"#, r#""fade":21"#),
        ] {
            let text = clip(0).replace(from, to);
            let p = plan(&format!(
                r#"{{{BASE},"music":null,"tracks":[{{"kind":"video","clips":[{text}]}}]}}"#
            ));
            assert!(graph(&p, &av()).is_err(), "{to}");
        }
    }
    #[test]
    fn keys_interpolate_like_frontend() {
        let k = |at, x| Key { at, x, y: 0.0, width: 50.0, opacity: 1.0, volume: 1.0 };
        let keys = [k(10, 0.0), k(20, 50.0), k(30, 20.0)];
        assert_eq!(value_at(&keys, |k| k.x, 0.0), 0.0);
        assert_eq!(value_at(&keys, |k| k.x, 15.0), 25.0);
        assert_eq!(value_at(&keys, |k| k.x, 25.0), 35.0);
        assert_eq!(value_at(&keys, |k| k.x, 99.0), 20.0);
        let e = lerp(&keys, |k| k.x, "L");
        assert_eq!(e, "0+(50)*clip((L-10)/10\\,0\\,1)+(-30)*clip((L-20)/10\\,0\\,1)");
        assert_eq!(need(120, 1.1), 132);
        assert_eq!(atempo(0.25), "atempo=0.5,atempo=0.5");
        assert_eq!(atempo(3.0), "atempo=2,atempo=1.5");
    }
    #[test]
    fn grade_and_subtitles() {
        let p = plan(r#"{"height":720,"music":null,"clips":[{"file":0,"start":0,"frames":48,"volume":1,"zoom":[100,100],"fade":0,"caption":null,"grade":{"brightness":1.2,"contrast":1,"saturation":0}}],
            "subtitles":[{"file":1,"start":0,"frames":10},{"file":2,"start":10,"frames":100}]}"#);
        let r = graph(&p, &av()).unwrap();
        assert!(r.filters.contains("lutrgb=r=clip((min(val*1.2\\,255)-127.5)*1+127.5\\,0\\,255)"));
        assert!(r.filters.contains("colorchannelmixer=rr=0.213:"));
        assert!(r.filters.contains("overlay=x=0:y=540:enable='between(n,10,47)'"));
        let p = plan(r#"{"height":720,"music":null,"clips":[{"file":0,"start":0,"frames":48,"volume":1,"zoom":[100,100],"fade":0,"caption":null}],
            "subtitles":[{"file":1,"start":5,"frames":10},{"file":2,"start":10,"frames":10}]}"#);
        assert!(graph(&p, &av()).is_err());
        let p = plan(r#"{"height":720,"music":null,"clips":[{"file":0,"start":0,"frames":48,"volume":1,"zoom":[100,100],"fade":0,"caption":null,"grade":{"brightness":2}}]}"#);
        assert!(graph(&p, &av()).is_err());
    }
}
