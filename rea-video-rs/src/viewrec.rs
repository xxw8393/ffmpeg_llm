//! 零浏览器「看 / 录」层（技术方案 12），与 rea-video-py/viewrec.py 逐逻辑对等。
//! 全程不调用 chrome / chromium / remotion / node / npx；argv 列表执行。
use crate::json::*;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FFMPEG: &str = "ffmpeg";
const KINDS: [&str; 3] = ["box", "text", "gradient"];
const EXPR_TOKENS: [&str; 10] = ["t", "n", "w", "h", "if", "lt", "lerp", "min", "max", "abs"];

fn g(v: f64) -> String {
    if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") }
}
fn cmd_str(args: &[String]) -> String { args.join(" ") }
fn s_args(v: &[&str]) -> Vec<String> { v.iter().map(|x| x.to_string()).collect() }

fn run(args: &[String]) -> (i32, String) {
    match Command::new(FFMPEG).args(args).output() {
        Ok(o) => (o.status.code().unwrap_or(1), String::from_utf8_lossy(&o.stderr).into_owned()),
        Err(e) => (1, e.to_string()),
    }
}
fn run_pipe(args: &[String], data: &[u8]) -> (i32, String) {
    let mut ch = match Command::new(FFMPEG).args(args).stdin(Stdio::piped())
        .stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c, Err(e) => return (1, e.to_string()),
    };
    if let Some(mut si) = ch.stdin.take() {
        let _ = si.write_all(data);
    }
    match ch.wait_with_output() {
        Ok(o) => (o.status.code().unwrap_or(1), String::from_utf8_lossy(&o.stderr).into_owned()),
        Err(e) => (1, e.to_string()),
    }
}
fn tail(e: &str) -> String { e.trim().lines().last().unwrap_or("").to_string() }

fn ok(cmd: &[String], outputs: Vec<String>, extra: Vec<(&str, Json)>) -> String {
    let mut v = vec![("ok", jbool(true)), ("cmd", jstr(cmd_str(cmd))),
                     ("outputs", jarr(outputs.into_iter().map(jstr).collect()))];
    v.extend(extra);
    jobj(v).pretty()
}
fn dry(cmd: &[String], extra: Vec<(&str, Json)>) -> String {
    let mut v = vec![("dry_run", jbool(true)), ("cmd", jstr(cmd_str(cmd)))];
    v.extend(extra);
    jobj(v).pretty()
}

fn abs_of(p: &Path) -> PathBuf {
    if p.is_absolute() { p.to_path_buf() }
    else { std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p) }
}
fn check_path(p: &Path, root: &Path) -> Result<(), String> {
    let abs = abs_of(p);
    let parent = abs.parent().unwrap_or(Path::new("."));
    let base = parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf());
    let norm = base.join(abs.file_name().unwrap_or_default());
    let r = root.canonicalize().unwrap_or_else(|_| abs_of(root));
    if !norm.starts_with(&r) { return Err(format!("路径越界（须在 {} 内）：{}", r.display(), p.display())); }
    Ok(())
}

fn color(s: &str) -> Result<String, String> {
    let h = s.strip_prefix('#').unwrap_or(s);
    if h.len() != 6 || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("颜色须为 #RRGGBB：{s}"));
    }
    Ok(format!("0x{}", h.to_lowercase()))
}
fn rgb(s: &str) -> (u8, u8, u8) {
    let mut h = s.strip_prefix('#').unwrap_or(s);
    if let Some(x) = h.strip_prefix("0x") { h = x; }
    let b = h;
    (u8::from_str_radix(&b[0..2], 16).unwrap(), u8::from_str_radix(&b[2..4], 16).unwrap(),
     u8::from_str_radix(&b[4..6], 16).unwrap())
}
fn num(j: Option<&Json>, lo: f64, hi: f64, name: &str) -> Result<f64, String> {
    let v = j.and_then(|x| x.as_f64()).ok_or_else(|| format!("{name} 须为数值"))?;
    if !(lo..=hi).contains(&v) { return Err(format!("{name} 越界：{v}")); }
    Ok(v)
}

// ---------------------------------------------------------------- Canvas IR

