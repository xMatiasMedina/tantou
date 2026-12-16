// The assistant's title: the chat on screen, opening the list of this session's
// chats to switch, rename or delete.
import { Button, Popover, PopoverSurface, PopoverTrigger, Spinner, Tooltip } from "@fluentui/react-components";
import { Add20Regular, ChevronDown16Regular, Delete16Regular, Edit16Regular } from "@fluentui/react-icons";
import { useState } from "react";
import { activeChat, deleteChat, newChat, renameChat, selectChat, useAssistant, type Chat } from "../ai/assistant";

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });

function when(time: number): string {
  const minutes = Math.round((time - Date.now()) / 60_000);
  if (Math.abs(minutes) < 60) return relative.format(minutes, "minute");
  const hours = Math.round(minutes / 60);
  if (Math.abs(hours) < 24) return relative.format(hours, "hour");
  return relative.format(Math.round(hours / 24), "day");
}

function ChatRow({ chat, current, onPick }: { chat: Chat; current: boolean; onPick(): void }) {
  const [mode, setMode] = useState<"row" | "rename" | "delete">("row");

  if (mode === "rename") {
    const commit = (value: string) => {
      renameChat(chat.id, value);
      setMode("row");
    };
    return (
      <li className="chat-row">
        <input
          className="chat-row-input"
          autoFocus
          defaultValue={chat.title}
          aria-label="Chat name"
          maxLength={80}
          onFocus={(e) => e.currentTarget.select()}
          onBlur={(e) => commit(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) commit(e.currentTarget.value);
            if (e.key === "Escape") {
              // Only leaves renaming; the list stays open.
              e.stopPropagation();
              setMode("row");
            }
          }}
        />
      </li>
    );
  }

  if (mode === "delete") {
    return (
      <li className="chat-row chat-row-confirm">
        <span>Delete this chat?</span>
        <Button size="small" appearance="primary" autoFocus onClick={() => deleteChat(chat.id)}>
          Delete
        </Button>
        <Button size="small" onClick={() => setMode("row")}>
          Cancel
        </Button>
      </li>
    );
  }

  return (
    <li className={`chat-row${current ? " current" : ""}`}>
      <button type="button" className="chat-row-pick" aria-current={current || undefined} onClick={onPick}>
        <span className="chat-row-title">{chat.title}</span>
        <span className="chat-row-when">{chat.busy ? "Answering…" : when(chat.updated)}</span>
      </button>
      {chat.busy && <Spinner size="extra-tiny" />}
      <Tooltip content="Rename" relationship="label" withArrow>
        <Button size="small" appearance="subtle" icon={<Edit16Regular />} onClick={() => setMode("rename")} />
      </Tooltip>
      <Tooltip content="Delete" relationship="label" withArrow>
        <Button size="small" appearance="subtle" icon={<Delete16Regular />} onClick={() => setMode("delete")} />
      </Tooltip>
    </li>
  );
}

export function ChatSwitcher({ detail }: { detail?: string }) {
  const [open, setOpen] = useState(false);
  const chats = useAssistant((s) => s.chats);
  const chat = useAssistant(activeChat);
  const listed = [...chats].sort((a, b) => b.updated - a.updated);
  const pick = (action: () => void) => {
    action();
    setOpen(false);
  };

  return (
    <Popover open={open} onOpenChange={(_, d) => setOpen(d.open)} positioning={{ position: "below", align: "start" }} trapFocus>
      <PopoverTrigger disableButtonEnhancement>
        <button type="button" className="assistant-title" aria-label={`Chats. Showing: ${chat.title}`}>
          <span className="assistant-title-line">
            <span className="assistant-title-text">{chat.title}</span>
            <ChevronDown16Regular />
          </span>
          {detail && <span className="assistant-model">{detail}</span>}
        </button>
      </PopoverTrigger>
      <PopoverSurface className="chat-list" aria-label="Chats">
        <ul>
          {listed.map((c) => (
            <ChatRow key={c.id} chat={c} current={c.id === chat.id} onPick={() => pick(() => selectChat(c.id))} />
          ))}
        </ul>
        <Button appearance="subtle" icon={<Add20Regular />} className="chat-list-new" onClick={() => pick(newChat)}>
          New chat
        </Button>
      </PopoverSurface>
    </Popover>
  );
}
