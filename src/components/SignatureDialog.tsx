// Signature picker: draw, type or import one; recent ones are remembered on this PC.
import { Button, Checkbox, Dialog, DialogActions, DialogBody, DialogContent, DialogSurface, DialogTitle, Input, Tab, TabList, Tooltip } from "@fluentui/react-components";
import { Dismiss16Regular } from "@fluentui/react-icons";
import { useCallback, useEffect, useRef, useState } from "react";
import { useBridge } from "../ui-bridge";

export interface Signature {
  src: string;
  aspect: number;
}

type TabId = "saved" | "draw" | "type" | "image";

const STORE_KEY = "tantou.signatures";
const MAX_SAVED = 4;
const INKS = [
  ["#000000", "Black ink"],
  ["#1f3a93", "Blue ink"],
] as const;
const SCRIPT_FONTS = ["Segoe Script", "Ink Free", "Segoe Print"];

function loadSaved(): Signature[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORE_KEY) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((s): s is Signature => typeof s?.src === "string" && s.src.startsWith("data:image/png") && s.aspect > 0);
  } catch {
    return [];
  }
}

function storeSaved(list: Signature[]): void {
  try {
    localStorage.setItem(STORE_KEY, JSON.stringify(list.slice(0, MAX_SAVED)));
  } catch {
    // Storage full or unavailable: the signature still gets placed, it just isn't remembered.
  }
}

/** Crops a canvas to its inked pixels and returns it as a PNG. */
function trimCanvas(canvas: HTMLCanvasElement, pad = 6): Signature | null {
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  const { width, height } = canvas;
  const data = ctx.getImageData(0, 0, width, height).data;
  let minX = width;
  let minY = height;
  let maxX = -1;
  let maxY = -1;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      if ((data[(y * width + x) * 4 + 3] ?? 0) > 10) {
        if (x < minX) minX = x;
        if (x > maxX) maxX = x;
        if (y < minY) minY = y;
        if (y > maxY) maxY = y;
      }
    }
  }
  if (maxX < 0) return null;
  minX = Math.max(0, minX - pad);
  minY = Math.max(0, minY - pad);
  maxX = Math.min(width - 1, maxX + pad);
  maxY = Math.min(height - 1, maxY + pad);
  const w = maxX - minX + 1;
  const h = maxY - minY + 1;
  const out = document.createElement("canvas");
  out.width = w;
  out.height = h;
  out.getContext("2d")?.drawImage(canvas, minX, minY, w, h, 0, 0, w, h);
  return { src: out.toDataURL("image/png"), aspect: w / h };
}

function InkPicker({ ink, onInk }: { ink: string; onInk: (ink: string) => void }) {
  return (
    <span className="ink-picker">
      {INKS.map(([color, name]) => (
        <Tooltip key={color} content={name} relationship="label">
          <button className={`swatch${ink === color ? " on" : ""}`} style={{ background: color }} onClick={() => onInk(color)} />
        </Tooltip>
      ))}
    </span>
  );
}

