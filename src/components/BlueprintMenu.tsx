// The Specialized dropdown (measure, area, scale, layers) and its two dialogs.
import {
  Button,
  Checkbox,
  Dialog,
  DialogActions,
  DialogBody,
  DialogContent,
  DialogSurface,
  DialogTitle,
  Dropdown,
  Field,
  Input,
  Menu,
  MenuDivider,
  MenuItem,
  MenuList,
  MenuPopover,
  MenuTrigger,
  Option,
  Tooltip,
} from "@fluentui/react-components";
import { Toolbox20Regular, ChevronDown12Regular, Delete20Regular, DrawShape20Regular, Layer20Regular, Ruler20Regular, ScaleFill20Regular } from "@fluentui/react-icons";
import { useEffect, useState } from "react";
import { calibratedScale, clearMeasurements, listLayers, openScaleDialog, PAPER, ratioScale, setLayerVisible, setScale, UNITS, useBlueprint, type Layer, type Unit } from "../blueprint";
import { useStore } from "../store";

const parse = (text: string) => Number(text.replace(",", ".").trim());

export function BlueprintMenu({ disabled }: { disabled: boolean }) {
  const tool = useStore((s) => s.tool);
  const setTool = useStore((s) => s.setTool);
  const scale = useBlueprint((s) => s.scale);
  const measured = useBlueprint((s) => s.measurements.length);
  const [layersOpen, setLayersOpen] = useState(false);
  const active = tool === "measure" || tool === "area" || tool === "calibrate";
  const pick = (next: "measure" | "area") => setTool(tool === next ? "none" : next);

  return (
    <>
      <Menu positioning="below-end">
        <MenuTrigger disableButtonEnhancement>
          <Tooltip content="Specialized tools: measure to scale, layers" relationship="label" withArrow positioning="below">
            <Button appearance={active ? "primary" : "subtle"} className={active ? "tb-active" : undefined} icon={<Toolbox20Regular />} disabled={disabled} aria-label="Specialized">
              <ChevronDown12Regular className="tb-chevron" />
            </Button>
          </Tooltip>
        </MenuTrigger>
        <MenuPopover>
          <MenuList>
            <MenuItem icon={<Ruler20Regular />} secondaryContent={tool === "measure" ? "On" : undefined} onClick={() => pick("measure")}>
              Measure distance
            </MenuItem>
            <MenuItem icon={<DrawShape20Regular />} secondaryContent={tool === "area" ? "On" : undefined} onClick={() => pick("area")}>
              Measure area
            </MenuItem>
            <MenuItem icon={<ScaleFill20Regular />} secondaryContent={scale.label} onClick={openScaleDialog}>
              Scale…
            </MenuItem>
            <MenuItem icon={<Delete20Regular />} disabled={!measured} onClick={clearMeasurements}>
              Clear measurements
            </MenuItem>
            <MenuDivider />
            <MenuItem icon={<Layer20Regular />} onClick={() => setLayersOpen(true)}>
              Layers…
            </MenuItem>
          </MenuList>
        </MenuPopover>
      </Menu>
      <LayersDialog open={layersOpen} onClose={() => setLayersOpen(false)} />
    </>
  );
}

/** What a measuring tool is doing, shown along the bottom like the other tool hints. */
export function MeasureHint() {
  const tool = useStore((s) => s.tool);
  const scale = useBlueprint((s) => s.scale);
  const text =
    tool === "measure"
      ? "Drag, or click at each end, to measure."
      : tool === "area"
        ? "Click each corner; click the first one again, double-click or press Enter to finish."
        : tool === "calibrate"
          ? "Draw a line along a length you know, such as a dimension on the drawing."
          : null;
  if (!text) return null;
  return (
    <div className="tool-hint">
      {text} {tool !== "calibrate" && <>Shift keeps it straight. Scale {scale.label}. </>}Esc to stop.
    </div>
  );
}

