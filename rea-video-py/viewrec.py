#!/usr/bin/env python3
"""viewrec.py — 零浏览器「看 / 录」层（技术方案 12，Python 标准库版）。

对标 REA 的 tiles / frames / compare / Remotion 路线，但全程不开浏览器：
  storyboard  frames/*.jpg → ffmpeg tile 网格图
  compare     两张图 → ffmpeg hstack 左右对比图
  contact     单文件 HTML + Canvas2D，借用户已有浏览器打开（零程序依赖）
  record      Canvas IR → ffmpeg filtergraph 或 rawvideo pipe → mp4
  ir-demo     生成示例 Canvas IR，零素材可复现

与 rea-video-rs 的 viewrec 模块逐逻辑对等：同一 IR、同一 argv、同一像素算法。
"""
from __future__ import annotations

import hashlib
import json
import math
import re
import subprocess
import sys
from pathlib import Path

FFMPEG = "ffmpeg"
KINDS = ("box", "text", "gradient")
EXPR_TOKENS = ("t", "n", "w", "h", "if", "lt", "lerp", "min", "max", "abs")


def run(args, stdin_bytes=None):
    """argv 列表执行，shell=False 等价。"""
    try:
        if stdin_bytes is None:
            o = subprocess.run([FFMPEG, *args], capture_output=True, text=True, errors="replace")
            return o.returncode, o.stdout, o.stderr
        p = subprocess.Popen([FFMPEG, *args], stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        _, err = p.communicate(stdin_bytes)
        return p.returncode, "", err.decode("utf-8", "replace")
    except OSError as e:
        return 1, "", str(e)


def cmd_str(args):
    return " ".join(args)


def ok(cmd, outputs=None, **extra):
    d = {"ok": True, "cmd": cmd_str(cmd), "outputs": outputs or []}
    d.update(extra)
    return json.dumps(d, ensure_ascii=False, indent=2)


def fail(msg):
    raise ValueError(msg)


def check_path(p: Path, root: Path):
    """路径锁在 root 内。"""
    try:
        p.resolve().relative_to(root.resolve())
    except ValueError:
        fail(f"路径越界（须在 {root} 内）：{p}")


def color(s):
    if not isinstance(s, str) or not re.fullmatch(r"#?[0-9a-fA-F]{6}", s):
        fail(f"颜色须为 #RRGGBB：{s}")
    return "0x" + s.lstrip("#").lower()


def rgb(s):
    h = s.lstrip("#")
    if h.startswith("0x"):
        h = h[2:]
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16))


def num(v, lo, hi, name):
    if not isinstance(v, (int, float)) or isinstance(v, bool):
        fail(f"{name} 须为数值：{v}")
    if not (lo <= v <= hi):
        fail(f"{name} 越界：{v}")
    return float(v)


# ---------------------------------------------------------------- Canvas IR

