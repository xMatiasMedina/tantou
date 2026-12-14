import {
  Button,
  Combobox,
  Dialog,
  DialogActions,
  DialogBody,
  DialogContent,
  DialogSurface,
  DialogTitle,
  Dropdown,
  Field,
  Input,
  Option,
  Spinner,
} from "@fluentui/react-components";
import { CheckmarkCircle16Filled, ErrorCircle16Filled, PlugConnected20Regular } from "@fluentui/react-icons";
import { useEffect, useState } from "react";
import { refreshAiSettings } from "../ai/assistant";
import { APP_NAME } from "../appName";
import { backend, errorMessage, type AgentProvider, type AgentStatus, type AiMode, type AiModel, type AiSettings, type LoginMethod, type SystemInfo } from "../backend";
import { openExternal } from "../host";
import { notify, useBridge } from "../ui-bridge";

type Check = { state: "idle" } | { state: "checking" } | { state: "ok"; count: number } | { state: "error"; message: string };

const contextLabel = (m: AiModel) => (m.contextLength ? ` (${Math.round(m.contextLength / 1024)}k context)` : "");

/** Backend messages end with "…in Settings." for the assistant panel; here the user is already in Settings. */
const inSettings = (message: string) => message.replace(/\s*(?:Add|Check) (?:it|them) in Settings\.$/, "");

const MODES: { id: AiMode; label: string }[] = [
  { id: "api", label: "API key" },
  { id: "subscription", label: "Subscription" },
];

type SignIn =
  | { state: "idle" }
  | { state: "working"; text: string; url: string | null }
  | { state: "choose"; methods: LoginMethod[] }
  | { state: "error"; message: string };

/** Subscription: the provider's own app, signed in with the user's account. */
function SubscriptionSettings({ status, provider, onProvider, onStatus }: { status: AgentStatus; provider: AgentProvider; onProvider(p: AgentProvider): void; onStatus(s: AgentStatus): void }) {
  const [signIn, setSignIn] = useState<SignIn>({ state: "idle" });
  const current = status.providers.find((p) => p.id === provider);
  const busy = signIn.state === "working";

  const start = async (method: string | null) => {
    setSignIn({ state: "working", text: "Starting…", url: null });
    try {
      const outcome = await backend.agentSignIn(provider, method, (event) => {
        if (event.kind === "status") setSignIn((s) => ({ state: "working", text: event.text, url: s.state === "working" ? s.url : null }));
        if (event.kind === "url") setSignIn((s) => (s.state === "working" ? { ...s, url: event.url } : s));
      });
      if (outcome.kind === "choose") {
        setSignIn({ state: "choose", methods: outcome.methods });
        return;
      }
      setSignIn({ state: "idle" });
      onStatus(await backend.agentGetStatus());
      notify.success(`Signed in to ${current?.name ?? "the provider"}`);
    } catch (error) {
      const message = errorMessage(error);
      setSignIn(message === "Stopped." ? { state: "idle" } : { state: "error", message });
      onStatus(await backend.agentGetStatus().catch(() => status));
    }
  };

  const signOut = async () => {
    try {
      onStatus(await backend.agentSignOut(provider));
    } catch (error) {
      setSignIn({ state: "error", message: errorMessage(error) });
    }
  };

  return (
    <>
      <Field label="Provider">
        <Dropdown
          value={current?.name ?? ""}
          selectedOptions={[provider]}
          disabled={busy}
          onOptionSelect={(_, d) => {
            if (!d.optionValue) return;
            setSignIn({ state: "idle" });
            onProvider(d.optionValue as AgentProvider);
          }}
        >
          {status.providers.map((p) => (
            <Option key={p.id} value={p.id} text={p.name}>
              {p.name + (p.signedIn ? " (signed in)" : "")}
            </Option>
          ))}
        </Dropdown>
      </Field>
      <p className="settings-note">
        {APP_NAME} runs {current?.name}'s own app and you sign in with your account in the browser. Questions count toward your plan. The login stays in {APP_NAME}'s folder, apart from any other app.
      </p>
      {!status.nodeFound && (
        <p className="settings-note">
          This needs Node.js.{" "}
          <button type="button" className="page-link" onClick={() => void openExternal("https://nodejs.org/")}>
            Get it from nodejs.org
          </button>
          , then sign in.
        </p>
      )}
      <div className="settings-row settings-spread">
        <div className={`settings-check settings-check-${current?.signedIn ? "ok" : "idle"}`} role="status" aria-live="polite">
          {current?.signedIn ? (
            <>
              <CheckmarkCircle16Filled /> Signed in to {current.name}.
            </>
          ) : (
            <>Not signed in.</>
          )}
        </div>
        <div className="settings-row">
          {busy ? (
            <Button onClick={() => void backend.agentCancelSignIn()}>Cancel</Button>
          ) : current?.signedIn ? (
            <Button onClick={() => void signOut()}>Sign out</Button>
          ) : (
            <Button appearance="primary" onClick={() => void start(null)} disabled={!status.nodeFound}>
              Sign in
            </Button>
          )}
        </div>
      </div>
      {signIn.state === "working" && (
        <div className="settings-check settings-check-checking" role="status" aria-live="polite">
          <Spinner size="extra-tiny" /> {signIn.text}
          {signIn.url && (
            <>
              {" "}
              <button type="button" className="page-link" onClick={() => signIn.url && void openExternal(signIn.url)}>
                Open the sign-in page
              </button>
            </>
          )}
        </div>
      )}
      {signIn.state === "choose" && (
        <div className="settings-methods" role="group" aria-label="How to sign in">
          {signIn.methods.map((m) => (
            <Button key={m.id} onClick={() => void start(m.id)}>
              {m.name}
            </Button>
          ))}
          <span className="settings-note">{signIn.methods.map((m) => m.description).filter(Boolean).join(" · ")}</span>
        </div>
      )}
      {signIn.state === "error" && (
        <div className="settings-check settings-check-error" role="status" aria-live="polite">
          <ErrorCircle16Filled /> {signIn.message}
        </div>
      )}
    </>
  );
}