#[derive(Clone)]
struct Layer {
    id: String, kind: String, color: String, rgb: (u8, u8, u8),
    reveal: (f64, f64), region: [f64; 4], centroid: Vec<(f64, f64, f64)>,
    blocks: i64, text: String, font_size: i64,
}
struct Ir {
    w: i64, h: i64, fps: f64, dur: f64, background: String, rgb: (u8, u8, u8),
    layers: Vec<Layer>,
}

fn load_ir(path: &Path) -> Result<Ir, String> {
    let d = parse(&fs::read_to_string(path).map_err(|e| format!("读 IR 失败：{e}"))?)
        .map_err(|e| format!("IR JSON 解析失败：{e}"))?;
    if d.get("videomd_canvas").map(|v| v.i_or(0)) != Some(1) {
        return Err("IR 须带 videomd_canvas: 1".into());
    }
    let c = d.get("canvas").cloned().unwrap_or_else(|| jobj(vec![]));
    let w = num(c.get("width"), 16.0, 4096.0, "canvas.width")? as i64;
    let h = num(c.get("height"), 16.0, 4096.0, "canvas.height")? as i64;
    let fps = num(c.get("fps"), 1.0, 120.0, "canvas.fps")?;
    let dur = num(c.get("duration"), 0.1, 600.0, "canvas.duration")?;
    let background = color(&c.get("background").map(|v| v.str_or("")).unwrap_or_default())?;
    let mut layers: Vec<Layer> = vec![];
    for (i, raw) in d.get("layers").map(|v| v.arr()).unwrap_or(&[]).iter().enumerate() {
        let kind = raw.get("kind").map(|v| v.str_or("")).unwrap_or_default();
        if !KINDS.contains(&kind.as_str()) {
            return Err(format!("layer[{i}].kind 须在 {:?} 内：{kind}", KINDS));
        }
        let col = color(&raw.get("color").map(|v| v.str_or("#ffffff")).unwrap_or_default())?;
        let rv = raw.get("reveal").cloned().unwrap_or_else(|| jarr(vec![jnum(0.0), jnum(dur)]));
        let a = num(rv.arr().first(), 0.0, dur, "reveal.start")?;
        let b = num(rv.arr().get(1), 0.0, dur, "reveal.end")?;
        if b < a { return Err(format!("layer[{i}].reveal 结束早于开始")); }
        let rg = raw.get("region").cloned().unwrap_or_else(|| jarr(vec![]));
        if rg.arr().len() != 4 { return Err(format!("layer[{i}].region 须为 [x,y,w,h]")); }
        let mut region = [0.0; 4];
        for (k, x) in rg.arr().iter().enumerate() { region[k] = num(Some(x), 0.0, 1.0, "region")?; }
        let tr = raw.get("centroid").cloned().unwrap_or_else(|| jarr(vec![]));
        if tr.arr().is_empty() { return Err(format!("layer[{i}].centroid 须非空")); }
        let mut centroid: Vec<(f64, f64, f64)> = vec![];
        let mut prev = -1.0;
        for x in tr.arr() {
            if x.arr().len() != 3 { return Err(format!("layer[{i}].centroid 每项须为 [t,x,y]")); }
            let t = num(x.arr().first(), 0.0, dur, "centroid.t")?;
            if t <= prev { return Err(format!("layer[{i}].centroid 时间须严格递增")); }
            prev = t;
            centroid.push((t, num(x.arr().get(1), 0.0, 1.0, "centroid.x")?,
                           num(x.arr().get(2), 0.0, 1.0, "centroid.y")?));
        }
        if centroid.is_empty() { centroid.push((0.0, region[0], region[1])); }
        let blocks = num(raw.get("blocks"), 1.0, 16.0, "blocks").unwrap_or(1.0) as i64;
        let text = raw.get("text").map(|v| v.str_or("")).unwrap_or_default();
        let font_size = num(raw.get("font_size"), 6.0, 200.0, "font_size").unwrap_or(24.0) as i64;
        layers.push(Layer {
            id: raw.get("id").map(|v| v.str_or("")).unwrap_or_else(|| format!("L{}", i + 1)),
            kind, color: col.clone(), rgb: rgb(&col), reveal: (a, b), region,
            centroid, blocks, text, font_size,
        });
    }
    Ok(Ir { w, h, fps, dur, background: background.clone(), rgb: rgb(&background), layers })
}