def load_ir(path: Path):
    d = json.loads(path.read_text(encoding="utf-8"))
    if d.get("videomd_canvas") != 1:
        fail("IR 须带 videomd_canvas: 1")
    c = d["canvas"]
    W = int(num(c["width"], 16, 4096, "canvas.width"))
    H = int(num(c["height"], 16, 4096, "canvas.height"))
    fps = num(c["fps"], 1, 120, "canvas.fps")
    dur = num(c["duration"], 0.1, 600, "canvas.duration")
    bg = color(c["background"])
    layers = []
    for i, raw in enumerate(d.get("layers", [])):
        kind = raw.get("kind")
        if kind not in KINDS:
            fail(f"layer[{i}].kind 须在 {KINDS} 内：{kind}")
        col = color(raw.get("color", "#ffffff"))
        a, b = raw.get("reveal", [0.0, dur])
        a, b = num(a, 0, dur, "reveal.start"), num(b, 0, dur, "reveal.end")
        if b < a:
            fail(f"layer[{i}].reveal 结束早于开始")
        reg = raw.get("region", [0.1, 0.1, 0.2, 0.2])
        if not isinstance(reg, list) or len(reg) != 4:
            fail(f"layer[{i}].region 须为 [x,y,w,h]")
        reg = [num(x, 0, 1, "region") for x in reg]
        traj = raw.get("centroid", [[0.0, reg[0], reg[1]]])
        if not isinstance(traj, list) or not traj:
            fail(f"layer[{i}].centroid 须非空")
        pts = []
        prev_t = -1.0
        for x in traj:
            if not isinstance(x, list) or len(x) != 3:
                fail(f"layer[{i}].centroid 每项须为 [t,x,y]")
            t = num(x[0], 0, dur, "centroid.t")
            if t <= prev_t:
                fail(f"layer[{i}].centroid 时间须严格递增")
            prev_t = t
            pts.append((t, num(x[1], 0, 1, "centroid.x"), num(x[2], 0, 1, "centroid.y")))
        blocks = int(num(raw.get("blocks", 1), 1, 16, "blocks"))
        text = str(raw.get("text", ""))
        fs = int(num(raw.get("font_size", 24), 6, 200, "font_size"))
        layers.append({"id": str(raw.get("id", f"L{i+1}")), "kind": kind,
                       "color": col, "rgb": rgb(col), "reveal": (a, b),
                       "region": reg, "centroid": pts, "blocks": blocks,
                       "text": text, "font_size": fs})
    return {"canvas": {"width": W, "height": H, "fps": fps,
                       "duration": dur, "background": bg, "rgb": rgb(bg)},
            "layers": layers}


IR_DEMO = {
    "videomd_canvas": 1,
    "canvas": {"width": 320, "height": 240, "fps": 25, "duration": 4.0,
               "background": "#101820"},
    "layers": [
        {"id": "L1", "kind": "box", "color": "#ffcc00",
         "reveal": [0.0, 4.0], "region": [0.06, 0.18, 0.16, 0.20],
         "centroid": [[0.0, 0.20, 0.40], [2.0, 0.55, 0.40], [4.0, 0.80, 0.40]],
         "blocks": 3, "text": "", "font_size": 24},
        {"id": "L2", "kind": "text", "color": "#ffffff",
         "reveal": [0.5, 3.5], "region": [0.10, 0.72, 0.80, 0.16],
         "centroid": [[0.5, 0.50, 0.80], [3.5, 0.50, 0.80]],
         "blocks": 1, "text": "CANVAS2D", "font_size": 28},
    ],
}


# ---------------------------------------------------------------- 轨迹表达式

def traj_expr(pts, scale, axis):
    """重心轨迹 → 分段线性插值 filtergraph 表达式（单引号包裹，逗号安全）。
    系数全为数值常量，不把用户文本塞进表达式。"""
    a = [p[axis] * scale for p in pts]        # axis 1=x, 2=y
    t = [p[0] for p in pts]
    n = len(a)
    expr = f"{a[n-1]:.4f}"
    for i in range(n - 2, -1, -1):
        dt = t[i + 1] - t[i]
        b = (a[i + 1] - a[i]) / dt if dt > 0 else 0.0
        expr = f"if(lt(t,{t[i+1]:.4f}),{a[i]:.4f}+({b:.6f})*(t-{t[i]:.4f}),{expr})"
    return expr


def check_expr(expr):
    """标识符白名单：只允许常量、运算符与白名单词。"""
    s = re.sub(r"\d+\.?\d*", "", expr)
    toks = re.findall(r"[A-Za-z_][A-Za-z0-9_]*", s)
    for x in toks:
        if x not in EXPR_TOKENS:
            fail(f"表达式含未授权标识符：{x}")


# ---------------------------------------------------------------- 看层