export function SettingsDialog({ system }: { system: SystemInfo | null }) {
  const open = useBridge((s) => s.settings);
  const [agent, setAgent] = useState<AgentStatus | null>(null);
  const [mode, setMode] = useState<AiMode>("api");
  const [provider, setProvider] = useState<AgentProvider>("claude");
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
      .agentGetStatus()
      .then((s) => {
        if (!live) return;
        setAgent(s);
        setMode(s.mode);
        setProvider(s.provider);
      })
      .catch(() => undefined);
    backend
      .aiGetSettings()
      .then((s) => {
        if (!live) return;
        setSaved(s);
        setBaseUrl(s.baseUrl);
        setModel(s.model);
        // With a key on file the list of models is one quick, read-only request away.
        if (s.hasKey && s.baseUrl) void runCheck(s.baseUrl, null);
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
      if (mode === "api" || baseUrl.trim()) await backend.aiSaveSettings({ baseUrl: baseUrl.trim(), model: model.trim(), apiKey: keyArgument });
      await backend.agentSaveSettings(mode, provider);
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
                <Field label="Connect with">
                  <Dropdown
                    value={MODES.find((m) => m.id === mode)?.label ?? ""}
                    selectedOptions={[mode]}
                    onOptionSelect={(_, d) => d.optionValue && setMode(d.optionValue as AiMode)}
                  >
                    {MODES.map((m) => (
                      <Option key={m.id} value={m.id}>
                        {m.label}
                      </Option>
                    ))}
                  </Dropdown>
                </Field>
                {mode === "subscription" ? (
                  agent ? (
                    <SubscriptionSettings status={agent} provider={provider} onProvider={setProvider} onStatus={setAgent} />
                  ) : (
                    <Spinner size="tiny" />
                  )
                ) : (
                  <>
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
                  </>
                )}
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
              <Button appearance="primary" type="submit" disabled={saving || (mode === "api" && (!baseUrl.trim() || !model.trim()))}>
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
