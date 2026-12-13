import {
  Button,
  Combobox,
  Dialog,
  DialogActions,
  DialogBody,
  DialogContent,
  DialogSurface,
  DialogTitle,
  Field,
  Input,
  Option,
  Spinner,
} from "@fluentui/react-components";
import { CheckmarkCircle16Filled, ErrorCircle16Filled, PlugConnected20Regular } from "@fluentui/react-icons";
import { useEffect, useState } from "react";
import { refreshAiSettings } from "../ai/assistant";
import { APP_NAME } from "../appName";
import { backend, errorMessage, type AiModel, type AiSettings, type SystemInfo } from "../backend";
import { notify, useBridge } from "../ui-bridge";

type Check = { state: "idle" } | { state: "checking" } | { state: "ok"; count: number } | { state: "error"; message: string };

const contextLabel = (m: AiModel) => (m.contextLength ? ` (${Math.round(m.contextLength / 1024)}k context)` : "");

/** Backend messages end with "…in Settings." for the assistant panel; here the user is already in Settings. */
const inSettings = (message: string) => message.replace(/\s*(?:Add|Check) (?:it|them) in Settings\.$/, "");

export function SettingsDialog({ system }: { system: SystemInfo | null }) {
  const open = useBridge((s) => s.settings);
  const [saved, setSaved] = useState<AiSettings | null>(null);
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [typedKey, setTypedKey] = useState("");
  const [removeKey, setRemoveKey] = useState(false);
  const [models, setModels] = useState<AiModel[]>([]);
  const [check, setCheck] = useState<Check>({ state: "idle" });
  const [saving, setSaving] = useState(false);

  // null keeps the stored key, "" removes it, anything else replaces it.
  const keyArgument = removeKey ? "" : typedKey.trim() || null;
  const hasSavedKey = Boolean(saved?.hasKey) && !removeKey;

  const runCheck = async (url: string, key: string | null) => {
    setCheck({ state: "checking" });
    try {
      const list = await backend.aiListModels(url.trim(), key);
      setModels(list);
      setCheck({ state: "ok", count: list.length });
      setModel((current) => current || list[0]?.id || "");
    } catch (error) {
      setCheck({ state: "error", message: inSettings(errorMessage(error)) });
    }
  };

  useEffect(() => {
    if (!open) return;
    let live = true;
    setTypedKey("");
    setRemoveKey(false);
    setModels([]);
    setCheck({ state: "idle" });
    backend
      .aiGetSettings()
      .then((s) => {
        if (!live) return;
        setSaved(s);
        setBaseUrl(s.baseUrl);
        setModel(s.model);
        // With a key on file the list of models is one quick, read-only request away.
        if (s.hasKey) void runCheck(s.baseUrl, null);
      })
      .catch((error) => live && setCheck({ state: "error", message: errorMessage(error) }));
    return () => {
      live = false;
    };
  }, [open]);

  const close = () => useBridge.setState({ settings: false });

  const save = async () => {
    setSaving(true);
    try {
      await backend.aiSaveSettings({ baseUrl: baseUrl.trim(), model: model.trim(), apiKey: keyArgument });
      notify.success("Settings saved");
      close();
      void refreshAiSettings();
    } catch (error) {
      setCheck({ state: "error", message: errorMessage(error) });
    } finally {
      setSaving(false);
    }
  };

  const unknownModel = check.state === "ok" && models.length > 0 && model.trim() !== "" && !models.some((m) => m.id === model.trim());

  return (
    <Dialog open={open} onOpenChange={(_, d) => !d.open && close()}>
      <DialogSurface className="settings-dialog">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void save();
          }}
        >
          <DialogBody>
            <DialogTitle>Settings</DialogTitle>
            <DialogContent className="settings-content">
              <section className="settings-section" aria-labelledby="settings-ai">
                <h3 id="settings-ai" className="settings-heading">
                  AI assistant
                </h3>
                <p className="settings-note">
                  Connect any OpenAI-compatible service. When you ask something, {APP_NAME} sends it the question and the text of the open PDF.
                </p>
                <Field label="Server address" hint="For example http://localhost:11434 or https://api.openai.com/v1">
                  <Input value={baseUrl} onChange={(_, d) => setBaseUrl(d.value)} spellCheck={false} />
                </Field>
                <Field
                  label="API key"
                  hint={
                    removeKey
                      ? "The saved key is removed when you save."
                      : hasSavedKey
                        ? "A key is saved in Windows Credential Manager. Type a new one to replace it."
                        : "Leave it empty if the service doesn't need one."
                  }
                >
                  <div className="settings-row">
                    <Input
                      className="settings-grow"
                      aria-label="API key"
                      type="password"
                      value={typedKey}
                      placeholder={hasSavedKey ? "Saved" : ""}
                      onChange={(_, d) => {
                        setTypedKey(d.value);
                        if (d.value) setRemoveKey(false);
                      }}
                      autoComplete="off"
                    />
                    {saved?.hasKey && (
                      <Button
                        appearance="subtle"
                        onClick={() => {
                          setRemoveKey(true);
                          setTypedKey("");
                        }}
                        disabled={removeKey}
                      >
                        Remove
                      </Button>
                    )}
                  </div>
                </Field>
                <Field
                  label="Model"
                  validationState={unknownModel ? "warning" : "none"}
                  validationMessage={unknownModel ? "The service doesn't list this model." : undefined}
                >
                  <div className="settings-row">
                    <Combobox
                      className="settings-grow"
                      aria-label="Model"
                      freeform
                      value={model}
                      selectedOptions={model ? [model] : []}
                      onOptionSelect={(_, d) => setModel(d.optionValue ?? "")}
                      onChange={(e) => setModel(e.target.value)}
                      placeholder="Test the connection to list models"
                    >
                      {models.map((m) => (
                        <Option key={m.id} value={m.id} text={m.id}>
                          {m.id + contextLabel(m)}
                        </Option>
                      ))}
                    </Combobox>
                    <Button icon={<PlugConnected20Regular />} onClick={() => void runCheck(baseUrl, keyArgument)} disabled={!baseUrl.trim() || check.state === "checking"}>
                      Test connection
                    </Button>
                  </div>
                </Field>
                <div className={`settings-check settings-check-${check.state}`} role="status" aria-live="polite">
                  {check.state === "checking" && (
                    <>
                      <Spinner size="extra-tiny" /> Connecting…
                    </>
                  )}
                  {check.state === "ok" && (
                    <>
                      <CheckmarkCircle16Filled /> Connected. {check.count === 1 ? "1 model" : `${check.count} models`} available.
                    </>
                  )}
                  {check.state === "error" && (
                    <>
                      <ErrorCircle16Filled /> {check.message}
                    </>
                  )}
                </div>
              </section>

              <section className="settings-section" aria-labelledby="settings-default">
                <h3 id="settings-default" className="settings-heading">
                  Default PDF app
                </h3>
                {system?.isDefaultPdfApp ? (
                  <p className="settings-note">PDFs you open from File Explorer, mail or the browser open in {APP_NAME}.</p>
                ) : (
                  <div className="settings-row settings-spread">
                    <p className="settings-note">PDFs still open in another app.</p>
                    <Button onClick={() => void backend.openDefaultAppsSettings()}>Make {APP_NAME} the default</Button>
                  </div>
                )}
              </section>
              {system && <p className="settings-version">{APP_NAME} {system.version}</p>}
            </DialogContent>
            <DialogActions>
              <Button appearance="primary" type="submit" disabled={saving || !baseUrl.trim() || !model.trim()}>
                Save
              </Button>
              <Button appearance="secondary" onClick={close}>
                Cancel
              </Button>
            </DialogActions>
          </DialogBody>
        </form>
      </DialogSurface>
    </Dialog>
  );
}