export function ScaleDialog() {
  const open = useBlueprint((s) => s.scaleDialog);
  const calibrating = useBlueprint((s) => s.calibrating);
  const scale = useBlueprint((s) => s.scale);
  const [ratio, setRatio] = useState("");
  const [length, setLength] = useState("");
  const [unit, setUnit] = useState<Unit>("m");

  useEffect(() => {
    if (!open) return;
    setRatio(scale !== PAPER && scale.label.startsWith("1:") ? scale.label.slice(2) : "");
    setUnit(scale === PAPER ? "m" : scale.unit);
    setLength("");
  }, [open, scale]);

  const close = () => useBlueprint.setState({ scaleDialog: false, calibrating: null });
  const ratioValue = parse(ratio);
  const lengthValue = parse(length);
  const valid = calibrating ? lengthValue > 0 : ratioValue > 0;
  const apply = () => {
    if (!valid) return;
    setScale(calibrating ? calibratedScale(calibrating, lengthValue, unit) : ratioValue === 1 && unit === "mm" ? PAPER : ratioScale(ratioValue, unit));
  };
  const unitPicker = (
    <Dropdown className="scale-unit" value={unit} selectedOptions={[unit]} onOptionSelect={(_, d) => d.optionValue && setUnit(d.optionValue as Unit)} aria-label="Unit">
      {UNITS.map((u) => (
        <Option key={u} value={u}>
          {u}
        </Option>
      ))}
    </Dropdown>
  );

  return (
    <Dialog open={open} onOpenChange={(_, d) => !d.open && close()}>
      <DialogSurface className="small-dialog">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            apply();
          }}
        >
          <DialogBody>
            <DialogTitle>{calibrating ? "How long is that line?" : "Drawing scale"}</DialogTitle>
            <DialogContent className="scale-dialog">
              {calibrating ? (
                <Field label="Real length" hint="Measurements on this PDF will use this scale.">
                  <div className="scale-row">
                    <Input value={length} onChange={(_, d) => setLength(d.value)} inputMode="decimal" autoFocus placeholder="e.g. 3.6" />
                    {unitPicker}
                  </div>
                </Field>
              ) : (
                <>
                  <Field label="Scale" hint="As printed on the drawing, for example 1:100. Measurements show in the unit you pick.">
                    <div className="scale-row">
                      <span className="scale-one">1 :</span>
                      <Input value={ratio} onChange={(_, d) => setRatio(d.value)} inputMode="decimal" autoFocus placeholder="100" />
                      {unitPicker}
                    </div>
                  </Field>
                  <Button
                    appearance="transparent"
                    className="scale-calibrate"
                    icon={<Ruler20Regular />}
                    onClick={() => {
                      useBlueprint.setState({ scaleDialog: false });
                      useStore.getState().setTool("calibrate");
                    }}
                  >
                    Set it from a length you know instead
                  </Button>
                </>
              )}
            </DialogContent>
            <DialogActions>
              {!calibrating && scale !== PAPER && (
                <Button appearance="secondary" onClick={() => setScale(PAPER)}>
                  Use paper size
                </Button>
              )}
              <Button appearance="secondary" onClick={close}>
                Cancel
              </Button>
              <Button appearance="primary" type="submit" disabled={!valid}>
                Set scale
              </Button>
            </DialogActions>
          </DialogBody>
        </form>
      </DialogSurface>
    </Dialog>
  );
}

function LayersDialog({ open, onClose }: { open: boolean; onClose(): void }) {
  const [layers, setLayers] = useState<Layer[] | null>(null);
  const docVersion = useStore((s) => s.docVersion);
  useEffect(() => {
    if (open) void listLayers().then(setLayers);
    else setLayers(null);
  }, [open, docVersion]);

  const toggle = (layer: Layer, visible: boolean) => {
    setLayers((all) => all?.map((l) => (l.id === layer.id ? { ...l, visible } : l)) ?? null);
    void setLayerVisible(layer.id, visible);
  };

  return (
    <Dialog open={open} onOpenChange={(_, d) => !d.open && onClose()}>
      <DialogSurface className="small-dialog">
        <DialogBody>
          <DialogTitle>Layers</DialogTitle>
          <DialogContent className="layers-dialog">
            {layers === null ? null : layers.length === 0 ? (
              <p className="layers-empty">This PDF has no layers. Drawings exported from CAD with layers show them here, for example walls, electrical or furniture.</p>
            ) : (
              <>
                <div className="layers-all">
                  <Button size="small" appearance="subtle" onClick={() => layers.forEach((l) => !l.visible && toggle(l, true))}>
                    Show all
                  </Button>
                  <Button size="small" appearance="subtle" onClick={() => layers.forEach((l) => l.visible && toggle(l, false))}>
                    Hide all
                  </Button>
                </div>
                <div className="layers-list">
                  {layers.map((layer) => (
                    <Checkbox key={layer.id} label={layer.name} checked={layer.visible} onChange={(_, d) => toggle(layer, !!d.checked)} />
                  ))}
                </div>
                <p className="layers-note">Hidden layers stay hidden on screen and when printing. The file isn't changed.</p>
              </>
            )}
          </DialogContent>
          <DialogActions>
            <Button appearance="primary" onClick={onClose}>
              Done
            </Button>
          </DialogActions>
        </DialogBody>
      </DialogSurface>
    </Dialog>
  );
}
