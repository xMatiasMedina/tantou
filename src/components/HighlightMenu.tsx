// Right-click on a highlight: its colour from the presets or a custom one, editing the
// presets, and removing it.
import { Button, Popover, PopoverSurface, Tooltip, type PositioningVirtualElement } from "@fluentui/react-components";
import { ArrowReset20Regular, Checkmark12Filled, Color16Regular, Delete16Regular, Edit16Regular } from "@fluentui/react-icons";
import { useState } from "react";
import { recolorHighlight, removeHighlight, type HighlightTarget } from "../highlight";
import { DEFAULT_PRESETS, useHighlightColors } from "../highlightColors";

/** Opens the system colour picker at `initial`; resolves with the picked colour once it closes. */
export function pickColor(initial: string): Promise<string> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "color";
    input.value = initial;
    input.className = "offscreen-input";
    document.body.append(input);
    input.addEventListener("change", () => {
      resolve(input.value);
      input.remove();
    });
    // A cancelled picker never fires change: drop the input when the window gets focus back.
    window.addEventListener("focus", () => window.setTimeout(() => input.isConnected && input.remove(), 1000), { once: true });
    input.click();
  });
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

export function HighlightMenu({ target, at, onClose }: { target: HighlightTarget | null; at: PositioningVirtualElement | undefined; onClose(): void }) {
  const { presets, custom, setPreset, setCustom, resetPresets } = useHighlightColors();
  const [editing, setEditing] = useState(false);
  const close = () => {
    setEditing(false);
    onClose();
  };
  const apply = (color: string) => {
    if (!target) return;
    close();
    if (!same(color, target.color)) void recolorHighlight(target, color);
  };

  return (
    <Popover open={target !== null} onOpenChange={(_, d) => !d.open && close()} positioning={{ target: at, position: "below", align: "start" }}>
      <PopoverSurface className="highlight-menu" aria-label="Highlight">
        <div className="highlight-menu-title">{editing ? "Click a colour to change it" : "Highlight colour"}</div>
        <div className="highlight-swatches">
          {presets.map((color, i) => (
            <Tooltip key={i} content={editing ? "Change this colour" : color.toUpperCase()} relationship="label">
              <button
                type="button"
                className={`hl-swatch${target && same(color, target.color) && !editing ? " on" : ""}${editing ? " editing" : ""}`}
                style={{ background: color }}
                aria-label={editing ? `Change colour ${i + 1}` : `Colour ${i + 1}`}
                onClick={() => (editing ? void pickColor(color).then((c) => setPreset(i, c)) : apply(color))}
              >
                {editing ? <Edit16Regular /> : target && same(color, target.color) ? <Checkmark12Filled /> : null}
              </button>
            </Tooltip>
          ))}
          {!editing && (
            <>
              <span className="hl-sep" />
              {custom && (
                <Tooltip content={`Custom ${custom.toUpperCase()}`} relationship="label">
                  <button type="button" className={`hl-swatch${target && same(custom, target.color) ? " on" : ""}`} style={{ background: custom }} aria-label="Custom colour" onClick={() => apply(custom)}>
                    {target && same(custom, target.color) ? <Checkmark12Filled /> : null}
                  </button>
                </Tooltip>
              )}
              <Tooltip content="Pick a custom colour" relationship="label">
                <button
                  type="button"
                  className="hl-swatch hl-custom"
                  aria-label="Pick a custom colour"
                  onClick={() =>
                    void pickColor(custom ?? target?.color ?? "#ffe500").then((c) => {
                      setCustom(c);
                      apply(c);
                    })
                  }
                >
                  <Color16Regular />
                </button>
              </Tooltip>
            </>
          )}
        </div>
        <div className="highlight-menu-actions">
          {editing ? (
            <>
              <Button size="small" appearance="subtle" icon={<ArrowReset20Regular />} disabled={presets.every((c, i) => same(c, DEFAULT_PRESETS[i]))} onClick={resetPresets}>
                Reset colours
              </Button>
              <Button size="small" appearance="primary" onClick={() => setEditing(false)}>
                Done
              </Button>
            </>
          ) : (
            <>
              <Button size="small" appearance="subtle" icon={<Edit16Regular />} onClick={() => setEditing(true)}>
                Edit colours
              </Button>
              <Button size="small" appearance="subtle" icon={<Delete16Regular />} onClick={() => target && (close(), void removeHighlight(target))}>
                Remove
              </Button>
            </>
          )}
        </div>
      </PopoverSurface>
    </Popover>
  );
}