function DrawPad({ ink, onResult }: { ink: string; onResult: (sig: Signature | null) => void }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const [empty, setEmpty] = useState(true);
  const scale = Math.max(2, window.devicePixelRatio || 1);

  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    canvas.width = Math.round(rect.width * scale);
    canvas.height = Math.round(rect.height * scale);
  }, [scale]);

  // Changing the ink recolours what is already drawn.
  useEffect(() => {
    const canvas = ref.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx || empty) return;
    ctx.save();
    ctx.globalCompositeOperation = "source-in";
    ctx.fillStyle = ink;
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.restore();
    onResult(trimCanvas(canvas));
    // Only when the ink changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ink]);

  const onPointerDown = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const canvas = event.currentTarget;
    const ctx = canvas.getContext("2d");
    if (!ctx || event.button !== 0) return;
    canvas.setPointerCapture(event.pointerId);
    const rect = canvas.getBoundingClientRect();
    const at = (e: PointerEvent | React.PointerEvent) => [(e.clientX - rect.left) * (canvas.width / rect.width), (e.clientY - rect.top) * (canvas.height / rect.height)] as const;
    const width = (e: PointerEvent | React.PointerEvent) => 2.4 * scale * (e.pointerType === "pen" ? 0.5 + e.pressure : 1);
    ctx.strokeStyle = ink;
    ctx.fillStyle = ink;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    let last = at(event);
    let mid = last;
    ctx.beginPath();
    ctx.arc(last[0], last[1], width(event) / 2, 0, Math.PI * 2);
    ctx.fill();
    const move = (e: PointerEvent) => {
      for (const p of e.getCoalescedEvents?.() ?? [e]) {
        const point = at(p);
        const nextMid = [(last[0] + point[0]) / 2, (last[1] + point[1]) / 2] as const;
        ctx.lineWidth = width(p);
        ctx.beginPath();
        ctx.moveTo(mid[0], mid[1]);
        ctx.quadraticCurveTo(last[0], last[1], nextMid[0], nextMid[1]);
        ctx.stroke();
        last = point;
        mid = nextMid;
      }
    };
    const up = () => {
      // Finish the stroke: the smoothing above stops at the last midpoint.
      ctx.beginPath();
      ctx.moveTo(mid[0], mid[1]);
      ctx.lineTo(last[0], last[1]);
      ctx.stroke();
      canvas.removeEventListener("pointermove", move);
      canvas.removeEventListener("pointerup", up);
      canvas.removeEventListener("pointercancel", up);
      setEmpty(false);
      onResult(trimCanvas(canvas));
    };
    canvas.addEventListener("pointermove", move);
    canvas.addEventListener("pointerup", up);
    canvas.addEventListener("pointercancel", up);
  };

  const clear = () => {
    const canvas = ref.current;
    canvas?.getContext("2d")?.clearRect(0, 0, canvas.width, canvas.height);
    setEmpty(true);
    onResult(null);
  };

  return (
    <div className="sig-pane">
      <div className="paper sig-pad">
        <canvas ref={ref} onPointerDown={onPointerDown} aria-label="Signature drawing area" />
        {empty && <span className="sig-hint">Sign here with your mouse, pen or finger</span>}
        <span className="sig-line" />
      </div>
      <div className="sig-tools">
        <Button size="small" appearance="subtle" onClick={clear} disabled={empty}>
          Clear
        </Button>
      </div>
    </div>
  );
}

function renderTyped(name: string, font: string, ink: string): Signature | null {
  if (!name.trim()) return null;
  const size = 160;
  const canvas = document.createElement("canvas");
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.font = `${size}px "${font}"`;
  const width = ctx.measureText(name).width;
  canvas.width = Math.ceil(width + size);
  canvas.height = Math.ceil(size * 1.8);
  ctx.font = `${size}px "${font}"`;
  ctx.fillStyle = ink;
  ctx.textBaseline = "middle";
  ctx.fillText(name, size / 2, canvas.height / 2);
  return trimCanvas(canvas, 8);
}

function TypePad({ ink, onResult }: { ink: string; onResult: (sig: Signature | null) => void }) {
  const [name, setName] = useState("");
  const [font, setFont] = useState(SCRIPT_FONTS[0] ?? "Segoe Script");
  useEffect(() => onResult(renderTyped(name, font, ink)), [name, font, ink, onResult]);
  return (
    <div className="sig-pane">
      <Input value={name} onChange={(_, d) => setName(d.value)} placeholder="Type your name" aria-label="Your name" autoFocus />
      <div className="font-choices" role="radiogroup" aria-label="Style">
        {SCRIPT_FONTS.map((f) => (
          <button key={f} role="radio" aria-checked={font === f} className={`paper font-choice${font === f ? " on" : ""}`} style={{ fontFamily: `"${f}"`, color: ink }} onClick={() => setFont(f)}>
            {name.trim() || "Your name"}
          </button>
        ))}
      </div>
    </div>
  );
}

