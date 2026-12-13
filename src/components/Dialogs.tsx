import {
  Button,
  CompoundButton,
  Dialog,
  DialogActions,
  DialogBody,
  DialogContent,
  DialogSurface,
  DialogTitle,
  Field,
  Input,
  Spinner,
  Toast,
  Toaster,
  ToastTitle,
  useId,
  useToastController,
} from "@fluentui/react-components";
import { DocumentArrowDown20Regular, DocumentArrowUp20Regular, DocumentOnePageAdd20Regular } from "@fluentui/react-icons";
import { useEffect, useRef, useState } from "react";
import { controller } from "../actions";
import { AfterPage } from "./AfterPage";
import { useStore } from "../store";
import { useBridge, type AddPagesChoice } from "../ui-bridge";

export function PasswordDialog() {
  const pending = useBridge((s) => s.password);
  const [value, setValue] = useState("");
  useEffect(() => setValue(""), [pending]);
  const finish = (password: string | null) => {
    if (!pending) return;
    useBridge.setState({ password: null });
    pending.resolve(password);
  };
  return (
    <Dialog open={pending !== null} onOpenChange={(_, d) => !d.open && finish(null)}>
      <DialogSurface className="small-dialog">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (value) finish(value);
          }}
        >
          <DialogBody>
            <DialogTitle>This PDF is protected</DialogTitle>
            <DialogContent>
              <Field label="Password" validationState={pending?.retry ? "error" : "none"} validationMessage={pending?.retry ? "That password didn't work. Try again." : undefined}>
                <Input type="password" value={value} onChange={(_, d) => setValue(d.value)} autoFocus />
              </Field>
            </DialogContent>
            <DialogActions>
              <Button appearance="secondary" onClick={() => finish(null)}>
                Cancel
              </Button>
              <Button appearance="primary" type="submit" disabled={!value}>
                Open
              </Button>
            </DialogActions>
          </DialogBody>
        </form>
      </DialogSurface>
    </Dialog>
  );
}

export function UnsavedDialog() {
  const pending = useBridge((s) => s.unsaved);
  // Keeps the name on screen while the dialog animates out.
  const name = useRef("");
  if (pending) name.current = pending.name;
  const finish = (choice: "save" | "discard" | "cancel") => {
    if (!pending) return;
    useBridge.setState({ unsaved: null });
    pending.resolve(choice);
  };
  return (
    <Dialog open={pending !== null} onOpenChange={(_, d) => !d.open && finish("cancel")}>
      <DialogSurface className="small-dialog">
        <DialogBody>
          <DialogTitle>Save changes to "{name.current}"?</DialogTitle>
          <DialogContent>Your text, signatures and page changes are lost if you don't save them.</DialogContent>
          <DialogActions>
            <Button appearance="primary" onClick={() => finish("save")}>
              Save
            </Button>
            <Button appearance="secondary" onClick={() => finish("discard")}>
              Don't save
            </Button>
            <Button appearance="secondary" onClick={() => finish("cancel")}>
              Cancel
            </Button>
          </DialogActions>
        </DialogBody>
      </DialogSurface>
    </Dialog>
  );
}

export function PagePositionDialog() {
  const pending = useBridge((s) => s.pagePosition);
  // Keeps the file names on screen while the dialog animates out.
  const files = useRef<string[]>([]);
  if (pending) files.current = pending.files;
  const finish = (choice: AddPagesChoice | null) => {
    if (!pending) return;
    useBridge.setState({ pagePosition: null });
    pending.resolve(choice);
  };
  const count = files.current.length;
  // No files yet: the toolbar asked, and a file is picked after a start/end choice.
  const fromFile = count === 0 ? "Pages from PDFs or images" : count === 1 ? `The pages of "${files.current[0]}"` : `The pages of these ${count} files`;
  return (
    <Dialog open={pending !== null} onOpenChange={(_, d) => !d.open && finish(null)}>
      <DialogSurface className="small-dialog position-dialog">
        <DialogBody>
          <DialogTitle>Add pages</DialogTitle>
          <DialogContent>
            <div className="position-choices">
              <CompoundButton icon={<DocumentArrowDown20Regular />} secondaryContent={`${fromFile}, after the last page`} onClick={() => finish("end")}>
                At the end
              </CompoundButton>
              <CompoundButton icon={<DocumentArrowUp20Regular />} secondaryContent={`${fromFile}, before the first page`} onClick={() => finish("start")}>
                At the start
              </CompoundButton>
              <AfterPage
                pages={controller.document?.numPages ?? 1}
                filesLabel={count === 0 ? "Choose files" : "Add them here"}
                onFiles={(page) => finish({ after: page })}
              />
              {count === 0 && (
                <CompoundButton icon={<DocumentOnePageAdd20Regular />} secondaryContent="One empty page, the same size as the last page" onClick={() => finish("blank")}>
                  Blank page at the end
                </CompoundButton>
              )}
            </div>
          </DialogContent>
          <DialogActions>
            <Button appearance="secondary" onClick={() => finish(null)}>
              Cancel
            </Button>
          </DialogActions>
        </DialogBody>
      </DialogSurface>
    </Dialog>
  );
}

export function Notifier() {
  const toasterId = useId("toaster");
  const { dispatchToast } = useToastController(toasterId);
  useEffect(() => {
    useBridge.setState({
      toast: (intent, message) =>
        dispatchToast(
          <Toast>
            <ToastTitle>{message}</ToastTitle>
          </Toast>,
          { intent, timeout: intent === "error" ? 7000 : 3000 },
        ),
    });
    return () => useBridge.setState({ toast: null });
  }, [dispatchToast]);
  return <Toaster toasterId={toasterId} position="bottom" />;
}

export function BusyOverlay() {
  const busy = useStore((s) => s.busy);
  // A dialog that opens mid-operation (a PDF's password) must stay usable.
  const asking = useBridge((s) => s.password !== null || s.unsaved !== null || s.signature !== null || s.pagePosition !== null || s.settings);
  if (!busy || asking) return null;
  return (
    <div className="busy" role="status" aria-live="polite">
      <div className="busy-pill">
        <Spinner size="extra-tiny" />
        <span>{busy}</span>
      </div>
    </div>
  );
}
