// Right-click on a shape: its colour (presets or any colour), its line width, and removing it.
import { Button, Popover, PopoverSurface, Tooltip } from "@fluentui/react-components";
import { create } from "zustand";
import { Checkmark12Filled, Color16Regular, Delete16Regular } from "@fluentui/react-icons";
import { SHAPE_RED, SHAPE_WIDTHS } from "../pdf/shapes";
import { useStore } from "../store";
import { pickColor } from "./HighlightMenu";

const COLORS: [string, string][] = [
  [SHAPE_RED, "Red"],
  ["#f7630c", "Orange"],
  ["#ffb900", "Yellow"],
  ["#16a34a", "Green"],
  ["#0078d4", "Blue"],
  ["#8b5cf6", "Purple"],
  ["#000000", "Black"],
  ["#ffffff", "White"],
];

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

/** The shape whose menu is open, and where the right-click was. */
export const useShapeMenu = create<{ id: string | null; x: number; y: number }>(() => ({ id: null, x: 0, y: 0 }));

export function openShapeMenu(id: string, x: number, y: number): void {
  useStore.getState().select(id);
  useShapeMenu.setState({ id, x, y });
}

export function ShapeMenu() {
  const { id, x, y } = useShapeMenu();
  const onClose = () => useShapeMenu.setState({ id: null });
  const at = { getBoundingClientRect: () => ({ x, y, left: x, top: y, right: x, bottom: y, width: 0, height: 0 }) };
  const item = useStore((s) => s.items.find((it) => it.id === id && it.kind === "shape"));
  const shape = item?.kind === "shape" ? item : null;
  const update = (patch: { color?: string; width?: number }) => shape && useStore.getState().updateItem(shape.id, patch, true);
  const custom = shape && !COLORS.some(([c]) => same(c, shape.color)) ? shape.color : null;

  return (
    <Popover open={!!shape} onOpenChange={(_, d) => !d.open && onClose()} positioning={{ target: at, position: "below", align: "start" }}>
      <PopoverSurface className="highlight-menu shape-menu" aria-label="Shape">
        <div className="highlight-menu-title">Colour</div>
        <div className="highlight-swatches">
          {COLORS.map(([color, name]) => (
            <Tooltip key={color} content={name} relationship="label">
              <button type="button" className={`hl-swatch${shape && same(color, shape.color) ? " on" : ""}`} style={{ background: color }} aria-label={name} onClick={() => update({ color })}>
                {shape && same(color, shape.color) ? <Checkmark12Filled /> : null}
              </button>
            </Tooltip>
          ))}
          <span className="hl-sep" />
          {custom && (
            <Tooltip content={`Custom ${custom.toUpperCase()}`} relationship="label">
              <button type="button" className="hl-swatch on" style={{ background: custom }} aria-label="Custom colour">
                <Checkmark12Filled />
              </button>
            </Tooltip>
          )}
          <Tooltip content="Pick any colour" relationship="label">
            <button type="button" className="hl-swatch hl-custom" aria-label="Pick any colour" onClick={() => shape && void pickColor(shape.color).then((color) => update({ color }))}>
              <Color16Regular />
            </button>
          </Tooltip>
        </div>
        <div className="highlight-menu-title">Line</div>
        <div className="shape-widths" role="group" aria-label="Line width">
          {SHAPE_WIDTHS.map((width) => (
            <Tooltip key={width} content={`${width} pt`} relationship="label">
              <button type="button" className={`shape-width${shape?.width === width ? " on" : ""}`} aria-label={`${width} point line`} aria-pressed={shape?.width === width} onClick={() => update({ width })}>
                <span style={{ height: Math.max(1, width) }} />
              </button>
            </Tooltip>
          ))}
        </div>
        <div className="highlight-menu-actions">
          <Button
            size="small"
            appearance="subtle"
            icon={<Delete16Regular />}
            onClick={() => {
              if (shape) useStore.getState().removeItem(shape.id);
              onClose();
            }}
          >
            Remove
          </Button>
        </div>
      </PopoverSurface>
    </Popover>
  );
}
