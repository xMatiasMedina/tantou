import { Button, Field, Input } from "@fluentui/react-components";
import { DocumentOnePageAdd20Regular, DocumentTextExtract20Regular } from "@fluentui/react-icons";
import { useState } from "react";

interface Props {
  /** Pages in the document now. */
  pages: number;
  /** Adds pages from files after `page` (counted from 1). */
  onFiles: (page: number) => void;
  /** Adds one blank page after `page`; leave out to offer files only. */
  onBlank?: (page: number) => void;
  filesLabel?: string;
}

/** "In between": the user types the page the new pages go after. */
export function AfterPage({ pages, onFiles, onBlank, filesLabel = "Add files here" }: Props) {
  const [text, setText] = useState("");
  const page = Number.parseInt(text, 10);
  const valid = Number.isInteger(page) && page >= 1 && page <= pages;
  const error = text.trim() && !valid ? `Type a page from 1 to ${pages}.` : undefined;
  return (
    <Field
      className="after-page"
      label="In between, after page"
      validationState={error ? "error" : "none"}
      validationMessage={error}
      hint={!error ? `The new pages go right after the page you type (1–${pages}).` : undefined}
    >
      <div className="after-page-row">
        <Input
          className="after-page-input"
          type="number"
          min={1}
          max={pages}
          value={text}
          placeholder={pages > 1 ? `e.g. ${Math.ceil(pages / 2)}` : "1"}
          onChange={(_, d) => setText(d.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && valid) {
              e.preventDefault();
              onFiles(page);
            }
          }}
        />
        <Button icon={<DocumentTextExtract20Regular />} disabled={!valid} onClick={() => onFiles(page)}>
          {filesLabel}
        </Button>
        {onBlank && (
          <Button icon={<DocumentOnePageAdd20Regular />} disabled={!valid} onClick={() => onBlank(page)}>
            Blank page here
          </Button>
        )}
      </div>
    </Field>
  );
}