function ImagePad({ onResult }: { onResult: (sig: Signature | null) => void }) {
  const [preview, setPreview] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  const load = (file: File) => {
    setError(null);
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      const scale = Math.min(1, 1600 / Math.max(img.naturalWidth, img.naturalHeight));
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(img.naturalWidth * scale));
      canvas.height = Math.max(1, Math.round(img.naturalHeight * scale));
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      if (!ctx) return;
      ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
      // Paper turns transparent so only the ink lands on the page.
      const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height);
      const d = pixels.data;
      for (let i = 0; i < d.length; i += 4) {
        const light = 0.299 * (d[i] ?? 0) + 0.587 * (d[i + 1] ?? 0) + 0.114 * (d[i + 2] ?? 0);
        if (light > 225) d[i + 3] = 0;
        else if (light > 160) d[i + 3] = Math.round(((d[i + 3] ?? 255) * (225 - light)) / 65);
      }
      ctx.putImageData(pixels, 0, 0);
      const sig = trimCanvas(canvas);
      URL.revokeObjectURL(url);
      if (!sig) setError("That image looks blank. Try a photo with darker ink.");
      setPreview(sig?.src ?? null);
      onResult(sig);
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      setError("Couldn't read that image. Use a PNG or JPEG.");
      onResult(null);
    };
    img.src = url;
  };

  return (
    <div className="sig-pane">
      <input
        ref={fileRef}
        type="file"
        accept="image/png,image/jpeg"
        hidden
        onChange={(e) => {
          const file = e.target.files?.[0];
          if (file) load(file);
          e.target.value = "";
        }}
      />
      <button className="paper sig-image" onClick={() => fileRef.current?.click()}>
        {preview ? <img src={preview} alt="Signature from image" /> : <span className="sig-hint">Choose a photo or scan of your signature</span>}
      </button>
      {error && <p className="sig-error">{error}</p>}
    </div>
  );
}

export function SignatureDialog() {
  const pending = useBridge((s) => s.signature);
  const [saved, setSaved] = useState<Signature[]>([]);
  const [tab, setTab] = useState<TabId>("draw");
  const [ink, setInk] = useState<string>(INKS[0][0]);
  const [result, setResult] = useState<Signature | null>(null);
  const [remember, setRemember] = useState(true);

  useEffect(() => {
    if (!pending) return;
    const list = loadSaved();
    setSaved(list);
    setTab(list.length ? "saved" : "draw");
    setResult(null);
  }, [pending]);

  const finish = useCallback(
    (sig: Signature | null) => {
      if (!pending) return;
      if (sig && remember && tab !== "saved") {
        const next = [sig, ...loadSaved().filter((s) => s.src !== sig.src)];
        storeSaved(next);
      }
      useBridge.setState({ signature: null });
      pending.resolve(sig);
    },
    [pending, remember, tab],
  );

  const forget = (src: string) => {
    const next = saved.filter((s) => s.src !== src);
    storeSaved(next);
    setSaved(next);
    if (!next.length) setTab("draw");
  };

  return (
    <Dialog open={pending !== null} onOpenChange={(_, data) => !data.open && finish(null)}>
      <DialogSurface className="sig-dialog">
        <DialogBody>
          <DialogTitle>Add a signature</DialogTitle>
          <DialogContent>
            <div className="sig-head">
              <TabList
                size="small"
                selectedValue={tab}
                onTabSelect={(_, data) => {
                  setTab(data.value as TabId);
                  setResult(null);
                }}
              >
                {saved.length > 0 && <Tab value="saved">Saved</Tab>}
                <Tab value="draw">Draw</Tab>
                <Tab value="type">Type</Tab>
                <Tab value="image">Image</Tab>
              </TabList>
              {(tab === "draw" || tab === "type") && <InkPicker ink={ink} onInk={setInk} />}
            </div>
            {tab === "saved" && (
              <ul className="saved-sigs">
                {saved.map((sig) => (
                  <li key={sig.src}>
                    <button className="paper saved-sig" onClick={() => finish(sig)} aria-label="Use this signature">
                      <img src={sig.src} alt="" />
                    </button>
                    <Tooltip content="Forget this signature" relationship="label">
                      <Button className="forget" size="small" appearance="subtle" icon={<Dismiss16Regular />} onClick={() => forget(sig.src)} />
                    </Tooltip>
                  </li>
                ))}
              </ul>
            )}
            {tab === "draw" && <DrawPad ink={ink} onResult={setResult} />}
            {tab === "type" && <TypePad ink={ink} onResult={setResult} />}
            {tab === "image" && <ImagePad onResult={setResult} />}
          </DialogContent>
          {tab !== "saved" && (
            <DialogActions position="start">
              <Checkbox checked={remember} onChange={(_, d) => setRemember(d.checked === true)} label="Remember this signature" />
            </DialogActions>
          )}
          <DialogActions>
            <Button appearance="secondary" onClick={() => finish(null)}>
              Cancel
            </Button>
            {tab !== "saved" && (
              <Button appearance="primary" disabled={!result} onClick={() => finish(result)}>
                Add signature
              </Button>
            )}
          </DialogActions>
        </DialogBody>
      </DialogSurface>
    </Dialog>
  );
}
