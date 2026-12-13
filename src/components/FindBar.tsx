import { Button, Input, Tooltip } from "@fluentui/react-components";
import { ChevronDown20Regular, ChevronUp20Regular, Dismiss20Regular } from "@fluentui/react-icons";
import { useEffect, useRef, useState } from "react";
import { controller, onFindResult, type FindResult } from "../actions";
import { useStore } from "../store";

export const FOCUS_FIND_EVENT = "tantou:focus-find";

export function FindBar() {
  const setFindOpen = useStore((s) => s.setFindOpen);
  const [query, setQuery] = useState("");
  const [result, setResult] = useState<FindResult | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const focus = () => {
      inputRef.current?.focus();
      inputRef.current?.select();
    };
    focus();
    window.addEventListener(FOCUS_FIND_EVENT, focus);
    const stop = onFindResult(setResult);
    return () => {
      window.removeEventListener(FOCUS_FIND_EVENT, focus);
      stop();
      controller.closeFind();
    };
  }, []);

  let status = "";
  if (query && result) {
    if (result.status === "notFound") status = "No results";
    else if (result.total > 0) status = `${Math.max(result.current, 1)} of ${result.total}`;
  }

  return (
    <div className="findbar" role="search">
      <Input
        size="small"
        appearance="filled-darker"
        placeholder="Find in document"
        aria-label="Find in document"
        value={query}
        input={{ ref: inputRef }}
        onChange={(_, data) => {
          setQuery(data.value);
          controller.find(data.value);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            controller.findAgain(e.shiftKey);
          } else if (e.key === "Escape") {
            e.preventDefault();
            setFindOpen(false);
          }
        }}
        contentAfter={<span className={`find-status${result?.status === "notFound" && query ? " miss" : ""}`}>{status}</span>}
      />
      <Tooltip content="Previous (Shift+Enter)" relationship="label">
        <Button size="small" appearance="subtle" icon={<ChevronUp20Regular />} disabled={!query} onClick={() => controller.findAgain(true)} />
      </Tooltip>
      <Tooltip content="Next (Enter)" relationship="label">
        <Button size="small" appearance="subtle" icon={<ChevronDown20Regular />} disabled={!query} onClick={() => controller.findAgain(false)} />
      </Tooltip>
      <Tooltip content="Close (Esc)" relationship="label">
        <Button size="small" appearance="subtle" icon={<Dismiss20Regular />} onClick={() => setFindOpen(false)} />
      </Tooltip>
    </div>
  );
}