def view_storyboard(a, root):
    frames = Path(a["frames"])
    out = Path(a["out"])
    check_path(out, root)
    cols = int(a.get("cols", 3))
    cw, ch = (int(x) for x in a.get("cell", "320x240").split("x"))
    files = sorted(frames.glob("*.jpg"))
    if not files:
        fail(f"没有抽帧：{frames}/*.jpg")
    rows = math.ceil(len(files) / cols)
    vf = (f"scale={cw}:{ch}:force_original_aspect_ratio=decrease,"
          f"pad={cw}:{ch}:(ow-iw)/2:(oh-ih)/2,tile={cols}x{rows}")
    cmd = ["-hide_banner", "-loglevel", "error", "-y", "-pattern_type", "glob",
           "-i", str(frames / "*.jpg"), "-vf", vf, "-frames:v", "1", "-q:v", "2", str(out)]
    if a.get("dry_run"):
        return json.dumps({"dry_run": True, "cmd": cmd_str(cmd)}, ensure_ascii=False, indent=2)
    rc, _, err = run(cmd)
    if rc != 0 or not out.is_file():
        fail("storyboard 生成失败：" + err.strip().splitlines()[-1] if err.strip() else "storyboard 生成失败")
    return ok(cmd, [str(out)], grid=f"{cols}x{rows}", frames=len(files), cell=f"{cw}x{ch}")


def view_compare(a, root):
    out = Path(a["out"])
    check_path(out, root)
    cw, ch = (int(x) for x in a.get("cell", "320x240").split("x"))
    left, right = a["left"], a["right"]
    fc = (f"[0:v]scale={cw}:{ch}:force_original_aspect_ratio=decrease,"
          f"pad={cw}:{ch}:(ow-iw)/2:(oh-ih)/2,setsar=1[a];"
          f"[1:v]scale={cw}:{ch}:force_original_aspect_ratio=decrease,"
          f"pad={cw}:{ch}:(ow-iw)/2:(oh-ih)/2,setsar=1[b];[a][b]hstack=inputs=2")
    cmd = ["-hide_banner", "-loglevel", "error", "-y", "-i", left, "-i", right,
           "-filter_complex", fc, "-frames:v", "1", "-q:v", "2", str(out)]
    if a.get("dry_run"):
        return json.dumps({"dry_run": True, "cmd": cmd_str(cmd)}, ensure_ascii=False, indent=2)
    rc, _, err = run(cmd)
    if rc != 0 or not out.is_file():
        fail("compare 生成失败：" + (err.strip().splitlines()[-1] if err.strip() else ""))
    return ok(cmd, [str(out)], size=f"{cw*2}x{ch}")


def view_contact(a, root):
    out = Path(a["out"])
    check_path(out, root)
    frames = Path(a["frames"])
    files = sorted(frames.glob("*.jpg"))
    if not files:
        fail(f"没有抽帧：{frames}/*.jpg")
    rel = [f"{frames.name}/{p.name}" for p in files]
    title = a.get("title", "VIDEO.md 逐镜查看")
    # 单文件：内联 CSS/JS，不引用任何 CDN / 外部资源
    flist = json.dumps(rel, ensure_ascii=False, separators=(",", ":"))
    html = f"""<!doctype html>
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
const files={flist};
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
"""
    out.write_text(html, encoding="utf-8")
    return ok(["<write>", str(out)], [str(out)], frames=len(files), external_refs=0)


# ---------------------------------------------------------------- 录层：filter

def compile_filter(ir, out: Path):
    c = ir["canvas"]
    W, H, fps, dur = c["width"], c["height"], c["fps"], c["duration"]
    parts = []
    textfiles = []
    for L in ir["layers"]:
        if L["kind"] == "gradient":
            fail("gradient 层只支持 backend=raw；请显式切换，不静默降级")
        a, b = L["reveal"]
        enable = f"enable='between(t,{a:.4f},{b:.4f})'"
        xe = traj_expr(L["centroid"], W, 1)
        ye = traj_expr(L["centroid"], H, 2)
        check_expr(xe); check_expr(ye)
        rw, rh = L["region"][2] * W, L["region"][3] * H
        if L["kind"] == "box":
            for k in range(L["blocks"]):
                off = (k - (L["blocks"] - 1) / 2.0) * rw
                parts.append(
                    f"drawbox=x='{xe}+({off:.4f})':y='{ye}':w={rw:.2f}:h={rh:.2f}:"
                    f"color={L['color']}:t=fill:{enable}")
        elif L["kind"] == "text":
            tf = out.parent / f"_viewrec_text_{L['id']}.txt"
            tf.write_text(L["text"], encoding="utf-8")
            textfiles.append(tf)
            parts.append(
                f"drawtext=textfile={tf}:fontsize={L['font_size']}:"
                f"x='{xe}':y='{ye}':fontcolor={L['color']}:{enable}")
    chain = ",".join(parts) if parts else "null"
    src = f"color=c={c['background']}:s={W}x{H}:r={fps:g}:d={dur:.4f}"
    return src, chain, textfiles