fn ir_demo() -> String {
    // 与 Python 版 IR_DEMO 逐字段等价
    let l1 = jobj(vec![
        ("id", jstr("L1")), ("kind", jstr("box")), ("color", jstr("#ffcc00")),
        ("reveal", jarr(vec![jnum(0.0), jnum(4.0)])),
        ("region", jarr(vec![jnum(0.06), jnum(0.18), jnum(0.16), jnum(0.20)])),
        ("centroid", jarr(vec![jarr(vec![jnum(0.0), jnum(0.20), jnum(0.40)]),
                               jarr(vec![jnum(2.0), jnum(0.55), jnum(0.40)]),
                               jarr(vec![jnum(4.0), jnum(0.80), jnum(0.40)])])),
        ("blocks", jnum(3.0)), ("text", jstr("")), ("font_size", jnum(24.0)),
    ]);
    let l2 = jobj(vec![
        ("id", jstr("L2")), ("kind", jstr("text")), ("color", jstr("#ffffff")),
        ("reveal", jarr(vec![jnum(0.5), jnum(3.5)])),
        ("region", jarr(vec![jnum(0.10), jnum(0.72), jnum(0.80), jnum(0.16)])),
        ("centroid", jarr(vec![jarr(vec![jnum(0.5), jnum(0.50), jnum(0.80)]),
                               jarr(vec![jnum(3.5), jnum(0.50), jnum(0.80)])])),
        ("blocks", jnum(1.0)), ("text", jstr("CANVAS2D")), ("font_size", jnum(28.0)),
    ]);
    jobj(vec![
        ("videomd_canvas", jnum(1.0)),
        ("canvas", jobj(vec![("width", jnum(320.0)), ("height", jnum(240.0)),
                             ("fps", jnum(25.0)), ("duration", jnum(4.0)),
                             ("background", jstr("#101820"))])),
        ("layers", jarr(vec![l1, l2])),
    ]).pretty()
}

// ---------------------------------------------------------------- 轨迹表达式

fn traj_expr(pts: &[(f64, f64, f64)], scale: f64, axis: usize) -> String {
    let a: Vec<f64> = pts.iter().map(|p| if axis == 1 { p.1 } else { p.2 } * scale).collect();
    let t: Vec<f64> = pts.iter().map(|p| p.0).collect();
    let n = a.len();
    let mut e = format!("{:.4}", a[n - 1]);
    for i in (0..n - 1).rev() {
        let dt = t[i + 1] - t[i];
        let b = if dt > 0.0 { (a[i + 1] - a[i]) / dt } else { 0.0 };
        e = format!("if(lt(t,{:.4}),{:.4}+({:.6})*(t-{:.4}),{})", t[i + 1], a[i], b, t[i], e);
    }
    e
}
fn check_expr(e: &str) -> Result<(), String> {
    let mut tok = String::new();
    let mut word = String::new();
    for ch in e.chars() {
        if ch.is_ascii_alphabetic() || ch == '_' { word.push(ch); }
        else { if !word.is_empty() { tok.push_str(&word); tok.push(' '); word.clear(); } }
    }
    if !word.is_empty() { tok.push_str(&word); }
    for x in tok.split_whitespace() {
        if !EXPR_TOKENS.contains(&x) { return Err(format!("表达式含未授权标识符：{x}")); }
    }
    Ok(())
}

// ---------------------------------------------------------------- 看层

fn jpgs(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).map_err(|e| format!("读 frames 失败：{e}"))?
        .flatten().map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("jpg")).collect();
    v.sort();
    if v.is_empty() { return Err(format!("没有抽帧：{}/ *.jpg", dir.display())); }
    Ok(v)
}

fn storyboard(a: &Args, root: &Path) -> Result<String, String> {
    let frames = PathBuf::from(a.val("frames")?);
    let out = PathBuf::from(a.val("out")?);
    check_path(&out, root)?;
    let cols: i64 = a.get("cols").unwrap_or("3").parse().unwrap_or(3);
    let (cw, ch) = cell(a.get("cell").unwrap_or("320x240"))?;
    let n = jpgs(&frames)?.len() as i64;
    let rows = (n + cols - 1) / cols;
    let vf = format!("scale={cw}:{ch}:force_original_aspect_ratio=decrease,\
                      pad={cw}:{ch}:(ow-iw)/2:(oh-ih)/2,tile={cols}x{rows}");
    let cmd = s_args(&["-hide_banner", "-loglevel", "error", "-y", "-pattern_type", "glob",
                       "-i", &format!("{}/*.jpg", frames.display()), "-vf", &vf,
                       "-frames:v", "1", "-q:v", "2", &out.to_string_lossy()]);
    if a.flag("dry_run") { return Ok(dry(&cmd, vec![])); }
    let (rc, err) = run(&cmd);
    if rc != 0 || !out.is_file() { return Err(format!("storyboard 生成失败：{}", tail(&err))); }
    Ok(ok(&cmd, vec![out.display().to_string()],
          vec![("grid", jstr(format!("{cols}x{rows}"))), ("frames", jnum(n as f64)),
               ("cell", jstr(format!("{cw}x{ch}")))]))
}

