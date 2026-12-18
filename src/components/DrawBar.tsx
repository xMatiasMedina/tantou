// Pen options while the Draw tool is on: colour, width, eraser, and Done.
import { Button, ToggleButton, Tooltip } from "@fluentui/react-components";
import { Eraser20Regular, Ruler20Regular } from "@fluentui/react-icons";
import { toggleRuler, useRuler } from "./Ruler";
import { INK_COLORS, PEN_WIDTHS } from "../palette";
import { useStore } from "../store";

export function DrawBar() {
  const tool = useStore((s) => s.tool);
  const pen = useStore((s) => s.pen);
  const setPen = useStore((s) => s.setPen);
  const setTool = useStore((s) => s.setTool);
  const erasing = tool === "erase";
  const ruler = useRuler((s) => s.shown);
  // Picking a colour or width while erasing goes back to the pen.
  const choose = (patch: Parameters<typeof setPen>[0]) => {
    setPen(patch);
    if (erasing) setTool("draw");
  };

  return (
    <div className="draw-bar" role="toolbar" aria-label="Pen">
      {INK_COLORS.map(([color, name]) => (
        <Tooltip key={color} content={name} relationship="label">
          <button
            className={`swatch${!erasing && pen.color === color ? " on" : ""}`}
            style={{ background: color }}
            aria-label={name}
            aria-pressed={!erasing && pen.color === color}
            onClick={() => choose({ color })}
          />
        </Tooltip>
      ))}
      <span className="item-sep" />
      {PEN_WIDTHS.map(({ width, name, dot }) => (
        <Tooltip key={width} content={name} relationship="label">
          <button className={`pen-width${!erasing && pen.width === width ? " on" : ""}`} aria-label={name} aria-pressed={!erasing && pen.width === width} onClick={() => choose({ width })}>
            <span style={{ width: dot, height: dot }} />
          </button>
        </Tooltip>
      ))}
      <span className="item-sep" />
      <Tooltip content="Eraser: drag across strokes to remove them" relationship="label">
        <ToggleButton size="small" appearance="subtle" icon={<Eraser20Regular />} aria-label="Eraser" checked={erasing} onClick={() => setTool(erasing ? "draw" : "erase")} />
      </Tooltip>
      <Tooltip content="Ruler: strokes started beside it come out straight" relationship="label">
        <ToggleButton size="small" appearance="subtle" icon={<Ruler20Regular />} aria-label="Ruler" checked={ruler} onClick={toggleRuler} />
      </Tooltip>
      <span className="item-sep" />
      <Button size="small" appearance="subtle" onClick={() => setTool("none")}>
        Done
      </Button>
    </div>
  );
}