def record_filter(ir, a, out: Path):
    c = ir["canvas"]
    src, chain, _ = compile_filter(ir, out)
    cmd = ["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", src,
           "-vf", chain, "-c:v", "libx264", "-preset", "ultrafast", "-crf", "23",
           "-pix_fmt", "yuv420p", "-r", f"{c['fps']:g}", "-t", f"{c['duration']:.4f}",
           "-movflags", "+faststart", str(out)]
    if a.get("dry_run"):
        return json.dumps({"dry_run": True, "cmd": cmd_str(cmd)}, ensure_ascii=False, indent=2)
    rc, _, err = run(cmd)
    if rc != 0 or not out.is_file():
        fail("filter 录制失败：" + (err.strip().splitlines()[-1] if err.strip() else ""))
    return ok(cmd, [str(out)], backend="filter",
              duration=c["duration"], size=f"{c['width']}x{c['height']}", fps=c["fps"])


# ---------------------------------------------------------------- 录层：raw 像素

def centroid_at(pts, t):
    """按时间线性插值取重心（归一化），t 超出范围时钳到端点。两版算法一致。"""
    if t <= pts[0][0]:
        return pts[0][1], pts[0][2]
    for i in range(len(pts) - 1):
        t0, x0, y0 = pts[i]
        t1, x1, y1 = pts[i + 1]
        if t <= t1:
            f = (t - t0) / (t1 - t0)
            return x0 + (x1 - x0) * f, y0 + (y1 - y0) * f
    return pts[-1][1], pts[-1][2]


def fill_rect(buf, W, H, cx, cy, rw, rh, col, gradient=False, bg=(0, 0, 0)):
    x0, y0 = int(cx - rw / 2), int(cy - rh / 2)
    x1, y1 = int(cx + rw / 2), int(cy + rh / 2)
    x0, y0 = max(0, x0), max(0, y0)
    x1, y1 = min(W, x1), min(H, y1)
    span = max(1, x1 - x0 - 1)
    for y in range(y0, y1):
        for x in range(x0, x1):
            if gradient:
                i = (x - x0) * 255 // span
                c = tuple(int(col[j] + (bg[j] - col[j]) * i / 255) for j in range(3))
            else:
                c = col
            o = (y * W + x) * 4
            buf[o] = c[0]; buf[o + 1] = c[1]; buf[o + 2] = c[2]; buf[o + 3] = 255


def raw_frame(ir, t):
    c = ir["canvas"]
    W, H = c["width"], c["height"]
    bg = c["rgb"]
    buf = bytearray()
    for _ in range(W * H):
        buf += bytes((bg[0], bg[1], bg[2], 255))
    for L in ir["layers"]:
        a, b = L["reveal"]
        if not (a <= t <= b):
            continue
        cx, cy = centroid_at(L["centroid"], t)
        rw, rh = L["region"][2] * W, L["region"][3] * H
        if L["kind"] == "text":
            continue  # raw 后端不画字（filter 后端用 drawtext）
        for k in range(L["blocks"]):
            off = (k - (L["blocks"] - 1) / 2.0) * rw
            fill_rect(buf, W, H, cx * W + off, cy * H, rw, rh, L["rgb"],
                      gradient=(L["kind"] == "gradient"), bg=bg)
    return bytes(buf)