fn cell(s: &str) -> Result<(i64, i64), String> {
    let v: Vec<&str> = s.split('x').collect();
    if v.len() != 2 { return Err(format!("cell 须为 WxH：{s}")); }
    Ok((v[0].parse().map_err(|_| "cell 宽度非整数")?, v[1].parse().map_err(|_| "cell 高度非整数")?))
}

fn compare(a: &Args, root: &Path) -> Result<String, String> {
    let out = PathBuf::from(a.val("out")?);
    check_path(&out, root)?;
    let (cw, ch) = cell(a.get("cell").unwrap_or("320x240"))?;
    let fc = format!(
        "[0:v]scale={cw}:{ch}:force_original_aspect_ratio=decrease,pad={cw}:{ch}:(ow-iw)/2:(oh-ih)/2,setsar=1[a];\
         [1:v]scale={cw}:{ch}:force_original_aspect_ratio=decrease,pad={cw}:{ch}:(ow-iw)/2:(oh-ih)/2,setsar=1[b];\
         [a][b]hstack=inputs=2");
    let cmd = s_args(&["-hide_banner", "-loglevel", "error", "-y", "-i", a.val("left")?,
                       "-i", a.val("right")?, "-filter_complex", &fc,
                       "-frames:v", "1", "-q:v", "2", &out.to_string_lossy()]);
    if a.flag("dry_run") { return Ok(dry(&cmd, vec![])); }
    let (rc, err) = run(&cmd);
    if rc != 0 || !out.is_file() { return Err(format!("compare 生成失败：{}", tail(&err))); }
    Ok(ok(&cmd, vec![out.display().to_string()], vec![("size", jstr(format!("{}x{}", cw * 2, ch)))]))
}