def record_raw(ir, a, out: Path):
    c = ir["canvas"]
    W, H, fps, dur = c["width"], c["height"], c["fps"], c["duration"]
    n = int(round(dur * fps))
    cmd = ["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo",
           "-pixel_format", "rgba", "-video_size", f"{W}x{H}", "-framerate", f"{fps:g}",
           "-i", "-", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "23",
           "-pix_fmt", "yuv420p", "-r", f"{fps:g}", "-t", f"{dur:.4f}",
           "-movflags", "+faststart", str(out)]
    first = raw_frame(ir, 0.0)
    sha = hashlib.sha256(first).hexdigest()
    if a.get("dry_run"):
        return json.dumps({"dry_run": True, "cmd": cmd_str(cmd),
                           "first_frame_sha256": sha, "frames": n},
                          ensure_ascii=False, indent=2)
    chunks = [raw_frame(ir, i / fps) for i in range(n)]
    rc, _, err = run(cmd, b"".join(chunks))
    if rc != 0 or not out.is_file():
        fail("raw 录制失败：" + (err.strip().splitlines()[-1] if err.strip() else ""))
    return ok(cmd, [str(out)], backend="raw", first_frame_sha256=sha, frames=n,
              duration=dur, size=f"{W}x{H}", fps=fps)


def record(a, root):
    out = Path(a["out"])
    check_path(out, root)
    ir = load_ir(Path(a["ir"]))
    backend = a.get("backend", "filter")
    if backend not in ("filter", "raw"):
        fail(f"backend 须为 filter/raw：{backend}")
    return record_filter(ir, a, out) if backend == "filter" else record_raw(ir, a, out)


# ---------------------------------------------------------------- CLI

USAGE = """viewrec.py — 零浏览器看/录层（技术方案 12）

  python viewrec.py storyboard --frames <dir> -o <jpg> [--cols 3] [--cell 320x240] [--dry-run]
  python viewrec.py compare    --left <img> --right <img> -o <jpg> [--cell 320x240]
  python viewrec.py contact    --frames <dir> -o <html> [--title ...]
  python viewrec.py record     --ir <json> -o <mp4> [--backend filter|raw] [--dry-run]
  python viewrec.py ir-demo    -o <json>

全程不调用 chrome / chromium / remotion / node / npx；argv 列表执行，shell=False 等价。"""


def parse(argv):
    if not argv or argv[0] in ("-h", "--help"):
        return None
    a = {"cmd": argv[0]}
    i = 1
    keys = {"-o": "out", "--out": "out", "--frames": "frames", "--cols": "cols",
            "--cell": "cell", "--left": "left", "--right": "right", "--title": "title",
            "--ir": "ir", "--backend": "backend"}
    while i < len(argv):
        x = argv[i]
        if x in keys:
            i += 1
            if i >= len(argv):
                fail(f"{x} 缺参数")
            a[keys[x]] = argv[i]
        elif x == "--dry-run":
            a["dry_run"] = True
        elif x.startswith("-"):
            fail(f"未知选项：{x}")
        else:
            fail(f"多余参数：{x}")
        i += 1
    return a


def main(argv):
    try:
        a = parse(argv)
        if a is None:
            print(USAGE); return 0
        root = Path(a.get("out", ".")).resolve().parent
        if a["cmd"] == "storyboard":
            print(view_storyboard(a, root))
        elif a["cmd"] == "compare":
            print(view_compare(a, root))
        elif a["cmd"] == "contact":
            print(view_contact(a, root))
        elif a["cmd"] == "record":
            print(record(a, root))
        elif a["cmd"] == "ir-demo":
            out = Path(a["out"])
            out.write_text(json.dumps(IR_DEMO, ensure_ascii=False, indent=2), encoding="utf-8")
            print(ok(["<write>", str(out)], [str(out)], layers=len(IR_DEMO["layers"])))
        else:
            fail("未知命令：" + a["cmd"])
    except (OSError, ValueError, KeyError, TypeError) as e:
        print("错误：" + str(e), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