fn contact(a: &Args, root: &Path) -> Result<String, String> {
    let out = PathBuf::from(a.val("out")?);
    check_path(&out, root)?;
    let frames = PathBuf::from(a.val("frames")?);
    let files = jpgs(&frames)?;
    let rel: Vec<String> = files.iter().map(|p| format!("{}/{}", frames.file_name()
        .unwrap_or_default().to_string_lossy(), p.file_name().unwrap_or_default().to_string_lossy())).collect();
    let title = a.get("title").unwrap_or("VIDEO.md 逐镜查看");
    let list = jarr(rel.iter().map(|x| jstr(x.clone())).collect()).dump();
    // 与 Python 版逐字节相同的单文件 HTML
    let html = format!(r#"<!doctype html>
<html lang="zh"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
*{{box-sizing:border-box}}body{{margin:0;background:#11151c;color:#e8edf5;
font:14px/1.6 system-ui,-apple-system,"PingFang SC","Microsoft YaHei",sans-serif}}
header{{padding:14px 18px;border-bottom:1px solid #2a3240;display:flex;
gap:14px;align-items:center;flex-wrap:wrap}}
h1{{font-size:16px;margin:0;font-weight:600}}span{{color:#8b97a8;font-size:12px}}
main{{padding:16px}}canvas{{display:block;max-width:100%;height:auto;
background:#0b0e13;border:1px solid #2a3240;border-radius:6px;cursor:zoom-in}}
footer{{padding:12px 18px;color:#6f7b8c;font-size:12px}}
</style></head><body>
<header><h1>{title}</h1><span id="meta"></span>
<span>← → 切换 · 点击画布放大/还原 · 零外部依赖</span></header>
<main><canvas id="c" width="960" height="540"></canvas></main>
<footer>单文件查看器：只读取同目录 frames/ 下的本地 JPG，借你已有的浏览器打开即可。</footer>
<script>
const files={list};
const cv=document.getElementById('c'),ctx=cv.getContext('2d');
let idx=0,zoom=false;
document.getElementById('meta').textContent=files.length+' 帧';
function draw(){{
  const im=new Image();
  im.onload=function(){{
    ctx.fillStyle='#0b0e13';ctx.fillRect(0,0,cv.width,cv.height);
    const s=Math.min(cv.width/im.width,cv.height/im.height);
    const w=im.width*s,h=im.height*s;
    ctx.drawImage(im,(cv.width-w)/2,(cv.height-h)/2,w,h);
    ctx.fillStyle='#8b97a8';ctx.font='14px system-ui';
    ctx.fillText((idx+1)+' / '+files.length+'  '+files[idx],12,22);
  }};
  im.src=files[idx];
}}
cv.addEventListener('click',()=>{{zoom=!zoom;cv.style.width=zoom?'160%':'100%';}});
window.addEventListener('keydown',e=>{{
  if(e.key==='ArrowRight'){{idx=(idx+1)%files.length;draw();}}
  if(e.key==='ArrowLeft'){{idx=(idx-1+files.length)%files.length;draw();}}
}});
draw();
</script></body></html>
"#);
    fs::write(&out, html).map_err(|e| format!("写 HTML 失败：{e}"))?;
    Ok(ok(&s_args(&["<write>", &out.to_string_lossy()]), vec![out.display().to_string()],
          vec![("frames", jnum(files.len() as f64)), ("external_refs", jnum(0.0))]))
}

// ---------------------------------------------------------------- 录层：filter

fn compile_filter(ir: &Ir, out: &Path) -> Result<(String, String), String> {
    let mut parts: Vec<String> = vec![];
    for l in &ir.layers {
        if l.kind == "gradient" {
            return Err("gradient 层只支持 backend=raw；请显式切换，不静默降级".into());
        }
        let (a, b) = l.reveal;
        let enable = format!("enable='between(t,{a:.4},{b:.4})'");
        let xe = traj_expr(&l.centroid, ir.w as f64, 1);
        let ye = traj_expr(&l.centroid, ir.h as f64, 2);
        check_expr(&xe)?; check_expr(&ye)?;
        let rw = l.region[2] * ir.w as f64;
        let rh = l.region[3] * ir.h as f64;
        if l.kind == "box" {
            for k in 0..l.blocks {
                let off = (k as f64 - (l.blocks - 1) as f64 / 2.0) * rw;
                parts.push(format!("drawbox=x='{xe}+({off:.4})':y='{ye}':w={rw:.2}:h={rh:.2}:\
                                    color={}:t=fill:{enable}", l.color));
            }
        } else if l.kind == "text" {
            let tf = out.parent().unwrap_or(Path::new(".")).join(format!("_viewrec_text_{}.txt", l.id));
            fs::write(&tf, &l.text).map_err(|e| format!("写 textfile 失败：{e}"))?;
            parts.push(format!("drawtext=textfile={}:fontsize={}:x='{xe}':y='{ye}':\
                                fontcolor={}:{enable}",
                               tf.to_string_lossy(), l.font_size, l.color));
        }
    }
    let chain = if parts.is_empty() { "null".into() } else { parts.join(",") };
    let src = format!("color=c={}:s={}x{}:r={}:d={:.4}", ir.background, ir.w, ir.h, g(ir.fps), ir.dur);
    Ok((src, chain))
}

fn record_filter(ir: &Ir, a: &Args, out: &Path) -> Result<String, String> {
    let (src, chain) = compile_filter(ir, out)?;
    let cmd = s_args(&["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", &src,
                       "-vf", &chain, "-c:v", "libx264", "-preset", "ultrafast", "-crf", "23",
                       "-pix_fmt", "yuv420p", "-r", &g(ir.fps), "-t", &format!("{:.4}", ir.dur),
                       "-movflags", "+faststart", &out.to_string_lossy()]);
    if a.flag("dry_run") { return Ok(dry(&cmd, vec![])); }
    let (rc, err) = run(&cmd);
    if rc != 0 || !out.is_file() { return Err(format!("filter 录制失败：{}", tail(&err))); }
    Ok(ok(&cmd, vec![out.display().to_string()],
          vec![("backend", jstr("filter")), ("duration", jnum(ir.dur)),
               ("size", jstr(format!("{}x{}", ir.w, ir.h))), ("fps", jnum(ir.fps))]))
}

// ---------------------------------------------------------------- 录层：raw 像素

fn centroid_at(pts: &[(f64, f64, f64)], t: f64) -> (f64, f64) {
    if t <= pts[0].0 { return (pts[0].1, pts[0].2); }
    for i in 0..pts.len() - 1 {
        let (t0, x0, y0) = pts[i];
        let (t1, x1, y1) = pts[i + 1];
        if t <= t1 {
            let f = (t - t0) / (t1 - t0);
            return (x0 + (x1 - x0) * f, y0 + (y1 - y0) * f);
        }
    }
    (pts[pts.len() - 1].1, pts[pts.len() - 1].2)
}

fn fill_rect(buf: &mut [u8], w: i64, h: i64, cx: f64, cy: f64, rw: f64, rh: f64,
             col: (u8, u8, u8), gradient: bool, bg: (u8, u8, u8)) {
    let x0 = ((cx - rw / 2.0) as i64).max(0);
    let y0 = ((cy - rh / 2.0) as i64).max(0);
    let x1 = ((cx + rw / 2.0) as i64).min(w);
    let y1 = ((cy + rh / 2.0) as i64).min(h);
    let arr = [col.0, col.1, col.2];
    let barr = [bg.0, bg.1, bg.2];
    let span = (x1 - x0 - 1).max(1);
    for y in y0..y1 {
        for x in x0..x1 {
            let c = if gradient {
                let i = (x - x0) * 255 / span;
                let mut v = [0u8; 3];
                for j in 0..3 { v[j] = (arr[j] as f64 + (barr[j] as f64 - arr[j] as f64) * i as f64 / 255.0) as i64 as u8; }
                v
            } else { arr };
            let o = ((y * w + x) * 4) as usize;
            buf[o] = c[0]; buf[o + 1] = c[1]; buf[o + 2] = c[2]; buf[o + 3] = 255;
        }
    }
}

fn raw_frame(ir: &Ir, t: f64) -> Vec<u8> {
    let (w, h) = (ir.w, ir.h);
    let bg = ir.rgb;
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for p in buf.chunks_exact_mut(4) {
        p[0] = bg.0; p[1] = bg.1; p[2] = bg.2; p[3] = 255;
    }
    for l in &ir.layers {
        let (a, b) = l.reveal;
        if !(a <= t && t <= b) { continue; }
        let (cx, cy) = centroid_at(&l.centroid, t);
        let rw = l.region[2] * w as f64;
        let rh = l.region[3] * h as f64;
        if l.kind == "text" { continue; }
        for k in 0..l.blocks {
            let off = (k as f64 - (l.blocks - 1) as f64 / 2.0) * rw;
            fill_rect(&mut buf, w, h, cx * w as f64 + off, cy * h as f64, rw, rh,
                      l.rgb, l.kind == "gradient", bg);
        }
    }
    buf
}

fn sha256_hex(data: &[u8]) -> String {
    // 用系统 sha256sum（零 crate），避免引入 crypto 依赖
    let mut ch = Command::new("sha256sum").stdin(Stdio::piped()).stdout(Stdio::piped())
        .spawn().expect("sha256sum 不可用");
    ch.stdin.take().unwrap().write_all(data).unwrap();
    let o = ch.wait_with_output().unwrap();
    String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap_or("").to_string()
}

fn record_raw(ir: &Ir, a: &Args, out: &Path) -> Result<String, String> {
    let (w, h, fps, dur) = (ir.w, ir.h, ir.fps, ir.dur);
    let n = (dur * fps).round() as i64;
    let cmd = s_args(&["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo",
                       "-pixel_format", "rgba", "-video_size", &format!("{w}x{h}"),
                       "-framerate", &g(fps), "-i", "-", "-c:v", "libx264", "-preset", "ultrafast",
                       "-crf", "23", "-pix_fmt", "yuv420p", "-r", &g(fps),
                       "-t", &format!("{dur:.4}"), "-movflags", "+faststart",
                       &out.to_string_lossy()]);
    let first = raw_frame(ir, 0.0);
    let sha = sha256_hex(&first);
    if a.flag("dry_run") {
        return Ok(dry(&cmd, vec![("first_frame_sha256", jstr(&sha)), ("frames", jnum(n as f64))]));
    }
    let mut data: Vec<u8> = vec![];
    for i in 0..n { data.extend_from_slice(&raw_frame(ir, i as f64 / fps)); }
    let (rc, err) = run_pipe(&cmd, &data);
    if rc != 0 || !out.is_file() { return Err(format!("raw 录制失败：{}", tail(&err))); }
    Ok(ok(&cmd, vec![out.display().to_string()],
          vec![("backend", jstr("raw")), ("first_frame_sha256", jstr(&sha)),
               ("frames", jnum(n as f64)), ("duration", jnum(dur)),
               ("size", jstr(format!("{w}x{h}"))), ("fps", jnum(fps))]))
}

fn record(a: &Args, root: &Path) -> Result<String, String> {
    let out = PathBuf::from(a.val("out")?);
    check_path(&out, root)?;
    let ir = load_ir(Path::new(a.val("ir")?))?;
    match a.get("backend").unwrap_or("filter") {
        "filter" => record_filter(&ir, a, &out),
        "raw" => record_raw(&ir, a, &out),
        x => Err(format!("backend 须为 filter/raw：{x}")),
    }
}

// ---------------------------------------------------------------- CLI

pub struct Args { cmd: String, kv: Vec<(String, String)>, flags: Vec<String> }
impl Args {
    fn get(&self, k: &str) -> Option<&str> {
        self.kv.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str())
    }
    fn val(&self, k: &str) -> Result<&str, String> {
        self.get(k).ok_or_else(|| format!("缺参数 --{k}"))
    }
    fn flag(&self, f: &str) -> bool { self.flags.iter().any(|x| x == f) }
}

pub const USAGE: &str = "viewrec — 零浏览器看/录层（技术方案 12）\n\n\
  rea-video-rs storyboard --frames <dir> -o <jpg> [--cols 3] [--cell 320x240] [--dry-run]\n\
  rea-video-rs compare    --left <img> --right <img> -o <jpg> [--cell 320x240]\n\
  rea-video-rs contact    --frames <dir> -o <html> [--title ...]\n\
  rea-video-rs record     --ir <json> -o <mp4> [--backend filter|raw] [--dry-run]\n\
  rea-video-rs ir-demo    -o <json>\n\n\
全程不调用 chrome / chromium / remotion / node / npx；argv 列表执行。";

/// 入口：argv 含命令本身（由 main 传入 skip(1) 后的全部参数）。
pub fn execute(argv: &[String]) -> Result<String, String> {
    if argv.is_empty() || argv[0] == "-h" || argv[0] == "--help" {
        return Ok(USAGE.into());
    }
    let keys = ["-o", "--out", "--frames", "--cols", "--cell", "--left", "--right",
                "--title", "--ir", "--backend"];
    let mut a = Args { cmd: argv[0].clone(), kv: vec![], flags: vec![] };
    let mut i = 1;
    while i < argv.len() {
        let x = &argv[i];
        if keys.contains(&x.as_str()) {
            i += 1;
            let v = argv.get(i).ok_or_else(|| format!("{x} 缺参数"))?.clone();
            let k = x.trim_start_matches('-').to_string();
            a.kv.push((if k == "o" { "out".into() } else { k }, v));
        } else if x == "--dry-run" {
            a.flags.push("dry_run".into());
        } else if x.starts_with('-') {
            return Err(format!("未知选项：{x}"));
        } else {
            return Err(format!("多余参数：{x}"));
        }
        i += 1;
    }
    let root = PathBuf::from(a.get("out").unwrap_or(".")).parent()
        .unwrap_or(Path::new(".")).canonicalize().unwrap_or_else(|_| PathBuf::from("."));
    match a.cmd.as_str() {
        "storyboard" => storyboard(&a, &root),
        "compare" => compare(&a, &root),
        "contact" => contact(&a, &root),
        "record" => record(&a, &root),
        "ir-demo" => {
            let out = PathBuf::from(a.val("out")?);
            fs::write(&out, ir_demo()).map_err(|e| format!("写 IR 失败：{e}"))?;
            Ok(ok(&s_args(&["<write>", &out.to_string_lossy()]),
                  vec![out.display().to_string()], vec![("layers", jnum(2.0))]))
        }
        x => Err(format!("未知命令：{x}\n\n{USAGE}")),
    }
}
